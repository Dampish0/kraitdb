//! Cluster-wide sequence counters, shared by every session and every
//! write path (serialized, private or snapshot). nextval and setval are
//! not transactional: a counter only moves forward, whatever the outcome
//! of the transaction that moved it.
//!
//! Each counter's heap holds one row. That row only ever holds a value
//! that was logged ahead (redo-only, xid 0), as PostgreSQL's SEQ_LOG_VALS
//! does: the in-memory counter may trail it by up to the logged room.
//! After a crash or on a promoted standby the counter resumes at the
//! logged value, so a value handed out is never handed out again; the
//! unused room becomes a gap. Every caller flushes WAL through the record
//! that covers its value before the value leaves the store.
//!
//! Counters are keyed by physical relation: a handle resolves a logical
//! OID within its database (docs/databases.md), so databases copied from
//! one template never share a counter. A committed drop forgets its
//! counter; a database copy starts from the template's live value.
use crate::{corrupt, decode_row, encode_row, recovery, Shared, State, Store};
use std::sync::Arc;
use storage::Heap;
use types::{SqlError, Value};
use wal::Record;

/// The live state of one counter. `log` is PostgreSQL's log_cnt: how
/// many more values can be handed out before the next WAL record.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Counter {
    pub value: i64,
    pub called: bool,
    pub log: i64,
}

/// A counter is bound to one heap. `row` is what that heap's row holds
/// as far as this cell knows (the last value it loaded or logged).
pub(crate) struct Cell {
    heap: Arc<Heap>,
    counter: Counter,
    lsn: u64,
    row: (i64, bool),
}

/// A handle that can read and advance counters without being the
/// physical writer. Snapshot and private transactions carry one. It
/// resolves logical OIDs within one database.
#[derive(Clone)]
pub struct Sequencer(Arc<Shared>, u32);

/// What a change asks the store to do: the next live state and, when the
/// room runs out, a (value, called) row to log ahead.
pub type Change = (Counter, Option<(i64, bool)>);

fn missing() -> SqlError {
    SqlError::new("42P01", "relation does not exist".to_string())
}

fn read_only() -> SqlError {
    SqlError::new("25006", "cannot execute nextval() in a read-only transaction".to_string())
}

/// The physical relation of a logical sequence OID of `space`.
fn resolve(s: &State, space: u32, rel: u32) -> Result<u32, SqlError> {
    if rel == crate::SYSTEM { return Err(missing()); }
    s.names.phys(space, rel).ok_or_else(missing)
}

fn logged(heap: &Heap) -> Result<Counter, SqlError> {
    let row = heap.get((0, 0))?.ok_or_else(corrupt)?;
    match decode_row(&row)?.as_slice() {
        [Value::Int8(value), Value::Bool(called)] => Ok(Counter { value: *value, called: *called, log: 0 }),
        _ => Err(corrupt()),
    }
}

/// The live cell for physical relation `rel`, loaded from its logged row on first use.
/// A heap that comes back (the rollback of a DROP, RESTART or ALTER that
/// replaced it) still holds the row this cell logged, so the cell carries
/// on without a gap; a different row (a new relation reusing the OID)
/// starts again from that row.
fn cell<'a>(s: &'a mut State, rel: u32) -> Result<&'a mut Cell, SqlError> {
    if rel == crate::SYSTEM { return Err(missing()); }
    let heap = s.heaps.get(&rel).cloned().ok_or_else(missing)?;
    let bound = s.counters.get(&rel).map_or(false, |c| Arc::ptr_eq(&c.heap, &heap));
    if !bound {
        let found = logged(&heap)?;
        let keep = s.counters.get(&rel).map_or(false, |c| c.row == (found.value, found.called));
        // Cells of dropped counters wait for a possible rollback, within
        // a bound: past it, forget the ones whose relation is gone.
        if s.counters.len() > s.heaps.len().saturating_add(1024) {
            let heaps = &s.heaps;
            s.counters.retain(|r, _| heaps.contains_key(r));
        }
        match s.counters.get_mut(&rel) {
            Some(c) if keep => c.heap = heap,
            _ => {
                let row = (found.value, found.called);
                s.counters.insert(rel, Cell { heap, counter: found, lsn: 0, row });
            }
        }
    }
    s.counters.get_mut(&rel).ok_or_else(corrupt)
}

