//! Session settings travel with the connection across writer reservations.
use super::*;
use std::time::{SystemTime, UNIX_EPOCH};
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use syscat::settings::{all, find, Effect, Setting};

pub(crate) mod value;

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

/// What SET changes, as COMMIT after a SET LOCAL returns to it.
#[derive(Clone)]
struct Saved {
    values: Arc<BTreeMap<String,String>>,
    zone: types::Zone,
    timeout: i64,
    lock_timeout: u64,
    deadlock_timeout: u64,
    identities: [u32;3],
    user: String,
    session: String,
    is_superuser: bool,
    touched: Arc<BTreeSet<String>>,
}

impl Saved {
    /// Take a finished function's changes. The settings it `kept` for itself,
    /// its `SET` clauses, and the role of a security definer function end
    /// with it, unless a plain `SET` inside named them again.
    fn adopt(&mut self, from: Saved, kept: &[&str], set: &BTreeSet<String>, identity: bool) {
        let mine = std::mem::replace(self,from);
        self.touched = mine.touched.clone();
        if !set.is_subset(&self.touched) { Arc::make_mut(&mut self.touched).extend(set.iter().cloned()); }
        for &name in kept {
            if set.contains(name) || set.contains("all") || self.values.get(name) == mine.values.get(name) { continue; }
            let values = Arc::make_mut(&mut self.values);
            match mine.values.get(name) {
                Some(v) => { values.insert(name.to_string(),v.clone()); }
                None => { values.remove(name); }
            }
            let (mut style,old) = (self.zone.style(),mine.zone.style());
            match name {
                "TimeZone" => self.zone = mine.zone.styled(style),
                "DateStyle" => { style.dates = old.dates; style.order = old.order; self.zone = self.zone.styled(style); }
                "IntervalStyle" => { style.intervals = old.intervals; self.zone = self.zone.styled(style); }
                "bytea_output" => { style.escape = old.escape; self.zone = self.zone.styled(style); }
                "extra_float_digits" => { style.digits = old.digits; self.zone = self.zone.styled(style); }
                "xmloption" => { style.xml_document = old.xml_document; self.zone = self.zone.styled(style); }
                "xmlbinary" => { style.xml_hex = old.xml_hex; self.zone = self.zone.styled(style); }
                "statement_timeout" => self.timeout = mine.timeout,
                "lock_timeout" => self.lock_timeout = mine.lock_timeout,
                "deadlock_timeout" => self.deadlock_timeout = mine.deadlock_timeout,
                _ => {}
            }
        }
        if identity {
            self.identities = mine.identities;
            self.user = mine.user;
            self.session = mine.session;
            self.is_superuser = mine.is_superuser;
        }
    }
}

/// The state set_config calls lead to, and what COMMIT then restores.
type Live = (Saved,Option<Arc<Saved>>);

#[derive(Clone)]
pub struct Settings {
    pub user: String,
    pub session: String,
    pub login: String,
    pub(crate) identities: [u32;3],
    pub(crate) restricted: bool,
    /// How many trigger functions run inside one another here.
    pub(crate) trigger_depth: u32,
    /// What restricts it is maintenance of a table, not a function.
    pub(crate) maintaining: bool,
    pub(crate) is_superuser: bool,
    /// What this routine call has set for longer than itself, by a `SET` or
    /// `RESET` without `LOCAL`.
    touched: Arc<BTreeSet<String>>,
    pub database: String,
    pub pid: u32,
    pub encrypted: bool,
    pub cipher: String,
    pub client_addr: String,
    pub client_port: u16,
    pub port: i32,
    /// Values the session changed, as SHOW prints them. Built-in parameters
    /// use their listed spelling, custom ones lower case.
    values: Arc<BTreeMap<String,String>>,
    /// Clones across savepoints and nested calls share session-local values.
    pub(super) counters: std::sync::Arc<std::sync::Mutex<sequence::Session>>,
    /// Session defaults from the role and the startup packet, which RESET
    /// returns to, as PostgreSQL's reset values from PGC_S_USER and PGC_S_CLIENT.
    resets: Arc<BTreeMap<String,String>>,
    /// What the server reports about itself.
    server: Arc<BTreeMap<String,String>>,
    /// Custom names this session has used. They stay known, with an empty
    /// value, after the value itself is rolled back or reset.
    known: Arc<Mutex<BTreeSet<String>>>,
    /// The state COMMIT returns to once a SET LOCAL ran.
    outer: Option<Arc<Saved>>,
    /// The result of set_config calls in the running statement. Evaluation
    /// only has a shared engine, so the statement's end installs it.
    live: Arc<Mutex<Option<Live>>>,
    /// The session's `random()` generator.
    pub(crate) prng: crate::random::Prng,
    pub zone: types::Zone,
    timeout: i64,
    pub lock_timeout: u64,
    pub deadlock_timeout: u64,
    deadline: Option<i64>,
    /// When transaction_timeout ends the running transaction.
    ends: Option<i64>,
    standby: bool,
    queried: bool,
}

