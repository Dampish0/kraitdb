//! Serializable Snapshot Isolation (Cahill/Ports/Fekete, PostgreSQL 17
//! style). Tracks SIREAD predicate locks and rw-antidependencies between
//! concurrent SERIALIZABLE transactions inside a single database.
//!
//! Only SERIALIZABLE transactions register an `Sxact`. Non-serializable
//! transactions neither acquire SIREAD locks nor trigger 40001 here.
//! All mutations and conflict checks run under one short mutex; there is
//! no blocking wait in SSI. Commits are ordered by the installer lease,
//! calling `stage_commit` before WAL publish and `finalize_commit` (or
//! `abort`) after it.
use crate::snapshot::{Csn, RowId};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use types::SqlError;

const MAX_TUPLES_PER_REL: usize = 64;
const MAX_RANGES_PER_INDEX: usize = 64;
const MAX_WRITE_TUPLES_PER_REL: usize = 256;
const MAX_WRITE_KEYS_PER_INDEX: usize = 256;
/// Transactions remembered per database, active and committed.
const MAX_TRACKED: usize = 10_000;

/// Order-preserving byte range matching `SnapshotGuard::range`.
#[derive(Clone, PartialEq, Eq)]
pub struct RangePred {
    pub low: Option<Vec<u8>>,
    pub lo_inc: bool,
    pub high: Option<Vec<u8>>,
    pub hi_inc: bool,
}

impl RangePred {
    pub fn matches(&self, key: &[u8]) -> bool {
        if let Some(a) = &self.low {
            if key < a.as_slice() || (!self.lo_inc && key.starts_with(a.as_slice())) {
                return false;
            }
        }
        if let Some(b) = &self.high {
            if key >= b.as_slice() && (!self.hi_inc || !key.starts_with(b.as_slice())) {
                return false;
            }
        }
        true
    }
}

/// Summary of rows and index keys written by a committing transaction.
#[derive(Default, Clone)]
pub struct WriteSet {
    /// Whole-database write (e.g. journal overflow): matches every predicate.
    pub all: bool,
    /// Newly inserted rows by relation OID (matches Relation locks only).
    pub inserts: BTreeSet<u32>,
    /// Updated or deleted existing tuples `(rel, gen, slot)`.
    pub tuples: BTreeMap<u32, BTreeSet<(u64, u64)>>,
    /// Relations promoted past `MAX_WRITE_TUPLES_PER_REL`.
    pub rel_all: BTreeSet<u32>,
    /// Inserted or deleted index keys by index OID.
    pub keys: BTreeMap<u32, Vec<Vec<u8>>>,
    /// Indexes promoted past `MAX_WRITE_KEYS_PER_INDEX`.
    pub index_all: BTreeSet<u32>,
}

impl WriteSet {
    pub fn everything() -> WriteSet {
        WriteSet { all: true, ..WriteSet::default() }
    }

    pub fn is_empty(&self) -> bool {
        !self.all
            && self.inserts.is_empty()
            && self.tuples.is_empty()
            && self.rel_all.is_empty()
            && self.keys.is_empty()
            && self.index_all.is_empty()
    }

    pub fn record_insert(&mut self, rel: u32) {
        if !self.all && !self.rel_all.contains(&rel) {
            self.inserts.insert(rel);
        }
    }

    pub fn record_tuple(&mut self, rel: u32, id: RowId) {
        if self.all || self.rel_all.contains(&rel) {
            return;
        }
        let set = self.tuples.entry(rel).or_default();
        if set.len() >= MAX_WRITE_TUPLES_PER_REL {
            self.tuples.remove(&rel);
            self.inserts.remove(&rel);
            self.rel_all.insert(rel);
        } else {
            set.insert((id.generation, id.slot));
        }
    }

    pub fn record_rel_all(&mut self, rel: u32) {
        if self.all {
            return;
        }
        self.tuples.remove(&rel);
        self.inserts.remove(&rel);
        self.rel_all.insert(rel);
    }

    pub fn record_key(&mut self, index: u32, key: Vec<u8>) {
        if self.all || self.index_all.contains(&index) {
            return;
        }
        let list = self.keys.entry(index).or_default();
        if list.len() >= MAX_WRITE_KEYS_PER_INDEX {
            self.keys.remove(&index);
            self.index_all.insert(index);
        } else {
            list.push(key);
        }
    }

    pub fn record_index_all(&mut self, index: u32) {
        if self.all {
            return;
        }
        self.keys.remove(&index);
        self.index_all.insert(index);
    }

    fn merge(&mut self, other: &WriteSet) {
        if other.all { *self = WriteSet::everything(); }
        for &rel in &other.rel_all { self.record_rel_all(rel); }
        for &rel in &other.inserts { self.record_insert(rel); }
        for (&rel, set) in &other.tuples {
            for &(generation, slot) in set { self.record_tuple(rel, RowId { incarnation: 0, generation, slot }); }
        }
        for &index in &other.index_all { self.record_index_all(index); }
        for (&index, keys) in &other.keys {
            for key in keys { self.record_key(index, key.clone()); }
        }
    }

