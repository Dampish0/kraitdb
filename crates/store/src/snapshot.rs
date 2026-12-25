//! Optional bridge for the single installer. A root owns every heap and every
//! index at one complete decision, in leaves that are in memory or in the
//! scratch file (leaves.rs). No live buffer pins occur in a reader. A reader
//! cannot chase a relocated TID into another generation.
use super::*;
use btree::{Bound, Direction, Spec};
use crate::leaves::{Builder, Cache, Entry, Home, Meter, Pages, Pair, Row};
use crate::scratch::Scratch;
use std::sync::atomic::{AtomicUsize, Ordering};
use types::Value;

pub type TransactionId = u64;
pub type CommandId = u64;
pub type Csn = u64;

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct RowId {
    pub incarnation: u32,
    pub generation: u64,
    pub slot: u64,
}

fn exhausted() -> SqlError { SqlError::new("54000", "snapshot identity exhausted".to_string()) }
fn full() -> SqlError { SqlError::new("53200", "snapshot budget exhausted".to_string()) }

#[derive(Clone)]
struct Index {
    spec: Spec,
    pairs: Pages<Pair>,
}

/// The installer records logical edits separately from physical undo.
/// A move is one edit even if the heap logged two before-images.
#[derive(Clone)]
pub enum Edit {
    Row(u32, Option<Tid>, Option<(Tid,Vec<u8>)>),
    Pair(u32, Vec<u8>, Tid, bool),
    /// A new empty heap, or a new empty index. Only private sets hold this
    /// and the two below: the installer's image reads the store instead.
    Create(u32, Option<Arc<Spec>>),
    Drop(u32),
    /// A catalog entry's value before and after.
    Define(u32, Option<Arc<Vec<u8>>>, Option<Arc<Vec<u8>>>),
}

/// Catalog entries by key.
pub(crate) type Definitions = BTreeMap<u32,Arc<Vec<u8>>>;

#[derive(Default)]
pub(crate) struct Journal {
    pub command: CommandId,
    pub edits: Vec<(CommandId,Edit)>,
    pub limit: usize,
    bytes: usize,
    overflow: bool,
}

impl Journal {
    pub fn push(&mut self, edit: Edit) {
        if self.limit == 0 || self.overflow { return; }
        let bytes = match &edit {
            Edit::Row(_,_,Some((_,v))) | Edit::Pair(_,v,..) => v.len(),
            _ => 0,
        };
        self.bytes = self.bytes.saturating_add(96).saturating_add(bytes);
        if self.bytes > self.limit { self.overflow = true; return; }
        self.edits.push((self.command,edit));
    }

    pub fn mark(&self) -> (usize,usize,bool) { (self.edits.len(),self.bytes,self.overflow) }
    pub fn overflowed(&self) -> bool { self.overflow }

    pub fn rewind(&mut self, mark: (usize,usize,bool)) {
        self.edits.truncate(mark.0);
        self.bytes = mark.1;
        self.overflow = mark.2;
    }
}

pub struct ChangeBatch {
    pub xid: TransactionId,
    pub csn: Csn,
    pub end: u64,
    pub schema: u64,
    pub reset: bool,
    edits: Vec<(CommandId,Edit)>,
}

impl ChangeBatch {
    /// An empty iterator still has a decision watermark. A reset requires
    /// consuming the accompanying complete image instead of applying deltas.
    pub fn iter(&self) -> impl Iterator<Item=&(CommandId,Edit)> { self.edits.iter() }
}

#[derive(Clone)]
struct Image {
    generation: u64,
    /// The last number given to a row or to a version of one.
    next: u64,
    /// `next` when the image was published: later versions are not in it.
    cut: u64,
    rows: BTreeMap<u32,Pages<Row>>,
    indexes: BTreeMap<u32,Index>,
    sizes: BTreeMap<u32,i64>,
    /// The physical file that each committed relation was read from.
    files: BTreeMap<u32,u32>,
    /// The catalog entries of this database and the cluster's.
    catalog: Arc<Definitions>,
    /// Logical size of the complete image, shared leaves included.
    bytes: usize,
    home: Home,
    /// Pool of all private write sets forked from this lineage.
    private: Arc<Meter>,
}

