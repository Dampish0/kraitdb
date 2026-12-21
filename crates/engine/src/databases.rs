//! CREATE, ALTER and DROP DATABASE, and the cluster's database entries.
//! A database is a store space: its relations and catalog rows live under
//! its OID, while its entry, ACL and login settings are cluster-wide
//! (docs/databases.md). The server owns sessions and per-database
//! publication; this module only edits the catalog and the store.
use super::*;
use plpgsql::Cursor;
use roles::{Database, DbSetting, denied};
use sql::lexer::TokenKind as K;

pub(super) const TEMPLATE1: u32 = 1;
pub(super) const TEMPLATE0: u32 = 4;
pub(super) const POSTGRES: u32 = store::DEFAULT_SPACE;
/// The OID w15 reported for its single database, kept by the upgrade.
pub(super) const UPGRADED: u32 = 16384;

fn missing(name: &str) -> SqlError {
    SqlError::new("3D000", format!("database \"{}\" does not exist", name))
}

fn block(what: &str) -> SqlError {
    SqlError::new("25001", format!("{} cannot run inside a transaction block", what))
}

fn others(n: usize) -> String {
    if n == 1 { "There is 1 other session using the database.".to_string() }
    else { format!("There are {} other sessions using the database.", n) }
}

fn invalid_value(option: &str, value: &str) -> SqlError {
    SqlError::new("22023", format!("invalid value for option \"{}\": \"{}\"", option, value))
}

/// Server encodings PostgreSQL knows. rattleDB stores UTF-8 only.
const ENCODINGS: &[&str] = &["sql_ascii","euc_jp","euc_cn","euc_kr","euc_tw","euc_jis_2004","utf8","mule_internal",
    "latin1","latin2","latin3","latin4","latin5","latin6","latin7","latin8","latin9","latin10","win1256","win1258",
    "win866","win874","koi8r","win1251","win1252","iso_8859_5","iso_8859_6","iso_8859_7","iso_8859_8","win1250",
    "win1253","win1254","win1255","win1257","koi8u"];

/// The canonical name of an encoding given by name or number.
fn encoding(raw: &str) -> Option<String> {
    let folded: String = raw.chars().filter(|c| *c != '-' && *c != '_').collect::<String>().to_ascii_lowercase();
    let name = match folded.as_str() {
        "6" | "utf8" | "unicode" => "utf8",
        "0" | "sqlascii" => "sql_ascii",
        _ => ENCODINGS.iter().copied().find(|e| e.replace('_', "") == folded)?,
    };
    Some(name.to_ascii_uppercase())
}

/// libc locale names valid in a C-only installation, with the names
/// PostgreSQL 17 records for LC_COLLATE and LC_CTYPE.
fn libc_locale(category: &str, name: &str) -> Result<String, SqlError> {
    match name {
        "C" | "POSIX" => Ok("C".to_string()),
        "C.UTF-8" if category == "LC_COLLATE" => Ok("C".to_string()),
        "C.UTF-8" | "C.utf8" => Ok(name.to_string()),
        _ => Err(SqlError::new("42809", format!("invalid {} locale name: \"{}\"", category, name))
            .with_hint("If the locale name is specific to ICU, use ICU_LOCALE.".to_string())),
    }
}

/// An option value: a word, string or number, or None for DEFAULT.
fn value(c: &mut Cursor) -> Result<Option<String>, SqlError> {
    c.eat("=");
    let v = match c.kind().clone() {
        K::Word { text, quoted } => { if !quoted && text == "default" { c.bump(); return Ok(None); } text }
        K::String(s) | K::Number(s) => s,
        K::Op(op) if op == "-" => {
            c.bump();
            let K::Number(n) = c.kind().clone() else { return Err(c.bad()); };
            format!("-{}", n)
        }
        _ => return Err(c.bad()),
    };
    c.bump();
    Ok(Some(v))
}

fn boolean(option: &str, v: &str) -> Result<bool, SqlError> {
    match v.to_ascii_lowercase().as_str() {
        "true" | "on" | "yes" | "1" | "t" | "y" => Ok(true),
        "false" | "off" | "no" | "0" | "f" | "n" => Ok(false),
        _ => Err(SqlError::new("22023", format!("{} requires a Boolean value", option))),
    }
}

fn limit(v: &str) -> Result<i32, SqlError> {
    let n: i32 = v.parse().map_err(|_| SqlError::new("22P02", format!("invalid input syntax for type integer: \"{}\"", v)))?;
    if n < -1 { return Err(SqlError::new("22023", format!("invalid connection limit: {}", n))); }
    Ok(n)
}