    fn matches_rel(&self, rel: u32) -> bool {
        self.all
            || self.rel_all.contains(&rel)
            || self.inserts.contains(&rel)
            || self.tuples.get(&rel).map_or(false, |s| !s.is_empty())
    }

    fn matches_tuple(&self, rel: u32, tuple: (u64, u64)) -> bool {
        self.all
            || self.rel_all.contains(&rel)
            || self.tuples.get(&rel).map_or(false, |s| s.contains(&tuple))
    }

    fn matches_index_all(&self, index: u32) -> bool {
        self.all
            || self.index_all.contains(&index)
            || self.keys.get(&index).map_or(false, |v| !v.is_empty())
    }

    fn matches_range(&self, index: u32, pred: &RangePred) -> bool {
        self.all
            || self.index_all.contains(&index)
            || self.keys.get(&index).map_or(false, |v| v.iter().any(|k| pred.matches(k)))
    }
}

/// Predicate lock rows reported to `pg_locks`.
pub struct LockReport {
    pub pid: u32,
    pub rel: u32,
    pub slot: Option<u64>,
}

struct Sxact {
    id: u64,
    pid: u32,
    snapshot_csn: Csn,
    /// Writes nothing: declared so, or committed without a write.
    read_only: bool,
    /// Past the last check that can fail it. Without a `commit_csn` it is
    /// pending: its WAL flush is under way, and the installer lease
    /// allows only one such transaction.
    committed: bool,
    commit_csn: Option<Csn>,
    /// Must fail at its next read, write or commit.
    doomed: bool,
    /// The earliest commit that this transaction had an edge to when it
    /// committed itself. It outlives that peer's own record.
    earliest_out: Option<Csn>,
    in_conflicts: BTreeSet<u64>,
    out_conflicts: BTreeSet<u64>,
    relations: BTreeSet<u32>,
    tuples: BTreeMap<u32, BTreeSet<(u64, u64)>>,
    index_all: BTreeSet<u32>,
    ranges: BTreeMap<u32, Vec<RangePred>>,
    writes: WriteSet,
}

impl Sxact {
    /// Its place in commit order. A pending commit follows every finished one.
    fn order(&self) -> Csn { self.commit_csn.unwrap_or(Csn::MAX) }

    fn has_any_read(&self) -> bool {
        !self.relations.is_empty()
            || !self.tuples.is_empty()
            || !self.index_all.is_empty()
            || !self.ranges.is_empty()
    }

    fn matches_writes(&self, w: &WriteSet) -> bool {
        if w.is_empty() {
            return false;
        }
        if w.all && self.has_any_read() {
            return true;
        }
        if self.relations.iter().any(|&r| w.matches_rel(r)) {
            return true;
        }
        if self.tuples.iter().any(|(&r, set)| set.iter().any(|&t| w.matches_tuple(r, t))) {
            return true;
        }
        if self.index_all.iter().any(|&i| w.matches_index_all(i)) {
            return true;
        }
        self.ranges.iter().any(|(&i, list)| list.iter().any(|p| w.matches_range(i, p)))
    }
}

fn concurrent(a: &Sxact, b: &Sxact) -> bool {
    a.id != b.id
        && a.commit_csn.map_or(true, |c| c > b.snapshot_csn)
        && b.commit_csn.map_or(true, |c| c > a.snapshot_csn)
}

/// Why a transaction failed, as in PostgreSQL's DETAIL.
#[derive(Clone, Copy)]
enum Reason { Write, Read, DoomedRead, DoomedWrite, DoomedCommit }

#[derive(Default)]
struct State {
    next_id: u64,
    /// Aborted transactions leave at once, so an ID that is absent never commits.
    txns: BTreeMap<u64, Sxact>,
}

impl State {
    fn earliest_out(&self, t: &Sxact) -> Option<Csn> {
        t.out_conflicts.iter()
            .filter_map(|id| self.txns.get(id).filter(|o| o.committed).map(|o| o.order()))
            .chain(t.earliest_out)
            .min()
    }

    /// Whether `reader --rw--> pivot --rw--> T3` can be an anomaly: only if
    /// T3 commits first of the three and, for a reader that writes nothing,
    /// before the reader's snapshot (Ports and Grittner, VLDB 2012).
    fn dangerous(&self, reader: &Sxact, pivot: &Sxact) -> bool {
        self.earliest_out(pivot).map_or(false, |first| {
            (!pivot.committed || first <= pivot.order())
                && (!reader.committed || first <= reader.order())
                && (!reader.read_only || first <= reader.snapshot_csn)
        })
    }