impl Image {
    /// Compare complete physical order at the same installer boundary.
    /// No SQL, volatile expression or policy is evaluated a second time.
    fn check(&self, state: &State, space: u32) -> Result<(),SqlError> {
        let phys = |rel: &u32| state.names.phys(space,*rel).ok_or_else(corrupt);
        for (rel,pages) in &self.rows {
            let file = phys(rel)?;
            // A sequence moves on without a commit, and is never read here.
            if state.counters.contains_key(&file) { continue; }
            let mut rows = pages.cursor();
            crate::spill::scan(&**state.heaps.get(&file).ok_or_else(corrupt)?, |tid,row| {
                let (t,(_,_,bytes)) = rows.next()?.ok_or_else(corrupt)?;
                if t != tid || bytes.as_slice() != row { return Err(corrupt()); }
                Ok(())
            })?;
            if rows.next()?.is_some() { return Err(corrupt()); }
        }
        for (rel,index) in &self.indexes {
            let mut pairs = index.pairs.cursor();
            state.trees.get(&phys(rel)?).ok_or_else(corrupt)?.range_isolated(
                Bound::Unbounded,Bound::Unbounded,Direction::Forward,|key,tid| {
                    let ((k,t),_) = pairs.next()?.ok_or_else(corrupt)?;
                    if k.as_slice() != key || t != tid { return Err(corrupt()); }
                    Ok(true)
                })?;
            if pairs.next()?.is_some() { return Err(corrupt()); }
        }
        Ok(())
    }

    /// Grow the logical size. The limit applies to the image's meter:
    /// for a published image the shared meter, which already holds the
    /// published root and every pinned one; for a private image only that
    /// transaction's own copies, and then the private pool is capped too.
    /// `usize::MAX` means unlimited (a REPEATABLE READ private set).
    /// A published image makes room first by forgetting cold leaves, in the
    /// end those that this very commit made.
    fn charge(&mut self, n: usize, limit: usize) -> Result<(),SqlError> {
        self.bytes = self.bytes.checked_add(n).ok_or_else(full)?;
        if let Some(cache) = self.home.cache.clone() {
            if cache.trim() { return Ok(()); }
            self.publish();
            return if cache.trim() { Ok(()) } else { Err(full()) };
        }
        if self.home.meter.live() > limit { return Err(full()); }
        if limit != usize::MAX {
            if let Some(pool) = &self.home.meter.parent {
                if pool.live() > pool.cap { return Err(full()); }
            }
        }
        Ok(())
    }

    /// Let the leaves that this image made leave memory.
    fn publish(&mut self) {
        let Some(cache) = &self.home.cache else { return; };
        for pages in self.rows.values_mut() { pages.publish(cache); }
        for index in self.indexes.values_mut() { index.pairs.publish(cache); }
    }

    fn number(&mut self) -> Result<u64,SqlError> {
        self.next = self.next.checked_add(1).ok_or_else(exhausted)?;
        Ok(self.next)
    }

    fn apply(&mut self, edit: &Edit, limit: usize) -> Result<(),SqlError> {
        match edit {
            Edit::Row(rel,old,new) => {
                let id = if let Some(tid) = old {
                    let row = self.rows.get_mut(rel).ok_or_else(corrupt)?
                        .change(tid,None,&self.home)?.ok_or_else(corrupt)?;
                    self.bytes = self.bytes.checked_sub(row.weight()).ok_or_else(corrupt)?;
                    row.1.0
                } else {
                    RowId { incarnation: *rel, generation: self.generation, slot: self.number()? }
                };
                if let Some((tid,bytes)) = new {
                    let row = (*tid,(id,self.number()?,Arc::new(bytes.clone())));
                    let weight = row.weight();
                    let old = self.rows.get_mut(rel).ok_or_else(corrupt)?.change(tid,Some(row),&self.home)?;
                    if old.is_some() { return Err(corrupt()); }
                    self.charge(weight,limit)?;
                }
            }
            Edit::Pair(rel,key,tid,add) => {
                let index = self.indexes.get_mut(rel).ok_or_else(corrupt)?;
                let pair: Pair = ((key.clone(),*tid),());
                let weight = pair.weight();
                if index.pairs.change(&pair.0,add.then(|| pair.clone()),&self.home)?.is_some() == *add {
                    return Err(corrupt());
                }
                if *add { self.charge(weight,limit)?; }
                else { self.bytes = self.bytes.checked_sub(weight).ok_or_else(corrupt)?; }
            }
            Edit::Create(rel,spec) => {
                if self.sizes.insert(*rel,0).is_some() { return Err(corrupt()); }
                match spec {
                    Some(spec) => { self.indexes.insert(*rel,Index { spec: (**spec).clone(), pairs: Pages::default() }); }
                    None => { self.rows.insert(*rel,Pages::default()); }
                }
                self.charge(512,limit)?;
            }
            Edit::Drop(rel) => self.remove(*rel),
            Edit::Define(key,before,after) => {
                let entries = Arc::make_mut(&mut self.catalog);
                let found = match after {
                    Some(value) => entries.insert(*key,value.clone()),
                    None => entries.remove(key),
                };
                if found != *before { return Err(locks::changed()); }
            }
        }
        Ok(())
    }