/// Parameters whose changes the client hears about.
const REPORTED: [&str;8] = ["DateStyle","IntervalStyle","TimeZone","application_name","client_encoding","standard_conforming_strings",
    "default_transaction_read_only","in_hot_standby"];

pub(crate) const SEARCH_PATH: &str = "\"$user\", public";

/// RESET ALL leaves the running transaction alone.
const TRANSACTION: [&str;4] = ["transaction_isolation","transaction_read_only","transaction_deferrable","in_hot_standby"];

pub const TRANSACTION_TIMEOUT: (&str,&str) = ("25P04","terminating connection due to transaction timeout");

/// The clock's reading after so many milliseconds, or none for 0.
fn until(limit: u64) -> Option<i64> {
    if limit == 0 { return None; }
    micros().ok()?.checked_add(i64::try_from(limit).ok()?.checked_mul(1000)?)
}

pub(crate) fn unrecognized(name: &str) -> SqlError {
    SqlError::new("42704", format!("unrecognized configuration parameter \"{}\"", name))
}

fn invalid_name(name: &str, detail: String) -> SqlError {
    SqlError::new("42602",format!("invalid configuration parameter name \"{}\"",name)).with_detail(detail)
}

impl Settings {
    pub fn application_name(&self) -> &str { self.value("application_name").unwrap_or("") }

    pub fn new(application: &str) -> Self {
        let mut resets = BTreeMap::new();
        if !application.is_empty() { resets.insert("application_name".to_string(),application.to_string()); }
        let resets = Arc::new(resets);
        Self { touched:Arc::default(), encrypted:false, cipher:String::new(), client_addr:String::new(), client_port:0, counters: Arc::new(std::sync::Mutex::new(sequence::Session::default())), is_superuser:true, identities: [10;3], restricted: false, maintaining: false, trigger_depth: 0, session: "rattledb".to_string(), login: "rattledb".to_string(), user: "rattledb".to_string(), database: "rattledb".to_string(), pid: 1, port: 5432, values: resets.clone(), resets, server: Arc::new(BTreeMap::new()), known: Arc::default(), outer: None, live: Arc::default(), prng: Arc::default(), zone: types::Zone::UTC, timeout: 0, lock_timeout:0, deadlock_timeout:1000, deadline: None, ends: None, standby: false, queried: false }
    }

    /// Report a server parameter, such as `data_directory`, with this value.
    pub fn describe_server(&mut self, name: &str, value: &str) {
        if let Some(s) = find(name) {
            let shown = value::normal(s,value).unwrap_or_else(|_| value.to_string());
            Arc::make_mut(&mut self.server).insert(s.name.to_string(),shown);
        }
    }

    pub fn connection(&mut self, enabled: bool, suites: &str, encrypted: bool, cipher: &str, addr: String, port: u16) {
        self.describe_server("ssl",if enabled { "on" } else { "off" });
        self.describe_server("ssl_ciphers",suites);
        self.encrypted = encrypted;
        self.cipher = cipher.to_string();
        self.client_addr = addr;
        self.client_port = port;
    }

    /// Protocol frames, transaction rollback and Parse take frequent
    /// snapshots. Copy the map only when a setting actually changes.
    fn change(&mut self, key: &str, value: &str) {
        if self.values.get(key).map(|s| s.as_str()) == Some(value) { return; }
        Arc::make_mut(&mut self.values).insert(key.to_string(),value.to_string());
    }