    /// Record `reader --rw--> writer`, found by `me`, which is one of them.
    /// Fails if `me` has to abort; a pivot that can still abort is doomed.
    fn record_rw(&mut self, me: u64, reader: u64, writer: u64) -> Result<(), SqlError> {
        let related = match (self.txns.get(&reader), self.txns.get(&writer)) {
            (Some(r), Some(w)) => concurrent(r, w),
            _ => false,
        };
        if !related { return Ok(()); }
        if let Some(r) = self.txns.get_mut(&reader) { r.out_conflicts.insert(writer); }
        if let Some(w) = self.txns.get_mut(&writer) { w.in_conflicts.insert(reader); }
        let (Some(r), Some(w)) = (self.txns.get(&reader), self.txns.get(&writer)) else { return Ok(()); };
        let writer_pivots = self.dangerous(r, w);
        let reader_pivots = r.in_conflicts.iter().filter_map(|id| self.txns.get(id))
            .any(|t1| !t1.doomed && self.dangerous(t1, r));
        let writer_active = !w.committed;
        if me == writer {
            // A committed reader that pivots was checked when it committed.
            return if writer_pivots { Err(self.fail(me, Reason::Write)) } else { Ok(()) };
        }
        if reader_pivots || (writer_pivots && !writer_active) {
            return Err(self.fail(me, Reason::Read));
        }
        if writer_pivots {
            if let Some(w) = self.txns.get_mut(&writer) { w.doomed = true; }
        }
        Ok(())
    }

    /// Check a new predicate of `me` against what the others wrote so far.
    fn check_read<F>(&mut self, me: u64, matches: F) -> Result<(), SqlError>
    where F: Fn(&WriteSet) -> bool {
        let writers: Vec<u64> = self.txns.values()
            .filter(|w| w.id != me && matches(&w.writes)).map(|w| w.id).collect();
        for w in writers { self.record_rw(me, me, w)?; }
        Ok(())
    }

    /// Check writes of `me` against what the others read.
    fn check_readers(&mut self, me: u64, writes: &WriteSet) -> Result<(), SqlError> {
        let readers: Vec<u64> = self.txns.values()
            .filter(|r| r.id != me && r.matches_writes(writes)).map(|r| r.id).collect();
        for r in readers { self.record_rw(me, r, me)?; }
        Ok(())
    }

    /// The transaction if it can go on. One that is unknown was aborted
    /// here, so it fails instead of continuing without protection.
    fn active(&mut self, id: u64, doomed: Reason) -> Result<&mut Sxact, SqlError> {
        if self.txns.get(&id).map_or(true, |t| t.doomed && !t.committed) {
            return Err(self.fail(id, doomed));
        }
        self.txns.get_mut(&id).ok_or_else(|| conflict(doomed))
    }

    fn fail(&mut self, id: u64, why: Reason) -> SqlError {
        self.remove(id);
        conflict(why)
    }

    fn remove(&mut self, id: u64) {
        if self.txns.remove(&id).is_some() {
            self.forget(&BTreeSet::from([id]));
            self.gc();
        }
    }

    fn forget(&mut self, gone: &BTreeSet<u64>) {
        for t in self.txns.values_mut() {
            for id in gone {
                t.in_conflicts.remove(id);
                t.out_conflicts.remove(id);
            }
        }
    }

    /// Drop the committed transactions that no unfinished one overlaps. A
    /// pending one is unfinished: its peers still decide what it was.
    fn gc(&mut self) {
        let oldest = self.txns.values().filter(|t| t.commit_csn.is_none()).map(|t| t.snapshot_csn).min();
        let gone: BTreeSet<u64> = self.txns.values()
            .filter(|t| t.commit_csn.map_or(false, |c| oldest.map_or(true, |o| c <= o)))
            .map(|t| t.id).collect();
        if gone.is_empty() { return; }
        for id in &gone { self.txns.remove(id); }
        self.forget(&gone);
    }

    /// One forgotten session must not make the server remember every later
    /// commit: past the limit, the transaction with the oldest snapshot fails.
    fn bound(&mut self, limit: usize) {
        while self.txns.len() > limit {
            let oldest = self.txns.values().filter(|t| !t.committed)
                .min_by_key(|t| (t.snapshot_csn, t.id)).map(|t| t.id);
            let Some(id) = oldest else { return; };
            self.remove(id);
        }
    }
}

fn conflict(why: Reason) -> SqlError {
    SqlError::new("40001", "could not serialize access due to read/write dependencies among transactions".to_string())
        .with_detail(match why {
            Reason::Write => "Reason code: Canceled on identification as a pivot, during write.",
            Reason::Read => "Reason code: Canceled on conflict out to old pivot.",
            Reason::DoomedRead => "Reason code: Canceled on identification as a pivot, during conflict out checking.",
            Reason::DoomedWrite => "Reason code: Canceled on identification as a pivot, during conflict in checking.",
            Reason::DoomedCommit => "Reason code: Canceled on identification as a pivot, during commit attempt.",
        }.to_string())
        .with_hint("The transaction might succeed if retried.".to_string())
}