    fn remove(&mut self, rel: u32) {
        self.sizes.remove(&rel);
        self.files.remove(&rel);
        if let Some(rows) = self.rows.remove(&rel) {
            self.bytes = self.bytes.saturating_sub(rows.bytes());
        }
        if let Some(index) = self.indexes.remove(&rel) {
            self.bytes = self.bytes.saturating_sub(index.pairs.bytes());
        }
        self.bytes = self.bytes.saturating_sub(512);
    }

    /// Directory memory is never shared between roots.
    fn directory(&self) -> usize {
        let pages = self.rows.values().map(|p| p.len())
            .chain(self.indexes.values().map(|i| i.pairs.len()))
            .fold(0usize, |n,p| n.saturating_add(p));
        pages.saturating_mul(16).saturating_add(self.sizes.len().saturating_mul(512))
    }
}

/// A root is retained exactly while it is published or borrowed. The
/// meter charges each leaf once, plus every root's own directory and
/// change list, so retention stays bounded even when every connected
/// client pins a different cut.
#[derive(Clone)]
pub struct Budget {
    /// The cluster-wide limit.
    total: usize,
    /// This budget's current share of `total`.
    share: Arc<AtomicUsize>,
    meter: Arc<Meter>,
    private: Arc<Meter>,
    cache: Arc<Cache>,
    shadow: bool,
}

impl Budget {
    /// Private write sets draw on a separate pool of the same size, so a
    /// large writer can neither disable the published image nor exhaust
    /// the reader budget.
    pub fn new(limit: usize) -> Self {
        // A hard cap on the images of all databases together: an image
        // charge fails once the cluster meter passes it, whatever the
        // database's own share (see docs/databases.md).
        let meter = Arc::new(Meter::new(limit,None));
        let private = Arc::new(Meter::new(limit,None));
        Self::over(limit,meter,private,None,std::env::var("RATTLEDB_SNAPSHOT_CHECK").is_ok())
    }

    fn over(total: usize, meter: Arc<Meter>, private: Arc<Meter>, scratch: Option<Arc<Scratch>>, shadow: bool) -> Self {
        let share = Arc::new(AtomicUsize::new(total));
        let cache = Arc::new(Cache::new(meter.clone(),share.clone(),scratch));
        Self { total, share, meter, private, cache, shadow }
    }

    /// Let images outgrow the budget: what isn't in use goes to a file at
    /// `path`, which takes at most `cap` bytes.
    pub fn with_scratch(self, path: &str, cap: u64) -> Result<Self,SqlError> {
        let scratch = Arc::new(Scratch::open(path,cap)?);
        Ok(Self::over(self.total,self.meter,self.private,Some(scratch),self.shadow))
    }

    /// Whether images may outgrow the budget.
    pub fn spills(&self) -> bool { self.cache.scratch.is_some() }

    /// The bytes that the scratch file takes.
    pub fn spilled(&self) -> u64 { self.cache.scratch.as_ref().map_or(0, |s| s.size()) }

    /// Bring this database's images within its share now. False if that
    /// takes giving one up.
    pub fn trim(&self) -> bool { self.cache.trim() }

    /// Whether an image of a database with `bytes` of files is hopeless.
    /// Finding out by building it would read them all.
    fn hopeless(&self, bytes: u64) -> bool {
        self.cache.scratch.as_ref().map_or(false, |s| bytes > s.cap().saturating_add(u64::try_from(self.limit()).unwrap_or(u64::MAX)))
    }

