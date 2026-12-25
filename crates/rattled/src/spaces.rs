//! Each database's published image and definitions, shared by all sessions, and how they are rebuilt.

use crate::admission::Gate;
use engine::{Effects, Engine, Schema};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use types::SqlError;
use store::{locks, Budget, Csn, SnapshotGuard};

/// The image, definitions and effect summary always change together, so
/// a reader taking them under one lock sees a matching set.
pub(super) struct Published {
    pub(super) image: Option<SnapshotGuard>,
    pub(super) csn: Csn,
    pub(super) readers: usize,
    pub(super) rr_bytes: usize,
    pub(super) peak_rr: usize,
    /// Fenced until recovery. A replay rebuild does not set it: Parse
    /// and Describe keep using the previous definitions meanwhile.
    pub(super) offline: bool,
    pub(super) schema: Schema,
    pub(super) effects: Arc<Effects>,
    /// Generation of this database's own definitions. A private writer
    /// that started on an older one gets 40001 at commit.
    pub(super) version: u64,
    /// The last version that changed more than a transaction's own new
    /// objects. A private writer goes on beside later ones.
    pub(super) breaks: u64,
    /// The last version in which a private transaction changed definitions
    /// that others had: kept snapshots must not write after it, while
    /// transactions that rebind at each statement can go on and commit.
    pub(super) revised: u64,
    /// Generation of the cluster-wide rows (roles, memberships, databases)
    /// in `schema`. Sessions rebind when it changes, but no writer fails.
    pub(super) cluster: u64,
    /// A disabled image is rebuilt in full no earlier than `retry`, and
    /// only once `want` more bytes fit beside the roots still pinned.
    pub(super) retry: Csn,
    pub(super) backoff: u64,
    pub(super) want: usize,
}