/// The error of a transaction that already failed, at any later step.
pub fn rw_conflict() -> SqlError { conflict(Reason::DoomedCommit) }

#[derive(Default)]
pub struct Manager {
    state: Mutex<State>,
}

impl Manager {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Register a SERIALIZABLE transaction that reads the snapshot at `csn`.
    /// The caller holds the lock under which commits publish their CSN, so
    /// that no commit is both missing from the snapshot and forgotten here.
    pub fn begin(&self, pid: u32, snapshot_csn: Csn, read_only: bool) -> u64 {
        let mut s = self.lock();
        s.next_id = s.next_id.wrapping_add(1).max(1);
        let id = s.next_id;
        s.txns.insert(id, Sxact {
            id, pid, snapshot_csn, read_only,
            committed: false, commit_csn: None, doomed: false, earliest_out: None,
            in_conflicts: BTreeSet::new(), out_conflicts: BTreeSet::new(),
            relations: BTreeSet::new(), tuples: BTreeMap::new(),
            index_all: BTreeSet::new(), ranges: BTreeMap::new(),
            writes: WriteSet::default(),
        });
        id
    }

    pub fn read_relation(&self, id: u64, rel: u32) -> Result<(), SqlError> {
        let mut s = self.lock();
        let tx = s.active(id, Reason::DoomedRead)?;
        if tx.committed || !tx.relations.insert(rel) { return Ok(()); }
        tx.tuples.remove(&rel);
        s.check_read(id, |w| w.matches_rel(rel))
    }

    pub fn read_tuple(&self, id: u64, rel: u32, row: RowId) -> Result<(), SqlError> {
        let tuple = (row.generation, row.slot);
        let mut s = self.lock();
        let tx = s.active(id, Reason::DoomedRead)?;
        if tx.committed || tx.relations.contains(&rel) { return Ok(()); }
        let set = tx.tuples.entry(rel).or_default();
        if set.contains(&tuple) { return Ok(()); }
        if set.len() < MAX_TUPLES_PER_REL {
            set.insert(tuple);
            return s.check_read(id, |w| w.matches_tuple(rel, tuple));
        }
        tx.tuples.remove(&rel);
        tx.relations.insert(rel);
        s.check_read(id, |w| w.matches_rel(rel))
    }

    pub fn read_range(&self, id: u64, index: u32, pred: RangePred) -> Result<(), SqlError> {
        let mut s = self.lock();
        let tx = s.active(id, Reason::DoomedRead)?;
        if tx.committed || tx.index_all.contains(&index) { return Ok(()); }
        let list = tx.ranges.entry(index).or_default();
        if list.contains(&pred) { return Ok(()); }
        if (pred.low.is_some() || pred.high.is_some()) && list.len() < MAX_RANGES_PER_INDEX {
            list.push(pred.clone());
            return s.check_read(id, |w| w.matches_range(index, &pred));
        }
        tx.ranges.remove(&index);
        tx.index_all.insert(index);
        s.check_read(id, |w| w.matches_index_all(index))
    }

    /// Check a write as it happens. Later readers see it too, even though
    /// a savepoint may still undo it, as in PostgreSQL.
    pub fn check_write(&self, id: u64, writes: &WriteSet) -> Result<(), SqlError> {
        let mut s = self.lock();
        let tx = s.active(id, Reason::DoomedWrite)?;
        if tx.committed || writes.is_empty() { return Ok(()); }
        tx.writes.merge(writes);
        s.check_readers(id, writes)
    }

    /// The last check that can fail a commit, before its WAL. The caller
    /// holds the installer lease. `writes` are those that survived, and
    /// replace what `check_write` collected. Each active pivot that this
    /// commit turns into a dangerous structure is doomed.
    pub fn stage_commit(&self, id: u64, writes: WriteSet) -> Result<(), SqlError> {
        let mut s = self.lock();
        s.active(id, Reason::DoomedCommit)?;
        if !writes.is_empty() { s.check_readers(id, &writes)?; }
        let Some(me) = s.txns.get(&id) else { return Err(rw_conflict()); };
        let earliest_out = s.earliest_out(me);
        let pivots: Vec<u64> = me.in_conflicts.iter().filter_map(|p| s.txns.get(p))
            .filter(|p| !p.committed && p.in_conflicts.iter().any(|t1| *t1 == id
                || s.txns.get(t1).map_or(false, |t| !t.committed && !t.read_only && !t.doomed)))
            .map(|p| p.id).collect();
        for p in pivots {
            if let Some(p) = s.txns.get_mut(&p) { p.doomed = true; }
        }
        if let Some(tx) = s.txns.get_mut(&id) {
            tx.committed = true;
            tx.read_only |= writes.is_empty();
            tx.earliest_out = earliest_out;
            tx.writes = writes;
        }
        Ok(())
    }

