//! The only transactional WAL chain consists of logical slot changes and
//! CLRs. All physiological records are redo-only (xid zero).
use crate::{codec, corrupt, decode_row, encode_row, recovery, spaces::Ddl, Shared, State, Tid, SYSTEM, SHARED_SPACE};
use std::sync::Arc;
use storage::{apply, Heap};
use types::{SqlError, Value};
use wal::{Kind, Record};

pub(crate) struct Step {
    start: u64,
    prev: u64,
    before: Undo,
    pub(crate) ddl: Option<Ddl>,
}

enum Undo {
    Heap(recovery::Before),
    Pair(Vec<u8>),
}

/// Statement boundary. The anchor rejects a stale mark from a discarded branch.
#[derive(Clone, Copy)]
pub struct Mark {
    pub(crate) intents: usize,
    pub(crate) locks: usize,
    changes: (usize,usize,bool),
    pub(crate) temporary: usize,
    xid: u64,
    depth: usize,
    anchor: Option<u64>,
}

/// Explicitly commit or abort. Abandoning a writer leaves recovery in
/// charge of its undo chain and prevents any further work on this handle.
pub struct Txn {
    pub locks: Option<crate::locks::Client>,
    pub(crate) ssi: Option<crate::ssi::Session>,
    pub(crate) private: crate::private::Writes,
    pub temp: crate::Temporary,
    pub(crate) snapshot: Option<crate::SnapshotGuard>,
    pub(crate) sequencer: Option<crate::Sequencer>,
    /// A snapshot transaction's ID, assigned at its first write; for the
    /// physical writer, whether txid_current() exposed its ID.
    pub(crate) early: std::cell::Cell<u64>,
    pub(crate) journal: crate::snapshot::Journal,
    pub(crate) owner: Option<Arc<Shared>>,
    pub(crate) xid: u64,
    /// Database whose relations and catalog partition this handle uses.
    pub(crate) space: u32,
    /// A shared catalog row changed; other databases must reload.
    pub(crate) shared_write: bool,
    /// A catalog row or relation of this database changed.
    pub(crate) local_write: bool,
    /// Commit synchronously even for an asynchronous writer.
    pub(crate) force_sync: bool,
    pub(crate) last: u64,
    pub(crate) steps: Vec<Step>,
    failed: bool,
    /// Sticky: a snapshot reader reached a write path. Its statement
    /// result is void even if a procedural handler caught the error.
    denied: std::cell::Cell<bool>,
    /// Definitions have moved on: the statement runs again on new ones.
    pub(crate) outdated: std::cell::Cell<bool>,
}

pub(crate) fn missing() -> SqlError {
    SqlError::new("42P01", "relation does not exist".to_string())
}

fn invalid() -> SqlError {
    SqlError::new("25P02", "transaction is not usable".to_string())
}

pub(crate) fn heap(s: &State, rel: u32) -> Result<Arc<Heap>, SqlError> {
    s.heaps.get(&rel).cloned().ok_or_else(missing)
}

impl Txn {
    pub(super) fn new(owner: Arc<Shared>, xid: u64, space: u32) -> Txn {
        Txn { locks: None, ssi: None, private: crate::private::Writes::default(), temp: crate::Temporary::default(), owner: Some(owner), snapshot: None,
            sequencer: None, early: std::cell::Cell::new(0), journal: crate::snapshot::Journal::default(), xid, space, shared_write: false,
            local_write: false, force_sync: false, last: 0, steps: Vec::new(), failed: false, denied: std::cell::Cell::new(false),
            outdated: std::cell::Cell::new(false) }
    }

    /// Readers deliberately have no capability to access the live store.
    pub fn reader(root: crate::SnapshotGuard) -> Txn {
        Txn { locks: None, ssi: None, private: crate::private::Writes::default(), temp: crate::Temporary::default(), owner: None, snapshot: Some(root),
            sequencer: None, early: std::cell::Cell::new(0), journal: crate::snapshot::Journal::default(), xid: 0, space: SHARED_SPACE,
            shared_write: false, local_write: false, force_sync: false, last: 0, steps: Vec::new(), failed: false,
            denied: std::cell::Cell::new(false), outdated: std::cell::Cell::new(false) }
    }