/// Options of CREATE and ALTER DATABASE, in source order, each once.
fn options(c: &mut Cursor) -> Result<Vec<(String, Option<String>, usize)>, SqlError> {
    let mut seen: Vec<(String, Option<String>, usize)> = Vec::new();
    c.eat("with");
    while !matches!(c.word(0), "" | ";") {
        let at = c.at(c.i);
        let mut name = c.id()?;
        if name == "connection" { c.need("limit")?; name = "connection_limit".to_string(); }
        let v = value(c)?;
        if seen.iter().any(|(n, _, _)| *n == name) {
            let mut e = SqlError::new("42601", "conflicting or redundant options".to_string());
            e.position = Some(at);
            return Err(e);
        }
        seen.push((name, v, at));
    }
    Ok(seen)
}

fn unrecognized(name: &str, at: usize) -> SqlError {
    let mut e = SqlError::new("42601", format!("option \"{}\" not recognized", name));
    e.position = Some(at);
    e
}

impl Engine {
    pub(super) fn database_id(&self, name: &str) -> Result<u32, SqlError> {
        self.sec().databases.iter().find(|(_, d)| d.name == name).map(|(&id, _)| id).ok_or_else(|| missing(name))
    }

    /// Other client sessions connected to a database.
    fn connected(&self, id: u32) -> Vec<repl::Activity> {
        let me = self.settings.pid;
        self.replication.as_ref().map_or_else(Vec::new, |node| node.sessions.list().into_iter()
            .filter(|a| a.datid == id && a.pid != me).collect())
    }

    /// Like PostgreSQL, give sessions that are leaving up to five seconds
    /// to finish before reporting the database busy. Only `prepare_database`
    /// waits, before the installer lease; under it a command checks once.
    fn settle(&self, id: u32) -> Vec<repl::Activity> {
        let mut busy = self.connected(id);
        for _ in 0..50 {
            if busy.is_empty() { break; }
            std::thread::sleep(std::time::Duration::from_millis(100));
            busy = self.connected(id);
        }
        busy
    }

    /// Whether `who` may terminate a session of `role`, as
    /// pg_terminate_backend decides.
    fn may_terminate(&self, role: u32, admin: bool) -> bool {
        self.superuser() || (!admin && !self.sec().admin(role)
            && (self.sec().has(self.uid(), role, "usage") || self.sec().has(self.uid(), 4200, "usage")))
    }

    /// Run before the installer lease, which a database command must not
    /// hold while sessions leave: wait up to five seconds for the
    /// sessions that CREATE (on the template), DROP or ALTER ... RENAME
    /// must exclude, terminating them first for DROP ... WITH (FORCE).
    /// Every check is repeated by the command; one this cannot pass here
    /// is left to it.
    pub fn prepare_database(&self, text: &str) -> Result<(), SqlError> {
        let Ok(mut c) = Cursor::new(text) else { return Ok(()); };
        if c.word(1) != "database" { return Ok(()); }
        let verb = c.word(0).to_string();
        c.bump();
        c.bump();
        let createdb = self.superuser() || self.sec().roles.get(&self.uid()).map_or(false, |r| r.createdb);
        let named = |c: &mut Cursor| c.id().ok().and_then(|n| self.database_id(&n).ok());
        let owned = |id: u32| self.sec().has(self.uid(), self.owner_of(id, "database"), "usage") && id != self.sec().database;
        let target = match verb.as_str() {
            "create" if createdb => {
                if c.id().is_err() { return Ok(()); }
                let Ok(opts) = options(&mut c) else { return Ok(()); };
                let source = opts.iter().find(|(k, _, _)| k == "template").and_then(|(_, v, _)| v.clone());
                self.database_id(source.as_deref().unwrap_or("template1")).ok()
            }
            "alter" => named(&mut c).filter(|&id| c.word(0) == "rename" && owned(id) && createdb),
            "drop" => {
                if c.eat("if") && !c.eat("exists") { return Ok(()); }
                let Some(id) = named(&mut c).filter(|&id| owned(id)) else { return Ok(()); };
                if self.sec().databases.get(&id).map_or(true, |d| d.template) { return Ok(()); }
                let force = c.eat("with") && c.eat("(") && c.word(0) == "force";
                let busy = self.connected(id);
                if force {
                    // The command reports 42501 for a session it may not end.
                    if !busy.iter().all(|a| self.may_terminate(a.role, self.sec().admin(a.role))) { return Ok(()); }
                    if let Some(node) = &self.replication {
                        let allowed = |oid, admin| self.may_terminate(oid, admin);
                        for a in &busy { node.sessions.signal(a.pid, true, 0, &allowed)?; }
                    }
                }
                Some(id)
            }
            _ => None,
        };
        if let Some(id) = target { self.settle(id); }
        Ok(())
    }

    /// CREATE and DROP DATABASE commit on their own: their file
    /// operations cannot be undone by a later rollback.
    fn standalone(&self, what: &str) -> Result<(), SqlError> {
        if self.explicit || self.implicit_block { return Err(block(what)); }
        if self.stack.nested() {
            return Err(SqlError::new("25001", format!("{} cannot be executed from a function", what)));
        }
        Ok(())
    }