    /// The staged transaction is durable at `csn`. The caller publishes
    /// that CSN under the same lock that `begin` is called with.
    pub fn finalize_commit(&self, id: u64, csn: Csn) {
        let mut s = self.lock();
        if let Some(tx) = s.txns.get_mut(&id) { tx.commit_csn = Some(csn); }
        s.gc();
        s.bound(MAX_TRACKED);
    }

    /// Commit a transaction that wrote nothing. It needs no lease and never
    /// becomes pending, so the writer that holds the lease stays the only one.
    pub fn commit_read_only(&self, id: u64, csn: Csn) -> Result<(), SqlError> {
        let mut s = self.lock();
        let tx = s.active(id, Reason::DoomedCommit)?;
        tx.committed = true;
        tx.read_only = true;
        tx.commit_csn = Some(csn);
        tx.writes = WriteSet::default();
        s.gc();
        s.bound(MAX_TRACKED);
        Ok(())
    }

    /// Release an aborted transaction. One that committed is left alone.
    pub fn abort(&self, id: u64) {
        let mut s = self.lock();
        if s.txns.get(&id).map_or(false, |t| t.commit_csn.is_none()) { s.remove(id); }
    }

    /// The SIReadLock rows of `pg_locks`.
    pub fn report(&self) -> Vec<LockReport> {
        let s = self.lock();
        let mut out = Vec::new();
        for tx in s.txns.values() {
            for &rel in tx.relations.iter().chain(&tx.index_all).chain(tx.ranges.keys()) {
                out.push(LockReport { pid: tx.pid, rel, slot: None });
            }
            for (&rel, set) in &tx.tuples {
                out.extend(set.iter().map(|&(_, slot)| LockReport { pid: tx.pid, rel, slot: Some(slot) }));
            }
        }
        out
    }

    #[cfg(test)]
    fn tracked(&self) -> usize { self.lock().txns.len() }
}

/// Handle carried by `store::Txn` to record SIREAD locks on reads.
#[derive(Clone)]
pub struct Session {
    pub manager: Arc<Manager>,
    pub id: u64,
    /// Sticky once this transaction hits 40001, so a savepoint rollback
    /// cannot silently continue without SSI after `Sxact` was aborted.
    pub poisoned: Arc<AtomicBool>,
}

