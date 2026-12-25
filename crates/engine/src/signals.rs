//! What a session holds outside any table: the channels it listens to, the
//! notifications its transaction has raised, and its advisory locks.
//!
//! LISTEN, UNLISTEN and NOTIFY are transactional: they wait in the handle
//! until the commit, which the server then asks for with `take`. Nothing is
//! written to disk. Advisory locks live in the database's one lock manager,
//! so deadlock detection sees them beside row and table locks.
use super::*;
use std::sync::{Arc, Mutex, MutexGuard};
use store::locks::{self, Client, Resource};

/// NOTIFY's payload must be shorter than this many bytes, as in PostgreSQL.
const MAX_PAYLOAD: usize = 8000;
/// Channel names are identifiers: shorter than `NAMEDATALEN`.
const MAX_CHANNEL: usize = 64;
/// The most bytes of notifications one transaction may hold.
const MAX_PENDING: usize = 64 << 20;

/// A handle shared by the session, its engine and the frames of its routines.
#[derive(Clone, Default)]
pub struct Signals(Arc<Mutex<State>>);

#[derive(Default)]
struct State {
    /// Committed channels, in the order they were first listened to.
    channels: Vec<String>,
    /// `channels` changed since the server last took them.
    relisted: bool,
    /// What the transaction in progress does when it commits.
    actions: Vec<Action>,
    /// The notifications in `actions`, to send each only once.
    raised: BTreeSet<(String, String)>,
    bytes: usize,
    /// Committed notifications, as (channel, payload), not yet taken.
    outbox: Vec<(String, String)>,
    outbox_bytes: usize,
    /// Session locks taken (true) or released by this transaction, so that
    /// a statement which reruns doesn't count them twice.
    journal: Vec<(Resource, u8, bool)>,
    /// The lock table of an engine that no server gave one.
    own: Option<Client>,
}

enum Action {
    Listen(String),
    /// `None` is every channel.
    Unlisten(Option<String>),
    Notify(String, String),
}

/// Where a savepoint or statement began.
#[derive(Clone, Copy)]
pub struct Mark {
    actions: usize,
    journal: usize,
}

impl Signals {
    /// Whether the transaction has LISTEN, UNLISTEN or NOTIFY to carry out.
    pub(super) fn pending_actions(&self) -> bool {
        !self.0.lock().unwrap_or_else(|e| e.into_inner()).actions.is_empty()
    }
}

/// The advisory lock functions that take a key.
pub(super) fn locking(name: &str) -> bool {
    matches!(name, "pg_advisory_lock" | "pg_advisory_lock_shared" | "pg_try_advisory_lock"
        | "pg_try_advisory_lock_shared" | "pg_advisory_unlock" | "pg_advisory_unlock_shared"
        | "pg_advisory_xact_lock" | "pg_advisory_xact_lock_shared" | "pg_try_advisory_xact_lock"
        | "pg_try_advisory_xact_lock_shared")
}

/// The functions of this module, which must run once for each row.
pub(super) fn volatile(name: &str) -> bool {
    // Every built-in call asks, for each row.
    name.starts_with("pg_") && (locking(name) || matches!(name, "pg_advisory_unlock_all" | "pg_notify" | "pg_notification_queue_usage" | "pg_blocking_pids"))
}

/// Whether the function returns PostgreSQL's `void`.
pub(super) fn void(name: &str) -> bool {
    locking(name) && !name.starts_with("pg_try_") && !name.contains("_unlock")
        || matches!(name, "pg_advisory_unlock_all" | "pg_notify")
}

/// The parameters and result of a call with `n` arguments.
pub(super) fn signature(name: &str, n: usize) -> Option<(Vec<Type>, Type)> {
    let result = if void(name) { Type::Text } else { Type::Bool };
    Some(match (name, n) {
        (_, 1) if locking(name) => (vec![Type::Int8], result),
        (_, 2) if locking(name) => (vec![Type::Int4; 2], result),
        ("pg_advisory_unlock_all", 0) => (vec![], result),
        ("pg_notify", 2) => (vec![Type::Text; 2], result),
        ("pg_notification_queue_usage", 0) => (vec![], Type::Float8),
        ("pg_blocking_pids", 1) => (vec![Type::Int4], Type::Int4.array()),
        _ => return None,
    })
}

