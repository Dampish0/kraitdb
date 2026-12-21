//! The only transactional WAL chain consists of logical slot changes and
//! CLRs. All physiological records are redo-only (xid zero).
use crate::{codec::Input, corrupt, decode_row, encode_row, recovery, Shared, State, Tid, SYSTEM};
use std::sync::Arc;
use storage::{apply, Heap};
use types::{SqlError, Value};
use wal::{Kind, Record};

struct Step {
    start: u64,
    prev: u64,
    before: Undo,
    ddl: Option<Ddl>,
}

enum Undo {
    Heap(recovery::Before),
    Pair(Vec<u8>),
}

enum Ddl {
    Created(u32),
    Dropped(u32),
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
    pub(crate) private: crate::private::Writes,
    pub temp: crate::Temporary,
    pub(crate) snapshot: Option<crate::SnapshotGuard>,
    sequence_root: Option<crate::SnapshotGuard>,
    pub(crate) journal: crate::snapshot::Journal,
    pub(crate) owner: Option<Arc<Shared>>,
    pub(crate) xid: u64,
    last: u64,
    steps: Vec<Step>,
    failed: bool,
    /// Sticky: a snapshot reader reached a write path. Its statement
    /// result is void even if a procedural handler caught the error.
    denied: std::cell::Cell<bool>,
}

fn missing() -> SqlError {
    SqlError::new("42P01", "relation does not exist".to_string())
}

fn invalid() -> SqlError {
    SqlError::new("25P02", "transaction is not usable".to_string())
}

fn heap(s: &State, rel: u32) -> Result<Arc<Heap>, SqlError> {
    s.heaps.get(&rel).cloned().ok_or_else(missing)
}

fn user(rel: u32) -> Result<u32, SqlError> {
    if rel == SYSTEM { Err(missing()) } else { Ok(rel) }
}

/// The registry and engine catalog have disjoint key spaces.
pub(super) fn entry(row: &[u8]) -> Result<(u8, u32, &[u8]), SqlError> {
    let mut input = Input(row);
    let tag = input.byte()?;
    let key = input.word()?;
    if tag > 1 || (tag == 0 && !input.0.is_empty()) {
        return Err(corrupt());
    }
    Ok((tag, key, input.0))
}

fn find(s: &State, tag: u8, key: u32) -> Result<Option<Tid>, SqlError> {
    let mut found = None;
    heap(s, SYSTEM)?.scan(|tid, row| {
        let (kind, id, _) = entry(row)?;
        if kind == tag && key == id {
            if found.is_some() {
                return Err(corrupt());
            }
            found = Some(tid);
        }
        Ok(())
    })?;
    Ok(found)
}

impl Txn {
    pub(super) fn new(owner: Arc<Shared>, xid: u64) -> Txn {
        Txn { locks: None, private: crate::private::Writes::default(), temp: crate::Temporary::default(), owner: Some(owner), snapshot: None,
            sequence_root: None, journal: crate::snapshot::Journal::default(), xid, last: 0, steps: Vec::new(), failed: false,
            denied: std::cell::Cell::new(false) }
    }

    /// Readers deliberately have no capability to access the live store.
    pub fn reader(root: crate::SnapshotGuard) -> Txn {
        Txn { locks: None, private: crate::private::Writes::default(), temp: crate::Temporary::default(), owner: None, snapshot: Some(root),
            sequence_root: None, journal: crate::snapshot::Journal::default(), xid: 0, last: 0, steps: Vec::new(), failed: false,
            denied: std::cell::Cell::new(false) }
    }

    pub fn statement(&mut self, command: crate::CommandId, limit: usize) {
        self.journal.command = command;
        self.journal.limit = limit;
    }

    pub fn follow_sequences(&mut self, root: Option<crate::SnapshotGuard>) {
        self.sequence_root = root;
    }

    pub fn read_view(&self) -> bool { self.snapshot.is_some() }
    pub fn private_writer(&self) -> bool { self.private.enabled }
    pub fn pending(&self) -> bool { !self.private.edits.is_empty() }

    /// Record that a reader attempted a write. Only a writer clears it,
    /// by replacing this handle.
    pub fn deny(&self) { if self.snapshot.is_some() { self.denied.set(true); } }
    pub fn denied(&self) -> bool { self.denied.get() }

