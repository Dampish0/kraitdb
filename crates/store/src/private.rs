//! A writer edits a private COW directory. Installation replays values
//! and index keys, never SQL. A private TID remains stable until replay,
//! where earlier moves and inserts determine the actual physical TID.
//!
//! A private set is charged to its own meter (copied leaves, directory,
//! and the `edits`/`log` copies), never to the reader budget. When a READ
//! COMMITTED set would exceed its allowance, or when no published image
//! is available to check against, the writer is denied: the session
//! discards the statement and reruns it on the serialized path, which
//! replays the earlier private changes first.
use super::*;
use crate::leaves::Meter;
use locks::{Client,Resource};
use types::Value;
use crate::Counter;

/// One logical edit: `Row(relation, address, is an insert, new values)` and
/// `Pair(relation, index, address, key, is an addition)`.
#[derive(Clone)]
pub enum Change {
    Row(u32,Tid,bool,Option<Vec<Value>>),
    Pair(u32,u32,Tid,Vec<Value>,bool),
    /// A new heap, or a new index, under a reserved OID.
    Create(u32,Option<Arc<btree::Spec>>),
    /// The end of a relation that this transaction created.
    Drop(u32),
    /// A catalog entry's value before and after.
    Define(u32,Option<Arc<Vec<u8>>>,Option<Arc<Vec<u8>>>),
}

#[derive(Default)]
pub(crate) struct Writes {
    pub enabled: bool,
    /// The statement may create relations and change definitions here.
    pub definitions: bool,
    /// Whether any statement so far might have.
    pub redefined: bool,
    /// Whether it changes a definition that other sessions already have.
    revised: std::cell::Cell<bool>,
    /// The last OID that was reserved, to log at the install.
    reserved: std::cell::Cell<u32>,
    /// Live counters of sequences created here. As everywhere, rolling back
    /// to a savepoint doesn't take them back.
    counters: std::cell::RefCell<BTreeMap<u32,Counter>>,
    base: Option<SnapshotGuard>,
    pub edits: Vec<(CommandId,Edit)>,
    pub(crate) log: Vec<Change>,
    /// Estimated bytes of each `edits`/`log` pair, charged to `meter`.
    sizes: Vec<usize>,
    bytes: usize,
    meter: Option<Arc<Meter>>,
    touched: BTreeSet<(u32,Tid)>,
    next: u32,
    /// The last constraint overlay: published CSN, edits staged, image.
    /// Boxed so that `Writes`, and every frame holding a `Txn`, stays small.
    checked: std::cell::Cell<Option<Box<(Csn,usize,SnapshotGuard)>>>,
}

impl Drop for Writes {
    fn drop(&mut self) {
        if let Some(m) = &self.meter { m.sub(self.bytes); }
    }
}

/// One edit plus its logical copy: encoded payload twice and overhead.
fn weight(e:&Edit) -> usize {
    let payload = match e {
        Edit::Row(_,_,Some((_,v))) | Edit::Pair(_,v,..) => v.len(),
        Edit::Define(_,_,Some(v)) => v.len(),
        Edit::Row(..) | Edit::Create(..) | Edit::Drop(_) | Edit::Define(..) => 0,
    };
    payload.saturating_mul(2).saturating_add(160)
}

/// Private inserts carry a synthetic slot that no physical page has.
/// Nobody else can see such a row, so it never needs a tuple lock.
fn synthetic(tid:Tid) -> bool { tid.1 == u16::MAX }

/// The identity of a row that a write set changes. None stands for the whole
/// relation, which is always safe, so it covers a failure to look too.
fn identity(root:Option<&SnapshotGuard>,rel:u32,tid:Tid) -> Option<crate::RowId> {
    root?.row_id(rel,tid).ok().flatten()
}

impl Txn {
    pub fn participate(&mut self,client:Client,write:bool) {
        self.locks = Some(client);
        self.private.enabled |= write;
    }

    /// Whether the statement that starts may keep its new relations and
    /// definitions in the private set. Without this they need the lease.
    pub fn define_privately(&mut self,on:bool) {
        self.private.definitions = on && self.private.enabled && self.snapshot.is_some();
        self.private.redefined |= self.private.definitions;
    }