    pub fn attach_ssi(&mut self, session: Option<crate::ssi::Session>) {
        self.ssi = session;
    }

    pub fn ssi_session(&self) -> Option<crate::ssi::Session> {
        self.ssi.clone()
    }

    /// Explicitly record a relation-level SIREAD predicate lock (used by
    /// non-btree index probes whose key space does not preserve SQL order).
    pub fn read_relation(&self, rel: u32) -> Result<(), SqlError> {
        if !self.temp.contains(rel) {
            if let Some(s) = &self.ssi { s.read_relation(rel)?; }
        }
        Ok(())
    }

    pub fn statement(&mut self, command: crate::CommandId, limit: usize) {
        self.journal.command = command;
        self.journal.limit = limit;
    }

    pub fn read_view(&self) -> bool { self.snapshot.is_some() }
    pub fn private_writer(&self) -> bool { self.private.enabled }

    /// The root that this reader sees, to keep reading it after later
    /// statements have taken newer ones. A writer has none, and a private
    /// writer's root must stay unshared.
    pub fn root(&self) -> Option<crate::SnapshotGuard> {
        if self.private.enabled { None } else { self.snapshot.clone() }
    }

    /// Whether the relation exists for this transaction's reads.
    pub fn has_relation(&self, rel: u32) -> bool {
        match &self.snapshot {
            Some(view) => view.has_relation(rel),
            None => self.shared().and_then(|db| { let s = db.lock()?; self.resolve(&s, rel) }).is_ok(),
        }
    }
    pub fn pending(&self) -> bool { !self.private.edits.is_empty() }

    /// Record that a reader attempted a write. Only a writer clears it,
    /// by replacing this handle.
    pub fn deny(&self) { if self.snapshot.is_some() { self.denied.set(true); } }
    pub fn denied(&self) -> bool { self.denied.get() }
    pub(crate) fn allow(&self) { self.denied.set(false); }

    /// Whether this writer logged or journaled anything. Redo-only sequence
    /// allocations are live store state instead (crate::sequence).
    pub fn wrote(&self) -> bool {
        self.last != 0 || !self.steps.is_empty() || !self.journal.edits.is_empty() || self.journal.overflowed()
    }

    pub fn repin(&mut self, root: crate::SnapshotGuard) -> Result<(),SqlError> {
        if self.snapshot.is_none() { return Err(invalid()); }
        self.rebase(root)
    }

    pub(crate) fn shared(&self) -> Result<Arc<Shared>, SqlError> {
        if self.failed { return Err(invalid()); }
        self.deny();
        self.owner.clone().ok_or_else(invalid)
    }

    pub(crate) fn edit(&mut self, db: &Shared, s: &mut State, rel: u32, logical: u32, target: Option<Tid>, row: Option<&[u8]>)
        -> Result<Tid, SqlError> {
        // A failed edit leaves these forgotten.
        let entries = if rel == SYSTEM { s.entries.take() } else { None };
        // A long row of a table is several tuples (crate::spill). The old
        // parts go after the new row is in place.
        let tid = if rel == SYSTEM {
            self.edit_tuple(db, s, rel, target, row)?
        } else {
            let old = match target {
                Some(tid) => crate::spill::parts(&*heap(s, rel)?, tid)?,
                None => Vec::new(),
            };
            let tid = match row {
                Some(row) => {
                    let first = crate::spill::pack(row, |part| self.edit_tuple(db, s, rel, None, Some(part)))?;
                    self.edit_tuple(db, s, rel, target, Some(&first))?
                }
                None => self.edit_tuple(db, s, rel, target, None)?,
            };
            for part in old { self.edit_tuple(db, s, rel, Some(part), None)?; }
            tid
        };
        if let Some(mut entries) = entries {
            entries.follow(target, tid, row)?;
            s.entries = Some(entries);
        }
        if rel != SYSTEM && self.journal.limit != 0 {
            self.journal.push(crate::Edit::Row(logical,target,row.map(|v| (tid,v.to_vec()))));
        }
        Ok(tid)
    }