    pub(super) fn database_command(&mut self, c: &mut Cursor, verb: &str) -> Result<QueryResult, SqlError> {
        let label = format!("{} DATABASE", verb.to_ascii_uppercase());
        match verb {
            "create" | "drop" => self.standalone(&label)?,
            _ => {}
        }
        self.check_write(&label)?;
        let result = match verb {
            "create" => self.create_database(c)?,
            "drop" => self.drop_database(c)?,
            _ => self.alter_database(c)?,
        };
        self.changed_catalog = true;
        Ok(result)
    }

    fn create_database(&mut self, c: &mut Cursor) -> Result<QueryResult, SqlError> {
        let name = c.id()?;
        let opts = options(c)?;
        let get = |n: &str| opts.iter().find(|(k, _, _)| k == n).and_then(|(_, v, _)| v.clone());
        let at = |n: &str| opts.iter().find(|(k, _, _)| k == n).map(|(_, _, a)| *a);
        for (k, _, at) in &opts {
            if !matches!(k.as_str(), "owner" | "template" | "encoding" | "strategy" | "locale" | "lc_collate" | "lc_ctype"
                | "builtin_locale" | "icu_locale" | "icu_rules" | "locale_provider" | "collation_version" | "tablespace"
                | "allow_connections" | "connection_limit" | "is_template" | "oid") {
                return Err(unrecognized(k, *at));
            }
        }
        let me = self.uid();
        if !self.superuser() && !self.sec().roles.get(&me).map_or(false, |r| r.createdb) {
            return Err(denied("permission denied to create database".to_string()));
        }
        let owner = match get("owner") { Some(o) => self.role_id(&o)?, None => me };
        if !self.sec().has(me, owner, "set") {
            return Err(denied(format!("must be able to SET ROLE \"{}\"", self.sec().name(owner))));
        }
        let template_name = get("template").unwrap_or_else(|| "template1".to_string());
        let template = self.sec().databases.iter().find(|(_, d)| d.name == template_name).map(|(&id, d)| (id, d.clone()))
            .ok_or_else(|| SqlError::new("3D000", format!("template database \"{}\" does not exist", template_name)))?;
        let (source, src) = template;
        if !src.template && !self.superuser() && !self.sec().has(me, src.owner, "usage") {
            return Err(denied(format!("permission denied to copy database \"{}\"", template_name)));
        }
        let enc = match get("encoding") {
            Some(e) => encoding(&e).ok_or_else(|| {
                let mut err = SqlError::new("42704", format!("{} is not a valid encoding name", e));
                err.position = at("encoding");
                err
            })?,
            None => src.encoding.clone(),
        };
        if let Some(v) = get("connection_limit") { limit(&v)?; }
        if let Some(o) = get("oid") {
            let n: u32 = o.parse().map_err(|_| invalid_value("oid", &o))?;
            if n < 16384 { return Err(SqlError::new("22023", "OIDs less than 16384 are reserved for system objects".to_string())); }
            return Err(SqlError::new("0A000", "the OID option of CREATE DATABASE is not supported".to_string()));
        }
        if let Some(t) = get("tablespace") {
            if t != "pg_default" { return Err(SqlError::new("42704", format!("tablespace \"{}\" does not exist", t))); }
        }
        if let Some(s) = get("strategy") {
            if !matches!(s.to_ascii_lowercase().as_str(), "wal_log" | "file_copy") {
                return Err(SqlError::new("22023", format!("invalid create database strategy \"{}\"", s))
                    .with_hint("Valid strategies are \"wal_log\" and \"file_copy\".".to_string()));
            }
        }
        let provider = match get("locale_provider").map(|p| p.to_ascii_lowercase()).as_deref() {
            None => src.provider.clone(),
            Some("libc") => "c".to_string(),
            Some("builtin") => "b".to_string(),
            Some("icu") if get("locale").is_none() && get("icu_locale").is_none() && src.provider != "i" =>
                return Err(SqlError::new("22023", "LOCALE or ICU_LOCALE must be specified".to_string())),
            Some("icu") => return Err(SqlError::new("0A000", "ICU is not supported in this build".to_string())),
            Some(p) => return Err(SqlError::new("22023", format!("unrecognized locale provider: {}", p))),
        };
        if get("icu_locale").is_some() || get("icu_rules").is_some() {
            return Err(SqlError::new("22023", "ICU locale cannot be specified unless locale provider is ICU".to_string()));
        }
        let locale = get("locale");
        // An unknown name can only be reported against template0; any
        // other template first rejects it as different from its own.
        let checked = |category: &str, n: String| match libc_locale(category, &n) {
            Err(_) if source != TEMPLATE0 => Ok(n),
            r => r,
        };
        let collate = match get("lc_collate").or_else(|| locale.clone()) {
            Some(n) => checked("LC_COLLATE", n)?, None => src.collate.clone(),
        };
        let ctype = match get("lc_ctype").or_else(|| locale.clone()) {
            Some(n) => checked("LC_CTYPE", n)?, None => src.ctype.clone(),
        };
        let builtin = if provider == "b" {
            let n = match get("builtin_locale").or(locale) {
                Some(n) => n,
                None if src.provider == "b" => src.locale.clone(),
                None => return Err(SqlError::new("22023", "LOCALE or BUILTIN_LOCALE must be specified".to_string())),
            };
            if !matches!(n.as_str(), "C" | "C.UTF-8") {
                return Err(SqlError::new("42809", format!("invalid locale name \"{}\" for builtin provider", n)));
            }
            if n == "C.UTF-8" && enc != "UTF8" {
                return Err(SqlError::new("22023", format!("encoding \"{}\" does not match locale \"C.UTF-8\"", enc))
                    .with_detail("The chosen locale requires encoding \"UTF8\".".to_string()));
            }
            n
        } else { String::new() };
        if enc != "UTF8" && ctype != "C" {
            return Err(SqlError::new("22023", format!("encoding \"{}\" does not match locale \"{}\"", enc, ctype))
                .with_detail("The chosen LC_CTYPE setting requires encoding \"UTF8\".".to_string()));
        }
        if source != TEMPLATE0 {
            let hint = |what: &str| format!("Use the same {} as in the template database, or use template0 as template.", what);
            if enc != src.encoding {
                return Err(SqlError::new("22023", format!("new encoding ({}) is incompatible with the encoding of the template database ({})", enc, src.encoding))
                    .with_hint(hint("encoding")));
            }
            if collate != src.collate {
                return Err(SqlError::new("22023", format!("new collation ({}) is incompatible with the collation of the template database ({})", collate, src.collate))
                    .with_hint(hint("collation")));
            }
            if ctype != src.ctype {
                return Err(SqlError::new("22023", format!("new LC_CTYPE ({}) is incompatible with the LC_CTYPE of the template database ({})", ctype, src.ctype))
                    .with_hint(hint("LC_CTYPE")));
            }
            if provider != src.provider {
                let label = |p: &str| if p == "b" { "builtin" } else { "libc" };
                return Err(SqlError::new("22023", format!("new locale provider ({}) does not match locale provider of the template database ({})", label(&provider), label(&src.provider)))
                    .with_hint(hint("locale provider")));
            }
        }
        // PostgreSQL checks the name after options, template and locale,
        // and before the template's sessions; clients such as Django's
        // --keepdb rely on 42P04 here.
        if self.sec().databases.values().any(|d| d.name == name) {
            return Err(SqlError::new("42P04", format!("database \"{}\" already exists", name)));
        }
        let busy = self.connected(source).len();
        if busy > 0 {
            return Err(SqlError::new("55006", format!("source database \"{}\" is being accessed by other users", template_name))
                .with_detail(others(busy)));
        }
        // Valid in PostgreSQL, so reported only where it would succeed.
        if enc != "UTF8" {
            return Err(SqlError::new("0A000", format!("encoding \"{}\" is not supported: rattleDB databases are UTF8", enc)));
        }
        let d = Database { key: 0, name, owner, encoding: enc, collate, ctype, provider, locale: builtin,
            template: get("is_template").map(|v| boolean("is_template", &v)).transpose()?.unwrap_or(false),
            allow: get("allow_connections").map(|v| boolean("allow_connections", &v)).transpose()?.unwrap_or(true),
            limit: get("connection_limit").map(|v| limit(&v)).transpose()?.unwrap_or(-1) };
        let tx = self.batch.get_mut().as_mut().ok_or_else(no_transaction)?;
        let id = tx.catalog_oid()?;
        tx.copy_space(source, id)?;
        self.objects.security.databases.insert(id, d);
        self.save_database(id)?;
        Ok(QueryResult::command("CREATE DATABASE".to_string()))
    }