    /// Whether the running statement may define privately.
    pub fn defining(&self) -> bool { self.private.definitions }

    /// Whether any statement of this transaction might have.
    pub fn redefined(&self) -> bool { self.private.redefined }

    /// Whether this transaction made or dropped catalog entry `key` itself:
    /// no other transaction has ever seen it.
    pub fn owns_definition(&self,key:u32) -> bool {
        self.temp.contains(key) || self.private.base.as_ref().map_or(false,|b| !b.definitions().contains_key(&key))
            && self.snapshot.as_ref().map_or(false,|v| v.definitions().contains_key(&key))
    }

    /// Note that the transaction changes catalog entry `key`, or what hangs
    /// on it, where others may already have it: at COMMIT they have to hear
    /// of it as of any other change.
    pub fn revise(&self,key:u32) {
        if !self.private.definitions || self.temp.contains(key) { return; }
        let base = self.private.base.as_ref().or(self.snapshot.as_ref());
        // Built-in objects may have no entry of their own.
        if key < 16384 || base.map_or(true,|b| b.definitions().contains_key(&key)) { self.private.revised.set(true); }
    }

    /// Whether `revise` found such a change.
    pub fn revises(&self) -> bool { self.private.revised.get() }

    /// Whether the transaction wrote catalog entry `key`: a new one or a change.
    pub fn wrote_definition(&self,key:u32) -> bool {
        if self.temp.contains(key) { return true; }
        match (&self.private.base,&self.snapshot) {
            (Some(base),Some(view)) => view.definitions().get(&key)
                .map_or(false,|now| base.definitions().get(&key) != Some(now)),
            _ => false,
        }
    }

    /// Hold a name that this statement defines until the transaction ends,
    /// so that another definition of it waits. Definitions may have been
    /// committed since this statement's were read. If `takes` says that one
    /// of those entries has the name, the statement has to run again.
    pub fn claim(&self,space:u32,name:&str,takes:&dyn Fn(u32,&[u8]) -> bool) -> Result<(),SqlError> {
        if !self.hold(space,name,takes)? { return Ok(()); }
        if self.locks.as_ref().map_or(false,|l| l.repeatable) { return Err(locks::stale()); }
        Err(self.run_again())
    }

    /// `claim`, for a caller that has its own answer where this statement had
    /// to wait and the holder then committed what `takes` accepts: true.
    pub fn hold(&self,space:u32,name:&str,takes:&dyn Fn(u32,&[u8]) -> bool) -> Result<bool,SqlError> {
        if !self.private.definitions || self.temp.contains(space) { return Ok(false); }
        let l = self.locks.as_ref().ok_or_else(corrupt)?;
        let entry = Resource::Name(space,name.to_string());
        // Whoever had it before is among the definitions this statement read.
        if l.manager.holds(l.pid,&entry,locks::EXCLUSIVE) { return Ok(false); }
        // The name of an object claim starts with a NUL.
        let shown = name.trim_start_matches('\0');
        let waited = !l.acquire(entry.clone(),locks::EXCLUSIVE,locks::SKIP,shown)?;
        if waited { l.acquire(entry,locks::EXCLUSIVE,locks::WAIT,shown)?; }
        let base = match &self.private.base { Some(b) => b, None => self.view()? };
        if !self.latest(l)?.newer_definitions(base).any(|(key,bytes)| takes(key,bytes)) { return Ok(false); }
        if waited { return Ok(true); }
        if l.repeatable { return Err(locks::stale()); }
        Err(self.run_again())
    }

    fn run_again(&self) -> SqlError {
        self.outdated.set(true);
        self.deny();
        locks::changed()
    }

    /// Whether the statement failed only because definitions have moved on.
    pub fn outdated(&self) -> bool { self.outdated.get() }

    /// Forget why the last run of the statement was denied.
    pub fn again(&self) {
        self.outdated.set(false);
        self.allow();
    }