impl Session {
    pub fn new(manager: Arc<Manager>, id: u64) -> Session {
        Session { manager, id, poisoned: Arc::new(AtomicBool::new(false)) }
    }
    fn guard(&self, r: Result<(), SqlError>) -> Result<(), SqlError> {
        if r.is_err() {
            self.poisoned.store(true, Ordering::Relaxed);
        }
        r
    }
    pub fn read_relation(&self, rel: u32) -> Result<(), SqlError> {
        if self.poisoned.load(Ordering::Relaxed) { return Err(conflict(Reason::DoomedRead)); }
        self.guard(self.manager.read_relation(self.id, rel))
    }
    pub fn read_tuple(&self, rel: u32, row_id: RowId) -> Result<(), SqlError> {
        if self.poisoned.load(Ordering::Relaxed) { return Err(conflict(Reason::DoomedRead)); }
        self.guard(self.manager.read_tuple(self.id, rel, row_id))
    }
    pub fn read_range(&self, index: u32, pred: RangePred) -> Result<(), SqlError> {
        if self.poisoned.load(Ordering::Relaxed) { return Err(conflict(Reason::DoomedRead)); }
        self.guard(self.manager.read_range(self.id, index, pred))
    }
    pub fn check_write(&self, writes: &WriteSet) -> Result<(), SqlError> {
        if self.poisoned.load(Ordering::Relaxed) { return Err(conflict(Reason::DoomedWrite)); }
        self.guard(self.manager.check_write(self.id, writes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rid(rel: u32, slot: u64) -> RowId {
        RowId { incarnation: rel, generation: 1, slot }
    }

    fn ws_tuple(rel: u32, slot: u64) -> WriteSet {
        let mut w = WriteSet::default();
        w.record_tuple(rel, rid(rel, slot));
        w
    }

    #[test]
    fn write_skew_aborts_second() {
        let m = Manager::default();
        let t1 = m.begin(1, 1, false);
        let t2 = m.begin(2, 1, false);
        let _ = m.read_tuple(t1, 10, rid(10, 1));
        let _ = m.read_tuple(t2, 10, rid(10, 2));
        assert!(m.stage_commit(t1, ws_tuple(10, 2)).is_ok());
        m.finalize_commit(t1, 2);
        let err = m.stage_commit(t2, ws_tuple(10, 1));
        assert!(err.err().map_or(false, |e| e.code == "40001"));
        assert!(m.tracked() == 0);
    }

    #[test]
    fn write_skew_read_after_first_commits() {
        let m = Manager::default();
        let t1 = m.begin(1, 1, false);
        let t2 = m.begin(2, 1, false);
        let _ = m.read_tuple(t2, 10, rid(10, 2));
        assert!(m.stage_commit(t2, ws_tuple(10, 1)).is_ok());
        m.finalize_commit(t2, 2);
        // t1 reads row 1 (from snapshot 1) AFTER t2 committed its write to row 1.
        assert!(m.read_tuple(t1, 10, rid(10, 1)).is_ok());
        let err = m.check_write(t1, &ws_tuple(10, 2));
        assert!(err.err().map_or(false, |e| e.code == "40001"));
        assert!(m.tracked() == 0);
    }

    #[test]
    fn read_only_anomaly_aborts_reader_after_pivot_commits() {
        let m = Manager::default();
        // t2 (update) and t1 (batch) start at csn 1.
        let t1 = m.begin(1, 1, false);
        let t2 = m.begin(2, 1, false);
        assert!(m.read_tuple(t1, 10, rid(10, 1)).is_ok()); // x
        assert!(m.read_tuple(t2, 10, rid(10, 1)).is_ok()); // x
        // t2 updates x and commits at csn 2.
        assert!(m.stage_commit(t2, ws_tuple(10, 1)).is_ok());
        m.finalize_commit(t2, 2);
        // t3 (read-only) starts at csn 2 (sees t2's x, NOT t1's y).
        let t3 = m.begin(3, 2, false);
        // t1 updates y and commits at csn 3 (before t3 reads y).
        assert!(m.stage_commit(t1, ws_tuple(10, 2)).is_ok());
        m.finalize_commit(t1, 3);
        // t3 reads y (old version from csn 2) -> rw-edge t3 -> t1 -> t2 (committed first!).
        let err = m.read_tuple(t3, 10, rid(10, 2));
        assert!(err.err().map_or(false, |e| e.code == "40001"));
        assert!(m.tracked() == 0);
    }

    #[test]
    fn read_only_anomaly_survives_gc_of_t2() {
        let m = Manager::default();
        let t1 = m.begin(1, 1, false);
        let t2 = m.begin(2, 1, false);
        assert!(m.read_tuple(t1, 10, rid(10, 1)).is_ok());
        assert!(m.stage_commit(t2, ws_tuple(10, 1)).is_ok());
        m.finalize_commit(t2, 2);
        // t3 starts at csn 2 (before t1 commits at csn 3), so the oldest snapshot is 2.
        let t3 = m.begin(3, 2, false);
        // t1 writes y and commits at csn 3, keeping t2 as its earliest_out.
        // GC drops t2 (committed at 2) while keeping t1 (3 > 2) and t3.
        assert!(m.stage_commit(t1, ws_tuple(10, 2)).is_ok());
        m.finalize_commit(t1, 3);
        assert!(m.tracked() == 2);
        // Even though t2 was already GC'd, t1.earliest_out survives.
        let err = m.read_tuple(t3, 10, rid(10, 2));
        assert!(err.err().map_or(false, |e| e.code == "40001"));
        assert!(m.tracked() == 0);
    }

    #[test]
    fn disjoint_tuples_and_ranges_commit_together() {
        let m = Manager::default();
        let t1 = m.begin(1, 1, false);
        let t2 = m.begin(2, 1, false);
        assert!(m.read_tuple(t1, 10, rid(10, 1)).is_ok());
        assert!(m.read_range(t1, 20, RangePred { low: Some(vec![1]), lo_inc: true, high: Some(vec![1]), hi_inc: true }).is_ok());
        assert!(m.read_tuple(t2, 10, rid(10, 2)).is_ok());
        assert!(m.read_range(t2, 20, RangePred { low: Some(vec![2]), lo_inc: true, high: Some(vec![2]), hi_inc: true }).is_ok());
        let mut w1 = ws_tuple(10, 1);
        w1.record_key(20, vec![1]);
        let mut w2 = ws_tuple(10, 2);
        w2.record_key(20, vec![2]);
        assert!(m.stage_commit(t1, w1).is_ok());
        m.finalize_commit(t1, 2);
        assert!(m.stage_commit(t2, w2).is_ok());
        m.finalize_commit(t2, 3);
        assert!(m.tracked() == 0);
    }

    #[test]
    fn phantom_range_write_skew_aborts() {
        let m = Manager::default();
        let t1 = m.begin(1, 1, false);
        let t2 = m.begin(2, 1, false);
        let pred = RangePred { low: Some(vec![10]), lo_inc: true, high: Some(vec![20]), hi_inc: true };
        assert!(m.read_range(t1, 20, pred.clone()).is_ok());
        assert!(m.read_range(t2, 20, pred).is_ok());
        let mut w1 = WriteSet::default();
        w1.record_insert(10);
        w1.record_key(20, vec![12]);
        let mut w2 = WriteSet::default();
        w2.record_insert(10);
        w2.record_key(20, vec![18]);
        assert!(m.stage_commit(t1, w1).is_ok());
        m.finalize_commit(t1, 2);
        let err = m.stage_commit(t2, w2);
        assert!(err.err().map_or(false, |e| e.code == "40001"));
        assert!(m.tracked() == 0);
    }

    #[test]
    fn abort_clears_conflicts_so_peer_commits() {
        let m = Manager::default();
        let t1 = m.begin(1, 1, false);
        let t2 = m.begin(2, 1, false);
        assert!(m.read_tuple(t1, 10, rid(10, 1)).is_ok());
        assert!(m.read_tuple(t2, 10, rid(10, 2)).is_ok());
        m.abort(t1);
        assert!(m.stage_commit(t2, ws_tuple(10, 1)).is_ok());
        m.finalize_commit(t2, 2);
        assert!(m.tracked() == 0);
    }

    #[test]
    fn tuple_and_write_promotion_remain_sound() {
        let m = Manager::default();
        let t1 = m.begin(1, 1, false);
        let t2 = m.begin(2, 1, false);
        for s in 1..=(MAX_TUPLES_PER_REL as u64 + 5) {
            assert!(m.read_tuple(t1, 10, rid(10, s)).is_ok());
        }
        assert!(m.read_tuple(t2, 10, rid(10, 999)).is_ok());
        let mut w1 = WriteSet::default();
        for s in 1..=(MAX_WRITE_TUPLES_PER_REL as u64 + 5) {
            w1.record_tuple(10, rid(10, s));
        }
        assert!(m.stage_commit(t1, w1).is_ok());
        m.finalize_commit(t1, 2);
        // t2 wrote tuple 500 (not in t1's explicit set, caught by promotion)
        let err = m.stage_commit(t2, ws_tuple(10, 500));
        assert!(err.err().map_or(false, |e| e.code == "40001"));
        assert!(m.tracked() == 0);
    }

    #[test]
    fn report_and_cleanup() {
        let m = Manager::default();
        let t1 = m.begin(42, 1, false);
        assert!(m.read_tuple(t1, 10, rid(10, 7)).is_ok());
        assert!(m.read_relation(t1, 11).is_ok());
        let rep = m.report();
        assert!(rep.len() == 2);
        m.abort(t1);
        assert!(m.report().is_empty());
    }

    #[test]
    fn session_poisoned_stays_40001_after_abort() {
        let m = Arc::new(Manager::default());
        let t1 = m.begin(1, 1, false);
        let t2 = m.begin(2, 1, false);
        let s1 = Session::new(m.clone(), t1);
        let s2 = Session::new(m.clone(), t2);
        assert!(s1.read_tuple(10, rid(10, 1)).is_ok());
        assert!(s2.read_tuple(10, rid(10, 2)).is_ok());
        assert!(m.stage_commit(t2, ws_tuple(10, 1)).is_ok());
        m.finalize_commit(t2, 2);
        assert!(s1.check_write(&ws_tuple(10, 2)).err().map_or(false, |e| e.code == "40001"));
        assert!(s1.poisoned.load(Ordering::Relaxed));
        // Subsequent read or write cannot silently bypass SSI.
        assert!(s1.read_tuple(10, rid(10, 3)).err().map_or(false, |e| e.code == "40001"));
        assert!(s1.check_write(&ws_tuple(10, 3)).err().map_or(false, |e| e.code == "40001"));
        assert!(m.tracked() == 0);
    }

    #[test]
    fn commit_read_only_preserves_pending_invariant_and_catches_doomed() {
        let m = Manager::default();
        // t1 (pivot) and t2 (first writer) start at csn 1.
        let t1 = m.begin(1, 1, false);
        let t2 = m.begin(2, 1, false);
        assert!(m.read_tuple(t1, 10, rid(10, 1)).is_ok());
        assert!(m.stage_commit(t2, ws_tuple(10, 1)).is_ok());
        m.finalize_commit(t2, 2);
        // r1 (read-only) starts at csn 2, reads tuple 2, and commits while t1 is active.
        let r1 = m.begin(3, 2, false);
        assert!(m.read_tuple(r1, 10, rid(10, 2)).is_ok());
        assert!(m.commit_read_only(r1, 2).is_ok());
        // r1 stays retained until t1 (snapshot 1 < 2) finishes, so t1's write catches the anomaly.
        let err = m.stage_commit(t1, ws_tuple(10, 2));
        assert!(err.err().map_or(false, |e| e.code == "40001"));
        assert!(m.tracked() == 0);
    }

    #[test]
    fn commit_read_only_concurrent_with_pending_writer() {
        let m = Manager::default();
        let w = m.begin(1, 1, false);
        let r = m.begin(2, 1, false);
        assert!(m.read_tuple(r, 10, rid(10, 1)).is_ok());
        // Writer enters pending while read-only commits on disjoint tuple.
        assert!(m.stage_commit(w, ws_tuple(10, 2)).is_ok());
        assert!(m.commit_read_only(r, 1).is_ok());
        m.finalize_commit(w, 2);
        assert!(m.tracked() == 0);
    }

    fn refused(r: Result<(), SqlError>) -> bool { r.err().map_or(false, |e| e.code == "40001") }

    /// t1 --rw--> pivot --rw--> t3, where t3 is still flushing its WAL
    /// when an unrelated reader ends. The pivot must not commit.
    #[test]
    fn a_pending_commit_is_not_forgotten() {
        let m = Manager::default();
        let pivot = m.begin(1, 1, false);
        let t3 = m.begin(2, 1, false);
        assert!(m.read_tuple(pivot, 10, rid(10, 1)).is_ok());
        assert!(m.stage_commit(t3, ws_tuple(10, 1)).is_ok());
        let other = m.begin(3, 1, false);
        assert!(m.commit_read_only(other, 1).is_ok());
        m.finalize_commit(t3, 2);
        let t1 = m.begin(4, 2, false);
        assert!(m.read_tuple(t1, 10, rid(10, 2)).is_ok());
        assert!(refused(m.stage_commit(pivot, ws_tuple(10, 2))));
    }

    /// A transaction that was aborted here cannot go on unprotected.
    #[test]
    fn an_unknown_transaction_fails_closed() {
        let m = Manager::default();
        let t = m.begin(1, 1, false);
        m.abort(t);
        assert!(refused(m.read_relation(t, 10)));
        assert!(refused(m.read_tuple(t, 10, rid(10, 1))));
        assert!(refused(m.check_write(t, &ws_tuple(10, 1))));
        assert!(refused(m.stage_commit(t, ws_tuple(10, 1))));
        assert!(refused(m.commit_read_only(t, 1)));
    }

    /// t1 --rw--> pivot --rw--> t3, but t1 committed first: serial order t1, pivot, t3.
    #[test]
    fn a_reader_that_commits_first_is_safe() {
        let m = Manager::default();
        let t1 = m.begin(1, 1, false);
        let pivot = m.begin(2, 1, false);
        let t3 = m.begin(3, 1, false);
        assert!(m.read_tuple(t1, 10, rid(10, 1)).is_ok());
        assert!(m.read_tuple(pivot, 10, rid(10, 2)).is_ok());
        assert!(m.stage_commit(t1, ws_tuple(10, 9)).is_ok());
        m.finalize_commit(t1, 2);
        assert!(m.check_write(pivot, &ws_tuple(10, 1)).is_ok());
        assert!(m.stage_commit(t3, ws_tuple(10, 2)).is_ok());
        m.finalize_commit(t3, 3);
        assert!(m.stage_commit(pivot, ws_tuple(10, 1)).is_ok());
        m.finalize_commit(pivot, 4);
        assert!(m.tracked() == 0);
    }

    /// A READ ONLY reader is safe unless t3 committed before its snapshot.
    #[test]
    fn a_read_only_reader_needs_an_older_commit() {
        for read_only in [true, false] {
            let m = Manager::default();
            let reader = m.begin(1, 1, read_only);
            let pivot = m.begin(2, 1, false);
            let t3 = m.begin(3, 1, false);
            assert!(m.read_tuple(pivot, 10, rid(10, 2)).is_ok());
            assert!(m.stage_commit(t3, ws_tuple(10, 2)).is_ok());
            m.finalize_commit(t3, 2);
            assert!(m.read_tuple(reader, 10, rid(10, 1)).is_ok());
            assert!(refused(m.stage_commit(pivot, ws_tuple(10, 1))) != read_only);
        }
    }

    /// Both edges exist before anybody commits, so the first commit dooms the pivot.
    #[test]
    fn the_first_commit_dooms_an_active_pivot() {
        let m = Manager::default();
        let t1 = m.begin(1, 1, false);
        let pivot = m.begin(2, 1, false);
        let t3 = m.begin(3, 1, false);
        assert!(m.read_tuple(t1, 10, rid(10, 1)).is_ok());
        assert!(m.read_tuple(pivot, 10, rid(10, 2)).is_ok());
        assert!(m.check_write(pivot, &ws_tuple(10, 1)).is_ok());
        assert!(m.check_write(t3, &ws_tuple(10, 2)).is_ok());
        assert!(m.stage_commit(t3, ws_tuple(10, 2)).is_ok());
        m.finalize_commit(t3, 2);
        assert!(refused(m.commit_read_only(pivot, 2)));
        assert!(m.commit_read_only(t1, 2).is_ok());
    }

    /// An idle transaction keeps later commits tracked only up to the limit.
    #[test]
    fn the_oldest_transaction_yields_to_the_limit() {
        let m = Manager::default();
        let idle = m.begin(1, 1, false);
        for csn in 1..5u64 {
            let t = m.begin(2, csn, false);
            assert!(m.stage_commit(t, ws_tuple(10, csn)).is_ok());
            m.finalize_commit(t, csn.wrapping_add(1));
        }
        assert!(m.tracked() == 5);
        m.lock().bound(4);
        assert!(m.tracked() == 0);
        assert!(refused(m.read_relation(idle, 10)));
    }
}