    /// A database's budget: its own meter, whose parent is this one's,
    /// so the cluster meter still sees every root. Private write sets
    /// share the cluster pool.
    pub fn space(&self) -> Self {
        let meter = Arc::new(Meter::new(0,Some(self.meter.clone())));
        Self::over(self.total,meter,self.private.clone(),self.cache.scratch.clone(),self.shadow)
    }
    /// Cap this database's images at `total / parts`.
    pub fn divide(&self, parts: usize) {
        self.share.store(self.total / parts.max(1), Ordering::Relaxed);
    }
    /// Cap this database's images at `bytes`, at most the cluster limit.
    pub fn set_share(&self, bytes: usize) {
        self.share.store(bytes.min(self.total), Ordering::Relaxed);
    }
    /// The cluster-wide limit, whatever this budget's share.
    pub fn total(&self) -> usize { self.total }
    /// Bytes currently held by private write sets.
    pub fn private_live(&self) -> usize { self.private.live() }
    pub fn peak(&self) -> usize { self.meter.peak() }
    pub fn limit(&self) -> usize { self.share.load(Ordering::Relaxed) }
    /// Bytes currently held by published and pinned roots.
    pub fn live(&self) -> usize { self.meter.live() }
}

struct Root {
    image: Image,
    /// Unshared memory: directory and change list.
    charge: usize,
    logical: usize,
    changes: ChangeBatch,
}

impl Drop for Root {
    fn drop(&mut self) { self.image.home.meter.sub(self.charge); }
}

#[derive(Clone)]
pub struct SnapshotGuard(Arc<Root>);

impl SnapshotGuard {
    pub fn changes(&self) -> &ChangeBatch { &self.0.changes }
    /// Logical size, counting leaves shared with other roots.
    pub fn bytes(&self) -> usize { self.0.logical }
    /// The physical file behind `rel` when this image read it.
    pub(crate) fn file(&self, rel: u32) -> Option<u32> { self.0.image.files.get(&rel).copied() }
    pub fn row_id(&self, rel: u32, tid: Tid) -> Result<Option<RowId>,SqlError> {
        let Some(rows) = self.0.image.rows.get(&rel) else { return Ok(None); };
        Ok(rows.get(&tid)?.map(|r| r.1.0))
    }

    /// The addresses of the rows of `rel` whose identities, as (generation,
    /// slot), are in `wanted`, each with the value given there.
    pub(crate) fn places(&self, rel: u32, wanted: &BTreeMap<(u64,u64),u8>) -> Result<Vec<(Tid,u8)>,SqlError> {
        let mut found = Vec::new();
        let Some(rows) = self.0.image.rows.get(&rel) else { return Ok(found); };
        rows.scan(|(tid,row)| {
            if let Some(m) = wanted.get(&(row.0.generation,row.0.slot)) { found.push((*tid,*m)); }
            Ok(found.len() < wanted.len())
        })?;
        Ok(found)
    }

    /// The encoded keys under which `index` holds the rows at `tids`.
    pub(crate) fn keys_of(&self, index: u32, tids: &BTreeSet<Tid>) -> Result<Vec<(Tid,Vec<u8>)>,SqlError> {
        let mut found = Vec::new();
        let Some(index) = self.0.image.indexes.get(&index) else { return Ok(found); };
        index.pairs.scan(|((key,tid),_)| {
            if tids.contains(tid) { found.push((*tid,key.clone())); }
            Ok(true)
        })?;
        Ok(found)
    }

    /// The address that `index` holds under the encoded key.
    pub(crate) fn key_tid(&self, index: u32, key: &[u8]) -> Result<Option<Tid>,SqlError> {
        let Some(index) = self.0.image.indexes.get(&index) else { return Ok(None); };
        let mut found = None;
        index.pairs.walk(Some(&(key.to_vec(),(0,0))),false,|((k,tid),_)| {
            if k.as_slice() < key { return Ok(true); }
            if k.as_slice() == key { found = Some(*tid); }
            Ok(false)
        })?;
        Ok(found)
    }

    /// A new meter for one transaction's private write set.
    pub(crate) fn private_meter(&self) -> Arc<Meter> {
        Arc::new(Meter::new(0,Some(self.0.image.private.clone())))
    }