    /// Change one tuple, logging how to undo it first.
    fn edit_tuple(&mut self, db: &Shared, s: &mut State, rel: u32, target: Option<Tid>, tuple: Option<&[u8]>)
        -> Result<Tid, SqlError> {
        let mut previous = None;
        let result = heap(s, rel)?.edit(target, tuple, &mut |tid, page, op| {
            if previous != Some(tid) {
                let before = recovery::Before::capture(rel, tid, page)?;
                let start = db.wal.end_lsn()?;
                let prev = self.last;
                self.last = db.wal.append(&Record::new(self.xid, prev, before.logical()))?;
                self.steps.push(Step { start, prev, before: Undo::Heap(before), ddl: None });
                previous = Some(tid);
            }
            let redo = recovery::page_record(rel, tid.0, op);
            let end = db.wal.append(&Record::new(0, 0, redo))?;
            s.dirty.entry((rel, tid.0)).or_insert(end);
            Ok(end)
        });
        s.active = Some((self.xid, self.last));
        if result.is_err() && previous.is_some() {
            // A prefix can have reached WAL even though Heap published nothing.
            self.failed = true;
        }
        Ok(result?.0)
    }

    /// The id that stamps rows this transaction writes.
    pub fn row_xid(&self) -> Result<u32, SqlError> {
        // A transaction id is 32 bits wide to SQL.
        Ok(self.assign_xid()? as u32)
    }

    /// Temporary rows are writable where no id can be assigned.
    fn temp_stamp(&self) -> u32 { self.row_xid().unwrap_or(codec::FROZEN_XID) }

    /// Catalog rows stay in version one, which holds no id.
    fn row_bytes(&self, rel: u32, row: &[Value]) -> Result<Vec<u8>, SqlError> {
        if rel == SYSTEM { encode_row(row) } else { codec::encode_stamped(row,self.row_xid()?) }
    }

    /// The `xmin` of the current version of a tuple.
    pub fn stamp(&self, rel: u32, tid: Tid) -> Result<u32, SqlError> {
        if self.temp.contains(rel) { return Ok(self.temp.stamp(rel,tid).unwrap_or(codec::FROZEN_XID)); }
        if let Some(view) = &self.snapshot { return view.stamp(rel,tid); }
        let db = self.shared()?;
        let s = db.lock()?;
        match heap(&s, self.resolve(&s, rel)?)?.get(tid)? {
            Some(bytes) if !crate::spill::is_part(&bytes) => codec::stamp(&bytes),
            _ => Ok(codec::FROZEN_XID),
        }
    }

    /// The TID may be reused after deletion.
    pub fn insert(&mut self, rel: u32, row: &[Value]) -> Result<Tid, SqlError> {
        if self.temp.contains(rel) { let xmin = self.temp_stamp(); return self.temp.edit(rel,None,Some(row.to_vec()),xmin); }
        if self.private.enabled { return self.stage(rel,None,Some(row)); }
        let bytes = self.row_bytes(rel,row)?;
        let db = self.shared()?;
        let mut s = db.lock()?;
        let phys = self.resolve(&s, rel)?;
        self.edit(&db, &mut s, phys, rel, None, Some(&bytes))
    }

    /// Always keep the returned TID. A growing tuple may move.
    pub fn update(&mut self, rel: u32, tid: Tid, row: &[Value]) -> Result<Tid, SqlError> {
        if self.temp.contains(rel) { let xmin = self.temp_stamp(); return self.temp.edit(rel,Some(tid),Some(row.to_vec()),xmin); }
        if self.private.enabled { return self.stage(rel,Some(tid),Some(row)); }
        let bytes = self.row_bytes(rel,row)?;
        let db = self.shared()?;
        let mut s = db.lock()?;
        let phys = self.resolve(&s, rel)?;
        self.edit(&db, &mut s, phys, rel, Some(tid), Some(&bytes))
    }

    /// A missing tuple gives 02000.
    pub fn delete(&mut self, rel: u32, tid: Tid) -> Result<(), SqlError> {
        if self.temp.contains(rel) { return self.temp.edit(rel,Some(tid),None,0).map(|_| ()); }
        if self.private.enabled { return self.stage(rel,Some(tid),None).map(|_|()); }
        let db = self.shared()?;
        let mut s = db.lock()?;
        let phys = self.resolve(&s, rel)?;
        self.edit(&db, &mut s, phys, rel, Some(tid), None)?;
        Ok(())
    }