    /// The state of a sequence that only this transaction can see.
    pub(crate) fn own_counter(&self,rel:u32) -> Result<Option<Counter>,SqlError> {
        if !self.created(rel) { return Ok(None); }
        if let Some(c) = self.private.counters.try_borrow().map_err(|_|corrupt())?.get(&rel) { return Ok(Some(*c)); }
        let mut found = None;
        self.view()?.visit(rel,|_,row| {
            if let [Value::Int8(value),Value::Bool(called)] = row.as_slice() {
                found = Some(Counter { value:*value,called:*called,log:0 });
            }
            Ok(true)
        })?;
        found.ok_or_else(corrupt).map(Some)
    }

    pub(crate) fn set_own_counter(&self,rel:u32,c:Counter) -> Result<(),SqlError> {
        self.private.counters.try_borrow_mut().map_err(|_|corrupt())?.insert(rel,c);
        Ok(())
    }

    /// Whether the private set holds new relations or definitions.
    pub fn defined(&self) -> bool {
        self.private.edits.iter().any(|(_,e)| matches!(e,Edit::Create(..) | Edit::Drop(_) | Edit::Define(..)))
    }

    /// Whether this transaction created the relation, unseen by others.
    pub fn created(&self,rel:u32) -> bool {
        self.private.base.as_ref().map_or(false,|b| !b.has_relation(rel))
            && self.snapshot.as_ref().map_or(false,|v| v.has_relation(rel))
    }

    pub(crate) fn create_private(&mut self,spec:Option<btree::Spec>) -> Result<u32,SqlError> {
        let rel = self.reserve_oid()?;
        let spec = spec.map(Arc::new);
        self.append_private(Edit::Create(rel,spec.clone()),Change::Create(rel,spec))?;
        Ok(rel)
    }

    pub(crate) fn reserve_oid(&self) -> Result<u32,SqlError> {
        let oid = self.sequencer()?.reserve_oid()?;
        self.private.reserved.set(self.private.reserved.get().max(oid));
        Ok(oid)
    }

    pub(crate) fn view(&self) -> Result<&SnapshotGuard,SqlError> {
        self.snapshot.as_ref().ok_or_else(corrupt)
    }

    /// Deny private execution. The session reruns the statement under
    /// the installer lease after rolling back to the statement start.
    fn fallback(&self) -> SqlError {
        self.deny();
        SqlError::new("53200","private write set moved to the serialized path".to_string())
    }

    fn spill(&self,e:SqlError) -> SqlError {
        if e.code == "53200" { self.fallback() } else { e }
    }

    /// READ COMMITTED sets may use a quarter of the reader budget. A
    /// REPEATABLE READ set is not capped: its cut cannot move to the
    /// physical transaction without a serialization failure.
    fn allowance(&self) -> usize {
        if self.locks.as_ref().map_or(false,|l|l.repeatable) { usize::MAX } else { self.journal.limit / 4 }
    }

    fn latest(&self,l:&Client) -> Result<SnapshotGuard,SqlError> {
        l.manager.latest()?.ok_or_else(||self.fallback())
    }

    /// Restaging an admitted set is never refused. The next new edit
    /// checks the allowance again.
    fn overlay(&self,base:SnapshotGuard) -> Result<SnapshotGuard,SqlError> {
        if !self.pending() { return Ok(base); }
        let meter = self.private.meter.as_ref().ok_or_else(corrupt)?;
        let mut image = base.fork(meter)?;
        for (_,e) in &self.private.edits { image.stage(e,usize::MAX)?; }
        Ok(image)
    }

    pub(crate) fn rebase(&mut self,root:SnapshotGuard) -> Result<(),SqlError> {
        if self.view()?.changes().csn == root.changes().csn { return Ok(()); }
        // The constraint overlay of an older root would only pin it.
        *self.private.checked.get_mut() = None;
        self.snapshot = Some(self.overlay(root.clone())?);
        self.private.base = if self.pending() { Some(root) } else { None };
        Ok(())
    }