/// A database copy gives `target` (the copy of `source`) the template's
/// live value instead of its logged-ahead row, as PostgreSQL copies the
/// sequence page: nothing was handed out from the copy yet.
pub(crate) fn copy_live(db: &Shared, s: &mut State, source: u32, target: u32) -> Result<(), SqlError> {
    let live = match (s.counters.get(&source), s.heaps.get(&source)) {
        (Some(c), Some(h)) if Arc::ptr_eq(h, &c.heap) && c.row != (c.counter.value, c.counter.called) =>
            (c.counter.value, c.counter.called),
        _ => return Ok(()),
    };
    let heap = s.heaps.get(&target).cloned().ok_or_else(corrupt)?;
    let row = encode_row(&[Value::Int8(live.0), Value::Bool(live.1)])?;
    let dirty = &mut s.dirty;
    heap.edit(Some((0, 0)), Some(&row), &mut |tid, _, op| {
        if tid != (0, 0) { return Err(corrupt()); }
        let last = db.wal.append(&Record::new(0, 0, recovery::page_record(target, 0, op)))?;
        dirty.entry((target, 0)).or_insert(last);
        Ok(last)
    })?;
    Ok(())
}

/// Log every live counter exactly before a clean shutdown checkpoint, as
/// PostgreSQL's shutdown checkpoint writes its in-memory sequence pages:
/// a clean restart then continues without a gap.
pub(crate) fn settle(db: &Shared, s: &mut State) -> Result<(), SqlError> {
    s.settled = true;
    let heaps = &s.heaps;
    let dirty = &mut s.dirty;
    for (&rel, c) in s.counters.iter_mut() {
        if c.counter.log == 0 || !heaps.get(&rel).map_or(false, |h| Arc::ptr_eq(h, &c.heap)) { continue; }
        let row = encode_row(&[Value::Int8(c.counter.value), Value::Bool(c.counter.called)])?;
        let mut last = 0;
        c.heap.edit(Some((0, 0)), Some(&row), &mut |tid, _, op| {
            if tid != (0, 0) { return Err(corrupt()); }
            last = db.wal.append(&Record::new(0, 0, recovery::page_record(rel, 0, op)))?;
            dirty.entry((rel, 0)).or_insert(last);
            Ok(last)
        })?;
        c.counter.log = 0;
        c.lsn = last;
        c.row = (c.counter.value, c.counter.called);
    }
    Ok(())
}

impl Store {
    pub fn sequencer(&self) -> Sequencer { Sequencer(self.inner.clone(), self.space) }
}

impl Sequencer {
    pub(crate) fn of(shared: Arc<Shared>, space: u32) -> Sequencer { Sequencer(shared, space) }

    /// The live state. A standby replays the primary's logged rows, so it
    /// reports the logged value with no room, as PostgreSQL does.
    pub fn read(&self, rel: u32) -> Result<(Counter, u64), SqlError> {
        let mut s = self.0.lock()?;
        let phys = resolve(&s, self.1, rel)?;
        if s.replica {
            let heap = s.heaps.get(&phys).cloned().ok_or_else(missing)?;
            return Ok((logged(&heap)?, 0));
        }
        let c = cell(&mut s, phys)?;
        Ok((c.counter, c.lsn))
    }

    /// Reserve a permanent OID for a private transaction. Like a sequence
    /// value it is not given back. The relation that takes it logs it when
    /// it is installed.
    pub(crate) fn reserve_oid(&self) -> Result<u32, SqlError> {
        let mut s = self.0.lock()?;
        if s.replica { return Err(read_only()); }
        crate::spaces::allocate(&mut s)
    }

    /// Allocate a transaction ID for a private write set at its first
    /// write. Nothing is logged: an ID whose set never installs is a gap,
    /// and after a crash an unlogged ID may be handed out again, exactly
    /// as in PostgreSQL.
    pub(crate) fn assign_xid(&self) -> Result<u64, SqlError> {
        let mut s = self.0.lock()?;
        if s.replica { return Err(SqlError::new("XX000", "cannot assign TransactionIds during recovery".to_string())); }
        crate::assign(&mut s)
    }