    /// Whether this writer logged or journaled anything. Redo-only sequence
    /// reservations are published through shared cells instead.
    pub fn wrote(&self) -> bool {
        self.last != 0 || !self.steps.is_empty() || !self.journal.edits.is_empty() || self.journal.overflowed()
    }

    pub fn repin(&mut self, root: crate::SnapshotGuard) -> Result<(),SqlError> {
        if self.snapshot.is_none() { return Err(invalid()); }
        self.rebase(root)
    }

    fn shared(&self) -> Result<Arc<Shared>, SqlError> {
        if self.failed { return Err(invalid()); }
        self.deny();
        self.owner.clone().ok_or_else(invalid)
    }

    fn edit(&mut self, db: &Shared, s: &mut State, rel: u32, target: Option<Tid>, row: Option<&[u8]>)
        -> Result<Tid, SqlError> {
        let mut previous = None;
        let result = heap(s, rel)?.edit(target, row, &mut |tid, page, op| {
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
        let tid = result?.0;
        if rel != SYSTEM && self.journal.limit != 0 {
            self.journal.push(crate::Edit::Row(rel,target,row.map(|v| (tid,v.to_vec()))));
        }
        Ok(tid)
    }

    /// The TID may be reused after deletion.
    pub fn insert(&mut self, rel: u32, row: &[Value]) -> Result<Tid, SqlError> {
        if self.temp.contains(rel) { return self.temp.edit(rel,None,Some(row.to_vec())); }
        if self.private.enabled { return self.stage(rel,None,Some(row)); }
        let db = self.shared()?;
        let mut s = db.lock()?;
        self.edit(&db, &mut s, user(rel)?, None, Some(&encode_row(row)?))
    }

    /// Sequence heaps contain one fixed-width row. Hold the state lock
    /// through allocation and publication. As with OID reservations, log
    /// only redo, so neither a CLR nor a later abort can rewind a counter.
    pub fn sequence_set(&self, rel: u32, value: i64, called: bool) -> Result<(), SqlError> {
        let db = self.shared()?;
        let mut s = db.lock()?;
        let row = encode_row(&[Value::Int8(value), Value::Bool(called)])?;
        let mut last = 0;
        heap(&s, user(rel)?)?.edit(Some((0,0)), Some(&row), &mut |tid, _, op| {
            if tid != (0,0) { return Err(corrupt()); }
            last = db.wal.append(&Record::new(0, 0, recovery::page_record(rel, 0, op)))?;
            s.dirty.entry((rel, 0)).or_insert(last);
            Ok(last)
        })?;
        db.wal.flush_to(last)?;
        if let Some(root) = &self.sequence_root { root.sequence(rel,last,row)?; }
        Ok(())
    }

    /// Always keep the returned TID. A growing tuple may move.
    pub fn update(&mut self, rel: u32, tid: Tid, row: &[Value]) -> Result<Tid, SqlError> {
        if self.temp.contains(rel) { return self.temp.edit(rel,Some(tid),Some(row.to_vec())); }
        if self.private.enabled { return self.stage(rel,Some(tid),Some(row)); }
        let db = self.shared()?;
        let mut s = db.lock()?;
        self.edit(&db, &mut s, user(rel)?, Some(tid), Some(&encode_row(row)?))
    }

    /// A missing tuple gives 02000.
    pub fn delete(&mut self, rel: u32, tid: Tid) -> Result<(), SqlError> {
        if self.temp.contains(rel) { return self.temp.edit(rel,Some(tid),None).map(|_| ()); }
        if self.private.enabled { return self.stage(rel,Some(tid),None).map(|_|()); }
        let db = self.shared()?;
        let mut s = db.lock()?;
        self.edit(&db, &mut s, user(rel)?, Some(tid), None)?;
        Ok(())
    }

    /// Read the transaction's current version of a tuple.
    pub fn get(&self, rel: u32, tid: Tid) -> Result<Option<Vec<Value>>, SqlError> {
        if let Some(rows) = self.temp.rows(rel) { return Ok(rows.get(&tid).cloned()); }
        if let Some(view) = &self.snapshot { return view.get(rel,tid); }
        let db = self.shared()?;
        let s = db.lock()?;
        match heap(&s, user(rel)?)?.get(tid)? {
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
        if let Some(view) = &self.snapshot { return view.visit(rel,visit); }
        let db = self.shared()?;
        let s = db.lock()?;
        let h = heap(&s, user(rel)?)?;
        drop(s);
        let mut stopped = false;
        let result = h.scan(|tid, bytes| {
            if visit(tid, decode_row(bytes)?)? { return Ok(()); }
            stopped = true;
            Err(invalid())
        });
        if stopped { Ok(()) } else { result }
    }

    pub fn open_index(&self, rel: u32, spec: btree::Spec) -> Result<(), SqlError> {
        if self.temp.contains(rel) { return Ok(()); }
        let db = self.shared()?;
        let mut s = db.lock()?;
        heap(&s, user(rel)?)?;
        crate::index::open(&db, &mut s, rel, spec)?;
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
        let rel = self.create_relation()?;
        let db = self.shared()?;
        let mut s = db.lock()?;
        let tree = Arc::new(btree::Btree::create(db.pool.clone(), rel, spec)?);
        tree.set_redo_lsn(s.horizon)?;
        tree.bulk_build(rows, None, &mut |r, n, op| {
            check()?;
            crate::index::append(&db, &mut s, r, n, op)
        })?;
        s.trees.insert(rel, tree);
        Ok(rel)
    }

    fn tree(&self, rel: u32) -> Result<Arc<btree::Btree>, SqlError> {
        let db = self.shared()?;
        let s = db.lock()?;
        heap(&s, user(rel)?)?;
        s.trees.get(&rel).cloned().ok_or_else(missing)
    }

    pub fn check_index(&self, rel: u32) -> Result<(), SqlError> {
        self.tree(rel)?.check()
    }

    pub fn range<F>(&self, rel: u32, lo: btree::Bound<'_>, hi: btree::Bound<'_>,
        direction: btree::Direction, visit: F) -> Result<(), SqlError>
    where F: FnMut(&[u8], Tid) -> Result<bool, SqlError> {
        if self.temp.contains(rel) { return self.temp.range(rel,lo,hi,direction,visit); }
        if let Some(view) = &self.snapshot { return view.range(rel,lo,hi,direction,visit); }
        self.tree(rel)?.range_isolated(lo, hi, direction, visit)
    }

    /// Log the inverse before any structural or leaf change. The caller
    /// supplies a new pair for insertion and a live one for removal.
    pub fn index_edit(&mut self, rel: u32, key: &[Value], tid: Tid, insert: bool) -> Result<bool, SqlError> {
        if self.temp.contains(rel) { return self.temp.pair(rel,key,tid,insert); }
        let tree = self.tree(rel)?;
        let db = self.shared()?;
        let mut s = db.lock()?;
        let payload = crate::index::pair(rel, tree.specification(), key, tid, !insert)?;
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
        let db = self.shared()?;
        let s = db.lock()?;
        let mut rows = Vec::new();
        heap(&s, user(rel)?)?.scan(|tid, bytes| {
            check()?;
            rows.push((tid, decode_row(bytes)?));
            Ok(())
        })?;
        Ok(rows)
    }

    /// Metadata-only objects share the permanent OID allocator with heaps.
    /// Allocation redo survives rollback, so a dropped signature cannot alias
    /// a cached plan that still holds its old OID.
    pub fn catalog_oid(&mut self) -> Result<u32, SqlError> {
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
        Ok(i64::from(self.shared()?.pool.files().num_pages(user(oid)?)?) * 8192)
    }

    /// Reserve a permanent OID before publishing the new file name.
    pub fn create_relation(&mut self) -> Result<u32, SqlError> {
        let db = self.shared()?;
        let mut s = db.lock()?;
        let rel = s.next_rel;
        s.next_rel = rel.checked_add(1).ok_or_else(|| SqlError::new("54000", "OID exhausted".to_string()))?;
        let end = db.wal.append(&Record::new(0, 0, recovery::allocation(rel)))?;
        db.wal.flush_to(end)?;
        db.pool.files().create(rel)?;
        let mut row = vec![0];
        row.extend_from_slice(&rel.to_le_bytes());
        if let Err(e) = db.sync_base().and_then(|_| self.edit(&db, &mut s, SYSTEM, None, Some(&row))) {
            db.unlink(rel)?;
            return Err(e);
        }
        self.steps.last_mut().ok_or_else(corrupt)?.ddl = Some(Ddl::Created(rel));
        s.heaps.insert(rel, Arc::new(Heap::new(db.pool.clone(), rel)));
        Ok(rel)
    }

    /// Hide the relation now. Unlink only after a durable commit.
    pub fn drop_relation(&mut self, rel: u32) -> Result<(), SqlError> {
        if self.temp.contains(rel) { return self.temp.remove(rel); }
        let db = self.shared()?;
        let mut s = db.lock()?;
        let tid = find(&s, 0, user(rel)?)?.ok_or_else(missing)?;
        self.edit(&db, &mut s, SYSTEM, Some(tid), None)?;
        self.steps.last_mut().ok_or_else(corrupt)?.ddl = Some(Ddl::Dropped(rel));
        s.heaps.remove(&rel);
        Ok(())
    }

    /// Insert or replace opaque engine metadata.
    pub fn catalog_put(&mut self, key: u32, value: &[u8]) -> Result<(), SqlError> {
        if self.temp.contains(key) { return self.temp.define(key,value); }
        let db = self.shared()?;
        let mut s = db.lock()?;
        let old = find(&s, 1, key)?;
        let mut row = vec![1];
        row.extend_from_slice(&key.to_le_bytes());
        row.extend_from_slice(value);
        self.edit(&db, &mut s, SYSTEM, old, Some(&row))?;
        Ok(())
    }

    /// Removing a missing catalog key succeeds.
    pub fn catalog_delete(&mut self, key: u32) -> Result<(), SqlError> {
        if self.temp.contains(key) { return self.temp.define(key,&[]); }
        let db = self.shared()?;
        let mut s = db.lock()?;
        if let Some(tid) = find(&s, 1, key)? {
            self.edit(&db, &mut s, SYSTEM, Some(tid), None)?;
        }
        Ok(())
    }

    /// Scan engine entries only, in heap order.
    pub fn catalog_scan(&self) -> Result<Vec<(u32, Vec<u8>)>, SqlError> {
        let db = self.shared()?;
        let s = db.lock()?;
        let mut rows = Vec::new();
        heap(&s, SYSTEM)?.scan(|_, row| {
            let (tag, id, bytes) = entry(row)?;
            if tag == 1 { rows.push((id, bytes.to_vec())); }
            Ok(())
        })?;
        self.temp.catalog(&mut rows);
        Ok(rows)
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
            match step.ddl {
                Some(Ddl::Created(rel)) => {
                    db.wal.flush_to(self.last)?;
                    s.trees.remove(&rel);
                    s.heaps.remove(&rel);
                    db.unlink(rel)?;
                }
                Some(Ddl::Dropped(rel)) => {
                    s.heaps.insert(rel, Arc::new(Heap::new(db.pool.clone(), rel)));
                }
                None => {}
            }
            self.steps.pop();
        }
        Ok(())
    }

    /// Undo through the statement boundary, retaining earlier changes.
    pub fn rollback_to(&mut self, mark: Mark) -> Result<(), SqlError> {
        if self.snapshot.is_some() {
            if let Some(l) = &self.locks { l.manager.rewind(l.pid,mark.locks); }
            self.rewind_private(mark.intents)?;
            return self.temp.rollback(mark.temporary);
        }
        let db = self.shared()?;
        let anchor = mark.depth.checked_sub(1).and_then(|i| self.steps.get(i)).map(|s| s.start);
        if self.xid != mark.xid || mark.depth > self.steps.len() || anchor != mark.anchor {
            return Err(SqlError::new("3B001", "invalid savepoint".to_string()));
        }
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
        let sync = db.options.synchronous_commit || self.steps.iter().any(|st| matches!(st.ddl, Some(Ddl::Dropped(_))));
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
            if let Some(Ddl::Dropped(rel)) = step.ddl {
                s.trees.remove(&rel);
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
