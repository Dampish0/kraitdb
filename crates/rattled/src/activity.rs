//! One entry per authenticated backend. Never hold the registry lock
//! over a socket operation, engine admission or a termination wait.
use super::*;
use repl::{Activity, Sessions};
use std::time::{Duration, Instant};

/// These single-source monitoring queries need only the committed
/// catalog. A procedure holding the DDL barrier must remain cancellable.
/// Keep joins, routines and ordinary data reads on the normal path.
pub fn monitor(text: &str) -> bool {
    use sql::lexer::TokenKind;
    let Ok(tokens) = sql::lexer::tokenize(text) else { return false; };
    let mut monitor = false;
    let mut from = false;
    let mut source = false;
    for token in tokens {
        match token.kind {
            TokenKind::Word { text, .. } => match text.as_str() {
                "pg_cancel_backend" | "pg_terminate_backend" | "pg_reload_conf" => monitor = true,
                "from" if !from => from = true,
                "pg_stat_activity" if from && !source => { monitor = true; source = true; }
                "select" | "pg_catalog" | "where" | "and" | "or" | "is" | "null" | "not" |
                "pid" | "pg_backend_pid" | "query" | "backend_xid" | "state" | "state_change" |
                "application_name" | "datname" | "usename" | "backend_type" | "client_addr" | "client_port" |
                "backend_start" | "xact_start" | "query_start" | "wait_event_type" | "wait_event" => {}
                _ => return false,
            },
            TokenKind::Comma if source => return false,
            _ => {}
        }
    }
    monitor && from == source
}

/// A SELECT of nothing but advisory lock calls on constants or their hashes reads no
/// relation, so it skips the schema lock too: a waiter for a lock must not
/// block the DDL of the lock's holder, nor the holder's unlock wait behind
/// a queued DDL statement.
pub fn advisory(text: &str) -> bool {
    use sql::lexer::TokenKind;
    let Ok(tokens) = sql::lexer::tokenize(text) else { return false; };
    let mut calls = false;
    let mut alias = false;
    for token in tokens {
        match token.kind {
            TokenKind::Word { .. } if alias => alias = false,
            TokenKind::Word { text, .. } => match text.as_str() {
                "pg_advisory_lock" | "pg_advisory_lock_shared" | "pg_try_advisory_lock"
                | "pg_try_advisory_lock_shared" | "pg_advisory_unlock" | "pg_advisory_unlock_shared"
                | "pg_advisory_unlock_all" | "pg_advisory_xact_lock" | "pg_advisory_xact_lock_shared"
                | "pg_try_advisory_xact_lock" | "pg_try_advisory_xact_lock_shared" => calls = true,
                "as" => alias = true,
                "select" | "pg_catalog" | "cast" | "bigint" | "int" | "integer" | "int4" | "int8" => {}
                "hashtext" | "hashtextextended" | "text" => {}
                _ => return false,
            },
            _ => {}
        }
    }
    calls
}

struct Backend {
    row: Activity,
    admin: bool,
    secret: u32,
    cancel: Arc<AtomicBool>,
    stopped: Arc<AtomicBool>,
    socket: std::net::TcpStream,
}

/// Live backends, each database's lock table for pg_locks, and the files
/// that pg_reload_conf() loads again.
#[derive(Default)]
pub struct Registry(Mutex<BTreeMap<u32, Backend>>, Mutex<Vec<(u32, std::sync::Weak<store::locks::Manager>)>>,
    std::sync::OnceLock<Arc<config::Config>>);

fn now() -> u64 { engine::micros().unwrap_or(0).max(0) as u64 }

impl Registry {
    fn live(&self) -> std::sync::MutexGuard<'_, BTreeMap<u32, Backend>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Said once, before the first session.
    pub fn configure(&self, config: &Arc<config::Config>) { let _ = self.2.set(Arc::clone(config)); }