    /// Apply one allocation under the state lock, which also orders it
    /// against checkpoints. Returns the covering LSN, already flushed.
    pub fn change(&self, rel: u32, f: &mut dyn FnMut(Counter) -> Result<Change, SqlError>) -> Result<u64, SqlError> {
        let db = &self.0;
        let lsn = {
            let mut guard = db.lock()?;
            let s = &mut *guard;
            if s.replica { return Err(read_only()); }
            if s.settled { return Err(SqlError::new("57P01", "server is shutting down".to_string())); }
            let phys = resolve(s, self.1, rel)?;
            let (current, heap) = {
                let c = cell(s, phys)?;
                (c.counter, c.heap.clone())
            };
            let (next, log) = f(current)?;
            let mut last = 0;
            if let Some((value, called)) = log {
                let row = encode_row(&[Value::Int8(value), Value::Bool(called)])?;
                let dirty = &mut s.dirty;
                heap.edit(Some((0, 0)), Some(&row), &mut |tid, _, op| {
                    if tid != (0, 0) { return Err(corrupt()); }
                    last = db.wal.append(&Record::new(0, 0, recovery::page_record(phys, 0, op)))?;
                    dirty.entry((phys, 0)).or_insert(last);
                    Ok(last)
                })?;
            }
            let c = s.counters.get_mut(&phys).ok_or_else(corrupt)?;
            c.counter = next;
            if let Some(row) = log { c.row = row; }
            if last != 0 { c.lsn = last; }
            c.lsn
        };
        if lsn != 0 { db.wal.flush_to(lsn)?; }
        Ok(lsn)
    }
}

impl crate::Txn {
    /// Every handle that may write data may also advance counters. A
    /// physical writer uses its own store; a snapshot transaction uses
    /// the handle it was given. Pure readers deny, as for other writes.
    pub fn sequencer(&self) -> Result<Sequencer, SqlError> {
        if let Some(owner) = &self.owner { return Ok(Sequencer::of(owner.clone(), self.space)); }
        match &self.sequencer {
            Some(s) if self.private.enabled => Ok(s.clone()),
            _ => {
                self.deny();
                Err(SqlError::new("25006", "cannot execute nextval() in a read-only transaction".to_string()))
            }
        }
    }

    /// `Sequencer::change`, or the same for a sequence that this transaction
    /// created: nothing is logged for one that nobody else can see.
    pub fn sequence_change(&self, rel: u32, f: &mut dyn FnMut(Counter) -> Result<Change, SqlError>) -> Result<u64, SqlError> {
        if let Some(c) = self.own_counter(rel)? {
            let (next, _) = f(c)?;
            self.set_own_counter(rel, next)?;
            return Ok(0);
        }
        self.sequencer()?.change(rel, f)
    }

    /// Reading a counter never needs write rights.
    pub fn sequence_read(&self, rel: u32) -> Result<(Counter, u64), SqlError> {
        if let Some(c) = self.own_counter(rel)? { return Ok((c, 0)); }
        if let Some(owner) = &self.owner { return Sequencer::of(owner.clone(), self.space).read(rel); }
        match &self.sequencer {
            Some(s) => s.read(rel),
            None => Err(SqlError::new("25006", "sequence state is not available".to_string())),
        }
    }

    pub fn attach_sequencer(&mut self, sequencer: Option<Sequencer>) { self.sequencer = sequencer; }

    /// PostgreSQL's top-level transaction ID if one was assigned: at the
    /// first row write or row lock, or by txid_current().
    pub fn xid_if_assigned(&self) -> Option<u64> {
        if self.owner.is_some() {
            return if self.xid != 0 && (self.last != 0 || self.early.get() == self.xid) { Some(self.xid) } else { None };
        }
        Some(self.early.get()).filter(|x| *x != 0)
    }

    /// Assign the transaction ID now if this transaction has none yet.
    pub fn assign_xid(&self) -> Result<u64, SqlError> {
        if self.owner.is_some() {
            if self.xid == 0 { return Err(corrupt()); }
            if self.early.get() != self.xid {
                if let Some(l) = &self.locks { l.manager.own(l.pid, self.xid); }
            }
            self.early.set(self.xid);
            return Ok(self.xid);
        }
        if self.early.get() == 0 {
            let s = self.sequencer.as_ref().ok_or_else(|| SqlError::new("25006", "cannot assign a transaction ID here".to_string()))?;
            let xid = s.assign_xid()?;
            self.early.set(xid);
            if let Some(l) = &self.locks { l.manager.own(l.pid, xid); }
        }
        Ok(self.early.get())
    }

    /// The ID a private write set must install under (0: none yet).
    pub fn early_xid(&self) -> u64 { if self.owner.is_some() { 0 } else { self.early.get() } }
}