    pub(crate) fn rewind_private(&mut self,n:usize) -> Result<(),SqlError> {
        if self.private.edits.len() == n { return Ok(()); }
        let removed = self.private.sizes.get(n..).map_or(0,|t|t.iter().fold(0usize,|a,b|a.saturating_add(*b)));
        if let Some(m) = &self.private.meter { m.sub(removed); }
        self.private.bytes = self.private.bytes.saturating_sub(removed);
        self.private.sizes.truncate(n);
        *self.private.checked.get_mut() = None;
        self.private.edits.truncate(n);
        self.private.log.truncate(n);
        self.private.touched.clear();
        for change in &self.private.log {
            if let Change::Row(rel,tid,..) = change { self.private.touched.insert((*rel,*tid)); }
        }
        let root = self.private.base.clone().ok_or_else(corrupt)?;
        self.snapshot = Some(self.overlay(root)?);
        if n == 0 { self.private.base = None; }
        Ok(())
    }

    pub(crate) fn append_private(&mut self,e:Edit,change:Change) -> Result<(),SqlError> {
        if let Some(s) = &self.ssi {
            let mut one = crate::ssi::WriteSet::default();
            match &e {
                Edit::Row(rel, None, Some(_)) => one.record_insert(*rel),
                Edit::Row(rel, Some(tid), _) => {
                    if synthetic(*tid) {
                        one.record_insert(*rel);
                    } else if let Some(id) = identity(self.private.base.as_ref().or(self.snapshot.as_ref()), *rel, *tid) {
                        one.record_tuple(*rel, id);
                    } else {
                        one.record_rel_all(*rel);
                    }
                }
                Edit::Row(rel, None, None) => one.record_rel_all(*rel),
                Edit::Pair(index, key, ..) => one.record_key(*index, key.clone()),
                Edit::Create(..) | Edit::Drop(_) | Edit::Define(..) => {}
            }
            s.check_write(&one)?;
        }
        if !self.pending() {
            self.assign_xid()?;
            let root = self.view()?.clone();
            let meter = match &self.private.meter {
                Some(m) => m.clone(),
                None => root.private_meter(),
            };
            self.private.meter = Some(meter.clone());
            self.snapshot = Some(root.fork(&meter)?);
            self.private.base = Some(root);
        }
        let size = weight(&e);
        self.private.meter.as_ref().ok_or_else(corrupt)?.add(size);
        self.private.bytes = self.private.bytes.saturating_add(size);
        self.private.sizes.push(size);
        self.private.log.push(change);
        self.private.edits.push((self.journal.command,e.clone()));
        let limit = self.allowance();
        let staged = self.snapshot.as_mut().ok_or_else(corrupt)?.stage(&e,limit);
        staged.map_err(|x|self.spill(x))
    }

    pub(crate) fn stage(&mut self,rel:u32,old:Option<Tid>,row:Option<&[Value]>) -> Result<Tid,SqlError> {
        let tid = match old {
            Some(t) => t,
            None => {
                self.private.next = self.private.next.checked_add(1)
                    .ok_or_else(||SqlError::new("54000","private tuple limit exceeded".to_string()))?;
                // Physical slot numbers are bounded by the 8 KiB page.
                (self.private.next,u16::MAX)
            }
        };
        let new = match row {
            Some(row) => Some((tid,crate::codec::encode_stamped(row,self.row_xid()?)?)),
            None => None,
        };
        self.append_private(Edit::Row(rel,old,new),Change::Row(rel,tid,old.is_none(),row.map(|v|v.to_vec())))?;
        self.private.touched.insert((rel,tid));
        Ok(tid)
    }

    /// Refuse to show a row's address while it can still move: a private
    /// write gets its place at commit, so the statement reruns serialized.
    pub fn locator(&self,rel:u32,tid:Tid) -> Result<(),SqlError> {
        if self.private.enabled && !self.temp.contains(rel)
            && (synthetic(tid) || self.private.touched.contains(&(rel,tid))) {
            return Err(self.fallback());
        }
        Ok(())
    }

    pub fn membership(&mut self,heap:u32,index:u32,key:&[Value],tid:Tid,add:bool) -> Result<bool,SqlError> {
        if !self.private.enabled || self.temp.contains(index) { return self.index_edit(index,key,tid,add); }
        let bytes = self.view()?.encoded_key(index,key)?;
        self.append_private(Edit::Pair(index,bytes,tid,add),Change::Pair(heap,index,tid,key.to_vec(),add))?;
        Ok(true)
    }