impl Published {
    /// Record the outcome of an attempt to build an image at `csn`.
    pub(super) fn attempted(&mut self, image: &Option<SnapshotGuard>, csn: Csn, fresh: bool, limit: usize) {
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

/// One database: its published definitions and image, its lock table
/// and its share of the image budget. The installer lease, the WAL and
/// the commit order stay cluster-wide.
pub struct Space {
    pub oid: u32,
    pub(super) store: store::Store,
    pub(super) locks: Arc<locks::Manager>,
    /// The database's LISTEN and NOTIFY mailboxes.
    pub(super) hub: crate::notify::Hub,
    pub(super) budget: Budget,
    pub(super) drained: std::sync::Condvar,
    pub(super) published: Mutex<Published>,
    /// Set once DROP DATABASE committed; the space is never reused.
    pub(super) dropped: AtomicBool,
}

impl Space {
    pub(super) fn lock(&self) -> MutexGuard<'_, Published> {
        self.published.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn new(db: &Engine, store: store::Store, budget: Budget, image: Option<SnapshotGuard>, csn: Csn, version: u64,
        attempt: bool) -> Arc<Space> {
        let schema = db.schema();
        let effects = Arc::new(schema.effects());
        let limit = budget.limit();
        let mut root = Published { schema, effects, version, breaks: version, revised: 0, cluster: 1, image: None, csn, readers: 0,
            rr_bytes: 0, peak_rr: 0, offline: false, retry: 0, backoff: 1, want: 0 };
        if attempt { root.attempted(&image,csn,true,limit); }
        root.image = image;
        let locks = Arc::new(locks::Manager::default());
        locks.publish(root.image.clone());
        Arc::new(Space { oid: store.space(), store, locks, hub: Default::default(), budget, drained: std::sync::Condvar::new(),
            published: Mutex::new(root), dropped: AtomicBool::new(false) })
    }
}

pub struct Shared {
    pub node: Arc<repl::Node>,
    pub replication_user: Option<String>,
    /// The cluster's store handle, for WAL and backup operations.
    pub(super) store: store::Store,
    pub(super) gate: Gate,
    pub(super) budget: Budget,
    /// `postgres`, which answers login admission (cluster-wide rows are
    /// the same in every database). Kept even if that database is dropped.
    pub(super) root: Arc<Space>,
    pub(super) spaces: Mutex<BTreeMap<u32, Arc<Space>>>,
    /// Lists every database's lock table in pg_locks.
    pub(super) registry: Arc<crate::activity::Registry>,
    pub(super) autovacuum: crate::autovacuum::Control,
}

pub(super) fn advance(n: u64) -> Result<u64, SqlError> {
    n.checked_add(1).ok_or_else(|| SqlError::new("54000", "generation exhausted".to_string()))
}

/// The physical store is unaffected by a failure to build an image. Fall
/// back to serialized reads instead of fencing the server.
pub(super) fn image_or_none(built: Result<Option<SnapshotGuard>,SqlError>) -> Option<SnapshotGuard> {
    built.unwrap_or_else(|e| {
        eprintln!("rattled: snapshot image disabled: {} {}", e.code, e.message);
        None
    })
}

/// Give the images a scratch file. Without one they can't outgrow the budget.
fn scratch(budget: Budget, dir: &str) -> Budget {
    let limit = u64::try_from(budget.total()).unwrap_or(u64::MAX);
    let cap = std::env::var("RATTLEDB_SNAPSHOT_SCRATCH_BYTES").ok().and_then(|v| v.parse().ok())
        .unwrap_or(limit.saturating_mul(4));
    if limit == 0 || cap == 0 { return budget; }
    budget.clone().with_scratch(&format!("{}/snapshot_scratch", dir), cap).unwrap_or_else(|e| {
        eprintln!("rattled: snapshots stay in memory: {} {}", e.code, e.message);
        budget
    })
}

impl Shared {
    pub fn new(mut engine: Engine, dir: &str, node: Arc<repl::Node>, replication_user: Option<String>,
        registry: Arc<crate::activity::Registry>) -> Result<Shared,SqlError> {
        let limit = std::env::var("RATTLEDB_SNAPSHOT_BYTES").ok().and_then(|v| v.parse().ok())
            .unwrap_or_else(|| store::machine::image_budget(store::machine::memory()));
        let budget = scratch(Budget::new(limit), dir);
        let store = engine.store()?.clone();
        let root = Space::new(&engine, store.clone(), budget.space(), None, 1, 1, false);
        registry.track_locks(root.oid, &root.locks);
        let shared = Shared { node, replication_user, store, gate: Gate::default(), budget, root: root.clone(),
            spaces: Mutex::new(BTreeMap::new()), registry, autovacuum: Default::default() };
        engine.end_batch(true)?;
        let list = root.lock().schema.databases();
        // Every database is loaded at start, so a login never waits for
        // the installer to read a catalog.
        shared.sync(&list, true)?;
        shared.restore_prepared()?;
        Ok(shared)
    }

    pub(super) fn spaces(&self) -> MutexGuard<'_, BTreeMap<u32, Arc<Space>>> {
        self.spaces.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Every space whose definitions must follow cluster-wide changes.
    pub(super) fn all(&self) -> Vec<Arc<Space>> {
        let mut v: Vec<Arc<Space>> = self.spaces().values().cloned().collect();
        if !v.iter().any(|s| s.oid == self.root.oid) { v.push(self.root.clone()); }
        v
    }

    pub fn admission(&self, user: &str, database: &str) -> Result<engine::Admission,SqlError> {
        self.root.lock().schema.admission(user, database)
    }

    /// The live space of a database, if loaded.
    pub fn space(&self, oid: u32) -> Option<Arc<Space>> {
        self.spaces().get(&oid).filter(|s| !s.dropped.load(Ordering::Acquire)).cloned()
    }

    /// Cap a space's next image at what the other databases' images
    /// leave of the cluster budget, which is a hard limit (the cluster
    /// meter refuses any charge beyond it). A database may use what the
    /// others leave; when that is less than an equal share, the images
    /// of databases holding more than an equal share are retired,
    /// largest first, and this one is capped at the equal share, so
    /// shares converge and a database that never commits cannot keep
    /// more than its share. Runs under the installer lease.
    pub(super) fn divide(&self, space: &Space) {
        let others: Vec<Arc<Space>> = self.all().into_iter().filter(|s| s.oid != space.oid).collect();
        let holding = others.iter().filter(|s| s.lock().image.is_some()).count();
        let mut used = others.iter().fold(0usize, |n, s| n.saturating_add(s.budget.live()));
        let total = space.budget.total();
        let fair = total / holding.saturating_add(1);
        if total.saturating_sub(used) >= fair {
            space.budget.set_share(total.saturating_sub(used));
            return;
        }
        let mut large: Vec<(usize, Arc<Space>)> = others.into_iter().map(|s| (s.budget.live(), s)).filter(|(n, _)| *n > fair).collect();
        large.sort_by(|a, b| b.0.cmp(&a.0));
        for (bytes, other) in large {
            if total.saturating_sub(used) >= fair { break; }
            // Its cold leaves can go to the scratch file instead.
            other.budget.set_share(fair);
            if other.budget.trim() {
                used = used.saturating_sub(bytes.saturating_sub(other.budget.live()));
                continue;
            }
            let mut root = other.lock();
            if root.image.take().is_none() { continue; }
            other.locks.publish(None);
            // Rebuild no sooner than the backoff, and only within a share.
            let csn = root.csn;
            root.attempted(&None, csn, true, fair);
            drop(root);
            // Readers still pinning the old root release it later; until
            // then the cluster meter refuses charges beyond the limit.
            used = used.saturating_sub(bytes);
        }
        space.budget.set_share(fair);
    }

    /// Load a database's definitions and first image. Runs under the
    /// installer lease (or before the server accepts connections).
    pub(super) fn load(&self, oid: u32) -> Result<Arc<Space>,SqlError> {
        let store = self.store.in_space(oid);
        let mut db = self.root.lock().schema.session(store.clone(), self.node.clone());
        db.reload()?;
        if !self.node.standby() {
            db.begin_batch()?;
            db.drop_dangling_temporary()?;
            db.end_batch(true)?;
        }
        let budget = self.budget.space();
        let attempt = !self.node.standby() && budget.total() != 0;
        let space = Space::new(&db, store, budget, None, 1, 1, false);
        self.registry.track_locks(space.oid, &space.locks);
        if attempt {
            self.divide(&space);
            db.begin_batch()?;
            let mut image = image_or_none(db.candidate(None,&space.budget,1,1));
            db.end_batch(true)?;
            if let Some(view) = &mut image { view.seal(self.store.durable()?)?; }
            let mut root = space.lock();
            root.attempted(&image,1,true,space.budget.limit());
            root.image = image;
            space.locks.publish(root.image.clone());
        }
        Ok(space)
    }

    /// Match the loaded spaces to the database list: load new databases,
    /// retire dropped ones. `fresh` also reloads `postgres` itself. A
    /// database that fails to load is listed offline; the first error is
    /// returned after every other database was handled.
    pub(super) fn sync(&self, list: &[(u32, String)], fresh: bool) -> Result<(),SqlError> {
        let current: Vec<u32> = self.spaces().keys().copied().collect();
        let mut failed = None;
        for (oid,_) in list {
            if current.contains(oid) { continue; }
            let loaded = if *oid == self.root.oid && !fresh { Ok(self.root.clone()) }
                else if *oid == self.root.oid { self.reload_root() } else { self.load(*oid) };
            let space = match loaded {
                Ok(space) => space,
                Err(e) => {
                    eprintln!("rattled: database {} offline: {} {}", oid, e.code, e.message);
                    let db = self.root.lock().schema.session(self.store.in_space(*oid), self.node.clone());
                    let space = Space::new(&db, self.store.in_space(*oid), self.budget.space(), None, 1, 1, false);
                    space.lock().offline = true;
                    failed.get_or_insert(e);
                    space
                }
            };
            self.spaces().insert(*oid, space);
        }
        for oid in current {
            if list.iter().any(|(o,_)| *o == oid) { continue; }
            if let Some(space) = self.spaces().remove(&oid) {
                space.dropped.store(true, Ordering::Release);
                let mut root = space.lock();
                root.image = None;
                space.locks.publish(None);
            }
        }
        failed.map_or(Ok(()), Err)
    }

    /// The image of `postgres`, built once at start in place.
    pub(super) fn reload_root(&self) -> Result<Arc<Space>,SqlError> {
        let space = self.root.clone();
        if self.node.standby() || self.budget.total() == 0 { return Ok(space); }
        let mut db = space.lock().schema.session(space.store.clone(), self.node.clone());
        self.divide(&space);
        db.begin_batch()?;
        let mut image = image_or_none(db.candidate(None,&space.budget,1,1));
        db.end_batch(true)?;
        if let Some(view) = &mut image { view.seal(self.store.durable()?)?; }
        let mut root = space.lock();
        root.attempted(&image,1,true,space.budget.limit());
        root.image = image;
        space.locks.publish(root.image.clone());
        drop(root);
        Ok(space)
    }

    /// A durable commit changed cluster-wide rows: every other database
    /// takes them from the committing one's definitions (no catalog is
    /// read, and their own definitions and writers stay valid), then the
    /// space list follows CREATE and DROP DATABASE. Runs under the
    /// caller's lease. Never fails: the commit is already durable, so a
    /// database that cannot follow is fenced offline and logged.
    pub(super) fn refresh(&self, from: u32, committed: &Schema, list: &[(u32, String)]) {
        for space in self.all() {
            if space.oid == from || space.dropped.load(Ordering::Acquire) && space.oid != self.root.oid { continue; }
            let mut root = space.lock();
            match advance(root.cluster) {
                Ok(cluster) => {
                    root.schema = root.schema.with_cluster(committed);
                    root.cluster = cluster;
                }
                Err(e) => {
                    eprintln!("rattled: database {} offline: {} {}", space.oid, e.code, e.message);
                    root.offline = true;
                }
            }
        }
        if let Err(e) = self.sync(list, false) {
            eprintln!("rattled: cluster change not applied everywhere: {} {}", e.code, e.message);
        }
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
    pub(super) fn rebuild(&self) -> Result<(),SqlError> {
        for space in self.all() {
            self.rebuild_space(&space)?;
        }
        let list = self.root.lock().schema.databases();
        self.sync(&list, false)?;
        self.restore_prepared()
    }

    pub(super) fn rebuild_space(&self, space: &Space) -> Result<(),SqlError> {
        let (version,csn,mut db) = {
            let root = space.lock();
            (advance(root.version)?,advance(root.csn)?,root.schema.session(space.store.clone(),self.node.clone()))
        };
        let attempt = !self.node.standby() && space.budget.total() != 0;
        let built = (|| -> Result<Option<SnapshotGuard>,SqlError> {
            db.reload()?;
            if !attempt { return Ok(None); }
            self.divide(space);
            db.begin_batch()?;
            let mut image = image_or_none(db.candidate(None,&space.budget,csn,version));
            db.end_batch(true)?;
            if let Some(view) = &mut image { view.seal(self.store.durable()?)?; }
            Ok(image)
        })();
        let image = match built {
            Ok(image) => image,
            Err(e) => { space.lock().offline = true; return Err(e); }
        };
        let schema = db.schema();
        let effects = Arc::new(schema.effects());
        let mut root = space.lock();
        root.version = version;
        root.breaks = version;
        root.csn = csn;
        root.schema = schema;
        root.effects = effects;
        if attempt { root.attempted(&image,csn,true,space.budget.limit()); }
        root.image = image;
        space.locks.publish(root.image.clone());
        root.offline = false;
        Ok(())
    }

    /// Close under the installer lease, as the single writer did before:
    /// a standby's store is offline between receiving WAL and finishing
    /// replay, and a checkpoint there would fail. A writer left open by a
    /// client keeps the lease; give up after ten seconds, as before.
    pub fn close(&self) -> Result<(), SqlError> {
        let clock = |_| SqlError::new("58000", "clock unavailable".to_string());
        self.autovacuum.stop();
        let start = std::time::Instant::try_now().map_err(clock)?;
        let _lease = self.gate.enter(|| {
            let waited = std::time::Instant::try_now().map_err(clock)?.duration_since(start);
            if waited < std::time::Duration::from_secs(10) { Ok(()) }
            else { Err(SqlError::new("25001", "transaction still active".to_string())) }
        })?;
        let peak_rr = self.all().iter().map(|s| s.lock().peak_rr).max().unwrap_or(0);
        eprintln!("snapshot peak charged bytes={} peak RR pin bytes={} exclusion announcements={}",
            self.budget.peak(), peak_rr, engine::exclusion_announcements());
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