    /// Recovery forces the current transaction read-only, even if a
    /// session overrides its default. Recheck the role after promotion.
    pub fn begin(&mut self, standby: bool) {
        self.standby = standby;
        self.queried = false;
        let isolation = self.value("default_transaction_isolation").unwrap_or("read committed").to_string();
        self.change("transaction_isolation",&isolation);
        let deferrable = self.value("default_transaction_deferrable").unwrap_or("off").to_string();
        self.change("transaction_deferrable",&deferrable);
        self.change("in_hot_standby",if standby { "on" } else { "off" });
        let read_only = standby || self.value("default_transaction_read_only") == Some("on");
        self.change("transaction_read_only",if read_only { "on" } else { "off" });
        self.ends = until(self.limit("transaction_timeout"));
    }

    /// No transaction is open anymore, so none can run out of time.
    pub fn leave(&mut self) { self.ends = None; }

    /// A timeout in milliseconds; 0 is off.
    fn limit(&self, name: &str) -> u64 {
        let Some(v) = self.values.get(name).or_else(|| self.server.get(name)) else { return 0; };
        find(name).map_or(0,|s| value::millis(s,v))
    }

    /// How long the client may stay silent now, and the error that ends
    /// the session after that.
    pub fn patience(&self, open: bool) -> Result<Option<(std::time::Duration,&'static str,&'static str)>,SqlError> {
        let (name,code,message) = if open {
            ("idle_in_transaction_session_timeout","25P03","terminating connection due to idle-in-transaction timeout")
        } else { ("idle_session_timeout","57P05","terminating connection due to idle-session timeout") };
        let idle = match self.limit(name) { 0 => None, n => Some((std::time::Duration::from_millis(n),code,message)) };
        let left = match self.ends {
            Some(end) if open => std::time::Duration::from_micros(u64::try_from(end.saturating_sub(micros()?)).unwrap_or(0)),
            _ => return Ok(idle),
        };
        Ok(match idle { Some(i) if i.0 < left => Some(i), _ => Some((left,TRANSACTION_TIMEOUT.0,TRANSACTION_TIMEOUT.1)) })
    }

    fn saved(&self) -> Saved {
        Saved { values: self.values.clone(), zone: self.zone, timeout: self.timeout, lock_timeout: self.lock_timeout,
            deadlock_timeout: self.deadlock_timeout, identities: self.identities, user: self.user.clone(),
            session: self.session.clone(), is_superuser: self.is_superuser,
            touched: self.touched.clone() }
    }

    fn restore(&mut self, from: Saved) {
        self.values = from.values;
        self.zone = from.zone;
        self.timeout = from.timeout;
        self.lock_timeout = from.lock_timeout;
        self.deadlock_timeout = from.deadlock_timeout;
        self.identities = from.identities;
        self.user = from.user;
        self.session = from.session;
        self.is_superuser = from.is_superuser;
        self.touched = from.touched;
    }

    fn take_live(&self) -> Option<Live> { self.live.lock().unwrap_or_else(|e| e.into_inner()).take() }

    /// COMMIT undoes SET LOCAL.
    pub fn commit(&mut self) {
        self.settle();
        if let Some(outer) = self.outer.take() { self.restore((*outer).clone()); }
    }

    /// Install what set_config changed during the statement.
    pub(crate) fn settle(&mut self) {
        if let Some((now,outer)) = self.take_live() {
            self.restore(now);
            self.outer = outer;
        }
    }

    /// Forget set_config calls of a failed statement.
    pub(crate) fn discard_live(&self) { self.take_live(); }

    /// The settings as the running statement sees them, with its own
    /// set_config calls. A called function starts from here.
    pub(crate) fn frame(&self) -> Settings {
        let live = self.live.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let mut next = self.clone();
        next.live = Arc::default();
        if let Some((now,outer)) = live {
            next.restore(now);
            next.outer = outer;
        }
        next
    }

