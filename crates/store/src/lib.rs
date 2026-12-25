//! Durable, single-writer transactions over rattleDB heaps. One Store per
//! cluster. A Txn owns its writer reservation and can live in an engine batch.
mod codec;
mod index;
mod recovery;
mod replication;
mod txn;
mod spaces;
mod spill;
mod entries;
pub mod locks;
pub mod machine;
pub mod ssi;
mod private;
mod prepared;
mod prepared_codec;
pub use prepared::{export_locks, Claim, Info as PreparedInfo, Lock as PreparedLock, Log as PreparedLog, Record as PreparedRecord, Reservation};
pub use private::Change;
mod leaves;
mod scratch;
mod sequence;
mod steps;
pub use sequence::{Change as SequenceChange, Counter, Sequencer};
pub use steps::Steps;
mod snapshot;
pub use snapshot::{Budget, ChangeBatch, CommandId, Csn, Edit, RowId, SnapshotGuard, TransactionId};
mod temp;
mod vacuum;
pub use temp::{Temporary, TEMPORARY_OIDS};

#[cfg(test)]
mod tests;

pub use codec::{decode_row, encode_row};
pub use storage::Tid;
pub use txn::{Mark, Txn};
use spaces::Names;
use codec::Input;

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Instant;
use storage::{BufferPool, DataFiles, Heap, WalFlush};
use types::SqlError;
use wal::{Control, Kind, Wal};

const SYSTEM: u32 = 1;
const FIRST_REL: u32 = 16384;
/// Catalog partition of cluster-wide objects (roles, databases).
pub const SHARED_SPACE: u32 = 0;
/// The `postgres` database. Pre-databases directories hold only it.
pub const DEFAULT_SPACE: u32 = 5;

fn corrupt() -> SqlError {
    SqlError::new("XX001", "invalid store data".to_string())
}

fn offline() -> SqlError {
    SqlError::new("55000", "store requires recovery".to_string())
}

fn io(e: std::io::Error) -> SqlError {
    SqlError::new("58030", format!("store I/O error: {}", e))
}

/// Segment size must remain fixed for the life of a cluster. A zero
/// checkpoint threshold selects explicit checkpoints only.
#[derive(Clone, Copy)]
pub struct Options {
    pub frames: usize,
    pub segment_size: u64,
    pub synchronous_commit: bool,
    pub checkpoint_bytes: u64,
}

impl Default for Options {
    fn default() -> Options {
        Options { frames: 256, segment_size: wal::DEFAULT_SEGMENT_SIZE,
            synchronous_commit: true, checkpoint_bytes: 16 * 1024 * 1024 }
    }
}

struct Barrier(Arc<Wal>);

impl WalFlush for Barrier {
    fn flush_to(&self, lsn: u64) -> Result<(), SqlError> {
        self.0.flush_to(lsn)
    }
}

struct State {
    trees: BTreeMap<u32, Arc<btree::Btree>>,
    horizon: u64,
    heaps: BTreeMap<u32, Arc<Heap>>,
    names: Names,
    next_rel: u32,
    next_xid: u64,
    active: Option<(u64, u64)>,
    failed: bool,
    replica: bool,
    checkpoint: u64,
    // At a quiescent writeback boundary there are no outstanding undo
    // references. Since then retain first dirties even across eviction.
    base: u64,
    dirty: BTreeMap<(u32, u32), u64>,
    /// Live sequence counters (crate::sequence); never durable themselves.
    counters: BTreeMap<u32, sequence::Cell>,
    /// Set when the clean-shutdown checkpoint settles the counters: no
    /// counter may move after its exact value was written.
    settled: bool,
    /// Where the system heap's rows are, once something asked.
    entries: Option<entries::Entries>,
}

struct Shared {
    dir: String,
    options: Options,
    managed: bool,
    pool: Arc<BufferPool>,
    wal: Arc<Wal>,
    state: Mutex<State>,
    available: Condvar,
    checkpointer: Mutex<()>,
    /// The directory was initialized by this open.
    created: bool,
    prepared: Mutex<prepared::Registry>,
}

