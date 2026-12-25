//! Optional, in-memory bridge for the single installer. A root owns every
//! heap and every index at one complete decision. No file handles or live
//! buffer pins occur in a reader. A reader cannot chase a relocated TID
//! into another generation.
use super::*;
use btree::{Bound, Direction, Spec};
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

type Tuple = (RowId,Arc<Vec<u8>>);
type Pair = (Vec<u8>,Tid);

/// Memory held by all live roots. A leaf is charged once however many
/// roots share it: when it is built or copied, and released on its last
/// drop. Pinned old roots therefore cost only the leaves they no longer
/// share with newer ones.
///
/// A private write set has its own meter, so it never consumes the reader
/// budget. Its parent is the pool shared by all private sets; `cap`
/// bounds that pool.
#[derive(Default)]
pub(crate) struct Meter {
    live: AtomicUsize,
    peak: Mutex<usize>,
    parent: Option<Arc<Meter>>,
    cap: usize,
}

impl Meter {
    pub(crate) fn add(&self, n: usize) {
        self.live.fetch_add(n, Ordering::Relaxed);
        if let Some(p) = &self.parent { p.add(n); }
    }
    pub(crate) fn sub(&self, n: usize) {
        self.live.fetch_sub(n, Ordering::Relaxed);
        if let Some(p) = &self.parent { p.sub(n); }
    }
    pub(crate) fn live(&self) -> usize { self.live.load(Ordering::Relaxed) }
    fn note_peak(&self) {
        if let Ok(mut peak) = self.peak.lock() { *peak = (*peak).max(self.live()); }
        if let Some(p) = &self.parent { p.note_peak(); }
    }
}

/// Per-entry estimates: encoded payload plus allocation overhead.
trait Weigh { fn weight(&self) -> usize; }
impl Weigh for (Tid,Tuple) { fn weight(&self) -> usize { self.1.1.len().saturating_add(192) } }
impl Weigh for (Pair,()) { fn weight(&self) -> usize { self.0.0.len().saturating_add(112) } }

struct Leaf<T: Weigh> {
    items: Vec<T>,
    bytes: usize,
    meter: Arc<Meter>,
}

impl<T: Weigh> Leaf<T> {
    fn grow(&mut self, n: usize) -> Result<(),SqlError> {
        self.bytes = self.bytes.checked_add(n).ok_or_else(corrupt)?;
        self.meter.add(n);
        Ok(())
    }

    fn shrink(&mut self, n: usize) -> Result<(),SqlError> {
        self.bytes = self.bytes.checked_sub(n).ok_or_else(corrupt)?;
        self.meter.sub(n);
        Ok(())
    }
}

impl<T: Weigh + Clone> Clone for Leaf<T> {
    fn clone(&self) -> Self {
        self.meter.add(self.bytes);
        Leaf { items: self.items.clone(), bytes: self.bytes, meter: self.meter.clone() }
    }
}

impl<T: Weigh> Drop for Leaf<T> {
    fn drop(&mut self) { self.meter.sub(self.bytes); }
}

/// Two binary searches for a point. Only the directory and touched
/// leaves are copied. Sequential inserts split the last leaf in half.
struct Pages<K,V>(Vec<Arc<Leaf<(K,V)>>>) where (K,V): Weigh;

impl<K,V> Clone for Pages<K,V> where (K,V): Weigh {
    fn clone(&self) -> Self { Pages(self.0.clone()) }
}

impl<K: Ord + Clone,V: Clone> Pages<K,V> where (K,V): Weigh + Clone {
    fn page(&self, key: &K) -> usize {
        match self.0.binary_search_by(|p| p.items.last().map_or(std::cmp::Ordering::Less, |(k,_)| k.cmp(key))) {
            Ok(i) | Err(i) => i,
        }
    }

    fn get(&self, key: &K) -> Option<&V> {
        let p = &self.0.get(self.page(key))?.items;
        p.get(p.binary_search_by(|(k,_)| k.cmp(key)).ok()?).map(|(_,v)| v)
    }

    fn entries(&self) -> impl DoubleEndedIterator<Item=&(K,V)> {
        self.0.iter().flat_map(|p| p.items.iter())
    }

