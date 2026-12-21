//! Session settings travel with the connection across writer reservations.
use super::*;
use std::time::{SystemTime, UNIX_EPOCH};
use std::sync::Arc;

pub fn micros() -> Result<i64,SqlError> {
    let bad = || SqlError::new("58030", "could not read system clock".to_string());
    let d = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_| bad())?;
    i64::try_from(d.as_micros()).ok().and_then(|n| n.checked_sub(946684800000000)).ok_or_else(bad)
}

impl Engine {
    pub fn clock(&self) -> Result<types::Clock,SqlError> {
        types::Clock::new(self.settings.zone, if self.tx_start == 0 { micros()? } else { self.tx_start })
    }
}

#[derive(Clone)]
pub struct Settings {
    pub user: String,
    pub session: String,
    pub login: String,
    pub(crate) identities: [u32;3],
    pub(crate) restricted: bool,
    pub(crate) is_superuser: bool,
    pub database: String,
    pub pid: u32,
    pub encrypted: bool,
    pub cipher: String,
    pub client_addr: String,
    pub client_port: u16,
    pub port: i32,
    pub(crate) values: Arc<BTreeMap<String,String>>,
    /// Clones across savepoints and nested calls share session-local values.
    pub(super) counters: std::sync::Arc<std::sync::Mutex<sequence::Session>>,
    application: String,
    /// Session defaults from the role and the startup packet, which RESET
    /// returns to, as PostgreSQL's reset values from PGC_S_USER and PGC_S_CLIENT.
    resets: Arc<BTreeMap<String,String>>,
    pub zone: types::Zone,
    timeout: i64,
    pub lock_timeout: u64,
    pub deadlock_timeout: u64,
    deadline: Option<i64>,
    standby: bool,
    queried: bool,
}

const DEFAULTS: [(&str,&str);42] = [
    ("DateStyle","ISO, MDY"), ("IntervalStyle","postgres"), ("TimeZone","UTC"),
    ("application_name",""), ("client_encoding","UTF8"), ("standard_conforming_strings","on"),
    ("default_transaction_read_only","off"), ("in_hot_standby","off"), ("transaction_read_only","off"),
    ("lock_timeout","0"), ("deadlock_timeout","1s"), ("idle_in_transaction_session_timeout","0"), ("transaction_timeout","0"),
    ("row_security","on"), ("synchronize_seqscans","on"), ("check_function_bodies","on"),
    ("xmloption","content"), ("client_min_messages","notice"), ("default_tablespace",""),
    ("default_table_access_method","heap"), ("password_encryption","scram-sha-256"),
    ("server_version","17.11"), ("server_version_num","170011"), ("server_encoding","UTF8"),
    ("transaction_isolation","read committed"), ("default_transaction_isolation","read committed"),
    ("search_path","\"$user\", public"), ("statement_timeout","0"), ("extra_float_digits","1"),
    ("ssl","off"), ("ssl_min_protocol_version","TLSv1.3"), ("ssl_ciphers",""),
    // Planner switches are accepted and ignored; GIN has no pending list.
    ("enable_seqscan","on"), ("enable_indexscan","on"), ("enable_bitmapscan","on"), ("gin_pending_list_limit","4MB"),
    ("default_statistics_target","100"), ("shared_preload_libraries",""), ("pg_stat_statements.max","5000"),
    ("pg_stat_statements.track","top"), ("pg_stat_statements.track_utility","on"), ("pg_stat_statements.save","on"),
];

impl Settings {
    pub fn application_name(&self) -> &str {
        self.values.get("application_name").map_or("", |v| v.as_str())
    }

    pub fn new(application: &str) -> Self {
        let mut values = BTreeMap::new();
        for (k,v) in DEFAULTS { values.insert(k.to_string(), v.to_string()); }
        values.insert("application_name".to_string(),application.to_string());
        Self { encrypted:false, cipher:String::new(), client_addr:String::new(), client_port:0, counters: Arc::new(std::sync::Mutex::new(sequence::Session::default())), is_superuser:true, identities: [10;3], restricted: false, session: "rattledb".to_string(), login: "rattledb".to_string(), user: "rattledb".to_string(), database: "rattledb".to_string(), pid: 1, port: 5432, values: Arc::new(values), application: application.to_string(), resets: Arc::new(BTreeMap::new()), zone: types::Zone::UTC, timeout: 0, lock_timeout:0, deadlock_timeout:1000, deadline: None, standby: false, queried: false }
    }

