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
    commit_csn: Option<Csn>,
    pending: bool,
    committed: bool,
    aborted: bool,
    doomed: bool,
    /// Set at finalize_commit when this txn had an out-conflict to a
    /// transaction committed strictly before it. Survives GC of that peer.
    out_to_committed_first: bool,
    in_conflicts: BTreeSet<u64>,
    out_conflicts: BTreeSet<u64>,
    relations: BTreeSet<u32>,
    tuples: BTreeMap<u32, BTreeSet<(u64, u64)>>,
    index_all: BTreeSet<u32>,
    ranges: BTreeMap<u32, Vec<RangePred>>,
    writes: WriteSet,
}

impl Sxact {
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

fn is_committed_before(a: &Sxact, b: &Sxact) -> bool {
    if !a.committed || a.aborted {
        return false;
    }
    if !b.committed {
        return true;
    }
    if b.pending {
        return !a.pending;
    }
    if a.pending {
        return false;
    }
    match (a.commit_csn, b.commit_csn) {
        (Some(ca), Some(cb)) => ca < cb,
        _ => false,
    }
}

fn concurrent(a: &Sxact, b: &Sxact) -> bool {
    if a.id == b.id || a.aborted || b.aborted {
        return false;
    }
    let a_after_b = a.commit_csn.map_or(true, |c| c > b.snapshot_csn);
    let b_after_a = b.commit_csn.map_or(true, |c| c > a.snapshot_csn);
    a_after_b && b_after_a
}

#[derive(Default)]
struct State {
    next_id: u64,
    txns: BTreeMap<u64, Sxact>,
}

impl State {
    fn has_committed_out(&self, pivot: &Sxact) -> bool {
        if pivot.out_to_committed_first {
            return true;
        }
        pivot.out_conflicts.iter().any(|out_id| {
            self.txns.get(out_id).map_or(false, |out| is_committed_before(out, pivot))
        })
    }

    fn has_live_in(&self, pivot: &Sxact) -> bool {
        pivot.in_conflicts.iter().any(|in_id| {
            self.txns.get(in_id).map_or(false, |t| !t.aborted)
        })
    }

    fn record_rw(&mut self, from_id: u64, to_id: u64) {
        let (is_conc, to_committed_out) = {
            let (Some(from), Some(to)) = (self.txns.get(&from_id), self.txns.get(&to_id)) else {
                return;
            };
            if !concurrent(from, to) {
                return;
            }
            let to_out = to.committed && self.has_committed_out(to);
            (true, to_out)
        };
        if !is_conc {
            return;
        }
        if let Some(from) = self.txns.get_mut(&from_id) {
            from.out_conflicts.insert(to_id);
            if to_committed_out && !from.committed {
                from.doomed = true;
            }
        }
        if let Some(to) = self.txns.get_mut(&to_id) {
            to.in_conflicts.insert(from_id);
        }
    }

    /// Check one newly acquired read predicate against every concurrent
    /// committed/pending writer.
    fn check_read_against_writers<F>(&mut self, reader_id: u64, mut matches: F)
    where
        F: FnMut(&WriteSet) -> bool,
    {
        let Some(snap) = self.txns.get(&reader_id).map(|t| t.snapshot_csn) else {
            return;
        };
        let writers: Vec<u64> = self
            .txns
            .values()
            .filter(|w| {
                w.id != reader_id
                    && !w.aborted
                    && w.committed
                    && w.commit_csn.map_or(true, |c| c > snap)
                    && matches(&w.writes)
            })
            .map(|w| w.id)
            .collect();
        for w in writers {
            self.record_rw(reader_id, w);
        }
    }

    fn fail_if_doomed(&mut self, id: u64) -> Result<(), SqlError> {
        let doomed = self.txns.get(&id).map_or(false, |t| !t.committed && !t.aborted && t.doomed);
        if doomed {
            if let Some(tx) = self.txns.get_mut(&id) {
                tx.aborted = true;
            }
            self.gc();
            return Err(rw_conflict());
        }
        Ok(())
    }