    fn change(&mut self, key: K, value: Option<V>, meter: &Arc<Meter>) -> Result<Option<V>,SqlError> {
        if self.0.is_empty() { self.0.push(Arc::new(Leaf { items: Vec::new(), bytes: 0, meter: meter.clone() })); }
        let i = self.page(&key).min(self.0.len().saturating_sub(1));
        let slot = self.0.get_mut(i).ok_or_else(corrupt)?;
        // A private directory copies a published leaf onto its own meter
        // before editing, even when it happens to hold the last reference.
        if !Arc::ptr_eq(&slot.meter,meter) {
            meter.add(slot.bytes);
            *slot = Arc::new(Leaf { items: slot.items.clone(), bytes: slot.bytes, meter: meter.clone() });
        }
        let page = Arc::make_mut(slot);
        let pos = page.items.binary_search_by(|(k,_)| k.cmp(&key));
        let old = match (pos,value) {
            (Ok(n),Some(v)) => {
                let slot = page.items.get_mut(n).ok_or_else(corrupt)?;
                let before = slot.weight();
                let old = std::mem::replace(&mut slot.1,v);
                let after = slot.weight();
                page.shrink(before)?;
                page.grow(after)?;
                Some(old)
            }
            (Ok(n),None) if n < page.items.len() => {
                let entry = page.items.remove(n);
                page.shrink(entry.weight())?;
                Some(entry.1)
            }
            (Err(n),Some(v)) if n <= page.items.len() => {
                let entry = (key,v);
                page.grow(entry.weight())?;
                page.items.insert(n,entry);
                None
            }
            _ => return Err(corrupt()),
        };
        if page.items.is_empty() { self.0.remove(i); }
        else if page.items.len() > 128 {
            // Moving entries between two unshared leaves leaves the meter unchanged.
            let tail = page.items.split_off(64);
            let moved = tail.iter().try_fold(0usize, |n,e| n.checked_add(e.weight())).ok_or_else(corrupt)?;
            page.bytes = page.bytes.checked_sub(moved).ok_or_else(corrupt)?;
            let leaf = Leaf { items: tail, bytes: moved, meter: page.meter.clone() };
            self.0.insert(i.checked_add(1).ok_or_else(corrupt)?, Arc::new(leaf));
        }
        Ok(old)
    }
}

#[derive(Clone)]
struct Index {
    spec: Spec,
    pairs: Pages<Pair,()>,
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
    next: u64,
    rows: BTreeMap<u32,Pages<Tid,Tuple>>,
    indexes: BTreeMap<u32,Index>,
    sizes: BTreeMap<u32,i64>,
    /// The physical file that each committed relation was read from.
    files: BTreeMap<u32,u32>,
    /// The catalog entries of this database and the cluster's.
    catalog: Arc<Definitions>,
    /// Logical size of the complete image, shared leaves included.
    bytes: usize,
    meter: Arc<Meter>,
    /// Pool of all private write sets forked from this lineage.
    private: Arc<Meter>,
}

impl Image {
    /// Compare complete physical order at the same installer boundary.
    /// No SQL, volatile expression or policy is evaluated a second time.
    fn check(&self, state: &State, space: u32) -> Result<(),SqlError> {
        let phys = |rel: &u32| state.names.phys(space,*rel).ok_or_else(corrupt);
        for (rel,pages) in &self.rows {
            let mut rows = pages.entries();
            crate::spill::scan(&**state.heaps.get(&phys(rel)?).ok_or_else(corrupt)?, |tid,row| {
                let (t,(_,bytes)) = rows.next().ok_or_else(corrupt)?;
                if *t != tid || bytes.as_slice() != row { return Err(corrupt()); }
                Ok(())
            })?;
            if rows.next().is_some() { return Err(corrupt()); }
        }
        for (rel,index) in &self.indexes {
            let mut pairs = index.pairs.entries();
            state.trees.get(&phys(rel)?).ok_or_else(corrupt)?.range_isolated(
                Bound::Unbounded,Bound::Unbounded,Direction::Forward,|key,tid| {
                    let ((k,t),_) = pairs.next().ok_or_else(corrupt)?;
                    if k.as_slice() != key || *t != tid { return Err(corrupt()); }
                    Ok(true)
                })?;
            if pairs.next().is_some() { return Err(corrupt()); }
        }
        Ok(())
    }