    /// A private directory shares leaves with its base until first edit.
    /// Its directory and every leaf it copies are charged to `meter`.
    pub(crate) fn fork(&self,meter:&Arc<Meter>) -> Result<Self,SqlError> {
        let mut image = self.0.image.clone();
        image.home = Home { meter: meter.clone(), cache: None };
        // Its rows and versions share no number with a published one.
        image.next |= 1 << 63;
        let charge = image.directory();
        let prior = self.changes();
        let changes = ChangeBatch { xid:0, csn:prior.csn, end:prior.end, schema:prior.schema,
            reset:false, edits:Vec::new() };
        image.home.meter.add(charge);
        Ok(Self(Arc::new(Root { image,charge,logical:self.bytes(),changes })))
    }

    /// No other guard or reader shares this root, so it can be staged.
    pub(crate) fn unique(&mut self) -> bool { Arc::get_mut(&mut self.0).is_some() }

    pub(crate) fn stage(&mut self,edit:&Edit,limit:usize) -> Result<(),SqlError> {
        Arc::get_mut(&mut self.0).ok_or_else(corrupt)?.image.apply(edit,limit)
    }

    pub(crate) fn encoded_key(&self,rel:u32,key:&[Value]) -> Result<Vec<u8>,SqlError> {
        self.0.image.indexes.get(&rel).ok_or_else(corrupt)?.spec.key(key)
    }

    /// Whether rows have the same identities in both roots. They get new
    /// ones when an image is built from the store.
    pub(crate) fn related(&self, other: &Self) -> bool { self.0.image.generation == other.0.image.generation }

    /// Every version has its own number, even one that a no-op UPDATE
    /// made. A move keeps the ID.
    pub(crate) fn follow(&self, prior:&Self,rel:u32,tid:Tid) -> Result<Option<(Tid,bool)>,SqlError> {
        let old = prior.0.image.rows.get(&rel).ok_or_else(corrupt)?.get(&tid)?.ok_or_else(corrupt)?.1;
        let rows = self.0.image.rows.get(&rel).ok_or_else(locks::stale)?;
        if let Some((_,now)) = rows.get(&tid)? {
            if now.0 == old.0 { return Ok(Some((tid,now.1 != old.1))); }
        }
        // It moved after `prior`, so its version is a later one.
        let mut found = None;
        rows.since(prior.0.image.cut,|(t,now)| {
            if now.0 == old.0 { found = Some((*t,true)); }
            Ok(found.is_none())
        })?;
        Ok(found)
    }

    /// Whether `other` holds exactly this root's version of the row at `tid`.
    pub(crate) fn same_version(&self, other:&Self, rel:u32, tid:Tid) -> Result<bool,SqlError> {
        let of = |root: &Self| match root.0.image.rows.get(&rel) { Some(p) => p.get(&tid), None => Ok(None) };
        Ok(match (of(self)?,of(other)?) {
            (Some((_,a)),Some((_,b))) => a.0 == b.0 && a.1 == b.1,
            _ => false,
        })
    }

    /// The candidate is never shared before force. Filling the exclusive
    /// end needs no allocation and cannot partially install a relation.
    pub fn seal(&mut self, end: u64) -> Result<(),SqlError> {
        Arc::get_mut(&mut self.0).ok_or_else(offline)?.changes.end = end;
        Ok(())
    }

    pub(crate) fn size(&self, rel: u32) -> Result<i64,SqlError> {
        self.0.image.sizes.get(&rel).copied().ok_or_else(corrupt)
    }

    pub(crate) fn get(&self, rel: u32, tid: Tid) -> Result<Option<Vec<Value>>,SqlError> {
        self.0.image.rows.get(&rel).ok_or_else(corrupt)?.get(&tid)?
            .map(|(_,(_,_,v))| decode_row(&v)).transpose()
    }

    pub(crate) fn stamp(&self, rel: u32, tid: Tid) -> Result<u32,SqlError> {
        match self.0.image.rows.get(&rel).ok_or_else(corrupt)?.get(&tid)? {
            Some((_,(_,_,bytes))) => crate::codec::stamp(&bytes),
            None => Ok(crate::codec::FROZEN_XID),
        }
    }