    /// Make this the state after the running statement.
    pub(crate) fn set_live(&self, next: &Settings) {
        *self.live.lock().unwrap_or_else(|e| e.into_inner()) = Some((next.saved(),next.outer.clone()));
    }

    /// Changes a function made outlive it (see `Saved::adopt`).
    pub(crate) fn adopt(&self, after: &Settings, kept: &[&str], definer: bool) {
        let mut live = self.live.lock().unwrap_or_else(|e| e.into_inner());
        let (values,outer,identities) = live.as_ref().map_or((&self.values,&self.outer,self.identities),|(s,o)| (&s.values,o,s.identities));
        let same = match (outer,&after.outer) {
            (None,None) => true,
            (Some(a),Some(b)) => Arc::ptr_eq(a,b),
            _ => false,
        };
        if same && Arc::ptr_eq(values,&after.values) && after.touched.is_empty() && (definer || identities == after.identities) { return; }
        let (mut now,outer) = live.take().unwrap_or_else(|| (self.saved(),self.outer.clone()));
        let committed = after.outer.as_ref().map(|o| {
            let mut committed = outer.as_ref().map_or_else(|| now.clone(),|x| (**x).clone());
            committed.adopt((**o).clone(),kept,&after.touched,definer);
            Arc::new(committed)
        });
        now.adopt(after.saved(),kept,&after.touched,definer);
        *live = Some((now,committed));
    }

    fn touch(&mut self, name: &str) {
        let name = find(name).map_or_else(|| name.to_ascii_lowercase(),|s| s.name.to_string());
        if !self.touched.contains(&name) { Arc::make_mut(&mut self.touched).insert(name); }
    }

    /// A new call starts with nothing set.
    pub(crate) fn forget_touched(&mut self) { self.touched = Arc::default(); }

    /// For the parameters looked at for every row or name.
    fn set_or<'a>(&'a self, name: &str, default: &'a str) -> &'a str { self.values.get(name).map_or(default,|v| v.as_str()) }

    pub(crate) fn search_path(&self) -> &str { self.set_or("search_path",SEARCH_PATH) }
    pub(crate) fn path_names(&self) -> Vec<String> { value::names(self.search_path()).unwrap_or_default() }

    pub fn isolation(&self) -> &str { self.set_or("transaction_isolation","read committed") }

    /// Whether client_min_messages lets this message through.
    pub fn hears(&self, severity: &str) -> bool {
        const LEVELS: [&str;9] = ["debug5","debug4","debug3","debug2","debug1","log","notice","warning","error"];
        let level = |name: &str| LEVELS.iter().position(|l| l.eq_ignore_ascii_case(name));
        let wanted = if severity == "DEBUG" { "debug1" } else { severity };
        level(wanted).map_or(true,|n| Some(n) >= level(self.set_or("client_min_messages","notice")))
    }

    /// The current value of a built-in parameter without a unit.
    pub fn value(&self, name: &str) -> Option<&str> {
        self.values.get(name).or_else(|| self.server.get(name)).map(|v| v.as_str()).or_else(|| find(name).map(|s| s.default))
    }

    /// What SHOW prints for a built-in parameter.
    fn shown(&self, s: &Setting) -> String {
        self.values.get(s.name).or_else(|| self.server.get(s.name)).cloned().unwrap_or_else(|| Self::initial(s))
    }

    fn initial(s: &Setting) -> String { value::normal(s,s.default).unwrap_or_else(|_| s.default.to_string()) }

    /// Look up any parameter by any spelling, including set_config calls
    /// made earlier in the same statement.
    pub(crate) fn current(&self, name: &str) -> Result<Option<String>,SqlError> {
        let live = self.live.lock().unwrap_or_else(|e| e.into_inner()).is_some();
        if live { self.frame().lookup(name) } else { self.lookup(name) }
    }