    pub fn connection(&mut self, enabled: bool, suites: &str, encrypted: bool, cipher: &str, addr: String, port: u16) {
        self.change("ssl",if enabled { "on" } else { "off" });
        self.change("ssl_ciphers",suites);
        self.encrypted = encrypted;
        self.cipher = cipher.to_string();
        self.client_addr = addr;
        self.client_port = port;
    }

    /// Protocol frames, transaction rollback and Parse take frequent
    /// snapshots. Copy the map only when a setting actually changes.
    fn change(&mut self, key: &str, value: &str) {
        if self.values.get(key).map(|s| s.as_str()) == Some(value) { return; }
        let mut next = (*self.values).clone();
        next.insert(key.to_string(),value.to_string());
        self.values = Arc::new(next);
    }

    /// Recovery forces the current transaction read-only, even if a
    /// session overrides its default. Recheck the role after promotion.
    pub fn begin(&mut self, standby: bool) {
        self.standby = standby;
        self.queried = false;
        let isolation = self.values.get("default_transaction_isolation").cloned().unwrap_or_default();
        self.change("transaction_isolation",&isolation);
        self.change("in_hot_standby",if standby { "on" } else { "off" });
        let read_only = standby || self.values.get("default_transaction_read_only").map_or(false, |v| v == "on");
        self.change("transaction_read_only",if read_only { "on" } else { "off" });
    }

    pub fn isolation(&self) -> &str {
        self.values.get("transaction_isolation").map_or("read committed", |v| v.as_str())
    }

    /// TimeZone from the startup packet; PostgreSQL refuses the login if it is invalid.
    pub fn set_time_zone(&mut self, value: &str) -> Result<(),SqlError> {
        self.set_default("TimeZone",value)
    }

    /// Set a parameter and make the value what RESET returns to.
    pub fn set_default(&mut self, name: &str, value: &str) -> Result<(),SqlError> {
        self.run("set",name,Some(value))?;
        if let Some((key,_)) = DEFAULTS.iter().find(|(k,_)| k.eq_ignore_ascii_case(name)) {
            let mut next = (*self.resets).clone();
            next.insert(key.to_string(),value.to_string());
            self.resets = Arc::new(next);
        }
        Ok(())
    }

    pub fn time_zone(&self) -> String {
        self.values.get("TimeZone").cloned().unwrap_or_else(|| "UTC".to_string())
    }

    pub fn set_isolation(&mut self, value: &str) -> Result<(),SqlError> {
        self.run("set","transaction_isolation",Some(value)).map(|_| ())
    }

    pub fn read_only(&self) -> bool {
        self.standby || self.values.get("transaction_read_only").map_or(false, |v| v == "on")
    }

    pub fn note_query(&mut self) { self.queried = true; }

    pub fn start(&mut self) -> Result<(),SqlError> {
        self.deadline = if self.timeout > 0 { micros()?.checked_add(self.timeout) } else { None };
        Ok(())
    }

    pub fn expired(&self) -> Result<bool,SqlError> {
        match self.deadline { Some(end) => Ok(micros()? >= end), None => Ok(false) }
    }

    pub fn clock(&self) -> Result<types::Clock,SqlError> { types::Clock::new(self.zone, micros()?) }

    pub fn format(&self, v: &Value) -> Option<String> {
        if let Value::Temporal(t) = v {
            let style = self.values.get("IntervalStyle").map_or("postgres",|s| s.as_str());
            return Some(t.format_style(self.zone,style));
        }
        if let Value::Float4(f) = v {
            let digits = self.values.get("extra_float_digits").and_then(|s| s.parse().ok()).unwrap_or(1);
            return Some(builtins::numbers::real_out(*f,digits));
        }
        types::format_in(v,self.zone)
    }

    pub fn changes(&self, old: &Self) -> Vec<(&'static str, String)> {
        let mut out = Vec::new();
        if self.is_superuser!=old.is_superuser {
            out.push(("is_superuser",if self.is_superuser {"on"} else {"off"}.to_string()));
        }
        if self.session!=old.session { out.push(("session_authorization",self.session.clone())); }
        for (name,_) in DEFAULTS.iter().take(8) {
            if self.values.get(*name) != old.values.get(*name) {
                if let Some(v) = self.values.get(*name) { out.push((*name,v.clone())); }
            }
        }
        out
    }