    fn drop_database(&mut self, c: &mut Cursor) -> Result<QueryResult, SqlError> {
        let skip = c.eat("if");
        if skip { c.need("exists")?; }
        let name = c.id()?;
        let mut force = false;
        let with = c.eat("with");
        if c.eat("(") {
            loop {
                let at = c.at(c.i);
                let o = c.id()?;
                if o != "force" { return Err(unrecognized(&o, at)); }
                force = true;
                if !c.eat(",") { break; }
            }
            c.need(")")?;
        } else if with { return Err(c.bad()); }
        let Ok(id) = self.database_id(&name) else {
            if !skip { return Err(missing(&name)); }
            return Ok(QueryResult::command("DROP DATABASE".to_string())
                .with_notice("NOTICE", SqlError::new("00000", format!("database \"{}\" does not exist, skipping", name))));
        };
        let d = self.sec().databases.get(&id).cloned().ok_or_else(|| missing(&name))?;
        self.require_owner(id, "database", &name)?;
        if d.template {
            return Err(SqlError::new("42809", "cannot drop a template database".to_string()));
        }
        if id == self.sec().database {
            return Err(SqlError::new("55006", "cannot drop the currently open database".to_string()));
        }
        // prepare_database already waited outside the installer lease;
        // here a session still connected is reported at once.
        let mut busy = self.connected(id);
        if force && !busy.is_empty() {
            let node = self.replication.clone().ok_or_else(no_transaction)?;
            let allowed = |oid, admin| self.may_terminate(oid, admin);
            for a in &busy {
                if !allowed(a.role, self.sec().admin(a.role)) {
                    return Err(denied("permission denied to terminate process".to_string())
                        .with_detail(format!("Only roles with privileges of the role whose process is being terminated or with privileges of the \"pg_signal_backend\" role may terminate this process.")));
                }
            }
            for a in &busy { node.sessions.signal(a.pid, true, 0, &allowed)?; }
            busy = self.connected(id);
        }
        if !busy.is_empty() {
            return Err(SqlError::new("55006", format!("database \"{}\" is being accessed by other users", name))
                .with_detail(others(busy.len())));
        }
        self.batch.get_mut().as_mut().ok_or_else(no_transaction)?.drop_space(id)?;
        // Counters are not transactional; a reused OID must start at zero.
        self.counters.forget_database(id);
        self.objects.security.databases.remove(&id);
        self.forget_security(if d.key == 0 { id } else { d.key })?;
        if let Some(a) = self.objects.security.db_acls.remove(&id) { self.forget_security(a.id)?; }
        let settings: Vec<u32> = self.sec().db_settings.iter().filter(|(_, x)| x.database == id).map(|(&k, _)| k).collect();
        for k in settings { self.objects.security.db_settings.remove(&k); self.forget_security(k)?; }
        Ok(QueryResult::command("DROP DATABASE".to_string()))
    }