    /// The current and the session user, after set_config calls made earlier
    /// in the same statement.
    pub(crate) fn identity(&self) -> (String,String) {
        match self.live.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            Some((now,_)) => (now.user.clone(),now.session.clone()),
            None => (self.user.clone(),self.session.clone()),
        }
    }

    fn lookup(&self, name: &str) -> Result<Option<String>,SqlError> {
        if let Some(s) = find(name) {
            self.examine(s)?;
            return Ok(Some(self.shown(s)));
        }
        let key = name.to_ascii_lowercase();
        Ok(match key.as_str() {
            "is_superuser" => Some(if self.is_superuser { "on" } else { "off" }.to_string()),
            "session_authorization" => Some(self.session.clone()),
            "role" => Some(if self.session == self.user { "none".to_string() } else { self.user.clone() }),
            _ => match self.values.get(&key) {
                Some(v) => Some(v.clone()),
                None if key.contains('.') && self.known.lock().unwrap_or_else(|e| e.into_inner()).contains(&key) => Some(String::new()),
                None => None,
            },
        })
    }

    /// Where the server keeps its files is not for every role.
    fn examine(&self, s: &Setting) -> Result<(),SqlError> {
        if s.name != "data_directory" || self.is_superuser { return Ok(()); }
        Err(SqlError::new("42501","permission denied to examine \"data_directory\"".to_string())
            .with_detail("Only roles with privileges of the \"pg_read_all_settings\" role may examine this parameter.".to_string()))
    }

    /// The rows of pg_settings: the parameter, its value, the value RESET
    /// returns to, and where the current one came from.
    pub(crate) fn listed(&self) -> Vec<(&'static Setting,String,String,&'static str)> {
        let mut out = Vec::new();
        for s in all() {
            if self.examine(s).is_err() { continue; }
            let shown = self.shown(s);
            let reset = self.resets.get(s.name).or_else(|| self.server.get(s.name)).cloned().unwrap_or_else(|| Self::initial(s));
            let source = if self.server.contains_key(s.name) { "configuration file" }
                else if TRANSACTION.contains(&s.name) { "override" }
                else if !self.values.contains_key(s.name) { "default" }
                else if shown == reset && self.resets.contains_key(s.name) { "client" }
                else { "session" };
            out.push((s,value::plain(s,&shown),value::plain(s,&reset),source));
        }
        out
    }

    /// Set a parameter and make the value what RESET returns to. Stored
    /// role and database settings were checked when they were made.
    pub fn set_default(&mut self, name: &str, value: &str, stored: bool) -> Result<(),SqlError> {
        let admin = self.is_superuser;
        self.is_superuser |= stored;
        let result = self.run("set",name,Some(value));
        self.is_superuser = admin;
        result?;
        let key = find(name).map_or_else(|| name.to_ascii_lowercase(),|s| s.name.to_string());
        if let Some(v) = self.values.get(&key).cloned() { Arc::make_mut(&mut self.resets).insert(key,v); }
        Ok(())
    }

    pub fn time_zone(&self) -> String {
        self.value("TimeZone").unwrap_or("UTC").to_string()
    }

    pub fn set_isolation(&mut self, value: &str) -> Result<(),SqlError> {
        self.run("set","transaction_isolation",Some(value)).map(|_| ())
    }

    pub fn read_only(&self) -> bool {
        self.standby || self.set_or("transaction_read_only","off") == "on"
    }

    /// Outlives the statement, as what `begin` sets does.
    pub fn set_deferrable(&mut self) { self.change("transaction_deferrable","on"); }

    /// Take over from the transaction that this one chains to.
    pub fn resume(&mut self, read_only: bool, deferrable: bool) {
        self.change("transaction_read_only",if read_only { "on" } else { "off" });
        self.change("transaction_deferrable",if deferrable { "on" } else { "off" });
    }

    /// The isolation level, and whether read only and deferrable, of the
    /// transaction, for `AND CHAIN`.
    pub fn characteristics(&self) -> (String,bool,bool) {
        (self.isolation().to_string(),self.read_only(),self.set_or("transaction_deferrable","off") == "on")
    }

    /// Those that a transaction starts with.
    pub fn default_characteristics(&self) -> (String,bool,bool) {
        (self.value("default_transaction_isolation").unwrap_or("read committed").to_string(),
            self.standby || self.value("default_transaction_read_only") == Some("on"),
            self.value("default_transaction_deferrable") == Some("on"))
    }

    pub fn note_query(&mut self) { self.queried = true; }

    pub fn start(&mut self) -> Result<(),SqlError> {
        self.deadline = if self.timeout > 0 { micros()?.checked_add(self.timeout) } else { None };
        Ok(())
    }

    pub fn expired(&self) -> Result<bool,SqlError> {
        let end = match (self.deadline,self.ends) { (Some(a),Some(b)) => a.min(b), (a,b) => match a.or(b) {
            Some(end) => end, None => return Ok(false) } };
        Ok(micros()? >= end)
    }

    /// Whether the transaction, not just the statement, is out of time.
    pub fn transaction_expired(&self) -> Result<bool,SqlError> {
        match self.ends { Some(end) => Ok(micros()? >= end), None => Ok(false) }
    }

    pub fn clock(&self) -> Result<types::Clock,SqlError> { types::Clock::new(self.zone, micros()?) }

    pub fn format(&self, v: &Value) -> Option<String> {
        types::format_in(v,self.zone)
    }

    pub fn changes(&self, old: &Self) -> Vec<(&'static str, String)> {
        let mut out = Vec::new();
        if self.is_superuser!=old.is_superuser {
            out.push(("is_superuser",if self.is_superuser {"on"} else {"off"}.to_string()));
        }
        if self.session!=old.session { out.push(("session_authorization",self.session.clone())); }
        if Arc::ptr_eq(&self.values,&old.values) { return out; }
        for name in REPORTED {
            if self.value(name) != old.value(name) {
                if let Some(v) = self.value(name) { out.push((name,v.to_string())); }
            }
        }
        out
    }

    /// SHOW prints one text column.
    pub(crate) fn text_column(name: &str) -> Column {
        Column { name: name.to_string(), type_oid: 25, type_size: -1, type_modifier: -1, table_oid: 0, column_number: 0 }
    }

    fn show(&self, name: &str) -> Result<QueryResult,SqlError> {
        let mut r = QueryResult::command("SHOW".to_string());
        if name == "all" {
            r.columns = Some(["name","setting","description"].iter().map(|n| Self::text_column(n)).collect());
            for s in all() {
                if self.examine(s).is_ok() {
                    r.rows.push(vec![Some(s.name.to_string()),Some(self.shown(s)),Some(s.about.to_string())]);
                }
            }
            return Ok(r);
        }
        let shown = self.lookup(name)?.ok_or_else(|| unrecognized(name))?;
        r.columns = Some(vec![Self::text_column(find(name).map_or(name,|s| s.name))]);
        r.rows.push(vec![Some(shown)]);
        Ok(r)
    }

    /// Set, reset or show one parameter. A missing value means the one
    /// RESET returns to.
    pub(crate) fn run(&mut self, command: &str, name: &str, input: Option<&str>) -> Result<QueryResult,SqlError> {
        if command == "show" { return self.show(name); }
        let done = QueryResult::command(if command == "reset" { "RESET" } else { "SET" }.to_string());
        if command == "reset" && name == "all" {
            let keys: Vec<_> = self.values.keys().filter(|k| !TRANSACTION.contains(&k.as_str())).cloned().collect();
            // As in PostgreSQL, this also resets what the user may not set
            // or reset by name.
            let admin = std::mem::replace(&mut self.is_superuser,true);
            let result = keys.iter().try_for_each(|k| self.run("reset",k,None).map(|_| ()));
            self.is_superuser = admin;
            return result.map(|()| done);
        }
        let Some(s) = find(name) else {
            let key = name.to_ascii_lowercase();
            match key.split_once('.') {
                None => return Err(unrecognized(name)),
                Some(_) if !value::custom(&key) => return Err(invalid_name(name,
                    "Custom parameter names must be two or more simple identifiers separated by dots.".to_string())),
                Some((prefix @ ("pg_stat_statements"|"plpgsql"),_)) =>
                    return Err(invalid_name(name,format!("\"{}\" is a reserved prefix.",prefix))),
                Some(_) => {}
            }
            self.known.lock().unwrap_or_else(|e| e.into_inner()).insert(key.clone());
            match input.map(|v| v.to_string()).or_else(|| self.resets.get(&key).cloned()) {
                Some(v) => self.change(&key,&v),
                None => { if self.values.contains_key(&key) { Arc::make_mut(&mut self.values).remove(&key); } }
            }
            return Ok(done);
        };
        let key = s.name;
        if s.effect == Effect::Server {
            return Err(SqlError::new("55P02",format!("parameter \"{}\" cannot be changed{}",key,match s.context {
                "postmaster" => " without restarting the server", "sighup" => " now", _ => "" })));
        }
        if s.context == "superuser" && !self.is_superuser {
            return Err(SqlError::new("42501",format!("permission denied to set parameter \"{}\"",key)));
        }
        let back = self.resets.get(key).cloned().unwrap_or_else(|| Self::initial(s));
        let raw = input.unwrap_or(&back);
        let bad = || SqlError::new("22023", format!("invalid value for parameter \"{}\": \"{}\"", key,raw));
        let mut value = value::normal(s,raw)?;
        match key {
            "transaction_isolation" => if self.queried && value != self.isolation() {
                return Err(SqlError::new("25001","SET TRANSACTION ISOLATION LEVEL must be called before any query".to_string()));
            },
            "TimeZone" => {
                // SHOW reports the canonical spelling, as PostgreSQL does.
                let (zone, shown) = types::Zone::setting(raw).ok_or_else(bad)?;
                self.zone = zone.styled(self.zone.style());
                value = shown;
            }
            "DateStyle" => {
                let (dates,order) = value::date_style(raw,self.zone.style(),&back).map_err(|e| bad().with_detail(e))?;
                self.zone = self.zone.styled(types::Style { dates, order, ..self.zone.style() });
                value = value::date_style_name(dates,order);
            }
            "IntervalStyle" | "bytea_output" | "extra_float_digits" | "xmloption" | "xmlbinary" => {
                let mut style = self.zone.style();
                match (key,value.as_str()) {
                    ("IntervalStyle",v) => style.intervals = match v {
                        "iso_8601" => types::Intervals::Iso,
                        "sql_standard" => types::Intervals::Standard,
                        "postgres_verbose" => types::Intervals::Verbose,
                        _ => types::Intervals::Postgres,
                    },
                    ("bytea_output",v) => style.escape = v == "escape",
                    ("xmloption",v) => style.xml_document = v == "document",
                    ("xmlbinary",v) => style.xml_hex = v == "hex",
                    (_,v) => style.digits = v.parse().unwrap_or(1),
                }
                self.zone = self.zone.styled(style);
            }
            "search_path" if value::names(raw).is_none() => return Err(bad().with_detail("List syntax is invalid.".to_string())),
            "default_text_search_config" => {
                // The engine's paths, which have a catalog, check that it exists.
                value = types::search::config_setting(raw).ok_or_else(bad)?;
            }
            "client_encoding" => {
                value = builtins::encoding::Encoding::parse(raw).ok_or_else(bad)?.name().to_string();
            }
            "statement_timeout" => self.timeout = i64::try_from(value::millis(s,&value)).unwrap_or(i64::MAX).saturating_mul(1000),
            "transaction_timeout" => match value::millis(s,&value) {
                0 => self.ends = None,
                // A new limit counts from here; a running one goes on.
                n => if self.ends.is_none() { self.ends = until(n); },
            },
            "lock_timeout" => self.lock_timeout = value::millis(s,&value),
            "deadlock_timeout" => self.deadlock_timeout = value::millis(s,&value),
            "transaction_read_only" if value == "off" && self.read_only() => {
                if self.standby {
                    return Err(SqlError::new("0A000", "cannot set transaction read-write mode during recovery".to_string()));
                }
                if self.queried {
                    return Err(SqlError::new("25001", "transaction read-write mode must be set before any query".to_string()));
                }
            }
            _ => {}
        }
        let fits = match key {
            // Waiting until a standby has applied the commit is not built;
            // every weaker level gets at least what it asks for.
            "synchronous_commit" => value != "remote_apply",
            "default_tablespace" => matches!(value.as_str(),""|"pg_default"),
            "lc_messages"|"lc_monetary"|"lc_numeric"|"lc_time" => matches!(value.as_str(),"C"|"POSIX"),
            _ => s.effect != Effect::Fixed || value == Self::initial(s),
        };
        if !fits {
            return Err(SqlError::new("0A000",format!("setting \"{}\" to \"{}\" is not supported yet",key,value)));
        }
        if input.is_some() || self.resets.contains_key(key) { self.change(key,&value); }
        else if self.values.contains_key(key) { Arc::make_mut(&mut self.values).remove(key); }
        Ok(done)
    }

    /// The first SET LOCAL of a transaction remembers what COMMIT restores,
    /// and later plain SETs also change that.
    pub(crate) fn scoped(&mut self, local: bool, mut change: impl FnMut(&mut Settings) -> Result<QueryResult,SqlError>)
        -> Result<QueryResult,SqlError> {
        let before = if local && self.outer.is_none() { Some(self.saved()) } else { None };
        let result = change(self)?;
        if let Some(b) = before { self.outer = Some(Arc::new(b)); }
        else if !local {
            if let Some(o) = self.outer.clone() {
                let mut kept = self.clone();
                kept.restore((*o).clone());
                kept.outer = None;
                // It was accepted a moment ago for the current state.
                let _ = change(&mut kept);
                self.outer = Some(Arc::new(kept.saved()));
            }
        }
        Ok(result)
    }
}