    pub(crate) fn run(&mut self, command: &str, name: &str, input: Option<&str>) -> Result<QueryResult,SqlError> {
        if command == "reset" && name == "all" {
            let mut reset = Self::new(&self.application);
            reset.identities = self.identities;
            reset.restricted = self.restricted;
            reset.is_superuser = self.is_superuser;
            reset.session = self.session.clone();
            reset.login = self.login.clone();
            reset.user = self.user.clone();
            reset.database = self.database.clone();
            reset.connection(self.values.get("ssl").map_or(false,|v| v == "on"),
                self.values.get("ssl_ciphers").map_or("",|s| s.as_str()),self.encrypted,&self.cipher,
                self.client_addr.clone(),self.client_port);
            reset.pid = self.pid;
            reset.port = self.port;
            reset.begin(self.standby);
            reset.queried = self.queried;
            reset.change("transaction_isolation",self.isolation());
            reset.counters = self.counters.clone();
            if self.read_only() { reset.change("transaction_read_only","on"); }
            for (k,v) in self.resets.iter() { reset.run("set",k,Some(v))?; }
            reset.resets = self.resets.clone();
            *self = reset;
            return Ok(QueryResult::command("RESET".to_string()));
        }
        let (key,default) = DEFAULTS.iter().copied().find(|(k,_)| k.eq_ignore_ascii_case(name))
            .ok_or_else(|| SqlError::new("42704", format!("unrecognized configuration parameter \"{}\"", name)))?;
        if command == "show" {
            let mut r = QueryResult::command("SHOW".to_string());
            r.columns = Some(vec![Column { name: key.to_string(), type_oid: 25, type_size: -1,
                type_modifier: -1, table_oid: 0, column_number: 0 }]);
            r.rows.push(vec![self.values.get(key).cloned()]);
            return Ok(r);
        }
        let resets = self.resets.clone();
        let raw = match (input, resets.get(key)) {
            (Some(v), _) => v,
            (None, Some(v)) => v.as_str(),
            (None, None) => if key == "application_name" { &self.application } else { default },
        };
        let bad = || SqlError::new("22023", format!("invalid value for parameter \"{}\": \"{}\"", key,raw));
        let lower = raw.to_ascii_lowercase();
        let value = match key {
            "transaction_isolation" | "default_transaction_isolation" => {
                if !matches!(lower.as_str(),"read committed"|"read uncommitted"|"repeatable read"|"serializable") {
                    return Err(bad());
                }
                if key == "transaction_isolation" && self.queried && lower != self.isolation() {
                    return Err(SqlError::new("25001","SET TRANSACTION ISOLATION LEVEL must be called before any query".to_string()));
                }
                lower
            }
            "TimeZone" => {
                // SHOW reports the canonical spelling, as PostgreSQL does.
                let (zone, shown) = types::Zone::setting(raw).ok_or_else(bad)?;
                self.zone = zone;
                shown
            }
            "DateStyle" => {
                for part in lower.split(',') {
                    if !matches!(part.trim(),"iso"|"sql"|"postgres"|"german"|"mdy"|"dmy"|"ymd") { return Err(bad()); }
                }
                default.to_string()
            }
            "IntervalStyle" if matches!(lower.as_str(),"postgres"|"iso_8601"|"sql_standard"|"postgres_verbose") => lower,
            "client_encoding" if matches!(lower.as_str(),"utf8"|"utf-8"|"unicode") => "UTF8".to_string(),
            "in_hot_standby" => return Err(SqlError::new("55P02",
                "parameter \"in_hot_standby\" cannot be changed".to_string())),
            "gin_pending_list_limit" => {
                let n = lower.trim_end_matches(|c: char| c.is_ascii_alphabetic());
                let factor: i64 = match lower.get(n.len()..).ok_or_else(bad)? { ""|"kb" => 1, "mb" => 1024, "gb" => 1048576, _ => return Err(bad()) };
                let kb = n.trim().parse::<i64>().ok().and_then(|v| v.checked_mul(factor)).ok_or_else(bad)?;
                if !(64..=2147483647).contains(&kb) {
                    return Err(SqlError::new("22023",format!(
                        "{} kB is outside the valid range for parameter \"gin_pending_list_limit\" (64 kB .. 2147483647 kB)",kb)));
                }
                if kb % 1048576 == 0 { format!("{}GB",kb/1048576) } else if kb % 1024 == 0 { format!("{}MB",kb/1024) } else { format!("{}kB",kb) }
            }
            "transaction_read_only" | "default_transaction_read_only" | "standard_conforming_strings"
                | "enable_seqscan" | "enable_indexscan" | "enable_bitmapscan" => match lower.as_str() {
                "on"|"true"|"1"|"yes" => "on".to_string(),
                "off"|"false"|"0"|"no" => "off".to_string(),
                _ => return Err(bad()),
            },
            "statement_timeout"|"lock_timeout"|"deadlock_timeout" => {
                let n = lower.trim_end_matches(|c: char| c.is_ascii_alphabetic());
                let unit = lower.get(n.len()..).ok_or_else(bad)?;
                let factor = match unit { ""|"ms" => 1, "s" => 1000, "min" => 60000, "h" => 3600000, _ => return Err(bad()) };
                // PostgreSQL: integer overflow is an invalid value with a
                // hint; an in-range value below the minimum is out of range.
                let wide = n.trim().parse::<i64>().map_err(|_| bad())?;
                let ms = wide.checked_mul(factor).and_then(|x| i32::try_from(x).ok()).ok_or_else(|| {
                    let mut e = bad();
                    e.hint = Some("Value exceeds integer range.".to_string());
                    e
                })?;
                let least = if key == "deadlock_timeout" { 1 } else { 0 };
                if ms < least {
                    return Err(SqlError::new("22023",format!(
                        "{} ms is outside the valid range for parameter \"{}\" ({} ms .. 2147483647 ms)",ms,key,least)));
                }
                let wait = u64::try_from(ms).map_err(|_| bad())?;
                match key {
                    "lock_timeout" => self.lock_timeout = wait,
                    "deadlock_timeout" => self.deadlock_timeout = wait,
                    _ => self.timeout = i64::from(ms).saturating_mul(1000),
                }
                if ms == 0 { "0".to_string() }
                else if ms % 60000 == 0 { format!("{}min",ms/60000) }
                else if ms % 1000 == 0 { format!("{}s",ms/1000) }
                else { format!("{}ms",ms) }
            }
            "extra_float_digits" if matches!(raw.parse::<i32>(),Ok(-15..=3)) => raw.to_string(),
            "idle_in_transaction_session_timeout"|"transaction_timeout" if raw=="0" => raw.to_string(),
            "synchronize_seqscans"|"row_security"|"check_function_bodies" if matches!(lower.as_str(),"off"|"false"|"on"|"true") => lower,
            "default_statistics_target" => {
                let n = raw.trim().parse::<i64>().map_err(|_| bad())?;
                if !(1..=10000).contains(&n) {
                    return Err(SqlError::new("22023",format!(
                        "{} is outside the valid range for parameter \"{}\" (1 .. 10000)",n,key)));
                }
                n.to_string()
            }
            "shared_preload_libraries" | "pg_stat_statements.max" => return Err(SqlError::new("55P02",
                format!("parameter \"{}\" cannot be changed without restarting the server",key))),
            "pg_stat_statements.track" | "pg_stat_statements.track_utility" if !self.is_superuser => return Err(SqlError::new("42501",
                format!("permission denied to set parameter \"{}\"",key))),
            "pg_stat_statements.save" => return Err(SqlError::new("55P02",
                "parameter \"pg_stat_statements.save\" cannot be changed now".to_string())),
            "pg_stat_statements.track" if matches!(lower.as_str(),"none"|"top"|"all") => lower,
            "pg_stat_statements.track_utility" => match lower.as_str() {
                "on"|"true"|"1"|"yes" => "on".to_string(),
                "off"|"false"|"0"|"no" => "off".to_string(),
                _ => return Err(bad()),
            },
            "xmloption" if lower=="content" => lower,
            "password_encryption" if lower=="scram-sha-256" => lower,
            "default_table_access_method" if lower=="heap" => lower,
            "default_tablespace" if raw.is_empty() => String::new(),
            "client_min_messages" if matches!(lower.as_str(),"notice"|"warning"|"error") => lower,
            "application_name" | "search_path" => raw.to_string(),
            _ => return Err(bad()),
        };
        if key == "transaction_read_only" && value == "off" && self.read_only() {
            if self.standby {
                return Err(SqlError::new("0A000", "cannot set transaction read-write mode during recovery".to_string()));
            }
            if self.queried {
                return Err(SqlError::new("25001", "transaction read-write mode must be set before any query".to_string()));
            }
        }
        self.change(key,&value);
        Ok(QueryResult::command(command.to_ascii_uppercase()))
    }
}