    fn gc(&mut self) {
        let min_active = self
            .txns
            .values()
            .filter(|t| !t.committed && !t.aborted)
            .map(|t| t.snapshot_csn)
            .min();
        let drop_ids: Vec<u64> = self
            .txns
            .values()
            .filter(|t| {
                t.aborted
                    || (t.committed
                        && !t.pending
                        && match (t.commit_csn, min_active) {
                            (Some(_), None) => true,
                            (Some(csn), Some(min_csn)) => csn <= min_csn,
                            _ => false,
                        })
            })
            .map(|t| t.id)
            .collect();
        if drop_ids.is_empty() {
            return;
        }
        for id in &drop_ids {
            self.txns.remove(id);
        }
        if self.txns.is_empty() {
            return;
        }
        let dropped: BTreeSet<u64> = drop_ids.into_iter().collect();
        for tx in self.txns.values_mut() {
            tx.in_conflicts.retain(|id| !dropped.contains(id));
            tx.out_conflicts.retain(|id| !dropped.contains(id));
        }
    }
}

pub fn rw_conflict() -> SqlError {
    SqlError::new(
        "40001",
        "could not serialize access due to read/write dependencies among transactions".to_string(),
    )
}

#[derive(Default)]
pub struct Manager {
    state: Mutex<State>,
}

impl Manager {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Register a new SERIALIZABLE transaction taking its snapshot at `csn`.
    pub fn begin(&self, pid: u32, snapshot_csn: Csn) -> u64 {
        let mut s = self.lock();
        s.next_id = s.next_id.wrapping_add(1).max(1);
        let id = s.next_id;
        s.txns.insert(
            id,
            Sxact {
                id,
                pid,
                snapshot_csn,
                commit_csn: None,
                pending: false,
                committed: false,
                aborted: false,
                doomed: false,
                out_to_committed_first: false,
                in_conflicts: BTreeSet::new(),
                out_conflicts: BTreeSet::new(),
                relations: BTreeSet::new(),
                tuples: BTreeMap::new(),
                index_all: BTreeSet::new(),
                ranges: BTreeMap::new(),
                writes: WriteSet::default(),
            },
        );
        id
    }

    pub fn read_relation(&self, id: u64, rel: u32) -> Result<(), SqlError> {
        let mut s = self.lock();
        let added = match s.txns.get_mut(&id) {
            Some(tx) if !tx.committed && !tx.aborted => {
                let inserted = tx.relations.insert(rel);
                if inserted {
                    tx.tuples.remove(&rel);
                }
                inserted
            }
            _ => return Ok(()),
        };
        if added {
            s.check_read_against_writers(id, |w| w.matches_rel(rel));
        }
        s.fail_if_doomed(id)
    }

    pub fn read_tuple(&self, id: u64, rel: u32, row_id: RowId) -> Result<(), SqlError> {
        let tuple = (row_id.generation, row_id.slot);
        let mut s = self.lock();
        let promote = match s.txns.get_mut(&id) {
            Some(tx) if !tx.committed && !tx.aborted => {
                if tx.relations.contains(&rel) {
                    return s.fail_if_doomed(id);
                }
                let set = tx.tuples.entry(rel).or_default();
                if set.contains(&tuple) {
                    return s.fail_if_doomed(id);
                }
                if set.len() >= MAX_TUPLES_PER_REL {
                    tx.tuples.remove(&rel);
                    tx.relations.insert(rel);
                    true
                } else {
                    set.insert(tuple);
                    false
                }
            }
            _ => return Ok(()),
        };
        if promote {
            s.check_read_against_writers(id, |w| w.matches_rel(rel));
        } else {
            s.check_read_against_writers(id, |w| w.matches_tuple(rel, tuple));
        }
        s.fail_if_doomed(id)
    }

    pub fn read_range(&self, id: u64, index: u32, pred: RangePred) -> Result<(), SqlError> {
        let unbounded = pred.low.is_none() && pred.high.is_none();
        let mut s = self.lock();
        let promote = match s.txns.get_mut(&id) {
            Some(tx) if !tx.committed && !tx.aborted => {
                if tx.index_all.contains(&index) {
                    return s.fail_if_doomed(id);
                }
                if unbounded {
                    tx.ranges.remove(&index);
                    tx.index_all.insert(index);
                    true
                } else {
                    let list = tx.ranges.entry(index).or_default();
                    if list.iter().any(|p| p == &pred) {
                        return s.fail_if_doomed(id);
                    }
                    if list.len() >= MAX_RANGES_PER_INDEX {
                        tx.ranges.remove(&index);
                        tx.index_all.insert(index);
                        true
                    } else {
                        list.push(pred.clone());
                        false
                    }
                }
            }
            _ => return Ok(()),
        };
        if promote {
            s.check_read_against_writers(id, |w| w.matches_index_all(index));
        } else {
            s.check_read_against_writers(id, |w| w.matches_range(index, &pred));
        }
        s.fail_if_doomed(id)
    }