    /// Refuse a session over its role's or database's connection limit
    /// (superusers are exempt), naming which limit was reached.
    pub fn register(&self, mut row: Activity, role: &engine::Admission, database_limit: i32, secret: u32,
        cancel: Arc<AtomicBool>, stopped: Arc<AtomicBool>, socket: std::net::TcpStream) -> Result<(), &'static str> {
        let mut live = self.live();
        let client = row.backend == "client backend";
        if live.contains_key(&row.pid) || (!role.admin && role.limit >= 0 && client
            && live.values().filter(|b| b.row.role == role.oid && b.row.backend == "client backend").count() >= role.limit as usize) {
            return Err("role");
        }
        if !role.admin && database_limit >= 0 && row.datid != 0
            && live.values().filter(|b| b.row.datid == row.datid).count() >= database_limit as usize {
            return Err("database");
        }
        row.role = role.oid;
        row.start = now();
        row.changed = row.start;
        row.state = "idle".to_string();
        row.wait = Some(("Client".to_string(), "ClientRead".to_string()));
        live.insert(row.pid, Backend { row, secret, admin: role.admin, cancel, stopped, socket });
        Ok(())
    }

    pub fn remove(&self, pid: u32) { self.live().remove(&pid); }

    pub fn cancel(&self, pid: u32, key: u32) {
        if let Some(b) = self.live().get(&pid) {
            if b.secret == key { b.cancel.store(true, Ordering::Relaxed); }
        }
    }

    /// The lock manager can report a wait without exposing lock objects.
    pub fn wait(&self, pid: u32, wait: Option<(&str, &str)>) {
        if let Some(b) = self.live().get_mut(&pid) {
            b.row.wait = wait.map(|(kind, name)| (kind.to_string(), name.to_string()));
        }
    }

    pub fn idle(&self, pid: u32, status: u8, xid: Option<u64>, application: &str) {
        if let Some(b) = self.live().get_mut(&pid) {
            let r = &mut b.row;
            r.state = match status {
                b'T' => "idle in transaction",
                b'E' => "idle in transaction (aborted)",
                _ => "idle",
            }.to_string();
            r.application = application.to_string();
            r.xid = xid;
            if status == b'I' { r.transaction = 0; }
            r.changed = now();
            r.wait = Some(("Client".to_string(), "ClientRead".to_string()));
        }
    }
}

impl Registry {
    /// List a database's lock table in pg_locks while it is alive.
    pub fn track_locks(&self, database: u32, manager: &Arc<store::locks::Manager>) {
        let mut all = self.1.lock().unwrap_or_else(|e| e.into_inner());
        all.retain(|(_, m)| m.strong_count() > 0);
        all.push((database, Arc::downgrade(manager)));
    }
}

impl Sessions for Registry {
    fn reload(&self) -> bool { self.2.get().map_or(false, |c| c.reload()) }

    fn loaded(&self) -> Option<i64> { self.2.get().map(|c| c.loaded()) }

    fn access_rules(&self) -> Option<String> { self.2.get().and_then(|c| c.access_rules()) }

    fn list(&self) -> Vec<Activity> { self.live().values().map(|b| b.row.clone()).collect() }

    fn lock_tables(&self) -> Vec<(u32, Arc<store::locks::Manager>)> {
        self.1.lock().unwrap_or_else(|e| e.into_inner()).iter()
            .filter_map(|(d, m)| m.upgrade().map(|m| (*d, m))).collect()
    }

    fn running(&self, pid: u32, text: &str) {
        if let Some(b) = self.live().get_mut(&pid) {
            let r = &mut b.row;
            r.state = "active".to_string();
            r.query = text.chars().take(1023).collect();
            r.changed = now();
            r.query_start = r.changed;
            if r.transaction == 0 && r.backend == "client backend" { r.transaction = r.changed; }
            r.wait = None;
        }
    }

    fn signal(&self, pid: u32, terminate: bool, timeout: u64, allow: &dyn Fn(u32, bool) -> bool)
        -> Result<bool, SqlError> {
        let live = self.live();
        let Some(b) = live.get(&pid) else { return Ok(false); };
        if !allow(b.row.role, b.admin) {
            let action = if terminate { "terminate process" } else { "cancel query" };
            return Err(SqlError::new("42501", format!("permission denied to {}", action)));
        }
        if terminate { b.stopped.store(true, Ordering::Release); }
        b.cancel.store(true, Ordering::Relaxed);
        if !terminate { return Ok(true); }
        let socket = b.socket.try_clone().map_err(|_| SqlError::new("58030", "cannot signal backend".to_string()))?;
        drop(live);
        // Wake an idle reader, retaining the write side for FATAL 57P01.
        let _ = socket.shutdown(std::net::Shutdown::Read);
        if timeout == 0 { return Ok(true); }
        let start = Instant::now();
        while self.live().contains_key(&pid) {
            if start.elapsed() >= Duration::from_millis(timeout) { return Ok(false); }
            thread::sleep(Duration::from_millis(1));
        }
        Ok(true)
    }
}