    fn alter_database(&mut self, c: &mut Cursor) -> Result<QueryResult, SqlError> {
        let name = c.id()?;
        let id = self.database_id(&name)?;
        let mut d = self.sec().databases.get(&id).cloned().ok_or_else(|| missing(&name))?;
        let done = QueryResult::command("ALTER DATABASE".to_string());
        if c.eat("rename") {
            c.need("to")?;
            let new = c.id()?;
            self.require_owner(id, "database", &name)?;
            if !self.superuser() && !self.sec().roles.get(&self.uid()).map_or(false, |r| r.createdb) {
                return Err(denied("permission denied to rename database".to_string()));
            }
            if self.sec().databases.values().any(|x| x.name == new) {
                return Err(SqlError::new("42P04", format!("database \"{}\" already exists", new)));
            }
            if id == self.sec().database {
                return Err(SqlError::new("0A000", "current database cannot be renamed".to_string()));
            }
            let busy = self.connected(id).len();
            if busy > 0 {
                return Err(SqlError::new("55006", format!("database \"{}\" is being accessed by other users", name))
                    .with_detail(others(busy)));
            }
            d.name = new;
        } else if c.eat("owner") {
            c.need("to")?;
            let role = c.id()?;
            let new = self.role_id(&role)?;
            if new != d.owner {
                self.require_owner(id, "database", &name)?;
                if !self.superuser() && (!self.sec().has(self.uid(), new, "set")
                    || !self.sec().roles.get(&self.uid()).map_or(false, |r| r.createdb)) {
                    return Err(denied("permission denied to change owner of database".to_string()));
                }
                if self.sec().db_acls.contains_key(&id) { self.transfer_database_acl(id, new)?; }
                d.owner = new;
            }
        } else if c.word(0) == "set" && c.word(1) == "tablespace" {
            c.bump();
            c.bump();
            let t = c.id()?;
            self.require_owner(id, "database", &name)?;
            if t != "pg_default" { return Err(SqlError::new("42704", format!("tablespace \"{}\" does not exist", t))); }
            return Ok(done);
        } else if matches!(c.word(0), "set" | "reset") {
            self.require_owner(id, "database", &name)?;
            let sql = c.until(&[]);
            self.database_setting(id, 0, &sql)?;
            return Ok(done);
        } else if c.eat("refresh") {
            c.need("collation")?;
            c.need("version")?;
            self.require_owner(id, "database", &name)?;
            return Ok(done.with_notice("NOTICE", SqlError::new("00000", "version has not changed".to_string())));
        } else {
            let opts = options(c)?;
            self.require_owner(id, "database", &name)?;
            for (k, v, at) in opts {
                let v = v.unwrap_or_default();
                match k.as_str() {
                    "allow_connections" => {
                        let on = boolean("allow_connections", &v)?;
                        if !on && id == self.sec().database {
                            return Err(SqlError::new("22023", "cannot disallow connections for current database".to_string()));
                        }
                        d.allow = on;
                    }
                    "connection_limit" => d.limit = limit(&v)?,
                    "is_template" => d.template = boolean("is_template", &v)?,
                    _ => return Err(unrecognized(&k, at)),
                }
            }
        }
        self.objects.security.databases.insert(id, d);
        self.save_database(id)?;
        if id == self.sec().database { self.objects.security.owner = self.owner_of(id, "database"); }
        Ok(done)
    }