    /// Read the transaction's current version of a tuple.
    pub fn get(&self, rel: u32, tid: Tid) -> Result<Option<Vec<Value>>, SqlError> {
        if let Some(rows) = self.temp.rows(rel) { return Ok(rows.get(&tid).cloned()); }
        if let Some(view) = &self.snapshot {
            if tid.1 != u16::MAX {
                if let Some(s) = &self.ssi {
                    if let Some(id) = view.row_id(rel, tid)? { s.read_tuple(rel, id)?; }
                }
            }
            return view.get(rel,tid);
        }
        if rel != SYSTEM {
            if let Some(s) = &self.ssi { s.read_relation(rel)?; }
        }
        let db = self.shared()?;
        let s = db.lock()?;
        match crate::spill::get(&*heap(&s, self.resolve(&s, rel)?)?, tid)? {
            Some(bytes) => Ok(Some(decode_row(&bytes)?)),
            None => Ok(None),
        }
    }

    /// No state lock or heap pin survives a callback. Subqueries can scan
    /// the same table. Heap::scan propagates our private stop signal.
    pub fn visit<F>(&self, rel: u32, mut visit: F) -> Result<(), SqlError>
    where F: FnMut(Tid, Vec<Value>) -> Result<bool, SqlError> {
        if let Some(rows) = self.temp.rows(rel) {
            for (&tid,row) in rows { if !visit(tid,row.clone())? { break; } }
            return Ok(());
        }
        if let Some(view) = &self.snapshot {
            if let Some(s) = &self.ssi { s.read_relation(rel)?; }
            return view.visit(rel,visit);
        }
        if rel != SYSTEM {
            if let Some(s) = &self.ssi { s.read_relation(rel)?; }
        }
        let db = self.shared()?;
        let s = db.lock()?;
        let h = heap(&s, self.resolve(&s, rel)?)?;
        drop(s);
        let mut stopped = false;
        let result = crate::spill::scan(&h, |tid, bytes| {
            if visit(tid, decode_row(bytes)?)? { return Ok(()); }
            stopped = true;
            Err(invalid())
        });
        if stopped { Ok(()) } else { result }
    }

    pub fn open_index(&self, rel: u32, spec: btree::Spec) -> Result<(), SqlError> {
        if self.temp.contains(rel) { return Ok(()); }
        if let Some(view) = &self.snapshot { return if view.has_relation(rel) { Ok(()) } else { Err(corrupt()) }; }
        let db = self.shared()?;
        let mut s = db.lock()?;
        let phys = self.resolve(&s, rel)?;
        heap(&s, phys)?;
        crate::index::open(&db, &mut s, phys, spec)?;
        Ok(())
    }

    pub fn build_index(&mut self, spec: btree::Spec, rows: &[(Vec<Value>, Tid)]) -> Result<u32, SqlError> {
        self.build_index_checked(spec, rows, || Ok(()))
    }

    /// Check before each bulk page reaches WAL, including publication of
    /// the root. Registry undo discards a partially built tree on cancel.
    pub fn build_index_checked<F>(&mut self, spec: btree::Spec, rows: &[(Vec<Value>, Tid)], mut check: F)
        -> Result<u32, SqlError>
    where F: FnMut() -> Result<(), SqlError> {
        check()?;
        // A private index is for a heap that `index_heap` names.
        if self.private.definitions { self.deny(); }
        let rel = self.create_relation()?;
        self.fill_index(rel, spec, rows, check)?;
        Ok(rel)
    }

    /// `build_index_checked` for the rows of `heap`. Of a relation that this
    /// transaction created, the index stays in the private set too.
    pub fn index_heap<F>(&mut self, heap: u32, spec: btree::Spec, rows: &[(Vec<Value>, Tid)], mut check: F)
        -> Result<u32, SqlError>
    where F: FnMut() -> Result<(), SqlError> {
        if !self.private.definitions || !self.created(heap) { return self.build_index_checked(spec, rows, check); }
        check()?;
        let rel = self.create_private(Some(spec))?;
        for (key, tid) in rows {
            check()?;
            self.membership(heap, rel, key, *tid, true)?;
        }
        Ok(rel)
    }

