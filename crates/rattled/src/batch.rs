//! A connection owns the engine, including any active transaction. The
//! installer lease spans frames, but no mutex spans execution or socket I/O.
use crate::admission::{Gate, Lease};
use crate::spaces::{advance, image_or_none, Published, Shared, Space};
use crate::TcpStream;
use engine::{Description, Effects, Engine, Schema};
use sql::Statement;
use std::sync::atomic::{AtomicBool, Ordering};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};
use types::SqlError;
use store::{SnapshotGuard, Csn, Budget, locks::{self,Client,Resource}};

#[path = "prepared.rs"]
mod prepared;

struct Probe(Watch,engine::Settings,Arc<AtomicBool>);

/// The client's connection, or a second handle of its socket while COPY has
/// the stream to itself.
enum Watch { Stream(Arc<TcpStream>), Socket(std::net::TcpStream) }

impl locks::Check for Probe {
    fn check(&self) -> Result<(),SqlError> {
        if self.1.expired()? || self.2.load(Ordering::Relaxed) {
            return Err(SqlError::new("57014","canceling statement due to user request".to_string()));
        }
        let gone = match &self.0 {
            Watch::Stream(s) => s.disconnected(),
            Watch::Socket(s) => tls::closed(s),
        };
        if gone.unwrap_or(true) {
            return Err(SqlError::new("08006","client disconnected".to_string()));
        }
        Ok(())
    }
}



/// I includes an implicit transaction until Query completion or Sync.
/// E is local to the session. A failed subtransaction retains its writer until rollback.
pub struct Batch<'a> {
    pub settings: engine::Settings,
    saved: Option<engine::Settings>,
    shared: &'a Shared,
    space: Arc<Space>,
    pub status: u8,
    admin: bool,
    pub canceled_wait: bool,
    lease: Option<Lease<'a>>,
    db: Option<Engine>,
    /// Generations of the definitions bound in `db` (see `Published`).
    version: u64,
    cluster: u64,
    begin_lsn: u64,
    refresh: bool,
    ddl: bool,
    local: engine::Temporary,
    registered: bool,
    pinned: Option<SnapshotGuard>,
    /// The effect summary matching the definitions of an RR cut.
    pinned_effects: Option<Arc<Effects>>,
    /// Active SSI transaction ID (when isolation level is SERIALIZABLE).
    sxid: Option<u64>,
    ssi_poisoned: Arc<AtomicBool>,
    force: bool,
    /// The writer locks held before the present statement, and whether it
    /// joined the concurrent writers itself or found the session there.
    entry: usize,
    joined: bool,
    /// The statement runs again on newer definitions.
    again: bool,
    vacuum: bool,
    /// The open transaction stores ANALYZE's result and nothing else.
    pub statistics: bool,
    pub capture_portal: bool,
    pub portal_pin: Option<SnapshotGuard>,
    /// The current statement is one of several in a simple Query.
    pub implicit_block: bool,
    charge: usize,
    attached: bool,
    command: store::CommandId,
    was_standby: bool,
    invalid: bool,
    /// The client is gone and the session is cleaning up after itself.
    leaving: bool,
    pub cancel: Arc<AtomicBool>,
    two_phase: prepared::State,
}

impl<'a> Batch<'a> {
    pub fn new(shared: &'a Shared, space: Arc<Space>, cancel: Arc<AtomicBool>, admin: bool) -> Batch<'a> {
        Batch {
            local: engine::Temporary::default(), settings: engine::Settings::new(""),
            saved: None, refresh: true, shared, space, admin, canceled_wait: false,
            status: b'I', begin_lsn: 0, lease: None, db: None, version: 0, cluster: 0,
            ddl: false, registered: false, pinned: None, pinned_effects: None, sxid: None, ssi_poisoned: Arc::new(AtomicBool::new(false)), force: false, entry: 0, joined: true, again: false,
            vacuum: false, statistics: false, capture_portal: false, implicit_block: false,
            portal_pin: None, charge: 0, attached: false, command: 0,
            was_standby: false, invalid: false, leaving: false, cancel, two_phase: Default::default(),
        }
    }

    pub fn recoverable(&self) -> bool {
        !self.invalid && self.saved.is_some() && self.db.as_ref().map_or(false, Engine::has_savepoints)
    }

    /// A private write set has its ID from its first write on, before
    /// it installs; the physical writer once it has logged.
    pub fn writer_xid(&self) -> Option<u64> {
        self.lease.as_ref().and_then(|_| self.space.store.writer_xid())
            .or_else(|| self.db.as_ref().and_then(|db| db.xid_if_assigned()))
    }

    /// The session's cursors, wherever its temporary state is at the moment.
    pub fn cursors(&self) -> engine::Cursors {
        match &self.db {
            Some(db) if self.attached => db.cursors(),
            _ => self.local.cursors(),
        }
    }

    /// The session's list of prepared statements, as `cursors` finds them.
    pub fn statements(&self) -> engine::PreparedList {
        match &self.db {
            Some(db) if self.attached => db.statements(),
            _ => self.local.statements(),
        }
    }

    /// The session's notifications and channels, as `cursors` finds them.
    fn signals(&self) -> engine::Signals {
        match &self.db {
            Some(db) if self.attached => db.signals(),
            _ => self.local.signals(),
        }
    }

    pub fn hub(&self) -> &crate::notify::Hub { &self.space.hub }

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
        self.with_schema(|db| db.describe(stmt, types))
    }