impl Engine {
    /// Whether `session_replication_role` is `replica`: ordinary triggers,
    /// rules and foreign keys then leave the session's writes alone.
    pub(crate) fn replica(&self) -> Result<bool,SqlError> {
        Ok(self.settings.current("session_replication_role")?.as_deref() == Some("replica"))
    }

    /// SET, RESET and SHOW, including the role, which needs the catalog.
    pub(crate) fn assign(&self, s: &mut Settings, command: &str, name: &str, input: Option<&str>) -> Result<QueryResult,SqlError> {
        let local = command == "set local";
        let command = if local { "set" } else { command };
        if command == "show" { return s.run(command,name,None); }
        if matches!(name,"transaction"|"characteristics") {
            for mode in input.unwrap_or("").split(';') {
                if let Some((k,v)) = mode.split_once('=') { s.scoped(local,|s| s.run("set",k,Some(v)))?; }
            }
            return Ok(QueryResult::command("SET".to_string()));
        }
        let done = s.scoped(local,|s| match name.to_ascii_lowercase().as_str() {
            "role" => self.switch(s,command,false,input),
            "session_authorization" => self.switch(s,command,true,input),
            "is_superuser" => Err(SqlError::new("55P02","parameter \"is_superuser\" cannot be changed".to_string())),
            "default_text_search_config" if command == "set" && input.is_some() =>
                self.set_configuration(s,input.unwrap_or_default()),
            _ => s.run(command,name,input),
        })?;
        if !local && self.stack.nested() { s.touch(name); }
        Ok(done)
    }