    /// Make the empty relation `rel` an index of these rows.
    pub(crate) fn fill_index<F>(&mut self, rel: u32, spec: btree::Spec, rows: &[(Vec<Value>, Tid)], mut check: F)
        -> Result<(), SqlError>
    where F: FnMut() -> Result<(), SqlError> {
        let db = self.shared()?;
        let mut s = db.lock()?;
        let phys = self.resolve(&s, rel)?;
        let tree = Arc::new(btree::Btree::create(db.pool.clone(), phys, spec)?);
        tree.set_redo_lsn(s.horizon)?;
        tree.bulk_build(rows, None, &mut |r, n, op| {
            check()?;
            crate::index::append(&db, &mut s, r, n, op)
        })?;
        s.trees.insert(phys, tree);
        Ok(())
    }

    /// The physical relation and its open tree.
    fn tree(&self, rel: u32) -> Result<(u32, Arc<btree::Btree>), SqlError> {
        let db = self.shared()?;
        let s = db.lock()?;
        let phys = self.resolve(&s, rel)?;
        heap(&s, phys)?;
        Ok((phys, s.trees.get(&phys).cloned().ok_or_else(missing)?))
    }

    pub fn check_index(&self, rel: u32) -> Result<(), SqlError> {
        self.tree(rel)?.1.check()
    }