    pub fn relation(&self,oid:u32,mode:u8,how:u8,name:&str) -> Result<(),SqlError> {
        if let Some(l) = &self.locks {
            if !self.temp.contains(oid) {
                l.acquire(Resource::Table(oid),mode,how,name)?;
            } else {
                self.temp.touch();
            }
        }
        Ok(())
    }

    pub fn reserve(&self,index:u32,key:Vec<u8>) -> Result<(),SqlError> {
        if let Some(l) = &self.locks {
            if self.private.enabled && !self.temp.contains(index) {
                // An inserter has its ID before it can wait, as in PostgreSQL.
                self.assign_xid()?;
                l.acquire(Resource::Key(index,key),locks::UPDATE,locks::WAIT,"unique index")?;
            }
        }
        Ok(())
    }

    /// Wait until no transaction holds `key` exclusively, keeping no grant,
    /// as PostgreSQL's XactLockTableWait takes and drops a ShareLock. Two
    /// waiters on one owner therefore never queue behind each other.
    pub fn await_key(&self,index:u32,key:Vec<u8>) -> Result<(),SqlError> {
        if let Some(l) = &self.locks {
            if self.private.enabled && !self.temp.contains(index) {
                let mark = l.manager.mark(l.pid);
                l.acquire(Resource::Key(index,key),locks::SHARE,locks::WAIT,"exclusion constraint")?;
                l.manager.rewind(l.pid,mark);
            }
        }
        Ok(())
    }

    /// Check constraint probes against the latest committed owner even
    /// on RR. The caller retains its original statement view.
    pub fn constraint_view(&self,rel:u32) -> Result<Option<Txn>,SqlError> {
        if !self.private.enabled || self.temp.contains(rel) { return Ok(None); }
        let l = self.locks.as_ref().ok_or_else(corrupt)?;
        let latest = self.latest(l)?;
        if latest.changes().csn == self.view()?.changes().csn { return Ok(None); }
        let mut tx = Txn::reader(self.checked(latest)?);
        tx.locks = self.locks.clone();
        tx.ssi = self.ssi.clone();
        tx.private.touched = self.private.touched.clone();
        Ok(Some(tx))
    }

    /// Checks against a newer root reuse the previous overlay of that
    /// root and stage only the edits added since, so a stale writer's N
    /// checks restage O(N) edits rather than O(N²).
    fn checked(&self,latest:SnapshotGuard) -> Result<SnapshotGuard,SqlError> {
        let csn = latest.changes().csn;
        let total = self.private.edits.len();
        let mut reuse = match self.private.checked.take() {
            Some(cached) if cached.0 == csn && cached.1 <= total => Some(cached),
            _ => None,
        };
        if let Some(cached) = &mut reuse { if !cached.2.unique() { reuse = None; } }
        let image = match reuse {
            Some(cached) => {
                let (_,n,mut image) = *cached;
                for (_,e) in self.private.edits.get(n..).ok_or_else(corrupt)? { image.stage(e,usize::MAX)?; }
                image
            }
            None => self.overlay(latest)?,
        };
        self.private.checked.set(Some(Box::new((csn,total,image.clone()))));
        Ok(image)
    }

    pub fn refresh_write(&mut self) -> Result<(),SqlError> {
        if self.private.enabled {
            let l = self.locks.clone().ok_or_else(corrupt)?;
            if !l.repeatable {
                let root = self.latest(&l)?;
                self.rebase(root)?;
            }
        }
        Ok(())
    }