    /// Sequence heaps are read through crate::sequence, never the image.
    pub(crate) fn visit<F>(&self, rel: u32, mut visit: F) -> Result<(),SqlError>
    where F: FnMut(Tid,Vec<Value>) -> Result<bool,SqlError> {
        self.0.image.rows.get(&rel).ok_or_else(corrupt)?
            .scan(|(tid,(_,_,bytes))| visit(*tid,decode_row(bytes)?))
    }

    pub(crate) fn range_pred(&self, rel: u32, lo: Bound, hi: Bound) -> Result<crate::ssi::RangePred,SqlError> {
        let index = self.0.image.indexes.get(&rel).ok_or_else(corrupt)?;
        let edge = |b: Bound| -> Result<Option<Vec<u8>>,SqlError> {
            match b {
                Bound::Unbounded => Ok(None),
                Bound::Included(v) | Bound::Excluded(v) => Ok(Some(btree::encode(&index.spec.columns,v)?)),
            }
        };
        let lo_inc = !matches!(lo, Bound::Excluded(_));
        let hi_inc = !matches!(hi, Bound::Excluded(_));
        Ok(crate::ssi::RangePred { low: edge(lo)?, lo_inc, high: edge(hi)?, hi_inc })
    }

    pub(crate) fn range<F>(&self, rel: u32, lo: Bound, hi: Bound, dir: Direction, mut visit: F)
        -> Result<(),SqlError> where F: FnMut(&[u8],Tid) -> Result<bool,SqlError> {
        let index = self.0.image.indexes.get(&rel).ok_or_else(corrupt)?;
        let pred = self.range_pred(rel, lo, hi)?;
        let backward = dir == Direction::Backward;
        let from = pred.low.as_ref().map(|a| (a.clone(),(0,0)));
        index.pairs.walk(from.as_ref(),backward,|((k,tid),_)| {
            if let Some(a) = &pred.low {
                if k < a || (!pred.lo_inc && k.starts_with(a)) { return Ok(!backward); }
            }
            if let Some(b) = &pred.high {
                if k >= b && (!k.starts_with(b) || !pred.hi_inc) { return Ok(backward); }
            }
            visit(k,*tid)
        })
    }
}

impl SnapshotGuard {
    /// Whether the relation existed when this root was taken.
    pub fn has_relation(&self, rel: u32) -> bool { self.0.image.sizes.contains_key(&rel) }

    pub(crate) fn definitions(&self) -> &Definitions { &self.0.image.catalog }

    /// The catalog entries that `older` doesn't have, or has differently.
    pub(crate) fn newer_definitions<'a>(&'a self, older: &'a Self) -> impl Iterator<Item = (u32,&'a [u8])> + 'a {
        let same = Arc::ptr_eq(&self.0.image.catalog, &older.0.image.catalog);
        self.definitions().iter().filter(move |_| !same)
            .filter(move |(key,bytes)| older.definitions().get(key).map_or(true, |old| !Arc::ptr_eq(old,bytes) && old != *bytes))
            .map(|(key,bytes)| (*key,bytes.as_slice()))
    }

    /// Whether catalog entry `key` is the same in both roots.
    pub(crate) fn same_definition(&self, other: &Self, key: u32) -> bool {
        self.definitions().get(&key) == other.definitions().get(&key)
    }

    /// One tuple of this root, as `Txn::get` reads a reader's.
    pub fn read_row(&self, rel: u32, tid: Tid) -> Result<Option<Vec<Value>>,SqlError> { self.get(rel,tid) }

    /// One index range of this root, as `Txn::range` reads a reader's.
    pub fn read_range<F>(&self, rel: u32, lo: Bound, hi: Bound, dir: Direction, visit: F) -> Result<(),SqlError>
    where F: FnMut(&[u8],Tid) -> Result<bool,SqlError> {
        self.range(rel,lo,hi,dir,visit)
    }
}

impl Txn {
    /// Build while holding the installer lease. Existing memberships are
    /// updated logically. Newly created heaps and bulk-built indexes need
    /// a complete scan. A drop removes the whole incarnation.
    pub fn prepare_image(&mut self, prior: Option<&SnapshotGuard>, budget: &Budget, csn: Csn, schema: u64)
        -> Result<Option<SnapshotGuard>,SqlError> {
        if budget.limit() == 0 || self.journal.overflow { return Ok(None); }
        // What can't be read back is read from the store again.
        let prior = if budget.cache.failed() { None } else { prior };
        match self.prepare_inner(prior,budget,csn,schema) {
            Err(e) if e.code == "53200" => Ok(None),
            r => r.map(Some),
        }
    }