    pub fn range<F>(&self, rel: u32, lo: btree::Bound<'_>, hi: btree::Bound<'_>,
        direction: btree::Direction, visit: F) -> Result<(), SqlError>
    where F: FnMut(&[u8], Tid) -> Result<bool, SqlError> {
        if self.temp.contains(rel) { return self.temp.range(rel,lo,hi,direction,visit); }
        if let Some(view) = &self.snapshot {
            if let Some(s) = &self.ssi {
                s.read_range(rel, view.range_pred(rel, lo, hi)?)?;
            }
            return view.range(rel,lo,hi,direction,visit);
        }
        let (_, tree) = self.tree(rel)?;
        if rel != SYSTEM {
            if let Some(s) = &self.ssi {
                let spec = tree.specification();
                let edge = |b: btree::Bound<'_>| -> Result<Option<Vec<u8>>, SqlError> {
                    match b {
                        btree::Bound::Unbounded => Ok(None),
                        btree::Bound::Included(v) | btree::Bound::Excluded(v) => {
                            Ok(Some(btree::encode(&spec.columns, v)?))
                        }
                    }
                };
                let pred = crate::ssi::RangePred {
                    low: edge(lo)?,
                    lo_inc: !matches!(lo, btree::Bound::Excluded(_)),
                    high: edge(hi)?,
                    hi_inc: !matches!(hi, btree::Bound::Excluded(_)),
                };
                s.read_range(rel, pred)?;
            }
        }
        tree.range_isolated(lo, hi, direction, visit)
    }

    /// Log the inverse before any structural or leaf change. The caller
    /// supplies a new pair for insertion and a live one for removal.
    pub fn index_edit(&mut self, rel: u32, key: &[Value], tid: Tid, insert: bool) -> Result<bool, SqlError> {
        if self.temp.contains(rel) { return self.temp.pair(rel,key,tid,insert); }
        let (phys, tree) = self.tree(rel)?;
        let db = self.shared()?;
        let mut s = db.lock()?;
        let payload = crate::index::pair(phys, tree.specification(), key, tid, !insert)?;
        let start = db.wal.end_lsn()?;
        let prev = self.last;
        self.last = db.wal.append(&Record::new(self.xid, prev, Kind::Logical { payload: payload.clone() }))?;
        self.steps.push(Step { start, prev, before: Undo::Pair(payload), ddl: None });
        s.active = Some((self.xid, self.last));
        let mut log = |r, n, op: &btree::BtreeOp| crate::index::append(&db, &mut s, r, n, op);
        let changed = if insert {
            matches!(tree.insert(key, tid, &mut log)?, btree::InsertResult::Inserted)
        } else {
            tree.delete(key, tid, &mut log)?
        };
        if changed && self.journal.limit != 0 {
            self.journal.push(crate::Edit::Pair(rel,tree.specification().key(key)?,tid,insert));
        }
        Ok(changed)
    }

    /// Materialize the statement's input in TID order before updating it.
    pub fn scan(&self, rel: u32) -> Result<Vec<(Tid, Vec<Value>)>, SqlError> {
        self.scan_checked(rel, || Ok(()))
    }

    /// Check for cancellation during materialization, before decoding and
    /// allocating each row. The callback must not reenter the store.
    pub fn scan_checked<F>(&self, rel: u32, mut check: F) -> Result<Vec<(Tid, Vec<Value>)>, SqlError>
    where F: FnMut() -> Result<(), SqlError> {
        if let Some(view) = &self.snapshot {
            if !self.temp.contains(rel) {
                if let Some(s) = &self.ssi { s.read_relation(rel)?; }
                let mut out = Vec::new();
                view.visit(rel, |tid,row| { check()?; out.push((tid,row)); Ok(true) })?;
                return Ok(out);
            }
        }
        if let Some(rows) = self.temp.rows(rel) {
            let mut out = Vec::new();
            for (&tid,row) in rows { check()?; out.push((tid,row.clone())); }
            return Ok(out);
        }
        if rel != SYSTEM {
            if let Some(s) = &self.ssi { s.read_relation(rel)?; }
        }
        let db = self.shared()?;
        let s = db.lock()?;
        let mut rows = Vec::new();
        crate::spill::scan(&*heap(&s, self.resolve(&s, rel)?)?, |tid, bytes| {
            check()?;
            rows.push((tid, decode_row(bytes)?));
            Ok(())
        })?;
        Ok(rows)
    }

    /// The index edits of the undo stack, oldest first.
    pub(crate) fn pair_steps(&self) -> impl Iterator<Item=Result<crate::index::PairEdit,SqlError>> + '_ {
        self.steps.iter().filter_map(|step| match &step.before {
            Undo::Pair(payload) => Some(crate::index::parse_pair(payload)),
            Undo::Heap(_) => None,
        })
    }

    /// Metadata-only objects share the permanent OID allocator with heaps.
    /// Allocation redo survives rollback, so a dropped signature cannot alias
    /// a cached plan that still holds its old OID.
    pub fn catalog_oid(&mut self) -> Result<u32, SqlError> {
        if self.private.definitions { return self.reserve_oid(); }
        let db = self.shared()?;
        let mut s = db.lock()?;
        let rel = s.next_rel;
        s.next_rel = rel.checked_add(1).ok_or_else(|| SqlError::new("54000", "OID exhausted".to_string()))?;
        db.wal.append(&Record::new(0, 0, recovery::allocation(rel)))?;
        Ok(rel)
    }

    /// The physical relation length includes pages awaiting a checkpoint.
    pub fn relation_bytes(&self, oid: u32) -> Result<i64,SqlError> {
        if self.temp.contains(oid) { return Ok(0); }
        if let Some(view) = &self.snapshot { return view.size(oid); }
        let db = self.shared()?;
        let s = db.lock()?;
        Ok(i64::from(db.pool.files().num_pages(self.resolve(&s, oid)?)?) * 8192)
    }

    /// Capture a statement start without touching disk.
    pub fn mark(&self) -> Mark {
        Mark { intents:self.private.edits.len(), locks:self.locks.as_ref().map_or(0,|l|l.manager.mark(l.pid)), changes: self.journal.mark(), temporary: self.temp.mark(),xid: self.xid, depth: self.steps.len(), anchor: self.steps.last().map(|s| s.start) }
    }

    fn rollback(&mut self, db: &Shared, s: &mut State, depth: usize) -> Result<(), SqlError> {
        while self.steps.len() > depth {
            let step = self.steps.last().ok_or_else(corrupt)?;
            let mut heap = None;
            match &step.before {
                Undo::Heap(b) => {
                    if b.rel == SYSTEM { s.entries = None; }
                    let pin = db.pool.pin_write(b.rel, b.tid.0)?;
                    let op = b.inverse(pin.page()?)?;
                    let redo = recovery::page_record(b.rel, b.tid.0, &op);
                    let end = db.wal.append(&Record::new(0, 0, redo))?;
                    s.dirty.entry((b.rel, b.tid.0)).or_insert(end);
                    heap = Some((pin, op));
                }
                Undo::Pair(bytes) => crate::index::inverse(db, s, bytes)?,
            }
            let clr = Kind::Compensation { original_start: step.start, undo_next_lsn: step.prev };
            self.last = db.wal.append(&Record::new(self.xid, self.last, clr))?;
            s.active = Some((self.xid, self.last));
            if let Some((mut pin, op)) = heap {
                apply(pin.page_mut()?, &op, self.last)?;
            }
            if let Some(ddl) = &step.ddl { ddl.undo(db, s)?; }
            self.steps.pop();
        }
        Ok(())
    }

    /// Undo through the statement boundary, retaining earlier changes.
    pub fn rollback_to(&mut self, mark: Mark) -> Result<(), SqlError> {
        if self.snapshot.is_some() {
            if let Some(l) = &self.locks {
                if self.outdated.get() { l.manager.rewind_to_names(l.pid,mark.locks); }
                else { l.manager.rewind(l.pid,mark.locks); }
            }
            self.rewind_private(mark.intents)?;
            return self.temp.rollback(mark.temporary);
        }
        let db = self.shared()?;
        let anchor = mark.depth.checked_sub(1).and_then(|i| self.steps.get(i)).map(|s| s.start);
        if self.xid != mark.xid || mark.depth > self.steps.len() || anchor != mark.anchor {
            return Err(SqlError::new("3B001", "invalid savepoint".to_string()));
        }
        if let Some(l) = &self.locks { l.manager.rewind_advisory(l.pid,mark.locks); }
        let mut s = db.lock()?;
        self.failed = true;
        self.temp.rollback(mark.temporary)?;
        self.rollback(&db, &mut s, mark.depth)?;
        self.journal.rewind(mark.changes);
        self.failed = false;
        Ok(())
    }

    fn finish(&mut self, db: &Shared, s: &mut State) {
        self.owner = None;
        self.steps.clear();
        s.active = None;
        db.available.notify_all();
    }

    /// A drop forces synchronous commit even for an async writer. Cleanup
    /// failures after the decision are retried by startup, never SQL errors.
    pub fn commit(&mut self) -> Result<(), SqlError> {
        if self.pending() { return Err(invalid()); }
        if self.snapshot.take().is_some() { return Ok(()); }
        let db = self.shared()?;
        let mut s = db.lock()?;
        let sync = db.options.synchronous_commit || self.force_sync
            || self.steps.iter().any(|st| st.ddl.as_ref().map_or(false, |d| d.dropped().is_some()));
        if self.steps.iter().any(|st| st.ddl.as_ref().map_or(false, |d| d.created())) {
            // A committed relation must have its file after a power loss.
            if let Err(e) = db.sync_base() {
                s.failed = true;
                db.available.notify_all();
                return Err(e);
            }
        }
        if self.last != 0 {
            let end = db.wal.append(&Record::new(self.xid, self.last, Kind::CommitAt(crate::replication::timestamp()?)))?;
            if sync {
                if let Err(e) = db.wal.flush_to(end) {
                    // A device can fail fsync after persisting Commit. Never
                    // issue a contradictory Abort or let another session in.
                    s.failed = true;
                    db.available.notify_all();
                    return Err(SqlError::new("08007", "transaction resolution unknown".to_string())
                        .with_detail(e.message));
                }
            }
        }
        for step in &self.steps {
            if let Some(rel) = step.ddl.as_ref().and_then(|d| d.dropped()) {
                s.trees.remove(&rel);
                // A committed drop never comes back: forget its counter.
                s.counters.remove(&rel);
                if let Err(e) = db.unlink(rel) {
                    eprintln!("store deferred unlink rel={} error={}", rel, e.message);
                }
            }
        }
        self.finish(&db, &mut s);
        Ok(())
    }

    /// Restore the original TIDs, logging all inverses before Abort.
    pub fn abort(&mut self) -> Result<(), SqlError> {
        if self.snapshot.take().is_some() { return Ok(()); }
        let db = self.owner.clone().ok_or_else(invalid)?;
        let mut s = db.lock()?;
        self.failed = true;
        self.rollback(&db, &mut s, 0)?;
        if self.last != 0 {
            db.wal.append(&Record::new(self.xid, self.last, Kind::Abort))?;
        }
        self.finish(&db, &mut s);
        Ok(())
    }
}

impl Drop for Txn {
    fn drop(&mut self) {
        if let Some(db) = &self.owner {
            if let Ok(mut s) = db.state.lock() {
                s.failed = self.last != 0 || s.failed;
                s.active = None;
                db.available.notify_all();
            }
        }
    }
}