    /// None means skipped or deleted. An unchanged candidate needs no
    /// re-evaluation of potentially volatile predicates. A row this
    /// transaction already changed is still locked in the requested mode:
    /// a non-key update followed by a delete or key change must convert
    /// NO KEY UPDATE to UPDATE, which waits for foreign key probes.
    pub fn lock_row(&self,rel:u32,tid:Tid,mode:u8,how:u8,name:&str)
        -> Result<Option<(Tid,Option<Vec<Value>>)>,SqlError> {
        let same = Some((tid,None));
        let Some(l) = &self.locks else { return Ok(same); };
        if self.temp.contains(rel) || synthetic(tid) { return Ok(same); }
        let Some(view) = &self.snapshot else { return Ok(same); };
        let id = view.row_id(rel,tid)?.ok_or_else(corrupt)?;
        if let Some(s) = &self.ssi { s.read_tuple(rel, id)?; }
        if self.private.enabled || self.owner.is_some() { self.assign_xid()?; }
        if !l.acquire(Resource::Row(rel,id.generation,id.slot),mode,how,name)? { return Ok(None); }
        // Our own version is authoritative; nobody else could change it.
        if self.private.touched.contains(&(rel,tid)) { return Ok(same); }
        let latest = self.latest(l)?;
        // The row can't be found by an identity that it no longer has.
        if !latest.related(view) { return Err(if l.repeatable { locks::stale() } else { self.fallback() }); }
        match latest.follow(view,rel,tid)? {
            Some((_,false)) => Ok(same),
            None if l.repeatable => Err(locks::deleted()),
            _ if l.repeatable => Err(locks::stale()),
            None => Ok(None),
            Some((t,true)) => Ok(Some((t,Some(latest.get(rel,t)?.ok_or_else(corrupt)?)))),
        }
    }

    /// Whether this transaction's snapshot has a row at `tid`. A row an
    /// upsert found in a newer root may have moved after the snapshot was
    /// refreshed; the caller then refreshes and probes again.
    pub fn knows_row(&self,rel:u32,tid:Tid) -> Result<bool,SqlError> {
        if self.locks.is_none() || self.temp.contains(rel) || synthetic(tid) { return Ok(true); }
        self.snapshot.as_ref().map_or(Ok(true),|view| Ok(view.row_id(rel,tid)?.is_some()))
    }

    /// Whether this transaction's snapshot sees the latest committed
    /// version of the row at `tid` (its own changes count as seen). ON
    /// CONFLICT on REPEATABLE READ must not act on a conflicting version
    /// its snapshot cannot see: PostgreSQL raises 40001 there.
    pub fn sees_latest(&self,rel:u32,tid:Tid) -> Result<bool,SqlError> {
        let Some(l) = &self.locks else { return Ok(true); };
        if !self.private.enabled || self.temp.contains(rel) || synthetic(tid) { return Ok(true); }
        if self.private.touched.contains(&(rel,tid)) { return Ok(true); }
        let view = self.view()?;
        let latest = self.latest(l)?;
        if latest.changes().csn == view.changes().csn { return Ok(true); }
        latest.same_version(view,rel,tid)
    }

    /// Release locks taken since `mark` (from Txn::lock_mark) while keeping
    /// staged changes, e.g. key reservations of an upsert that found a
    /// conflicting row and will lock it instead.
    pub fn release_locks(&self,mark:usize) {
        if let Some(l) = &self.locks { l.manager.rewind(l.pid,mark); }
    }

    pub fn lock_mark(&self) -> usize {
        self.locks.as_ref().map_or(0,|l|l.manager.mark(l.pid))
    }

