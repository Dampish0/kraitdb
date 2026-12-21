//! A connection owns the engine, including any active transaction. The
//! installer lease spans frames, but no mutex spans execution or socket I/O.
use crate::admission::{Gate, Lease};
use crate::TcpStream;
use engine::{Description, Effects, Engine, Schema};
use sql::Statement;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use types::SqlError;
use store::{SnapshotGuard, Csn, Budget, locks::{self,Client,Resource}};

struct Probe(Arc<TcpStream>,engine::Settings,Arc<AtomicBool>);

impl locks::Check for Probe {
    fn check(&self) -> Result<(),SqlError> {
        if self.1.expired()? || self.2.load(Ordering::Relaxed) {
            return Err(SqlError::new("57014","canceling statement due to user request".to_string()));
        }
        if self.0.disconnected().unwrap_or(true) {
            return Err(SqlError::new("08006","client disconnected".to_string()));
        }
        Ok(())
    }
}

/// The image, definitions and effect summary always change together, so
/// a reader taking them under one lock sees a matching set.
struct Published {
    image: Option<SnapshotGuard>,
    csn: Csn,
    readers: usize,
    rr_bytes: usize,
    peak_rr: usize,
    /// Fenced until recovery. A replay rebuild does not set it: Parse
    /// and Describe keep using the previous definitions meanwhile.
    offline: bool,
    schema: Schema,
    effects: Arc<Effects>,
    version: u64,
    /// A disabled image is rebuilt in full no earlier than `retry`, and
    /// only once `want` more bytes fit beside the roots still pinned.
    retry: Csn,
    backoff: u64,
    want: usize,
}

impl Published {
    /// Record the outcome of an attempt to build an image at `csn`.
    fn attempted(&mut self, image: &Option<SnapshotGuard>, csn: Csn, fresh: bool, limit: usize) {
        match image {
            Some(view) => { self.backoff = 1; self.want = view.bytes(); }
            None => {
                self.retry = csn.saturating_add(self.backoff);
                self.backoff = self.backoff.saturating_mul(2).min(1024);
                if fresh { self.want = limit; }
            }
        }
    }
}

pub struct Shared {
    pub node: Arc<repl::Node>,
    pub replication_user: Option<String>,
    store: store::Store,
    gate: Gate,
    locks: Arc<locks::Manager>,
    budget: Budget,
    drained: std::sync::Condvar,
    published: Mutex<Published>,
}

fn advance(n: u64) -> Result<u64, SqlError> {
    n.checked_add(1).ok_or_else(|| SqlError::new("54000", "generation exhausted".to_string()))
}

/// The physical store is unaffected by a failure to build an image. Fall
/// back to serialized reads instead of fencing the server.
fn image_or_none(built: Result<Option<SnapshotGuard>,SqlError>) -> Option<SnapshotGuard> {
    built.unwrap_or_else(|e| {
        eprintln!("kraitd: snapshot image disabled: {} {}", e.code, e.message);
        None
    })
}