    /// The statement and parameter types that a FunctionCall of `oid` runs.
    pub fn function_target(&mut self, oid: u32) -> Result<(String, Vec<u32>), SqlError> {
        if self.saved.is_some() {
            if let Some(db) = &mut self.db { return db.fastpath_target(oid); }
        }
        self.with_schema(|db| db.fastpath_target(oid))
    }

    /// The OIDs of a `PREPARE`'s declared types, user types included.
    pub fn parameter_oids(&mut self, types: &[sql::TypeName]) -> Result<Vec<u32>, SqlError> {
        let each = |db: &mut Engine| types.iter().map(|t| db.prepare_oid(t)).collect();
        if self.saved.is_some() {
            if let Some(db) = &mut self.db { return each(db); }
        }
        self.with_schema(each)
    }

    /// Run `f` with the committed definitions, under this session's identity.
    fn with_schema<T>(&mut self, f: impl FnOnce(&mut Engine) -> Result<T, SqlError>) -> Result<T, SqlError> {
        // Never install a caller's role, settings or temporary namespace
        // in the copy of the schema shared with other sessions.
        let root = self.space.lock();
        if root.offline { return Err(offline()); }
        if self.version != root.version || self.cluster != root.cluster {
            let mut db = root.schema.session(self.space.store.clone(), self.shared.node.clone());
            db.ground();
            self.db = Some(db);
            self.version = root.version;
            self.cluster = root.cluster;
        }
        drop(root);
        let db = self.db.as_mut().ok_or_else(missing)?;
        db.settings = self.settings.clone();
        db.refresh_identity()?;
        db.attach(&mut self.local);
        let result = f(db);
        self.local = db.detach();
        result
    }

    fn wait_check(&self, stream: &TcpStream) -> Result<(),SqlError> {
        self.check_cancel()?;
        if !self.leaving && stream.disconnected().unwrap_or(true) {
            return Err(SqlError::new("08006", "client disconnected".to_string()));
        }
        Ok(())
    }

    fn unregister(&mut self) {
        if std::mem::take(&mut self.registered) {
            let mut root = self.space.lock();
            root.readers = root.readers.saturating_sub(1);
            root.rr_bytes = root.rr_bytes.saturating_sub(std::mem::take(&mut self.charge));
            if root.readers == 0 { self.space.drained.notify_one(); }
        }
    }

    fn abort_ssi(&mut self) {
        if let Some(id) = self.sxid.take() {
            self.space.locks.ssi.abort(id);
        }
        self.ssi_poisoned = Arc::new(AtomicBool::new(false));
    }

    fn client(&self,stream:&Arc<TcpStream>) -> Client {
        Client { manager:self.space.locks.clone(), pid:self.settings.pid,
            timeout:self.settings.lock_timeout, deadlock:self.settings.deadlock_timeout,
            repeatable:matches!(self.settings.isolation(),"repeatable read"|"serializable"),
            check:if self.leaving { None }
                else { Some(Arc::new(Probe(Watch::Stream(stream.clone()),self.settings.clone(),self.cancel.clone()))) } }
    }