    pub(crate) fn setting(&mut self, command: &str, name: &str, input: Option<&str>) -> Result<QueryResult,SqlError> {
        let mut next = self.settings.clone();
        let result = self.assign(&mut next,command,name,input)?;
        self.settings = next;
        let block = match (command,name) { ("set local",_) => "SET LOCAL", (_,"transaction") => "SET TRANSACTION", _ => return Ok(result) };
        if !self.explicit && !self.implicit_block && !self.stack.nested() {
            return Ok(result.with_notice("WARNING",SqlError::new("25P01",format!("{} can only be used in transaction blocks",block))));
        }
        Ok(result)
    }

    /// set_config(name, value, is_local) takes effect at once and returns
    /// the new value.
    pub(crate) fn set_config(&self, args: &[Value]) -> Result<Value,SqlError> {
        let text = |i: usize| match args.get(i) { Some(Value::Text(t)) => Some(t.as_str()), _ => None };
        let name = text(0).ok_or_else(|| SqlError::new("22004","SET requires parameter name".to_string()))?;
        let command = if args.get(2) == Some(&Value::Bool(true)) { "set local" } else { "set" };
        let mut next = self.settings.frame();
        self.assign(&mut next,command,name,text(1))?;
        let shown = next.lookup(name)?;
        self.settings.set_live(&next);
        Ok(shown.map_or(Value::Null,Value::Text))
    }
}