impl Shared {
    fn lock(&self) -> Result<MutexGuard<'_, State>, SqlError> {
        let s = self.state.lock().map_err(|_| offline())?;
        if s.failed {
            return Err(offline());
        }
        Ok(s)
    }

    fn sync_base(&self) -> Result<(), SqlError> {
        File::open(format!("{}/base", self.dir)).and_then(|f| f.sync_all()).map_err(io)
    }

    /// Remove a relation's file. Startup removes it again if a power loss
    /// brings it back, so nothing waits for the disk here.
    fn unlink(&self, rel: u32) -> Result<(), SqlError> {
        self.pool.discard_relation(rel)?;
        self.pool.files().drop_relation(rel)
    }

    fn snapshot(&self, s: &mut State) -> Result<(u64, Kind), SqlError> {
        let at = self.wal.end_lsn()?;
        self.pool.set_redo_lsn(at);
        s.horizon = at;
        for tree in s.trees.values() { tree.set_redo_lsn(at)?; }
        if s.active.is_none() {
            self.pool.flush_all()?;
            for &rel in s.heaps.keys() {
                self.pool.files().sync(rel)?;
            }
            s.base = at;
            s.dirty.clear();
        }
        for (key, end) in self.pool.dirty_pages() {
            s.dirty.entry(key).or_insert(end);
        }
        let dirty_pages = s.dirty.iter().map(|(&(r, n), &end)| (r, n, end)).collect();
        let active_xids = s.active.iter().copied().collect();
        Ok((at, Kind::Checkpoint { redo_lsn: s.base, dirty_pages, active_xids,
            next_xid: s.next_xid, next_rel: s.next_rel }))
    }

    fn checkpoint(&self, close: bool) -> Result<(), SqlError> {
        let _serial = self.checkpointer.lock().map_err(|_| offline())?;
        loop {
            let mut s = self.lock()?;
            if close && s.active.is_some() {
                return Err(SqlError::new("25001", "transaction still active".to_string()));
            }
            if s.replica { return Ok(()); }
            if close { sequence::settle(self, &mut s)?; }
            let (at, snapshot) = match self.snapshot(&mut s) {
                Ok(pair) => pair,
                Err(e) => {
                    s.failed = true;
                    return Err(e);
                }
            };
            // The WAL append compares the observed end. A concurrent edit
            // can win here, and can continue throughout checkpoint sync.
            drop(s);
            let result = if self.managed {
                wal::checkpoint(&self.wal, at, snapshot)
            } else {
                wal::checkpoint_and_prune(&self.wal, at, snapshot)
            };
            match result {
                Err(e) if e.code == "40001" => continue,
                Err(e) => return Err(e),
                Ok(end) => self.lock()?.checkpoint = end,
            }
            if close {
                let commit_time = self.wal.last_commit()?;
                Control { checkpoint_lsn: at, redo_lsn: at, clean_shutdown: true, commit_time }.write(&self.dir)?;
            }
            return Ok(());
        }
    }
}

/// Clones share a single cluster. Nested routines reuse the active Txn
/// and need the handle for replication status. Only the owner closes it.
#[derive(Clone)]
pub struct Store {
    inner: Arc<Shared>,
    /// Database of transactions begun through this handle.
    space: u32,
}

fn inventory(dir: &str, files: &DataFiles) -> Result<BTreeSet<u32>, SqlError> {
    let mut present = BTreeSet::new();
    for item in fs::read_dir(format!("{}/base", dir)).map_err(io)? {
        if let Ok(name) = item.map_err(io)?.file_name().into_string() {
            if let Ok(rel) = name.parse::<u32>() {
                if name == rel.to_string() && (rel == SYSTEM || rel >= FIRST_REL) {
                    files.open_relation(rel)?;
                    present.insert(rel);
                }
            }
        }
    }
    Ok(present)
}

impl Store {
    /// Acquire the cluster lock, replay history and finish every loser
    /// before making the writer or any heap available to clients.
    pub fn open(dir: &str, options: Options) -> Result<Store, SqlError> {
        Store::open_inner(dir, options, false, || Ok(None))
    }