impl Shared {
    pub fn new(mut engine: Engine, node: Arc<repl::Node>, replication_user: Option<String>) -> Result<Shared,SqlError> {
        let limit = std::env::var("KRAIT_SNAPSHOT_BYTES").ok().and_then(|v| v.parse().ok()).unwrap_or(256 * 1024 * 1024);
        let budget = Budget::new(limit);
        let mut image = None;
        let attempt = !node.standby() && limit != 0;
        if attempt {
            engine.begin_batch()?;
            image = image_or_none(engine.candidate(None,&budget,1,1));
            engine.end_batch(true)?;
            if let Some(view) = &mut image { view.seal(engine.store()?.durable()?)?; }
        }
        let schema = engine.schema();
        let effects = Arc::new(schema.effects());
        let mut root = Published { schema, effects, version: 1, image: None, csn: 1, readers: 0,
            rr_bytes: 0, peak_rr: 0, offline: false, retry: 0, backoff: 1, want: 0 };
        if attempt { root.attempted(&image,1,true,limit); }
        root.image = image;
        let locks = Arc::new(locks::Manager::default());
        locks.publish(root.image.clone());
        Ok(Shared {
            locks, budget, drained: std::sync::Condvar::new(),
            node, replication_user, store: engine.store()?.clone(), gate: Gate::default(),
            published: Mutex::new(root),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Published> {
        self.published.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn admission(&self, user: &str) -> Result<engine::Admission,SqlError> {
        self.lock().schema.admission(user)
    }

    pub fn promote(&self) -> Result<(), SqlError> {
        let _lease = self.gate.enter(|| Ok(()))?;
        self.node.promote(&self.store)?;
        self.rebuild()
    }

    /// Replay and promotion run under the lease, so every execution
    /// waits for them; Parse and Describe keep the previous definitions
    /// meanwhile. Never let a failed reload expose old handles on a new
    /// timeline: that fences the server.
    fn rebuild(&self) -> Result<(),SqlError> {
        let (version,csn,mut db) = {
            let root = self.lock();
            (advance(root.version)?,advance(root.csn)?,root.schema.session(self.store.clone(),self.node.clone()))
        };
        let attempt = !self.node.standby() && self.budget.limit() != 0;
        let built = (|| -> Result<Option<SnapshotGuard>,SqlError> {
            db.reload()?;
            if !attempt { return Ok(None); }
            db.begin_batch()?;
            let mut image = image_or_none(db.candidate(None,&self.budget,csn,version));
            db.end_batch(true)?;
            if let Some(view) = &mut image { view.seal(self.store.durable()?)?; }
            Ok(image)
        })();
        let image = match built {
            Ok(image) => image,
            Err(e) => { self.lock().offline = true; return Err(e); }
        };
        let schema = db.schema();
        let effects = Arc::new(schema.effects());
        let mut root = self.lock();
        root.version = version;
        root.csn = csn;
        root.schema = schema;
        root.effects = effects;
        if attempt { root.attempted(&image,csn,true,self.budget.limit()); }
        root.image = image;
        self.locks.publish(root.image.clone());
        root.offline = false;
        Ok(())
    }

    /// Close under the installer lease, as the single writer did before:
    /// a standby's store is offline between receiving WAL and finishing
    /// replay, and a checkpoint there would fail. A writer left open by a
    /// client keeps the lease; give up after ten seconds, as before.
    pub fn close(&self) -> Result<(), SqlError> {
        let clock = |_| SqlError::new("58000", "clock unavailable".to_string());
        let start = std::time::Instant::try_now().map_err(clock)?;
        let _lease = self.gate.enter(|| {
            let waited = std::time::Instant::try_now().map_err(clock)?.duration_since(start);
            if waited < std::time::Duration::from_secs(10) { Ok(()) }
            else { Err(SqlError::new("25001", "transaction still active".to_string())) }
        })?;
        eprintln!("snapshot peak charged bytes={} peak RR pin bytes={}", self.budget.peak(), self.lock().peak_rr);
        self.store.clone().close()
    }
}

impl repl::Host for Shared {
    fn snapshot(&self, pid: u32) -> Result<repl::Snapshot, SqlError> {
        let _lease = self.gate.enter(|| Ok(()))?;
        self.node.snapshot(&self.store, pid)
    }

    fn stop_backup(&self) -> Result<(u64, Option<u64>), SqlError> {
        let _lease = self.gate.enter(|| Ok(()))?;
        let stop = self.node.publish(&self.store)?;
        Ok((stop, self.store.consistent()?.0))
    }

    fn install(&self, history: &repl::History, input: &mut std::fs::File, start: u64, end: u64)
        -> Result<(), SqlError> {
        let _lease = self.gate.enter(|| Ok(()))?;
        self.node.install(&self.store, history, input, start, end)?;
        if start != end { self.rebuild()?; }
        Ok(())
    }
}

/// I includes an implicit transaction until Query completion or Sync.
/// E is local to the session. A failed subtransaction retains its writer until rollback.
pub struct Batch<'a> {
    pub settings: engine::Settings,
    saved: Option<engine::Settings>,
    shared: &'a Shared,
    pub status: u8,
    admin: bool,
    pub canceled_wait: bool,
    lease: Option<Lease<'a>>,
    db: Option<Engine>,
    /// Generation of the definitions bound in `db`.
    version: u64,
    begin_lsn: u64,
    refresh: bool,
    ddl: bool,
    local: engine::Temporary,
    registered: bool,
    pinned: Option<SnapshotGuard>,
    /// The effect summary matching the definitions of an RR cut.
    pinned_effects: Option<Arc<Effects>>,
    force: bool,
    vacuum: bool,
    pub capture_portal: bool,
    pub portal_pin: Option<SnapshotGuard>,
    charge: usize,
    attached: bool,
    command: store::CommandId,
    was_standby: bool,
    invalid: bool,
    pub cancel: Arc<AtomicBool>,
}

impl<'a> Batch<'a> {
    pub fn new(shared: &'a Shared, cancel: Arc<AtomicBool>, admin: bool) -> Batch<'a> {
        Batch {
            local: engine::Temporary::default(), settings: engine::Settings::new(""),
            saved: None, refresh: true, shared, admin, canceled_wait: false,
            status: b'I', begin_lsn: 0, lease: None, db: None, version: 0,
            ddl: false, registered: false, pinned: None, pinned_effects: None, force: false,
            vacuum: false, capture_portal: false,
            portal_pin: None, charge: 0, attached: false, command: 0,
            was_standby: false, invalid: false, cancel,
        }
    }

    pub fn recoverable(&self) -> bool {
        !self.invalid && self.saved.is_some() && self.db.as_ref().map_or(false, Engine::has_savepoints)
    }

    /// A private write set has its ID from its first write on, before
    /// it installs; the physical writer once it has logged.
    pub fn writer_xid(&self) -> Option<u64> {
        self.lease.as_ref().and_then(|_| self.shared.store.writer_xid())
            .or_else(|| self.db.as_ref().and_then(|db| db.xid_if_assigned()))
    }

    pub fn standby(&self) -> bool { self.shared.node.standby() }

    pub fn check_cancel(&self) -> Result<(), SqlError> {
        if self.settings.expired()? {
            self.cancel.store(true, Ordering::Relaxed);
            return Err(SqlError::new("57014", "canceling statement due to statement timeout".to_string()));
        }
        if self.cancel.load(Ordering::Relaxed) {
            return Err(SqlError::new("57014", String::from("canceling statement due to user request")));
        }
        Ok(())
    }

    /// Parse without reserving the single writer. A multiplexed client may
    /// be waiting for ParseComplete before it can service the current owner.
    pub fn describe(&mut self, stmt: &Statement, types: &[u32]) -> Result<Description, SqlError> {
        if self.saved.is_some() {
            if let Some(db) = &mut self.db { return db.describe(stmt, types); }
        }
        // Never install a caller's role, settings or temporary namespace
        // in the copy of the schema shared with other sessions.
        let root = self.shared.lock();
        if root.offline { return Err(offline()); }
        if self.version != root.version {
            self.db = Some(root.schema.session(self.shared.store.clone(),self.shared.node.clone()));
            self.version = root.version;
        }
        drop(root);
        let db = self.db.as_mut().ok_or_else(missing)?;
        db.settings = self.settings.clone();
        db.refresh_identity()?;
        db.attach(&mut self.local);
        let result = db.describe(stmt, types);
        self.local = db.detach();
        result
    }

    fn wait_check(&self, stream: &TcpStream) -> Result<(),SqlError> {
        self.check_cancel()?;
        if stream.disconnected().unwrap_or(true) {
            return Err(SqlError::new("08006", "client disconnected".to_string()));
        }
        Ok(())
    }

    fn unregister(&mut self) {
        if std::mem::take(&mut self.registered) {
            let mut root = self.shared.lock();
            root.readers = root.readers.saturating_sub(1);
            root.rr_bytes = root.rr_bytes.saturating_sub(std::mem::take(&mut self.charge));
            if root.readers == 0 { self.shared.drained.notify_one(); }
        }
    }

    fn client(&self,stream:&Arc<TcpStream>) -> Client {
        Client { manager:self.shared.locks.clone(), pid:self.settings.pid,
            timeout:self.settings.lock_timeout, deadlock:self.settings.deadlock_timeout,
            repeatable:self.settings.isolation()=="repeatable read",
            check:Some(Arc::new(Probe(stream.clone(),self.settings.clone(),self.cancel.clone()))) }
    }

    /// Take logical admission before physical ownership. In particular
    /// a DDL waiter must leave the installer free for existing writers.
    fn begin(&mut self, stream: &Arc<TcpStream>, stmt: &Statement, text: &str, mode: Option<&str>, ddl:bool)
        -> Result<(),SqlError> {
        self.check_cancel()?;
        let first = self.saved.is_none();
        if first {
            self.was_standby = self.standby();
            self.settings.begin(self.was_standby);
            self.saved = Some(self.settings.clone());
        }
        if let Some(level) = mode {
            if self.status != b'T' || matches!(stmt,Statement::Setting { .. }) {
                self.settings.set_isolation(level)?;
            }
        }
        let client = self.client(stream);
        if ddl {
            client.acquire(Resource::Schema,locks::EXCLUSIVE,locks::WAIT,"schema")?;
        }
        if self.lease.is_some() { return Ok(()); }
        let dml = matches!(stmt,Statement::Insert(_) | Statement::Update(_) | Statement::Delete(_) |
            Statement::LockTable(..) | Statement::With(..));
        let data = dml || matches!(stmt,Statement::Select(_) | Statement::Explain(_));
        let control = matches!(stmt,Statement::Start(_) | Statement::Begin | Statement::BeginReadOnly |
            Statement::BeginReadWrite | Statement::Setting { .. } | Statement::Savepoint(_) |
            Statement::Release(_) | Statement::RollbackTo(_) | Statement::SetConstraints(..));
        // Single-source monitoring queries (pg_stat_activity, cancel and
        // terminate) read only live session state, so they skip the schema
        // lock: an operator must be able to see and stop a session that a
        // queued DDL statement is waiting behind.
        if data && !crate::activity::monitor(text) {
            client.acquire(Resource::Schema,locks::ACCESS,locks::WAIT,"schema")?;
        }
        let force = std::mem::take(&mut self.force);
        let eligible = !force && self.settings.isolation() != "serializable" && (control || data);
        let mut root = self.shared.lock();
        let mut read = eligible && (root.image.is_some() || self.pinned.is_some());
        let mut private = false;
        if read && data {
            let version = root.version;
            let effects = self.pinned_effects.clone().unwrap_or_else(||root.effects.clone());
            drop(root);
            private = dml || !effects.read_safe(text);
            if private {
                read = effects.private_safe(text);
                if read { client.acquire(Resource::Writers,locks::ACCESS,locks::WAIT,"writers")?; }
            }
            root = self.shared.lock();
            if private && self.pinned.is_some() && self.version != root.version { return Err(locks::stale()); }
            read &= version == root.version && (root.image.is_some() || !private && self.pinned.is_some());
        }
        if !read {
            drop(root);
            client.acquire(Resource::Writers,locks::EXCLUSIVE,locks::WAIT,"writers")?;
            self.unregister();
            self.invalid = true;
            self.lease = Some(self.shared.gate.enter(|| self.wait_check(stream))?);
            root = self.shared.lock();
            if self.pinned.as_ref().map_or(false, |s| s.changes().csn != root.csn) {
                return Err(locks::stale());
            }
            self.invalid = false;
            self.begin_lsn = self.shared.store.position()?;
        }
        if root.offline { return Err(offline()); }
        if read && data && !self.registered {
            root.readers = root.readers.checked_add(1).ok_or_else(missing)?;
            self.registered = true;
        }
        // An RR cut keeps the definitions it was taken with, even when a
        // routine or trigger has since published a new generation.
        let keep = read && self.pinned.is_some();
        if self.version != root.version && !keep {
            if !first {
                self.db.as_mut().ok_or_else(missing)?.rebind(&root.schema);
            } else {
                self.db = Some(root.schema.session(self.shared.store.clone(), self.shared.node.clone()));
            }
            self.version = root.version;
        }
        let view = if keep { None } else { root.image.clone() };
        if read && data && self.settings.isolation() == "repeatable read" && self.pinned.is_none() {
            self.charge = view.as_ref().ok_or_else(missing)?.bytes();
            root.rr_bytes = root.rr_bytes.checked_add(self.charge).ok_or_else(missing)?;
            root.peak_rr = root.peak_rr.max(root.rr_bytes);
            self.pinned = view.clone();
            self.pinned_effects = Some(root.effects.clone());
        }
        drop(root);
        let db = self.db.as_mut().ok_or_else(missing)?;
        if first {
            db.set_admin(self.admin);
            db.set_cancel(Some(self.cancel.clone()));
        }
        if read && self.capture_portal && data {
            self.portal_pin = self.pinned.clone().or_else(||view.clone());
        }
        let began = if read {
            if let Some(image) = view { db.pin(image)?; }
            db.participate(Client { check:None,..client },private)
        } else { db.install(view) };
        if first { db.attach(&mut self.local); self.attached = true; }
        began
    }

    /// Rerun the current statement under the installer lease: a snapshot
    /// reader reached a write. Nothing from the first run was sent.
    pub fn force_lease(&mut self) {
        self.force = true;
        self.portal_pin = None;
    }

    pub fn acquire(&mut self) -> Result<&mut Engine, SqlError> {
        self.check_cancel()?;
        let db = self.db.as_mut().ok_or_else(missing)?;
        if std::mem::take(&mut self.refresh) { db.settings = self.settings.clone(); }
        db.refresh_identity()?;
        Ok(db)
    }

    pub fn rollback_copy(&mut self, target: &engine::CopyTarget) -> Result<(), SqlError> {
        self.db.as_mut().ok_or_else(missing)?.rollback_copy(target)
    }

    pub fn note_statement(&mut self, stmt: &Statement, stream: &Arc<TcpStream>, text: &str, mode: Option<&str>) -> Result<(),SqlError> {
        let ddl = matches!(stmt, Statement::Truncate(..) | Statement::Sequence { .. } | Statement::DropSequence(_) | Statement::ViewOwner(..) | Statement::ViewSecurity(..) | Statement::Owner(..) | Statement::TypeDdl(..) | Statement::DropType(..) | Statement::View(_) | Statement::AlterView(..) | Statement::Refresh(..)
            | Statement::DropView(..) | Statement::Temporary(..) | Statement::TableAs(..) | Statement::CreateTable(_) | Statement::DropTable(_) | Statement::Alter(..)
            | Statement::CreateIndex(_) | Statement::DropIndex(_) | Statement::CreateSchema(..)
            | Statement::DropSchema(..) | Statement::RenameSchema(..) | Statement::Comment(..) | Statement::Routine(_) | Statement::Call(_));
        self.begin(stream,stmt,text,mode,ddl)?;
        self.ddl |= ddl;
        // COPY holds the stream during transfer and runs serialized.
        let mut client = self.client(stream);
        if matches!(stmt,Statement::Copy(_)) { client.check = None; }
        self.command = advance(self.command)?;
        let db = self.db.as_mut().ok_or_else(missing)?;
        db.participate(client,false)?;
        db.command(self.command,self.shared.budget.limit())?;
        self.refresh = true;
        self.vacuum |= matches!(stmt, Statement::Maintenance { vacuum: true, .. });
        Ok(())
    }

    /// Construct all fallible row and membership changes before the
    /// decision. After force, a failed publication fences further work.
    /// A commit that changed nothing keeps the CSN, so RR cuts stay valid.
    /// Also returns the WAL position covering the batch's counter values.
    fn decide(&mut self, commit: bool, stream:Option<&Arc<TcpStream>>) -> Result<(u64,u64),SqlError> {
        let client = stream.map(|s| self.client(s));
        let db = self.db.as_mut().ok_or_else(missing)?;
        if commit && self.lease.is_none() && db.pending() {
            let installed = (|| {
                let client = client.ok_or_else(missing)?;
                // Deferred FK checks may need to wait for an uncommitted
                // parent delete. Let that owner enter the installer first.
                if let Err(e) = db.validate_private(client.clone()) {
                    // No published image to check against: exclude the
                    // other private writers and check physically at end.
                    if !db.snapshot_denied() { return Err(e); }
                    client.acquire(Resource::Writers,locks::EXCLUSIVE,locks::WAIT,"writers")?;
                }
                // Nothing is installed yet, so a cancel or disconnect
                // while queued for the installer simply rolls back.
                self.lease = Some(self.shared.gate.enter(|| client.check.as_ref().map_or(Ok(()),|c|c.check()))?);
                let root = self.shared.lock();
                if root.offline { return Err(offline()); }
                // A disabled image no longer matters here: replay applies
                // the private changes to the physical store under the lease.
                if self.version != root.version { return Err(locks::stale()); }
                let view = root.image.clone();
                drop(root);
                self.begin_lsn = self.shared.store.position()?;
                db.install(view)
            })();
            if let Err(e) = installed { db.end_batch(false)?; return Err(e); }
        }
        let covered = db.take_sequence_lsn();
        if self.lease.is_none() {
            db.end_batch(commit)?;
            return Ok((0,covered));
        }
        let shared = self.shared;
        let limit = shared.budget.limit();
        let changed = self.ddl || db.catalog_changed();
        let decided = commit && (changed || self.vacuum || self.was_standby || db.wrote());
        let prepared = (|| {
            let version = if commit && changed { advance(self.version)? } else { self.version };
            let root = shared.lock();
            let csn = if decided { advance(root.csn)? } else { root.csn };
            let prior = root.image.clone();
            // VACUUM retries a disabled image at once; otherwise wait for
            // the backoff and for pinned roots to leave room.
            let full = prior.is_none() && (changed || self.was_standby || self.vacuum ||
                (csn >= root.retry && shared.budget.live().saturating_add(root.want) <= limit));
            drop(root);
            let attempt = decided && limit != 0 && !shared.node.standby() && (prior.is_some() || full);
            let image = if attempt {
                image_or_none(db.candidate(prior.as_ref(),&shared.budget,csn,version))
            } else { None };
            Ok((version,csn,image,attempt,prior.is_none()))
        })();
        let (version,csn,mut image,attempt,fresh) = match prepared {
            Ok(p) => p,
            Err(e) => { db.end_batch(false)?; return Err(e); }
        };
        db.end_batch(commit)?;
        self.local = db.detach();
        self.attached = false;
        let end = match shared.node.publish(&shared.store) {
            Ok(end) => end,
            Err(e) => { shared.lock().offline = true; return Err(e); }
        };
        if decided {
            if let Some(view) = &mut image { view.seal(end)?; }
            let schema = if changed {
                let schema = db.schema();
                let effects = Arc::new(schema.effects());
                Some((schema,effects))
            } else { None };
            let mut root = shared.lock();
            root.csn = csn;
            if attempt { root.attempted(&image,csn,fresh,limit); }
            root.image = image;
            shared.locks.publish(root.image.clone());
            if let Some((schema,effects)) = schema {
                db.catalog_published();
                self.version = version;
                root.version = version;
                root.schema = schema;
                root.effects = effects;
            }
        }
        Ok((end,covered))
    }

    pub fn finish(&mut self, commit: bool, stream:Option<&Arc<TcpStream>>) -> Result<(), SqlError> {
        let Some(saved) = self.saved.take() else { return Ok(()); };
        self.unregister();
        self.pinned = None;
        self.pinned_effects = None;
        self.portal_pin = None;
        self.force = false;
        self.command = 0;
        let result = if !self.attached { Ok((0,0)) }
        else if self.invalid {
            self.db.as_mut().ok_or_else(missing).and_then(|db| db.end_batch(false)).map(|_| (0,0))
        } else { self.decide(commit,stream) };
        // Counter coverage belongs to this transaction only.
        if let Some(db) = &self.db { db.take_sequence_lsn(); }
        self.invalid = false;
        if let Some(db) = &mut self.db {
            if std::mem::take(&mut self.attached) { self.local = db.detach(); }
            db.set_cancel(None);
        }
        if !commit || result.is_err() {
            self.settings = saved;
            self.version = 0;
        }
        if self.lease.is_some() {
            let mut root = self.shared.lock();
            if let Err(e) = &result {
                if matches!(e.code,"08007"|"58030"|"55000"|"XX001") { root.offline = true; }
            }
        }
        self.ddl = false;
        self.vacuum = false;
        self.shared.locks.end(self.settings.pid);
        self.lease = None;
        self.refresh = true;
        let (end,covered) = result?;
        let mut target = if commit && end > self.begin_lsn { end } else { 0 };
        let canceled = || -> Result<bool,SqlError> { Ok(self.cancel.load(Ordering::Relaxed) || self.settings.expired()?) };
        if commit && covered != 0 && self.shared.node.synchronous() {
            // Counter values handed out in this transaction, cached ones
            // included, are covered by a record a standby may not have
            // yet: a promoted standby must never hand them out again.
            if covered > end {
                // The record lies beyond the last decision boundary.
                // Publish one; the queue for the installer ends on a cancel
                // or timeout like the standby wait, with the same warning.
                let entered = self.shared.gate.enter(|| if canceled()? { Err(wait_canceled()) } else { Ok(()) });
                let lease = match entered {
                    Ok(lease) => lease,
                    Err(e) if e.code == WAIT_CANCELED => {
                        self.cancel.store(false, Ordering::Relaxed);
                        self.canceled_wait = true;
                        return Ok(());
                    }
                    Err(e) => return Err(e),
                };
                let published = self.shared.node.publish(&self.shared.store);
                drop(lease);
                if published.is_err() { self.shared.lock().offline = true; }
                target = target.max(published?);
            }
            target = target.max(covered);
        }
        if target != 0 && !self.shared.node.wait(target, canceled)? {
            self.cancel.store(false, Ordering::Relaxed);
            self.canceled_wait = true;
        }
        Ok(())
    }
}

impl Drop for Batch<'_> {
    fn drop(&mut self) {
        if let Err(e) = self.finish(false,None) { eprintln!("kraitd: disconnect rollback: {}", e.message); }
    }
}


fn missing() -> SqlError { SqlError::new("XX000", "missing session engine".to_string()) }

/// Internal marker: a canceled queue for the installer before a standby
/// wait. Never reaches the client; it becomes the canceled-wait warning.
const WAIT_CANCELED: &str = "57014";

fn wait_canceled() -> SqlError { SqlError::new(WAIT_CANCELED, "canceling wait for synchronous replication".to_string()) }


fn offline() -> SqlError { SqlError::new("55000","store requires recovery".to_string()) }