    /// Eagerly check a write against concurrent SIREAD locks, matching
    /// PostgreSQL's CheckForSerializableConflictIn timing.
    pub fn check_write(&self, id: u64, writes: &WriteSet) -> Result<(), SqlError> {
        if writes.is_empty() {
            return Ok(());
        }
        let mut s = self.lock();
        let active = s.txns.get(&id).map_or(false, |t| !t.committed && !t.aborted);
        if !active {
            return Ok(());
        }
        if s.txns.get(&id).map_or(false, |t| t.doomed) {
            if let Some(tx) = s.txns.get_mut(&id) {
                tx.aborted = true;
            }
            s.gc();
            return Err(rw_conflict());
        }
        let readers: Vec<u64> = s
            .txns
            .values()
            .filter(|r| r.id != id && !r.aborted && r.matches_writes(writes))
            .map(|r| r.id)
            .collect();
        for r in readers {
            s.record_rw(r, id);
        }
        let conflict = match s.txns.get(&id) {
            Some(tx) => s.has_live_in(tx) && s.has_committed_out(tx),
            None => false,
        };
        if conflict {
            if let Some(tx) = s.txns.get_mut(&id) {
                tx.aborted = true;
            }
            s.gc();
            return Err(rw_conflict());
        }
        Ok(())
    }

    /// Check for dangerous structures before WAL publish. Runs under the
    /// installer lease so at most one transaction is `pending` at a time.
    /// On error, the transaction is marked aborted and cleaned up.
    pub fn stage_commit(&self, id: u64, writes: WriteSet) -> Result<(), SqlError> {
        let mut s = self.lock();
        let doomed = match s.txns.get(&id) {
            Some(tx) if !tx.aborted => tx.doomed,
            _ => return Ok(()),
        };
        if doomed {
            if let Some(tx) = s.txns.get_mut(&id) {
                tx.aborted = true;
            }
            s.gc();
            return Err(rw_conflict());
        }
        if !writes.is_empty() {
            let readers: Vec<u64> = s
                .txns
                .values()
                .filter(|r| r.id != id && !r.aborted && r.matches_writes(&writes))
                .map(|r| r.id)
                .collect();
            for r in readers {
                s.record_rw(r, id);
            }
            let conflict = match s.txns.get(&id) {
                Some(tx) => s.has_live_in(tx) && s.has_committed_out(tx),
                None => false,
            };
            if conflict {
                if let Some(tx) = s.txns.get_mut(&id) {
                    tx.aborted = true;
                }
                s.gc();
                return Err(rw_conflict());
            }
        }
        if let Some(tx) = s.txns.get_mut(&id) {
            tx.pending = true;
            tx.committed = true;
            tx.writes = writes;
        }
        Ok(())
    }

    /// Mark a staged transaction durably committed at `csn`.
    pub fn finalize_commit(&self, id: u64, csn: Csn) {
        let mut s = self.lock();
        let out_first = match s.txns.get(&id) {
            Some(tx) if !tx.aborted => s.has_committed_out(tx),
            _ => return,
        };
        if let Some(tx) = s.txns.get_mut(&id) {
            tx.pending = false;
            tx.committed = true;
            tx.commit_csn = Some(csn);
            tx.out_to_committed_first = out_first;
        }
        s.gc();
    }

    /// Commit a read-only SERIALIZABLE transaction atomically without
    /// entering `pending`, preserving the single-`pending` invariant for
    /// the writer holding the installer lease.
    pub fn commit_read_only(&self, id: u64, csn: Csn) -> Result<(), SqlError> {
        let mut s = self.lock();
        let doomed = match s.txns.get(&id) {
            Some(tx) if !tx.aborted => tx.doomed,
            _ => return Ok(()),
        };
        if doomed {
            if let Some(tx) = s.txns.get_mut(&id) {
                tx.aborted = true;
            }
            s.gc();
            return Err(rw_conflict());
        }
        let out_first = match s.txns.get(&id) {
            Some(tx) => s.has_committed_out(tx),
            None => false,
        };
        if let Some(tx) = s.txns.get_mut(&id) {
            tx.committed = true;
            tx.commit_csn = Some(csn);
            tx.out_to_committed_first = out_first;
        }
        s.gc();
        Ok(())
    }

    /// Abort and release a SERIALIZABLE transaction's state and locks.
    pub fn abort(&self, id: u64) {
        let mut s = self.lock();
        if let Some(tx) = s.txns.get_mut(&id) {
            tx.pending = false;
            tx.aborted = true;
        }
        s.gc();
    }

    /// Report live SIReadLock entries for `pg_locks`.
    pub fn report(&self) -> Vec<LockReport> {
        let s = self.lock();
        let mut out = Vec::new();
        for tx in s.txns.values() {
            if tx.aborted {
                continue;
            }
            for &rel in &tx.relations {
                out.push(LockReport { pid: tx.pid, rel, slot: None });
            }
            for (&rel, set) in &tx.tuples {
                for &(_, slot) in set {
                    out.push(LockReport { pid: tx.pid, rel, slot: Some(slot) });
                }
            }
            for &idx in &tx.index_all {
                out.push(LockReport { pid: tx.pid, rel: idx, slot: None });
            }
            for &idx in tx.ranges.keys() {
                out.push(LockReport { pid: tx.pid, rel: idx, slot: None });
            }
        }
        out
    }