impl Signals {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The channels, if they changed, and the notifications committed since
    /// the last call.
    pub fn take(&self) -> (Option<Vec<String>>, Vec<(String, String)>) {
        let mut state = self.lock();
        let channels = std::mem::take(&mut state.relisted).then(|| state.channels.clone());
        state.outbox_bytes = 0;
        (channels, std::mem::take(&mut state.outbox))
    }

    pub(super) fn channels(&self) -> Vec<String> { self.lock().channels.clone() }

    pub(crate) fn mark(&self) -> Mark {
        let state = self.lock();
        Mark { actions: state.actions.len(), journal: state.journal.len() }
    }

    /// Drop what was done since `mark`, as ROLLBACK TO does. Session locks
    /// stay: they aren't transactional.
    pub(super) fn rewind(&self, mark: Mark) {
        let mut state = self.lock();
        while state.actions.len() > mark.actions {
            if let Some(Action::Notify(channel, payload)) = state.actions.pop() {
                state.bytes = state.bytes.saturating_sub(channel.len().saturating_add(payload.len()));
                state.raised.remove(&(channel, payload));
            }
        }
    }

    /// Undo the session locks of a statement that is about to rerun.
    pub(super) fn revert(&self, mark: Mark) {
        let mut state = self.lock();
        while state.journal.len() > mark.journal {
            let Some((resource, mode, taken)) = state.journal.pop() else { break };
            let Some(client) = state.own.clone() else { break };
            if taken {
                client.manager.unlock(client.pid, &resource, mode);
            } else {
                // Nobody has run since on this session's behalf; if another
                // session took the lock meanwhile, it stays released.
                let _ = client.acquire_session(resource, mode, locks::SKIP, "");
            }
        }
    }

    /// The transaction is over.
    pub(super) fn end(&self, commit: bool) {
        let mut state = self.lock();
        let actions = std::mem::take(&mut state.actions);
        state.raised.clear();
        state.journal.clear();
        state.bytes = 0;
        if !commit { return; }
        for action in actions {
            match action {
                Action::Listen(channel) => {
                    if !state.channels.contains(&channel) { state.channels.push(channel); }
                    state.relisted = true;
                }
                Action::Unlisten(channel) => {
                    match channel {
                        Some(channel) => state.channels.retain(|c| *c != channel),
                        None => state.channels.clear(),
                    }
                    state.relisted = true;
                }
                Action::Notify(channel, payload) => {
                    let bytes = state.outbox_bytes.saturating_add(channel.len()).saturating_add(payload.len());
                    // Only an engine without a server leaves the outbox full.
                    if bytes <= MAX_PENDING {
                        state.outbox_bytes = bytes;
                        state.outbox.push((channel, payload));
                    }
                }
            }
        }
    }

    fn act(&self, action: Action) {
        self.lock().actions.push(action);
    }

    fn notify(&self, channel: &str, payload: &str) -> Result<(), SqlError> {
        let invalid = |message: &str| Err(SqlError::new("22023", message.to_string()));
        if channel.is_empty() { return invalid("channel name cannot be empty"); }
        if channel.len() >= MAX_CHANNEL { return invalid("channel name too long"); }
        if payload.len() >= MAX_PAYLOAD { return invalid("payload string too long"); }
        let mut state = self.lock();
        let entry = (channel.to_string(), payload.to_string());
        if state.raised.contains(&entry) { return Ok(()); }
        let bytes = state.bytes.saturating_add(channel.len()).saturating_add(payload.len());
        if bytes > MAX_PENDING {
            return Err(SqlError::new("54000", "too many notifications in one transaction".to_string()));
        }
        state.bytes = bytes;
        state.raised.insert(entry.clone());
        state.actions.push(Action::Notify(entry.0, entry.1));
        Ok(())
    }
}

impl Engine {
    pub fn signals(&self) -> Signals { self.temporary.signals.clone() }

    /// The session's lock client. An embedded engine has a lock table of its
    /// own, so that unlocking and counting work there too.
    fn advisory_client(&self) -> Result<Client, SqlError> {
        let mut client = self.tx()?.locks.clone();
        let mut state = self.temporary.signals.lock();
        if client.is_none() {
            client = state.own.clone();
        }
        let client = client.unwrap_or_else(|| Client {
            manager: Arc::new(locks::Manager::default()), pid: 0, timeout: 0, deadlock: 1000,
            repeatable: false, check: None,
        });
        // Kept without the cancel check: it holds the session's socket, which
        // the server must have to itself between statements.
        state.own = Some(Client { check: None, ..client.clone() });
        Ok(client)
    }