    /// Grow the logical size. The limit applies to the image's meter:
    /// for a published image the shared meter, which already holds the
    /// published root and every pinned one; for a private image only that
    /// transaction's own copies, and then the private pool is capped too.
    /// `usize::MAX` means unlimited (a REPEATABLE READ private set).
    fn charge(&mut self, n: usize, limit: usize) -> Result<(),SqlError> {
        self.bytes = self.bytes.checked_add(n).ok_or_else(full)?;
        if self.meter.live() > limit { return Err(full()); }
        if limit != usize::MAX {
            if let Some(pool) = &self.meter.parent {
                if pool.live() > pool.cap { return Err(full()); }
            }
        }
        Ok(())
    }

    fn apply(&mut self, edit: &Edit, limit: usize) -> Result<(),SqlError> {
        let meter = self.meter.clone();
        match edit {
            Edit::Row(rel,old,new) => {
                let id = if let Some(tid) = old {
                    let (id,bytes) = self.rows.get_mut(rel).ok_or_else(corrupt)?
                        .change(*tid,None,&meter)?.ok_or_else(corrupt)?;
                    self.bytes = self.bytes.checked_sub(bytes.len().saturating_add(192)).ok_or_else(corrupt)?;
                    id
                } else {
                    self.next = self.next.checked_add(1).ok_or_else(exhausted)?;
                    RowId { incarnation: *rel, generation: self.generation, slot: self.next }
                };
                if let Some((tid,bytes)) = new {
                    let old = self.rows.get_mut(rel).ok_or_else(corrupt)?
                        .change(*tid,Some((id,Arc::new(bytes.clone()))),&meter)?;
                    if old.is_some() { return Err(corrupt()); }
                    self.charge(bytes.len().saturating_add(192),limit)?;
                }
            }
            Edit::Pair(rel,key,tid,add) => {
                let index = self.indexes.get_mut(rel).ok_or_else(corrupt)?;
                if index.pairs.change((key.clone(),*tid),add.then_some(()),&meter)?.is_some() == *add {
                    return Err(corrupt());
                }
                if *add { self.charge(key.len().saturating_add(112),limit)?; }
                else { self.bytes = self.bytes.checked_sub(key.len().saturating_add(112)).ok_or_else(corrupt)?; }
            }
            Edit::Create(rel,spec) => {
                if self.sizes.insert(*rel,0).is_some() { return Err(corrupt()); }
                match spec {
                    Some(spec) => { self.indexes.insert(*rel,Index { spec: (**spec).clone(), pairs: Pages(Vec::new()) }); }
                    None => { self.rows.insert(*rel,Pages(Vec::new())); }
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
            for e in rows.entries() { self.bytes = self.bytes.saturating_sub(e.weight()); }
        }
        if let Some(index) = self.indexes.remove(&rel) {
            for e in index.pairs.entries() { self.bytes = self.bytes.saturating_sub(e.weight()); }
        }
        self.bytes = self.bytes.saturating_sub(512);
    }

    /// Directory memory is never shared between roots.
    fn directory(&self) -> usize {
        let pages = self.rows.values().map(|p| p.0.len())
            .chain(self.indexes.values().map(|i| i.pairs.0.len()))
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
    shadow: bool,
}

impl Budget {
    /// Private write sets draw on a separate pool of the same size, so a
    /// large writer can neither disable the published image nor exhaust
    /// the reader budget.
    pub fn new(limit: usize) -> Self { Self { total: limit, share: Arc::new(AtomicUsize::new(limit)),
        // A hard cap on the images of all databases together: an image
        // charge fails once the cluster meter passes it, whatever the
        // database's own share (see docs/databases.md).
        meter: Arc::new(Meter { cap: limit, ..Meter::default() }),
        private: Arc::new(Meter { cap: limit, ..Meter::default() }),
        shadow: std::env::var("RATTLEDB_SNAPSHOT_CHECK").is_ok() } }
    /// A database's budget: its own meter, whose parent is this one's,
    /// so the cluster meter still sees every root. Private write sets
    /// share the cluster pool.
    pub fn space(&self) -> Self {
        Self { total: self.total, share: Arc::new(AtomicUsize::new(self.total)),
            meter: Arc::new(Meter { parent: Some(self.meter.clone()), ..Meter::default() }),
            private: self.private.clone(), shadow: self.shadow }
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
    pub fn peak(&self) -> usize { self.meter.peak.lock().map_or(0, |p| *p) }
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
    fn drop(&mut self) { self.image.meter.sub(self.charge); }
}

#[derive(Clone)]
pub struct SnapshotGuard(Arc<Root>);

impl SnapshotGuard {
    pub fn changes(&self) -> &ChangeBatch { &self.0.changes }
    /// Logical size, counting leaves shared with other roots.
    pub fn bytes(&self) -> usize { self.0.logical }
    /// The physical file behind `rel` when this image read it.
    pub(crate) fn file(&self, rel: u32) -> Option<u32> { self.0.image.files.get(&rel).copied() }
    pub fn row_id(&self, rel: u32, tid: Tid) -> Option<RowId> {
        self.0.image.rows.get(&rel)?.get(&tid).map(|r| r.0)
    }

    /// The addresses of the rows of `rel` whose identities, as (generation,
    /// slot), are in `wanted`, each with the value given there.
    pub(crate) fn places(&self, rel: u32, wanted: &BTreeMap<(u64,u64),u8>) -> Vec<(Tid,u8)> {
        let Some(rows) = self.0.image.rows.get(&rel) else { return Vec::new(); };
        rows.entries().filter_map(|(tid,row)| wanted.get(&(row.0.generation,row.0.slot)).map(|m| (*tid,*m))).collect()
    }

    /// The encoded keys under which `index` holds the rows at `tids`.
    pub(crate) fn keys_of(&self, index: u32, tids: &BTreeSet<Tid>) -> Vec<(Tid,Vec<u8>)> {
        let Some(index) = self.0.image.indexes.get(&index) else { return Vec::new(); };
        index.pairs.entries().filter(|((_,tid),_)| tids.contains(tid)).map(|((key,tid),_)| (*tid,key.clone())).collect()
    }

    /// The address that `index` holds under the encoded key.
    pub(crate) fn key_tid(&self, index: u32, key: &[u8]) -> Option<Tid> {
        let pairs = &self.0.image.indexes.get(&index)?.pairs;
        let start = pairs.page(&(key.to_vec(),(0,0)));
        pairs.0.iter().skip(start).flat_map(|p| p.items.iter()).map(|((k,tid),_)| (k,*tid))
            .find(|(k,_)| k.as_slice() >= key).filter(|(k,_)| k.as_slice() == key).map(|(_,tid)| tid)
    }

    /// A new meter for one transaction's private write set.
    pub(crate) fn private_meter(&self) -> Arc<Meter> {
        Arc::new(Meter { parent: Some(self.0.image.private.clone()), ..Meter::default() })
    }

    /// A private directory shares leaves with its base until first edit.
    /// Its directory and every leaf it copies are charged to `meter`.
    pub(crate) fn fork(&self,meter:&Arc<Meter>) -> Result<Self,SqlError> {
        let mut image = self.0.image.clone();
        image.meter = meter.clone();
        let charge = image.directory();
        let prior = self.changes();
        let changes = ChangeBatch { xid:0, csn:prior.csn, end:prior.end, schema:prior.schema,
            reset:false, edits:Vec::new() };
        image.meter.add(charge);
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

    /// The same byte allocation survives exactly while that version does.
    /// Even a no-op UPDATE allocates a fresh version. A move keeps the ID.
    pub(crate) fn follow(&self, prior:&Self,rel:u32,tid:Tid) -> Result<Option<(Tid,bool)>,SqlError> {
        let (id,old) = prior.0.image.rows.get(&rel).and_then(|p|p.get(&tid)).ok_or_else(corrupt)?;
        let rows = self.0.image.rows.get(&rel).ok_or_else(locks::stale)?;
        if let Some((now,bytes)) = rows.get(&tid) {
            if now == id { return Ok(Some((tid,!Arc::ptr_eq(old,bytes)))); }
        }
        Ok(rows.entries().find(|(_,pair)| pair.0 == *id).map(|(t,_)|(*t,true)))
    }

    /// Whether `other` holds exactly this root's version of the row at `tid`.
    pub(crate) fn same_version(&self, other:&Self, rel:u32, tid:Tid) -> bool {
        let mine = self.0.image.rows.get(&rel).and_then(|p|p.get(&tid));
        let theirs = other.0.image.rows.get(&rel).and_then(|p|p.get(&tid));
        match (mine,theirs) {
            (Some((a,x)),Some((b,y))) => a == b && Arc::ptr_eq(x,y),
            _ => false,
        }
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
        self.0.image.rows.get(&rel).ok_or_else(corrupt)?.get(&tid)
            .map(|(_,v)| decode_row(v)).transpose()
    }

    pub(crate) fn stamp(&self, rel: u32, tid: Tid) -> Result<u32,SqlError> {
        match self.0.image.rows.get(&rel).ok_or_else(corrupt)?.get(&tid) {
            Some((_,bytes)) => crate::codec::stamp(bytes),
            None => Ok(crate::codec::FROZEN_XID),
        }
    }

    /// Sequence heaps are read through crate::sequence, never the image.
    pub(crate) fn visit<F>(&self, rel: u32, mut visit: F) -> Result<(),SqlError>
    where F: FnMut(Tid,Vec<Value>) -> Result<bool,SqlError> {
        for (tid,(_,bytes)) in self.0.image.rows.get(&rel).ok_or_else(corrupt)?.entries() {
            if !visit(*tid,decode_row(bytes)?)? { return Ok(()); }
        }
        Ok(())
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
        let start = pred.low.as_ref().map_or(0, |a| index.pairs.page(&(a.clone(),(0,0))));
        let mut pages = index.pairs.0.iter().skip(start);
        while let Some(p) = if backward { pages.next_back() } else { pages.next() } {
            let mut rows = p.items.iter();
            while let Some(((k,tid),_)) = if backward { rows.next_back() } else { rows.next() } {
                if let Some(a) = &pred.low {
                    if k < a || (!pred.lo_inc && k.starts_with(a)) {
                        if backward { return Ok(()); }
                        continue;
                    }
                }
                if let Some(b) = &pred.high {
                    if k >= b && (!k.starts_with(b) || !pred.hi_inc) {
                        if !backward { return Ok(()); }
                        continue;
                    }
                }
                if !visit(k,*tid)? { return Ok(()); }
            }
        }
        Ok(())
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
                generation: csn, next: 0, bytes: 0,
                meter: budget.meter.clone(), private: budget.private.clone() },
        };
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
                image.indexes.insert(rel,Index { spec, pairs: Pages(Vec::new()) });
                tree.range_isolated(Bound::Unbounded,Bound::Unbounded,Direction::Forward,|key,tid| {
                    image.apply(&Edit::Pair(rel,key.to_vec(),tid,true),limit)?;
                    Ok(true)
                })?;
            } else {
                image.rows.insert(rel,Pages(Vec::new()));
                crate::spill::scan(h, |tid,row| image.apply(&Edit::Row(rel,None,Some((tid,row.to_vec()))),limit))?;
            }
        }
        if budget.shadow { image.check(&s,space)?; }
        let charge = image.directory().checked_add(self.journal.bytes).ok_or_else(full)?;
        let logical = image.bytes.checked_add(self.journal.bytes).ok_or_else(full)?;
        let changes = ChangeBatch { xid: self.xid, csn, end: 0, schema, reset, edits: Vec::new() };
        // From here the root's drop returns its own charge.
        budget.meter.add(charge);
        let mut root = Root { image, charge, logical, changes };
        // The directory counts against the cluster cap too.
        let pool = budget.meter.parent.as_ref().filter(|_| limit != usize::MAX);
        if budget.meter.live() > limit || pool.map_or(false, |p| p.live() > p.cap) { return Err(full()); }
        budget.meter.note_peak();
        root.changes.edits = std::mem::take(&mut self.journal.edits);
        Ok(SnapshotGuard(Arc::new(root)))
    }
}