    /// Number of tracked transactions (for unit tests).
    #[cfg(test)]
    pub fn tracked(&self) -> usize {
        self.lock().txns.len()
    }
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
        if self.poisoned.load(Ordering::Relaxed) { return Err(rw_conflict()); }
        self.guard(self.manager.read_relation(self.id, rel))
    }
    pub fn read_tuple(&self, rel: u32, row_id: RowId) -> Result<(), SqlError> {
        if self.poisoned.load(Ordering::Relaxed) { return Err(rw_conflict()); }
        self.guard(self.manager.read_tuple(self.id, rel, row_id))
    }
    pub fn read_range(&self, index: u32, pred: RangePred) -> Result<(), SqlError> {
        if self.poisoned.load(Ordering::Relaxed) { return Err(rw_conflict()); }
        self.guard(self.manager.read_range(self.id, index, pred))
    }
    pub fn check_write(&self, writes: &WriteSet) -> Result<(), SqlError> {
        if self.poisoned.load(Ordering::Relaxed) { return Err(rw_conflict()); }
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
        let t1 = m.begin(1, 1);
        let t2 = m.begin(2, 1);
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
        let t1 = m.begin(1, 1);
        let t2 = m.begin(2, 1);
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
        let t1 = m.begin(1, 1);
        let t2 = m.begin(2, 1);
        assert!(m.read_tuple(t1, 10, rid(10, 1)).is_ok()); // x
        assert!(m.read_tuple(t2, 10, rid(10, 1)).is_ok()); // x
        // t2 updates x and commits at csn 2.
        assert!(m.stage_commit(t2, ws_tuple(10, 1)).is_ok());
        m.finalize_commit(t2, 2);
        // t3 (read-only) starts at csn 2 (sees t2's x, NOT t1's y).
        let t3 = m.begin(3, 2);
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
        let t1 = m.begin(1, 1);
        let t2 = m.begin(2, 1);
        assert!(m.read_tuple(t1, 10, rid(10, 1)).is_ok());
        assert!(m.stage_commit(t2, ws_tuple(10, 1)).is_ok());
        m.finalize_commit(t2, 2);
        // t3 starts at csn 2 (before t1 commits at csn 3), so min_active = 2.
        let t3 = m.begin(3, 2);
        // t1 writes y and commits at csn 3, capturing out_to_committed_first = true.
        // GC drops t2 (commit_csn 2 <= min_active 2) while keeping t1 (3 > 2) and t3.
        assert!(m.stage_commit(t1, ws_tuple(10, 2)).is_ok());
        m.finalize_commit(t1, 3);
        assert!(m.tracked() == 2);
        // Even though t2 was already GC'd, t1.out_to_committed_first == true survives.
        let err = m.read_tuple(t3, 10, rid(10, 2));
        assert!(err.err().map_or(false, |e| e.code == "40001"));
        assert!(m.tracked() == 0);
    }

    #[test]
    fn disjoint_tuples_and_ranges_commit_together() {
        let m = Manager::default();
        let t1 = m.begin(1, 1);
        let t2 = m.begin(2, 1);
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
        let t1 = m.begin(1, 1);
        let t2 = m.begin(2, 1);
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
        let t1 = m.begin(1, 1);
        let t2 = m.begin(2, 1);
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
        let t1 = m.begin(1, 1);
        let t2 = m.begin(2, 1);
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
        let t1 = m.begin(42, 1);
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
        let t1 = m.begin(1, 1);
        let t2 = m.begin(2, 1);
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
        let t1 = m.begin(1, 1);
        let t2 = m.begin(2, 1);
        assert!(m.read_tuple(t1, 10, rid(10, 1)).is_ok());
        assert!(m.stage_commit(t2, ws_tuple(10, 1)).is_ok());
        m.finalize_commit(t2, 2);
        // r1 (read-only) starts at csn 2, reads tuple 2, and commits while t1 is active.
        let r1 = m.begin(3, 2);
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
        let w = m.begin(1, 1);
        let r = m.begin(2, 1);
        assert!(m.read_tuple(r, 10, rid(10, 1)).is_ok());
        // Writer enters pending while read-only commits on disjoint tuple.
        assert!(m.stage_commit(w, ws_tuple(10, 2)).is_ok());
        assert!(m.commit_read_only(r, 1).is_ok());
        m.finalize_commit(w, 2);
        assert!(m.tracked() == 0);
    }
}