    fn prepare_inner(&mut self, prior: Option<&SnapshotGuard>, budget: &Budget, csn: Csn, schema: u64)
        -> Result<SnapshotGuard,SqlError> {
        let db = self.owner.as_ref().ok_or_else(offline)?;
        let limit = budget.limit();
        let space = self.space();
        let s = db.lock()?;
        let live = |rel: &u32| s.names.phys(space,*rel).is_some();
        let mut image = match prior {
            Some(root) => root.0.image.clone(),
            None => Image { rows: BTreeMap::new(), indexes: BTreeMap::new(), sizes: BTreeMap::new(), files: BTreeMap::new(), catalog: Arc::default(),
                generation: csn, next: 0, cut: 0, bytes: 0,
                home: Home { meter: budget.meter.clone(), cache: Some(budget.cache.clone()) }, private: budget.private.clone() },
        };
        if prior.is_none() {
            let mut size = 0u64;
            for (_,phys) in s.names.space(space) { size = size.saturating_add(u64::from(db.pool.files().num_pages(phys)?).saturating_mul(8192)); }
            if budget.hopeless(size) { return Err(full()); }
        }
        let reset = prior.map_or(true, |r| r.changes().schema != schema);
        for (rel,_) in image.sizes.clone() {
            if !live(&rel) { image.remove(rel); }
        }
        if reset || self.local_write || self.shared_write {
            image.catalog = Arc::new(crate::spaces::definitions(&s,space)?);
        }
        for (_,edit) in &self.journal.edits {
            let rel = match edit { Edit::Row(r,..) | Edit::Pair(r,..) | Edit::Create(r,_) | Edit::Drop(r) | Edit::Define(r,..) => r };
            if image.sizes.contains_key(rel) { image.apply(edit,limit)?; }
        }
        for (rel,phys) in s.names.space(space) {
            let h = s.heaps.get(&phys).ok_or_else(corrupt)?;
            let size = i64::from(db.pool.files().num_pages(phys)?) * 8192;
            image.files.insert(rel,phys);
            if image.sizes.insert(rel,size).is_some() { continue; }
            image.charge(512,limit)?;
            if let Some(tree) = s.trees.get(&phys) {
                let spec = tree.specification().clone();
                let mut pairs = Builder::new();
                tree.range_isolated(Bound::Unbounded,Bound::Unbounded,Direction::Forward,|key,tid| {
                    pairs.add(((key.to_vec(),tid),()),&image.home)?;
                    Ok(true)
                })?;
                let pairs = pairs.finish(&image.home)?;
                image.bytes = image.bytes.checked_add(pairs.bytes()).ok_or_else(full)?;
                image.indexes.insert(rel,Index { spec, pairs });
            } else {
                let mut rows = Builder::new();
                crate::spill::scan(h, |tid,row| {
                    let slot = image.number()?;
                    let id = RowId { incarnation: rel, generation: image.generation, slot };
                    rows.add((tid,(id,slot,Arc::new(row.to_vec()))),&image.home)
                })?;
                let rows = rows.finish(&image.home)?;
                image.bytes = image.bytes.checked_add(rows.bytes()).ok_or_else(full)?;
                image.rows.insert(rel,rows);
            }
        }
        image.publish();
        image.cut = image.next;
        if budget.shadow { image.check(&s,space)?; }
        let charge = image.directory().checked_add(self.journal.bytes).ok_or_else(full)?;
        let logical = image.bytes.checked_add(self.journal.bytes).ok_or_else(full)?;
        let changes = ChangeBatch { xid: self.xid, csn, end: 0, schema, reset, edits: Vec::new() };
        // From here the root's drop returns its own charge.
        budget.meter.add(charge);
        let mut root = Root { image, charge, logical, changes };
        // The directory counts against the cluster cap too.
        if !budget.cache.trim() { return Err(full()); }
        budget.meter.note_peak();
        root.changes.edits = std::mem::take(&mut self.journal.edits);
        Ok(SnapshotGuard(Arc::new(root)))
    }
}