    /// Take logical admission before physical ownership. In particular
    /// a DDL waiter must leave the installer free for existing writers.
    /// Returns whether the new objects of the statement stay private.
    fn begin(&mut self, stream: &Arc<TcpStream>, stmt: &Statement, text: &str, mode: Option<&str>, ddl:bool)
        -> Result<bool,SqlError> {
        self.check_cancel()?;
        // A statement that runs again keeps the place it has among the writers.
        let again = std::mem::take(&mut self.again);
        if !again { self.joined = true; }
        if self.space.dropped.load(Ordering::Acquire) {
            return Err(SqlError::new("3D000", format!("database with OID {} does not exist", self.space.oid)));
        }
        let first = self.saved.is_none();
        if first {
            self.was_standby = self.standby();
            self.settings.begin(self.was_standby);
            self.saved = Some(self.settings.clone());
        }
        if let Some(level) = mode {
            if self.status != b'T' { self.settings.set_isolation(level)?; }
        }
        let define = ddl && self.defines(stmt,first);
        let ddl = ddl && !define;
        let client = self.client(stream);
        let repeatable = client.repeatable;
        if ddl { self.lock_schema(&client,stmt)?; }
        let dml = matches!(stmt,Statement::Insert(_) | Statement::Update(_) | Statement::Delete(_) | Statement::Merge(_) |
            Statement::LockTable(..) | Statement::With(..)) || matches!(stmt,Statement::Copy(c) if c.input);
        let data = dml || define || matches!(stmt,Statement::Select(_) | Statement::Explain(_) | Statement::DeclareCursor(_));
        let control = matches!(stmt,Statement::Start(_) | Statement::Begin | Statement::BeginReadOnly |
            Statement::BeginReadWrite | Statement::Setting { .. } | Statement::Savepoint(_) |
            Statement::Release(_) | Statement::RollbackTo(_) | Statement::SetConstraints(..) |
            // A cursor's rows were read when it was opened.
            Statement::Fetch { .. } | Statement::CloseCursor(_) |
            // They only touch the session until it commits.
            Statement::Listen(_) | Statement::Unlisten(_) | Statement::Notify(..))
            // A pooler's DISCARD ALL must not queue behind another writer.
            || matches!(stmt,Statement::Discard(_)) && !ddl;
        if self.lease.is_some() {
            if !control && !ddl && self.settings.isolation() == "serializable" && self.sxid.is_none() {
                let csn = self.space.lock().csn;
                let id = self.space.locks.ssi.begin(self.settings.pid, csn, self.settings.read_only());
                self.sxid = Some(id);
                self.db.as_mut().ok_or_else(missing)?.attach_ssi(Some(store::ssi::Session {
                    manager: self.space.locks.ssi.clone(),
                    id,
                    poisoned: self.ssi_poisoned.clone(),
                }))?;
            }
            return Ok(false);
        }
        // Single-source monitoring queries (pg_stat_activity, cancel and
        // terminate) read only live session state, so they skip the schema
        // lock: an operator must be able to see and stop a session that a
        // queued DDL statement is waiting behind.
        let reads = data && !crate::activity::monitor(text) && !crate::activity::advisory(text);
        // A transaction that keeps its snapshot could not write after a
        // definition change, so it holds off all of them, not only those
        // that readers can't run beside.
        let reading = if repeatable && !self.settings.read_only() { locks::ROW_EXCLUSIVE } else { locks::ACCESS };
        if reads { client.acquire(Resource::Schema,reading,locks::WAIT,"schema")?; }
        let force = std::mem::take(&mut self.force);
        let eligible = !force && (control || data);
        let mut root = self.space.lock();
        let mut read = eligible && (root.image.is_some() || self.pinned.is_some());
        let mut private = false;
        if !again { self.entry = client.manager.mark(client.pid); }
        while read && data {
            let version = root.version;
            let effects = self.pinned_effects.clone().unwrap_or_else(||root.effects.clone());
            drop(root);
            private = dml || define || !effects.read_safe(text);
            if private {
                read = define || effects.private_safe(text);
                if read {
                    admit(&client,locks::ACCESS,reads.then_some(locks::ACCESS))?;
                    // An earlier statement of the transaction took it.
                    if !again { self.joined = client.manager.mark(client.pid) == self.entry; }
                }
            }
            root = self.space.lock();
            if private && self.pinned.is_some() && self.version < root.breaks.max(root.revised) { return Err(locks::stale()); }
            // Definitions changed since this statement was classified.
            if self.pinned.is_none() && version != root.version && root.image.is_some() { continue; }
            read &= (self.pinned.is_some() || version == root.version) && (root.image.is_some() || !private && self.pinned.is_some());
            break;
        }
        if !read {
            drop(root);
            if define {
                // The image has gone meanwhile.
                self.force_lease();
                self.force = false;
                self.lock_schema(&client,stmt)?;
            }
            let held = if ddl || define { Some(self.schema_mode(stmt)) } else { reads.then_some(locks::ACCESS) };
            admit(&client,locks::EXCLUSIVE,held)?;
            self.unregister();
            self.invalid = true;
            self.lease = Some(self.shared.gate.enter(|| self.wait_check(stream))?);
            root = self.space.lock();
            if self.pinned.as_ref().map_or(false, |s| s.changes().csn != root.csn) {
                return Err(locks::stale());
            }
            self.invalid = false;
            self.begin_lsn = self.space.store.position()?;
        }
        if root.offline { return Err(offline()); }
        if read && data && !self.registered {
            root.readers = root.readers.checked_add(1).ok_or_else(missing)?;
            self.registered = true;
        }
        // An RR cut keeps the definitions it was taken with, even when a
        // routine or trigger has since published a new generation.
        let keep = read && self.pinned.is_some();
        let mut merge = false;
        if (self.version != root.version || self.cluster != root.cluster) && !keep {
            merge = !first && self.db.as_ref().map_or(false,Engine::own_definitions);
            if merge {
                // Its own are not among the published ones.
            } else if !first {
                self.db.as_mut().ok_or_else(missing)?.rebind(&root.schema);
            } else {
                let mut db = root.schema.session(self.space.store.clone(), self.shared.node.clone());
                db.ground();
                self.db = Some(db);
            }
            self.version = root.version;
            self.cluster = root.cluster;
        }
        let view = if keep { None } else { root.image.clone() };
        if read && data && repeatable && self.pinned.is_none() {
            self.charge = view.as_ref().ok_or_else(missing)?.bytes();
            root.rr_bytes = root.rr_bytes.checked_add(self.charge).ok_or_else(missing)?;
            root.peak_rr = root.peak_rr.max(root.rr_bytes);
            self.pinned = view.clone();
            self.pinned_effects = Some(root.effects.clone());
            if self.settings.isolation() == "serializable" && self.sxid.is_none() {
                let csn = view.as_ref().ok_or_else(missing)?.changes().csn;
                self.sxid = Some(self.space.locks.ssi.begin(self.settings.pid, csn, self.settings.read_only()));
            }
        } else if !read && !control && !ddl && self.settings.isolation() == "serializable" && self.sxid.is_none() {
            self.sxid = Some(self.space.locks.ssi.begin(self.settings.pid, root.csn, self.settings.read_only()));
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
        let began = if merge { began.and_then(|_| db.merge_definitions()) } else { began };
        if began.is_ok() {
            if let Some(id) = self.sxid {
                db.attach_ssi(Some(store::ssi::Session {
                    manager: self.space.locks.ssi.clone(),
                    id,
                    poisoned: self.ssi_poisoned.clone(),
                }))?;
            }
        }
        if first { db.attach(&mut self.local); self.attached = true; }
        began.map(|_| define && read)
    }

    /// Take the lock on the definitions as a whole that a change of existing
    /// ones needs.
    fn lock_schema(&self, client: &Client, stmt: &Statement) -> Result<(),SqlError> {
        let mode = self.schema_mode(stmt);
        if !client.acquire(Resource::Schema,mode,locks::SKIP,"schema")? {
            // Two sessions that have read and now want to change
            // definitions would each wait for the other's reads.
            if !client.repeatable && self.lease.is_none() { client.manager.forget(client.pid,&Resource::Schema); }
            client.acquire(Resource::Schema,mode,locks::WAIT,"schema")?;
        }
        Ok(())
    }

    fn schema_mode(&self, stmt: &Statement) -> u8 {
        // A serializable transaction's DDL is not tracked for conflicts.
        if beside_readers(stmt) && self.settings.isolation() != "serializable" { locks::DEFINE } else { locks::EXCLUSIVE }
    }

    /// Whether the statement makes objects that stay private until COMMIT.
    fn defines(&self, stmt: &Statement, first: bool) -> bool {
        // A serializable transaction's DDL is not tracked for conflicts.
        if self.force || self.lease.is_some() || self.settings.isolation() == "serializable" { return false; }
        let known = match &self.db {
            Some(db) if !first => db.defines_privately(stmt),
            _ => engine::may_define(stmt),
        };
        known && self.space.lock().image.is_some()
    }

    /// Rerun the current statement as a snapshot reader or writer: others
    /// have committed definitions since it began.
    pub fn rerun(&mut self) {
        self.again = true;
        self.portal_pin = None;
    }

    /// Rerun the current statement under the installer lease: a snapshot
    /// reader reached a write. Nothing from the first run was sent.
    pub fn force_lease(&mut self) {
        // The first run changed nothing, so its place among the concurrent
        // writers and its row locks go. Two sessions that kept theirs would
        // each wait for the other to leave.
        if !std::mem::replace(&mut self.joined,true) {
            self.space.locks.rewind(self.settings.pid,self.entry);
        }
        self.force = true;
        self.portal_pin = None;
    }

    /// Whether an earlier statement's transaction is still open.
    pub fn pending(&self) -> bool { self.saved.is_some() }

    /// Once the transaction is over, whether ending the session changes
    /// permanent definitions. If so, stop watching the client, which is gone.
    pub fn leave(&mut self) -> bool {
        if !self.local.referenced() { return false; }
        self.leaving = true;
        self.implicit_block = false;
        self.status = b'I';
        self.cancel.store(false, Ordering::Relaxed);
        true
    }

    fn has_temporary(&self) -> bool {
        !self.local.is_empty() || self.attached && self.db.as_ref().map_or(false, Engine::has_temporary)
    }

    pub fn acquire(&mut self) -> Result<&mut Engine, SqlError> {
        self.check_cancel()?;
        let db = self.db.as_mut().ok_or_else(missing)?;
        if std::mem::take(&mut self.refresh) { db.settings = self.settings.clone(); }
        db.refresh_identity()?;
        db.set_implicit_block(self.implicit_block);
        Ok(db)
    }

    /// Hand the engine to a statement that may end its transactions. It has to
    /// come back before anything else here is used.
    pub fn lend(&mut self) -> Result<Engine, SqlError> {
        self.acquire()?;
        self.db.take().ok_or_else(missing)
    }

    /// The engine, which still has the notices of triggers that a commit fired.
    pub fn engine(&self) -> Option<&Engine> { self.db.as_ref() }

    pub fn lent(&self) -> bool { self.db.is_none() }

    pub fn give_back(&mut self, db: Engine) { self.db = Some(db); }

    pub fn failed_build(&mut self) -> Option<SqlError> { self.db.as_mut().and_then(Engine::take_failed_build) }

    pub fn rollback_copy(&mut self, target: &engine::CopyTarget) -> Result<(), SqlError> {
        self.db.as_mut().ok_or_else(missing)?.rollback_copy(target)
    }

    /// CREATE, DROP and ALTER DATABASE wait for other sessions before
    /// taking the installer lease, so an idle session never stalls the
    /// commits of every database (see `Engine::prepare_database`).
    fn prepare_database(&mut self, text: &str) -> Result<(),SqlError> {
        let mut words = text.split_whitespace();
        let (_, second) = (words.next(), words.next());
        if !second.map_or(false, |w| w.eq_ignore_ascii_case("database")) { return Ok(()); }
        let mut db = {
            let root = self.space.lock();
            if root.offline { return Err(offline()); }
            root.schema.session(self.space.store.clone(), self.shared.node.clone())
        };
        db.ground();
        db.settings = self.settings.clone();
        db.refresh_identity()?;
        db.set_admin(self.admin);
        db.prepare_database(text)
    }

    /// Whether `pg_stat_statements` is installed and collecting for this session.
    pub fn statements_on(&self) -> bool { self.db.as_ref().map_or(false, |d| d.statements_active()) }

    pub fn record_statement(&self, text: &str, executing: bool, tag: &str, ms: f64) {
        if let Some(d) = self.db.as_ref() { d.record_statement(text, executing, tag, ms); }
    }

    pub fn note_statement(&mut self, stmt: &Statement, stream: &Arc<TcpStream>, text: &str, mode: Option<&str>) -> Result<(),SqlError> {
        // Inside a block the command fails with 25001 anyway.
        if let Statement::Routine(text) = stmt {
            if self.saved.is_none() && self.status == b'I' && !self.implicit_block { self.prepare_database(text)?; }
        }
        let ddl = matches!(stmt, Statement::Truncate(..) | Statement::Sequence { .. } | Statement::AlterSequence(..) | Statement::DropSequence(_) | Statement::ViewOwner(..) | Statement::Existing(_) | Statement::Owner(..) | Statement::TypeDdl(..) | Statement::DropType(..) | Statement::View(_) | Statement::AlterView(..) | Statement::Refresh(..)
            | Statement::DropView(..) | Statement::Temporary(..) | Statement::TableAs(..) | Statement::CreateTable(_) | Statement::DropTable(_) | Statement::Alter(..)
            | Statement::CreateIndex(_) | Statement::DropIndex(..) | Statement::Reindex(_) | Statement::Cluster(_) | Statement::CreateSchema(..) | Statement::Extension { .. }
            | Statement::DropSchema(..) | Statement::RenameSchema(..) | Statement::Comment(..) | Statement::Routine(_) | Statement::Call(_))
            || matches!(stmt, Statement::Discard(sql::Discard::All | sql::Discard::Temp)) && self.has_temporary()
            // A catalog write is a change of definitions.
            || matches!(stmt, Statement::Update(s) if engine::sets_convalidated(s))
            // It moves the rows that others have read.
            || matches!(stmt, Statement::Maintenance { vacuum: true, spec, .. }
                if spec.full || spec.options.iter().any(|o| o.name.eq_ignore_ascii_case("full")));
        let define = self.begin(stream,stmt,text,mode,ddl)?;
        self.ddl |= ddl;
        // COPY needs the only handle of the stream for its transfer, so its
        // lock waits watch a second one.
        let mut client = self.client(stream);
        if matches!(stmt,Statement::Copy(_)) {
            client.check = if self.leaving { None } else {
                stream.watcher().ok().map(|s| Arc::new(Probe(Watch::Socket(s),self.settings.clone(),self.cancel.clone())) as Arc<dyn locks::Check>)
            };
        }
        self.command = advance(self.command)?;
        let db = self.db.as_mut().ok_or_else(missing)?;
        db.participate(client,false)?;
        db.define_privately(define)?;
        db.command(self.command,self.space.budget.limit())?;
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
        let late = client.clone();
        let serializable = self.settings.isolation() == "serializable";
        if let Some(gid) = self.two_phase.preparing.take().filter(|_| commit) {
            return self.decide_prepare(&gid, stream);
        }
        // COMMIT PREPARED: conflicts were checked when it was prepared.
        let resolving = self.two_phase.resolving.take();
        let mut ssi_staged = resolving.flatten();
        let db = self.db.as_mut().ok_or_else(missing)?;
        // Then the definitions that changed are all the transaction's own.
        let own_only = self.lease.is_none() && !db.deferred_events();
        if commit && self.lease.is_none() && db.pending() {
            if self.ssi_poisoned.load(Ordering::Relaxed) {
                db.end_batch(false)?;
                return Err(store::ssi::rw_conflict());
            }
            let installed = (|| {
                let client = client.ok_or_else(missing)?;
                // A deferred trigger reads what has been committed by now,
                // unless the transaction keeps the snapshot it has.
                if db.deferred_events() && !client.repeatable {
                    let root = self.space.lock();
                    let view = if root.version == self.version { root.image.clone() } else { None };
                    drop(root);
                    if let Some(view) = view { db.pin(view)?; }
                }
                // Deferred FK checks may need to wait for an uncommitted
                // parent delete. Let that owner enter the installer first.
                if let Err(e) = db.validate_private(client.clone()) {
                    // No published image to check against: exclude the
                    // other private writers and check physically at end.
                    if !db.snapshot_denied() { return Err(e); }
                    client.acquire(Resource::Writers,locks::EXCLUSIVE,locks::WAIT,"writers")?;
                }
                let writes = if !serializable { None }
                    // What a trigger that has yet to fire writes is unknown.
                    else if db.deferred_events() { Some(store::ssi::WriteSet::everything()) }
                    else { Some(db.ssi_write_set(None)) };
                // Nothing is installed yet, so a cancel or disconnect
                // while queued for the installer simply rolls back.
                self.lease = Some(self.shared.gate.enter(|| client.check.as_ref().map_or(Ok(()),|c|c.check()))?);
                let root = self.space.lock();
                if root.offline { return Err(offline()); }
                // A disabled image no longer matters here: replay applies
                // the private changes to the physical store under the lease.
                if self.version < root.breaks { return Err(locks::stale()); }
                let view = root.image.clone();
                let moved = self.version != root.version || self.cluster != root.cluster;
                (self.version,self.cluster) = (root.version,root.cluster);
                drop(root);
                let own = db.own_definitions();
                if let Some(writes) = writes {
                    let id = self.sxid.ok_or_else(missing)?;
                    self.space.locks.ssi.stage_commit(id, writes).map_err(|e| { self.sxid = None; e })?;
                    ssi_staged = Some(id);
                }
                self.begin_lsn = self.space.store.position()?;
                db.install(view)?;
                if !moved { return Ok(()); }
                if own { return db.merge_definitions(); }
                db.rebind(&self.space.lock().schema);
                Ok(())
            })();
            if let Err(e) = installed { db.end_batch(false)?; return Err(e); }
        }
        // Before the image is made: what the triggers write belongs in it.
        if commit && self.lease.is_some() && db.deferred_events() {
            let fired = late.ok_or_else(missing).and_then(|client| db.validate_private(client));
            if let Err(e) = fired { db.end_batch(false)?; return Err(e); }
        }
        let covered = db.take_sequence_lsn();
        if self.lease.is_none() {
            if commit {
                if self.ssi_poisoned.load(Ordering::Relaxed) {
                    db.end_batch(false)?;
                    return Err(store::ssi::rw_conflict());
                }
                if let Some(id) = self.sxid.take() {
                    let csn = self.space.lock().csn;
                    if let Err(e) = self.space.locks.ssi.commit_read_only(id, csn) {
                        db.end_batch(false)?;
                        return Err(e);
                    }
                }
            }
            db.end_batch(commit)?;
            return Ok((0,covered));
        }
        let shared = self.shared;
        let space = self.space.clone();
        let wrote_shared = db.wrote_shared();
        // Only cluster-wide rows changed (CREATE ROLE, CREATE DATABASE,
        // GRANT ON DATABASE): this database's writers stay valid too.
        let cluster_only = wrote_shared && !db.wrote_local();
        shared.divide(&space);
        let limit = space.budget.limit();
        // Then what it changed privately is news to a kept snapshot.
        let revises = own_only && db.revises_definitions();
        let changed = self.ddl || db.catalog_changed();
        let decided = commit && (changed || self.vacuum || self.was_standby || db.wrote());
        let prepared = (|| {
            let version = if commit && changed && !cluster_only { advance(self.version)? } else { self.version };
            let root = space.lock();
            let csn = if decided { advance(root.csn)? } else { root.csn };
            let prior = root.image.clone();
            // VACUUM retries a disabled image at once; otherwise wait for
            // the backoff and for pinned roots to leave room.
            let full = prior.is_none() && (changed || self.was_standby || self.vacuum ||
                (csn >= root.retry && (space.budget.spills() || space.budget.live().saturating_add(root.want) <= limit)));
            let base_csn = root.csn;
            drop(root);
            if commit && serializable && ssi_staged.is_none() && resolving.is_none() {
                if self.ssi_poisoned.load(Ordering::Relaxed) {
                    return Err(store::ssi::rw_conflict());
                }
                if !self.ddl {
                    let id = match self.sxid {
                        Some(id) => id,
                        None if decided => {
                            let id = space.locks.ssi.begin(self.settings.pid, base_csn, self.settings.read_only());
                            self.sxid = Some(id);
                            id
                        }
                        None => 0,
                    };
                    if id != 0 {
                        let writes = if decided { db.ssi_write_set(prior.as_ref()) } else { store::ssi::WriteSet::default() };
                        space.locks.ssi.stage_commit(id, writes).map_err(|e| { self.sxid = None; e })?;
                        ssi_staged = Some(id);
                    }
                }
            }
            let attempt = decided && limit != 0 && !shared.node.standby() && (prior.is_some() || full);
            let image = if attempt {
                image_or_none(db.candidate(prior.as_ref(),&space.budget,csn,version))
            } else { None };
            Ok((version,csn,image,attempt,prior.is_none()))
        })();
        let (version,csn,mut image,attempt,fresh) = match prepared {
            Ok(p) => p,
            Err(e) => { db.end_batch(false)?; return Err(e); }
        };
        db.end_batch(commit)?;
        self.two_phase.resolved = commit && resolving.is_some();
        self.local = db.detach();
        self.attached = false;
        let end = match shared.node.publish(&shared.store) {
            Ok(end) => end,
            Err(e) => { for s in shared.all() { s.lock().offline = true; } return Err(e); }
        };
        let staged = ssi_staged.take();
        if staged.is_some() { self.sxid = None; }
        if let Some(id) = staged.filter(|_| !decided) { space.locks.ssi.finalize_commit(id, csn); }
        if decided {
            // Durable now: a failure here disables the image, never the commit.
            if let Some(Err(e)) = image.as_mut().map(|view| view.seal(end)) {
                eprintln!("rattled: snapshot image disabled: {} {}", e.code, e.message);
                image = None;
            }
            let schema = if changed {
                let schema = db.schema();
                let effects = Arc::new(schema.effects());
                Some((schema,effects))
            } else { None };
            let mut root = space.lock();
            root.csn = csn;
            if attempt { root.attempted(&image,csn,fresh,limit); }
            root.image = image;
            space.locks.publish(root.image.clone());
            // Under the same lock as the new CSN: a transaction that begins
            // now either sees this commit or finds it still tracked.
            if let Some(id) = staged { space.locks.ssi.finalize_commit(id, csn); }
            let committed = schema.as_ref().filter(|_| wrote_shared).map(|(schema,_)| (schema.databases(), db.schema()));
            if let Some((schema,effects)) = schema {
                db.catalog_published();
                self.version = version;
                root.version = version;
                if !own_only && !self.statistics { root.breaks = version; }
                if revises { root.revised = version; }
                root.schema = schema;
                root.effects = effects;
                if wrote_shared {
                    match advance(root.cluster) {
                        Ok(cluster) => { root.cluster = cluster; self.cluster = cluster; }
                        Err(e) => { eprintln!("rattled: database {} offline: {}", space.oid, e.message); root.offline = true; }
                    }
                }
            }
            drop(root);
            // Still under the lease: other databases see cluster-wide
            // changes before any later statement runs.
            if let Some((list, committed)) = committed { shared.refresh(space.oid, &committed, &list); }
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
        self.again = false;
        self.command = 0;
        let signals = self.signals();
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
        } else { self.settings.commit(); }
        self.settings.leave();
        if self.lease.is_some() {
            let mut root = self.space.lock();
            if let Err(e) = &result {
                if matches!(e.code,"08007"|"58030"|"55000"|"XX001") { root.offline = true; }
            }
        }
        // Only committed work reaches here. The data is visible by now, and
        // a writer still holds the installer lease, so listeners hear
        // commits in order.
        let (channels, raised) = signals.take();
        if let Some(channels) = channels { self.space.hub.subscribe(self.settings.pid, channels); }
        if !raised.is_empty() { self.space.hub.publish(self.settings.pid, &raised); }
        self.abort_ssi();
        self.two_phase.preparing = None;
        self.two_phase.resolving = None;
        // `pg_promote()` in this statement: prepared transactions get their
        // locks while writer admission is still ours.
        if self.was_standby && !self.standby() {
            if let Err(e) = self.shared.restore_prepared() {
                eprintln!("rattled: prepared transactions not locked: {} {}", e.code, e.message);
                self.space.lock().offline = true;
            }
        }
        self.ddl = false;
        self.vacuum = false;
        self.space.locks.end(self.settings.pid);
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
                if published.is_err() { for s in self.shared.all() { s.lock().offline = true; } }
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
        if let Err(e) = self.finish(false,None) { eprintln!("rattled: disconnect rollback: {}", e.message); }
        // Session locks and channels end with the session.
        self.space.hub.remove(self.settings.pid);
        self.space.locks.unlock_all(self.settings.pid);
    }
}

/// Whether readers can go on while `stmt`'s transaction is open. They keep
/// using the committed definitions, so this is where PostgreSQL locks no
/// existing relation against reads. A routine may do more than that, but
/// readers run on snapshots and never see it half done.
fn beside_readers(stmt: &Statement) -> bool {
    match stmt {
        Statement::CreateTable(_) | Statement::Temporary(..) | Statement::TableAs(..) | Statement::CreateIndex(_) |
        Statement::CreateSchema(..) | Statement::Comment(..) | Statement::Call(_) |
        Statement::Sequence { alter: false, .. } | Statement::Extension { create: true, .. } | Statement::Extension { alter: true, .. } => true,
        Statement::View(v) => !v.replace,
        Statement::Routine(src) => !matches!(sql::rule_command(src),
            Ok(Some(sql::RuleCommand::Create(_) | sql::RuleCommand::Drop { .. } | sql::RuleCommand::Rename { .. }))),
        _ => false,
    }
}

/// Wait for a place among the writers. A session that holds one may go on
/// to change definitions, which waits for everyone who has a lock on them. So
/// whoever waits here gives up its own, of mode `held`, and takes it again
/// afterwards. A transaction that keeps its snapshot can't: its definitions
/// must stay.
fn admit(client: &Client, mode: u8, held: Option<u8>) -> Result<(),SqlError> {
    if client.repeatable {
        client.acquire(Resource::Writers,mode,locks::WAIT,"writers")?;
        return Ok(());
    }
    loop {
        if client.acquire(Resource::Writers,mode,locks::SKIP,"writers")? { return Ok(()); }
        client.manager.forget(client.pid,&Resource::Schema);
        let mark = client.manager.mark(client.pid);
        client.acquire(Resource::Writers,mode,locks::WAIT,"writers")?;
        let Some(held) = held else { return Ok(()); };
        if client.acquire(Resource::Schema,held,locks::SKIP,"schema")? { return Ok(()); }
        client.manager.rewind(client.pid,mark);
        client.acquire(Resource::Schema,held,locks::WAIT,"schema")?;
    }
}

fn missing() -> SqlError { SqlError::new("XX000", "missing session engine".to_string()) }

/// Internal marker: a canceled queue for the installer before a standby
/// wait. Never reaches the client; it becomes the canceled-wait warning.
const WAIT_CANCELED: &str = "57014";

fn wait_canceled() -> SqlError { SqlError::new(WAIT_CANCELED, "canceling wait for synchronous replication".to_string()) }

fn offline() -> SqlError { SqlError::new("55000","store requires recovery".to_string()) }