    fn transfer_database_acl(&mut self, id: u32, new: u32) -> Result<(), SqlError> {
        let mut a = self.acl(id, "database");
        for g in &mut a.items {
            if g.to == a.owner { g.to = new; }
            if g.by == a.owner { g.by = new; }
        }
        a.owner = new;
        self.put_acl(a)
    }

    /// ALTER DATABASE ... SET/RESET and ALTER ROLE ... IN DATABASE.
    pub(super) fn database_setting(&mut self, database: u32, role: u32, sql: &str) -> Result<(), SqlError> {
        let stmts = sql::parse(sql)?;
        let Some(Statement::Setting { command, name, value }) = stmts.first() else {
            return Err(SqlError::new("42601", format!("syntax error at or near \"{}\"", sql.split_whitespace().next().unwrap_or(""))));
        };
        let mut test = Settings::new("");
        if !(command == "reset" && name == "all") { test.run(command, name, value.as_deref())?; }
        let existing = self.sec().db_settings.iter().find(|(_, x)| x.database == database && x.role == role).map(|(&k, x)| (k, x.clone()));
        let (key, mut entry) = match existing {
            Some(e) => e,
            None => (0, DbSetting { database, role, config: Vec::new() }),
        };
        match value {
            Some(v) if command == "set" => match entry.config.iter_mut().find(|(k, _)| k == name) {
                Some(slot) => slot.1 = v.clone(),
                None => entry.config.push((name.clone(), v.clone())),
            },
            _ if name == "all" => entry.config.clear(),
            _ => entry.config.retain(|(k, _)| k != name),
        }
        if entry.config.is_empty() {
            if key != 0 { self.objects.security.db_settings.remove(&key); self.forget_security(key)?; }
            return Ok(());
        }
        let key = if key != 0 { key } else { self.allocate_security()? };
        self.objects.security.db_settings.insert(key, entry);
        self.save_db_setting(key)
    }

    /// Give a new cluster, or a directory written before multiple
    /// databases, its cluster entries: template1, template0 and postgres
    /// start empty and `rattledb` is OID 16384. An upgraded directory's
    /// objects become `rattledb`'s; the caller moves them with `move_space`
    /// after the other upgrades (the returned OID).
    pub(super) fn bootstrap_databases(&mut self) -> Result<Option<u32>, SqlError> {
        if !self.sec().databases.is_empty() || self.replication.as_ref().map_or(false, |n| n.standby()) { return Ok(None); }
        if self.sec().database != POSTGRES { return Ok(None); }
        let created = self.store()?.created();
        let tx = self.batch.get_mut().as_mut().ok_or_else(no_transaction)?;
        for (key, bytes) in tx.catalog_partition(POSTGRES)? {
            if matches!(bytes.first(), Some(140 | 141)) || definition::database_acl(&bytes) {
                tx.catalog_delete(key)?;
                tx.catalog_put_shared(key, &bytes)?;
            }
        }
        let entry = |name: &str, template: bool, allow: bool| Database { key: 0, name: name.to_string(), owner: 10,
            encoding: "UTF8".to_string(), collate: "C".to_string(), ctype: "C".to_string(), provider: "c".to_string(),
            locale: String::new(), template, allow, limit: -1 };
        let mut all = vec![(TEMPLATE1, entry("template1", true, true)), (TEMPLATE0, entry("template0", true, false)),
            (POSTGRES, entry("postgres", false, true))];
        // A fresh cluster allocates 16384 itself; w15 may have given that
        // OID to a role, so the upgrade stores rattledb under a new key.
        let key = tx.catalog_oid()?;
        let id = if created { tx.copy_space(TEMPLATE1, key)?; key } else { UPGRADED };
        all.push((id, Database { key, ..entry("rattledb", false, true) }));
        for (id, d) in all {
            self.objects.security.databases.insert(id, d);
            self.save_database(id)?;
        }
        // w15 kept its database ACL under the pseudo-OID 5.
        if !created {
            if let Some(mut a) = self.objects.security.db_acls.remove(&POSTGRES) {
                a.object = UPGRADED;
                self.put_acl(a)?;
            }
        }
        self.changed_catalog = true;
        Ok(if created { None } else { Some(UPGRADED) })
    }
}