    /// The server owns retention. Read its durable receive boundary only
    /// after acquiring the cluster lock, before recovery examines the tail.
    pub fn open_managed<F: FnOnce() -> Result<Option<u64>, SqlError>>(
        dir: &str, options: Options, frontier: F,
    ) -> Result<Store, SqlError> {
        Store::open_inner(dir, options, true, frontier)
    }

    fn open_inner<F: FnOnce() -> Result<Option<u64>, SqlError>>(
        dir: &str, options: Options, managed: bool, frontier: F,
    ) -> Result<Store, SqlError> {
        let start = Instant::now();
        // DataFiles creates base/ and a lock file. Check the cluster identity
        // before making any changes to a pre-existing, nonempty directory.
        if !dir.is_empty() {
            match fs::read_dir(dir) {
                Ok(mut entries) => {
                    if entries.next().transpose().map_err(io)?.is_some() && Control::read(dir)?.is_none() {
                        return Err(SqlError::new("22023", format!("{} is not a rattleDB cluster (missing krait.control)", dir)));
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(io(e)),
            }
        }
        let files = Arc::new(DataFiles::open(dir)?);
        let control = Control::read(dir)?;
        let received = frontier()?;
        if let Some(end) = received {
            if !control.map_or(false, |c| c.checkpoint_lsn < end) { return Err(corrupt()); }
            wal::discard_suffix(dir, options.segment_size, end)?;
        }
        let mut present = inventory(dir, &files)?;
        if !present.contains(&SYSTEM) {
            if control.is_some() || !present.is_empty() {
                return Err(corrupt());
            }
            files.create(SYSTEM)?;
            present.insert(SYSTEM);
        }
        let mut handler = recovery::Restart::new(&files, &mut present);
        handler.replica = received.is_some();
        let report = wal::recover_with_segment_size(dir, options.segment_size, &mut handler)?;
        handler.flush()?;
        if let Some(end) = received {
            if report.end_lsn != end || report.in_flight != 0 { return Err(corrupt()); }
        }
        let next_rel = report.next_rel.max(handler.next_rel);
        let inverses = handler.inverses;
        let wal = Arc::new(Wal::with_segment_size(dir, options.segment_size)?);
        let pool = Arc::new(BufferPool::new(files.clone(), options.frames, Arc::new(Barrier(wal.clone())))?);
        pool.set_redo_lsn(report.end_lsn);
        let (heaps, names) = registry(&pool, &mut present, next_rel)?;
        let state = State { trees: BTreeMap::new(), horizon: report.end_lsn, heaps, names, next_rel, next_xid: report.next_xid, active: None,
            replica: received.is_some(), failed: false, checkpoint: report.end_lsn, base: report.end_lsn, dirty: BTreeMap::new(), counters: BTreeMap::new(), settled: false, entries: None };
        let store = Store { inner: Arc::new(Shared {
            dir: dir.to_string(), options, managed, pool, wal, state: Mutex::new(state),
            available: Condvar::new(), checkpointer: Mutex::new(()), created: control.is_none(),
            prepared: Mutex::default(),
        }), space: DEFAULT_SPACE };
        store.inner.sync_base()?;
        // Never admit a new writer until every deferred pair has been installed
        // and a checkpoint has retired its replay record.
        let deferred = !inverses.is_empty();
        if deferred { index::restore(&store.inner, inverses)?; }
        if deferred || report.redone != 0 || report.replayed_clrs != 0 || report.in_flight != 0 || control.is_none() {
            store.checkpoint()?;
        } else if let Some(mut c) = control {
            // Always republish in the current format (version 3). Earlier
            // builds then refuse this directory instead of misreading it.
            c.clean_shutdown = false;
            c.commit_time = store.inner.wal.last_commit()?;
            c.write(dir)?;
        }
        eprintln!("store recovery analyzed={} redo={} undo={} clrs={} end={} us={}",
            report.analyzed, report.redone, report.undone, report.replayed_clrs,
            report.end_lsn, start.elapsed().as_micros());
        Ok(store)
    }

    /// Wait for exclusive access. Automatic checkpointing runs between batches.
    pub fn begin(&self) -> Result<Txn, SqlError> { self.begin_as(0) }

    /// Begin the physical writer under a transaction ID that a private
    /// write set was already given at its first write (0: allocate one).
    /// Installs stay serial, so WAL chains never interleave, but decision
    /// order then differs from ID order.
    pub fn begin_as(&self, early: u64) -> Result<Txn, SqlError> {
        let mut s = self.inner.lock()?;
        loop {
            if s.failed {
                return Err(offline());
            }
            if s.active.is_some() {
                s = self.inner.available.wait(s).map_err(|_| offline())?;
                continue;
            }
            let limit = self.inner.options.checkpoint_bytes;
            if !s.replica && limit != 0 && self.inner.wal.end_lsn()?.saturating_sub(s.checkpoint) >= limit {
                drop(s);
                self.checkpoint()?;
                s = self.inner.lock()?;
                continue;
            }
            let reuse = early != 0 && early < s.next_xid;
            let xid = if reuse { early } else { assign(&mut s)? };
            s.active = Some((xid, 0));
            let tx = Txn::new(self.inner.clone(), xid, self.space);
            // The ID stays visibly assigned (backend_xid) before any write.
            if reuse { tx.early.set(xid); }
            return Ok(tx);
        }
    }

    /// A handle whose transactions run in another database.
    pub fn in_space(&self, space: u32) -> Store {
        Store { inner: self.inner.clone(), space }
    }

    pub fn space(&self) -> u32 { self.space }

    /// Bytes of all relation files of a database, including pages
    /// awaiting a checkpoint. Readers may call it; it takes no writer.
    pub fn space_bytes(&self, space: u32) -> Result<i64, SqlError> {
        let s = self.inner.lock()?;
        let mut pages = 0i64;
        for (_, phys) in s.names.space(space) {
            pages = pages.saturating_add(i64::from(self.inner.pool.files().num_pages(phys)?));
        }
        Ok(pages.saturating_mul(8192))
    }

    /// Whether this open created the cluster directory.
    pub fn created(&self) -> bool { self.inner.created }

    /// Publish a fuzzy checkpoint, including any active undo chain.
    pub fn checkpoint(&self) -> Result<(), SqlError> {
        self.inner.checkpoint(false)
    }

    /// Quiesce first. Force data and WAL and publish a clean control file.
    pub fn close(self) -> Result<(), SqlError> {
        self.inner.checkpoint(true)
    }
}

/// The next transaction ID. A standby's physical writer (replay, local
/// bookkeeping) still draws them; only sessions are refused early IDs.
fn assign(s: &mut State) -> Result<u64, SqlError> {
    let xid = s.next_xid;
    s.next_xid = xid.checked_add(1).ok_or_else(|| SqlError::new("54000", "xid exhausted".to_string()))?;
    Ok(xid)
}

/// Reconstruct both relation membership and fresh heap handles from the
/// replayed system heap. Retire orphan files only at a decision boundary.
fn registry(pool: &Arc<BufferPool>, present: &mut BTreeSet<u32>, next_rel: u32)
    -> Result<(BTreeMap<u32, Arc<Heap>>, Names), SqlError> {
    let mut heaps = BTreeMap::new();
    let mut names = Names::default();
    let system = Arc::new(Heap::new(pool.clone(), SYSTEM));
    present.remove(&SYSTEM);
    system.scan(|_, row| {
        if let spaces::Entry::Relation { phys, space, logical } = spaces::entry(row)? {
            if phys < FIRST_REL || phys >= next_rel || logical < FIRST_REL || !present.remove(&phys) {
                return Err(corrupt());
            }
            names.insert(phys, space, logical)?;
            heaps.insert(phys, Arc::new(Heap::new(pool.clone(), phys)));
        }
        Ok(())
    })?;
    heaps.insert(SYSTEM, system);
    for &rel in present.iter() {
        pool.files().drop_relation(rel)?;
    }
    Ok((heaps, names))
}