    /// A standby's sessions could never be told of anything, so PostgreSQL
    /// refuses LISTEN and NOTIFY there. UNLISTEN is allowed.
    fn refuse_on_standby(&self, command: &str) -> Result<(), SqlError> {
        if self.replication.as_ref().map_or(false, |node| node.standby()) {
            return Err(SqlError::new("25006", format!("cannot execute {} during recovery", command)));
        }
        Ok(())
    }

    pub(super) fn listen_command(&mut self, statement: &Statement) -> Result<QueryResult, SqlError> {
        let (tag, action) = match statement {
            Statement::Listen(channel) => ("LISTEN", Some(Action::Listen(channel.clone()))),
            Statement::Unlisten(channel) => ("UNLISTEN", Some(Action::Unlisten(channel.clone()))),
            _ => ("NOTIFY", None),
        };
        if tag != "UNLISTEN" { self.refuse_on_standby(tag)?; }
        if let Statement::Notify(channel, payload) = statement { self.temporary.signals.notify(channel, payload)?; }
        if let Some(action) = action { self.temporary.signals.act(action); }
        Ok(QueryResult::command(tag.to_string()))
    }

    /// The part of `DISCARD ALL` for this module.
    pub(super) fn discard_signals(&mut self) -> Result<(), SqlError> {
        self.temporary.signals.act(Action::Unlisten(None));
        let client = self.advisory_client()?;
        client.manager.unlock_all(client.pid);
        Ok(())
    }

    /// Call one of the `volatile` functions.
    pub(super) fn signal_function(&self, name: &str, args: &[Value]) -> Result<Value, SqlError> {
        let void = Value::Text(String::new());
        if name == "pg_notify" {
            self.refuse_on_standby("NOTIFY")?;
            let text = |i: usize| match args.get(i) { Some(Value::Text(t)) => t.as_str(), _ => "" };
            self.temporary.signals.notify(text(0), text(1))?;
            return Ok(void);
        }
        if args.iter().any(Value::is_null) { return Ok(Value::Null); }
        match name {
            "pg_notification_queue_usage" => Ok(Value::Float8(0.0)),
            "pg_blocking_pids" => match args { [Value::Int4(pid)] => self.blocking_pids(*pid), _ => Err(crate::scalar::bad()) },
            "pg_advisory_unlock_all" => {
                let client = self.advisory_client()?;
                client.manager.unlock_all(client.pid);
                Ok(void)
            }
            _ => self.advisory_lock(name, args),
        }
    }

    fn advisory_lock(&self, name: &str, args: &[Value]) -> Result<Value, SqlError> {
        // The halves of a bigint, or the two ints, as pg_locks shows them.
        let resource = match args {
            [Value::Int8(key)] => Resource::Advisory((*key as u64 >> 32) as u32, *key as u32, 1),
            [Value::Int4(a), Value::Int4(b)] => Resource::Advisory(*a as u32, *b as u32, 2),
            _ => return Err(crate::scalar::bad()),
        };
        let mode = if name.ends_with("_shared") { locks::SHARE } else { locks::UPDATE };
        let client = self.advisory_client()?;
        if name.contains("_unlock") {
            let held = client.manager.unlock(client.pid, &resource, mode);
            if held {
                self.temporary.signals.lock().journal.push((resource, mode, false));
            } else {
                self.warn(SqlError::new("01000", format!("you don't own a lock of type {}", locks::name(mode))));
            }
            return Ok(Value::Bool(held));
        }
        let attempt = name.starts_with("pg_try_");
        let how = if attempt { locks::SKIP } else { locks::WAIT };
        let label = match &resource {
            Resource::Advisory(a, b, c) => format!("[{},{},{},{}]", self.sec().database, a, b, c),
            _ => String::new(),
        };
        let granted = if name.contains("_xact_") {
            client.acquire(resource, mode, how, &label)?
        } else {
            let granted = client.acquire_session(resource.clone(), mode, how, &label)?;
            if granted { self.temporary.signals.lock().journal.push((resource, mode, true)); }
            granted
        };
        Ok(if attempt { Value::Bool(granted) } else { Value::Text(String::new()) })
    }
}