impl Engine {
    /// DROP ROLE's report for the other databases, as PostgreSQL words it:
    /// one line per database holding objects, ACL entries, default
    /// privileges or policies of the role.
    pub(super) fn remote_dependencies(&self, role: u32) -> Result<Vec<String>, SqlError> {
        let mut lines = Vec::new();
        let others: Vec<(u32, String)> = self.sec().databases.iter()
            .filter(|(&id, _)| id != self.sec().database).map(|(&id, d)| (id, d.name.clone())).collect();
        for (id, name) in others {
            let mut found = roles::Security::default();
            for (key, bytes) in self.tx()?.catalog_partition(id)? {
                if matches!(bytes.first(), Some(142 | 143 | 144)) { found.load(key, &bytes)?; }
            }
            let mentions = |a: &grants::Acl| a.items.iter().any(|g| g.by == role || g.to == role);
            let mut n = found.policies.values().filter(|p| p.roles.contains(&role)).count();
            for a in found.acls.values() {
                if a.defaults { n += usize::from(a.owner == role || a.items.iter().any(|g| g.to == role)); continue; }
                n += usize::from(a.owner == role) + usize::from(a.owner != role && mentions(a));
            }
            if n > 0 { lines.push(format!("{} object{} in database {}", n, if n == 1 { "" } else { "s" }, name)); }
        }
        Ok(lines)
    }
}

impl Schema {
    /// These definitions with the cluster-wide rows (roles, memberships,
    /// databases, their ACLs and login settings) of `from`, which just
    /// committed a shared write. Nothing else can differ, so no catalog
    /// is read.
    pub fn with_cluster(&self, from: &Schema) -> Schema {
        let mut next = self.0.schema();
        let (s, t) = (&from.0.objects.security, &mut next.0.objects.security);
        t.roles = s.roles.clone();
        t.members = s.members.clone();
        t.databases = s.databases.clone();
        t.db_acls = s.db_acls.clone();
        t.db_settings = s.db_settings.clone();
        t.owner = t.databases.get(&t.database).map_or(10, |d| d.owner);
        next
    }

    /// Every database of the cluster, by OID.
    pub fn databases(&self) -> Vec<(u32, String)> {
        self.0.sec().databases.iter().map(|(&id, d)| (id, d.name.clone())).collect()
    }

    /// The database these definitions belong to.
    pub fn database(&self) -> u32 { self.0.sec().database }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(db: &mut Engine, text: &str) -> Result<QueryResult, SqlError> {
        let mut last = Err(SqlError::new("XX000", "no statement".to_string()));
        let current = db.sec().databases.get(&db.sec().database).map(|d| d.name.clone()).unwrap_or_default();
        for s in &sql::parse_in(text, Some(&current))? {
            last = db.execute(s);
            if last.is_err() { return last; }
        }
        last
    }

    fn rows(db: &mut Engine, text: &str) -> Vec<String> {
        match run(db, text) {
            Ok(r) => r.rows.iter().map(|r| r.iter().map(|v| v.clone().unwrap_or_else(|| "NULL".to_string()))
                .collect::<Vec<_>>().join("|")).collect(),
            Err(e) => panic!("{} failed: {} {}", text, e.code, e.message),
        }
    }