    /// Summarize this transaction's staged or journaled edits for SSI
    /// conflict checking against concurrent SERIALIZABLE readers.
    pub fn write_set(&self, prior: Option<&SnapshotGuard>) -> crate::ssi::WriteSet {
        let mut out = crate::ssi::WriteSet::default();
        if self.pending() {
            // Use the unmodified base snapshot so DELETEs still resolve
            // their committed RowId instead of promoting to rel_all.
            let view = self.private.base.as_ref().or(self.snapshot.as_ref());
            for (_, edit) in &self.private.edits {
                match edit {
                    Edit::Row(rel, None, Some(_)) => out.record_insert(*rel),
                    Edit::Row(rel, Some(tid), _) => {
                        if synthetic(*tid) {
                            out.record_insert(*rel);
                        } else if let Some(id) = identity(view, *rel, *tid) {
                            out.record_tuple(*rel, id);
                        } else {
                            out.record_rel_all(*rel);
                        }
                    }
                    Edit::Row(rel, None, None) => out.record_rel_all(*rel),
                    Edit::Pair(index, key, ..) => out.record_key(*index, key.clone()),
                    // Which readers a new definition affects is unknown.
                    Edit::Create(..) | Edit::Drop(_) | Edit::Define(..) => return crate::ssi::WriteSet::everything(),
                }
            }
            return out;
        }
        // With snapshots off the journal keeps nothing.
        if self.journal.limit == 0 || self.journal.overflowed() {
            return crate::ssi::WriteSet::everything();
        }
        for (_, edit) in &self.journal.edits {
            match edit {
                Edit::Row(rel, None, Some(_)) => out.record_insert(*rel),
                Edit::Row(rel, Some(tid), _) => {
                    if let Some(id) = identity(prior, *rel, *tid) {
                        out.record_tuple(*rel, id);
                    } else {
                        out.record_rel_all(*rel);
                    }
                }
                Edit::Row(rel, None, None) => out.record_rel_all(*rel),
                Edit::Pair(index, key, ..) => out.record_key(*index, key.clone()),
                Edit::Create(..) | Edit::Drop(_) | Edit::Define(..) => return crate::ssi::WriteSet::everything(),
            }
        }
        out
    }

    /// Translate private savepoints before replaying their next change.
    /// No lock acquisition or user expression is allowed under installation.
    pub fn replay(&self,writer:&mut Txn,marks:&mut [Mark]) -> Result<(),SqlError> {
        writer.journal.limit = self.journal.limit;
        if self.private.reserved.get() != 0 { writer.log_oids(self.private.reserved.get())?; }
        let mut moved = BTreeMap::new();
        let mut marks = marks.iter_mut().peekable();
        for n in 0..=self.private.log.len() {
            while marks.peek().map_or(false,|m|m.intents==n) {
                let m = marks.next().ok_or_else(corrupt)?;
                let mut physical = writer.mark();
                physical.locks = m.locks;
                physical.temporary = m.temporary;
                *m = physical;
            }
            let Some(change) = self.private.log.get(n) else { break; };
            writer.journal.command = self.private.edits.get(n).ok_or_else(corrupt)?.0;
            writer.apply_change(&mut moved,change)?;
        }
        if marks.next().is_some() { return Err(corrupt()); }
        // A counter's heap has one row, the first.
        for (&rel,c) in self.private.counters.try_borrow().map_err(|_|corrupt())?.iter() {
            if self.created(rel) { writer.update(rel,(0,0),&[Value::Int8(c.value),Value::Bool(c.called)])?; }
        }
        Ok(())
    }

    /// Apply one logical edit to this physical writer. `moved` holds the
    /// rows that are no longer at the address the log names them by.
    pub(crate) fn apply_change(&mut self,moved:&mut BTreeMap<(u32,Tid),Tid>,change:&Change) -> Result<(),SqlError> {
        match change {
            Change::Row(rel,t,insert,row) => {
                let tid = moved.get(&(*rel,*t)).copied().unwrap_or(*t);
                if let Some(values) = row {
                    let physical = if *insert { self.insert(*rel,values)? }
                        else { self.update(*rel,tid,values)? };
                    moved.insert((*rel,*t),physical);
                } else { self.delete(*rel,tid)?; }
            }
            Change::Pair(heap,index,t,key,add) => {
                let tid = moved.get(&(*heap,*t)).copied().unwrap_or(*t);
                if !self.index_edit(*index,key,tid,*add)? { return Err(corrupt()); }
            }
            Change::Create(rel,spec) => {
                self.create_reserved(*rel)?;
                if let Some(spec) = spec { self.fill_index(*rel,(**spec).clone(),&[],||Ok(()))?; }
            }
            Change::Drop(rel) => self.drop_relation(*rel)?,
            Change::Define(key,before,after) => {
                if self.entry_bytes(*key)?.as_ref() != before.as_deref() { return Err(locks::changed()); }
                match after {
                    Some(value) => self.catalog_put(*key,value)?,
                    None => self.catalog_delete(*key)?,
                }
            }
        }
        Ok(())
    }
}