    fn code(db: &mut Engine, text: &str) -> &'static str {
        run(db, text).err().map_or("", |e| e.code)
    }

    fn dir(name: &str) -> String {
        match std::env::var("TEST_TMPDIR") {
            Ok(d) => format!("{}/{}", d, name),
            Err(_) => panic!("missing TEST_TMPDIR"),
        }
    }

    fn open(path: &str) -> Engine {
        match Engine::open(path, store::Options { frames: 4, ..store::Options::default() }) {
            Ok(e) => e,
            Err(e) => panic!("open failed: {:?}", e),
        }
    }

    fn space(db: &Engine, id: u32) -> Engine {
        let store = match db.store() { Ok(s) => s.in_space(id), Err(e) => panic!("{:?}", e) };
        match Engine::from_store(store, None) {
            Ok(e) => e,
            Err(e) => panic!("open space failed: {:?}", e),
        }
    }

    /// A fresh cluster has the four PostgreSQL databases; a copy carries
    /// the template's rows and nothing else; drop removes only its own.
    #[test]
    fn create_copy_alter_drop() {
        let path = dir("databases_lifecycle");
        let mut db = open(&path);
        assert!(rows(&mut db, "select oid, datname, datistemplate, datallowconn from pg_database order by oid")
            == vec!["1|template1|t|t", "4|template0|t|f", "5|postgres|f|t", "16384|rattledb|f|t"]);
        assert!(rows(&mut db, "select current_database()") == vec!["postgres"]);
        // Fill a template, then copy it.
        assert!(code(&mut db, "create database tpl is_template true") == "");
        let tpl = match db.database_id("tpl") { Ok(id) => id, Err(e) => panic!("{:?}", e) };
        {
            let mut t = space(&db, tpl);
            assert!(rows(&mut t, "select current_database()") == vec!["tpl"]);
            assert!(code(&mut t, "create table seed(k int primary key, v text)") == "");
            assert!(code(&mut t, "insert into seed values (1,'one'),(2,'two')") == "");
            // PostgreSQL checks the template flag before the open database.
            assert!(code(&mut t, "drop database tpl") == "42809");
        }
        assert!(code(&mut db, "create database copy template tpl") == "");
        let copy = match db.database_id("copy") { Ok(id) => id, Err(e) => panic!("{:?}", e) };
        {
            let mut c = space(&db, copy);
            assert!(rows(&mut c, "select k, v from seed order by k") == vec!["1|one", "2|two"]);
            assert!(code(&mut c, "insert into seed values (3,'three')") == "");
            assert!(code(&mut c, "select * from tpl.public.seed") == "0A000");
            assert!(rows(&mut c, "select count(*) from copy.public.seed") == vec!["3"]);
        }
        {
            let mut t = space(&db, tpl);
            assert!(rows(&mut t, "select count(*) from seed") == vec!["2"]);
        }
        assert!(code(&mut db, "select * from seed") == "42P01");
        // Cluster-wide rows are visible everywhere.
        assert!(code(&mut db, "create role reader login") == "");
        assert!(code(&mut db, "alter database copy set search_path = a, b") == "");
        assert!(code(&mut db, "alter role reader in database copy set extra_float_digits = 2") == "");
        assert!(code(&mut db, "grant connect on database copy to reader") == "");
        {
            let mut c = space(&db, copy);
            assert!(rows(&mut c, "select rolname from pg_roles where rolname = 'reader'") == vec!["reader"]);
            assert!(rows(&mut c, "select count(*) from pg_db_role_setting") == vec!["2"]);
        }
        assert!(code(&mut db, "alter database copy rename to copied") == "");
        assert!(code(&mut db, "alter database postgres rename to x") == "0A000");
        assert!(code(&mut db, "drop database tpl") == "42809");
        assert!(code(&mut db, "drop database postgres") == "55006");
        assert!(code(&mut db, "begin") == "");
        assert!(code(&mut db, "drop database copied") == "25001");
        assert!(code(&mut db, "rollback") == "");
        // ROLLBACK leaves a fresh batch open, as for a multi-statement
        // Query; the server ends it, so does the test.
        assert!(db.end_batch(true).is_ok());
        assert!(code(&mut db, "drop database copied") == "");
        assert!(code(&mut db, "drop database copied") == "3D000");
        assert!(rows(&mut db, "select count(*) from pg_db_role_setting") == vec!["0"]);
        assert!(db.close().is_ok());
        // Reopen: entries persist, the template keeps its rows.
        let mut db = open(&path);
        let names = rows(&mut db, "select oid, datname from pg_database order by oid");
        if names.len() != 5 { panic!("after reopen: {}", names.join(",")); }
        assert!(names.iter().map(|r| r.split('|').nth(1).unwrap_or("").to_string()).collect::<Vec<_>>()
            == vec!["template1", "template0", "postgres", "rattledb", "tpl"]);
        {
            let mut t = space(&db, tpl);
            assert!(rows(&mut t, "select count(*) from seed") == vec!["2"]);
        }
        assert!(db.close().is_ok());
    }

    /// DROP ROLE sees what the role owns or may use in other databases,
    /// as PostgreSQL's shared dependencies do.
    #[test]
    fn drop_role_checks_other_databases() {
        let path = dir("databases_drop_role");
        let mut db = open(&path);
        assert!(code(&mut db, "create role depper") == "");
        assert!(code(&mut db, "create database depdb") == "");
        let id = match db.database_id("depdb") { Ok(id) => id, Err(e) => panic!("{:?}", e) };
        {
            let mut d = space(&db, id);
            assert!(code(&mut d, "create table dt(i int)") == "");
            assert!(code(&mut d, "alter table dt owner to depper") == "");
            assert!(code(&mut d, "create table dt2(i int)") == "");
            assert!(code(&mut d, "grant select on dt2 to depper") == "");
        }
        let detail = match run(&mut db, "drop role depper") {
            Err(e) => { assert!(e.code == "2BP01"); e.detail.unwrap_or_default() }
            Ok(_) => panic!("drop role succeeded"),
        };
        assert!(detail == "2 objects in database depdb");
        {
            let mut d = space(&db, id);
            assert!(code(&mut d, "drop table dt") == "");
        }
        let detail = run(&mut db, "drop role depper").err().and_then(|e| e.detail).unwrap_or_default();
        assert!(detail == "1 object in database depdb");
        {
            let mut d = space(&db, id);
            assert!(code(&mut d, "revoke select on dt2 from depper") == "");
        }
        assert!(code(&mut db, "drop role depper") == "");
        assert!(db.close().is_ok());
    }
}
