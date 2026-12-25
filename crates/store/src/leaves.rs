//! The sorted, shared leaves of a snapshot image, and the memory they take.
//!
//! A published leaf never changes: a writer copies it first. So what it holds
//! can be in memory, in the scratch file or in both, and a root that is over
//! its budget only has to forget the leaves that nobody has read lately.
use crate::scratch::{Place, Scratch};
use crate::{corrupt, RowId, SqlError, Tid};
use crate::codec::Input;
use std::cmp::Ordering as Order;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};

fn full() -> SqlError { SqlError::new("53200", "snapshot budget exhausted".to_string()) }
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_,T> { m.lock().unwrap_or_else(|e| e.into_inner()) }

/// A leaf is split beyond this many entries or bytes.
const ENTRIES: usize = 128;
const BYTES: usize = 256 * 1024;
/// What a leaf takes when its entries are in the scratch file only.
pub(crate) const SHELL: usize = 224;

/// Memory held by all live roots. A leaf is charged once however many
/// roots share it: when it is built, copied or read back, and released on
/// its last drop or when its entries leave memory. Pinned old roots
/// therefore cost only the leaves they no longer share with newer ones.
///
/// A private write set has its own meter, so it never consumes the reader
/// budget. Its parent is the pool shared by all private sets; `cap`
/// bounds that pool.
pub(crate) struct Meter {
    live: AtomicUsize,
    peak: Mutex<usize>,
    pub(crate) parent: Option<Arc<Meter>>,
    pub(crate) cap: usize,
}

impl Meter {
    pub(crate) fn new(cap: usize, parent: Option<Arc<Meter>>) -> Meter {
        Meter { live: AtomicUsize::new(0), peak: Mutex::new(0), parent, cap }
    }

    pub(crate) fn add(&self, n: usize) {
        self.live.fetch_add(n, Ordering::Relaxed);
        if let Some(p) = &self.parent { p.add(n); }
    }
    pub(crate) fn sub(&self, n: usize) {
        self.live.fetch_sub(n, Ordering::Relaxed);
        if let Some(p) = &self.parent { p.sub(n); }
    }
    pub(crate) fn live(&self) -> usize { self.live.load(Ordering::Relaxed) }
    pub(crate) fn peak(&self) -> usize { *lock(&self.peak) }
    pub(crate) fn note_peak(&self) {
        let live = self.live();
        let mut peak = lock(&self.peak);
        *peak = (*peak).max(live);
        drop(peak);
        if let Some(p) = &self.parent { p.note_peak(); }
    }
}

/// One entry of a leaf.
pub(crate) trait Entry: Clone {
    type Key: Ord + Clone;
    fn key(&self) -> &Self::Key;
    /// An estimate: the encoded payload plus allocation overhead.
    fn weight(&self) -> usize;
    /// The number of the change that made it, 0 where nobody asks.
    fn version(&self) -> u64;
    fn write(&self, out: &mut Vec<u8>);
    fn read(from: &mut Input) -> Result<Self,SqlError>;
    fn hold(leaf: &Arc<Leaf<Self>>) -> Held;
}

/// A row's identity, the number of the change that made this version of it,
/// and its encoded values.
pub(crate) type Tuple = (RowId,u64,Arc<Vec<u8>>);
pub(crate) type Row = (Tid,Tuple);
pub(crate) type Pair = ((Vec<u8>,Tid),());

fn put_bytes(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend_from_slice(&u64::try_from(bytes.len()).unwrap_or(u64::MAX).to_le_bytes());
    out.extend_from_slice(bytes);
}

fn put_tid(out: &mut Vec<u8>, tid: Tid) {
    out.extend_from_slice(&tid.0.to_le_bytes());
    out.extend_from_slice(&tid.1.to_le_bytes());
}

fn take_bytes(from: &mut Input) -> Result<Vec<u8>,SqlError> {
    let len = usize::try_from(from.long()?).map_err(|_| corrupt())?;
    Ok(from.take(len)?.to_vec())
}

fn take_tid(from: &mut Input) -> Result<Tid,SqlError> { Ok((from.word()?,from.short()?)) }

impl Entry for Row {
    type Key = Tid;
    fn key(&self) -> &Tid { &self.0 }
    fn weight(&self) -> usize { self.1.2.len().saturating_add(200) }
    fn version(&self) -> u64 { self.1.1 }
    fn write(&self, out: &mut Vec<u8>) {
        let (id,version,bytes) = &self.1;
        put_tid(out,self.0);
        out.extend_from_slice(&id.incarnation.to_le_bytes());
        out.extend_from_slice(&id.generation.to_le_bytes());
        out.extend_from_slice(&id.slot.to_le_bytes());
        out.extend_from_slice(&version.to_le_bytes());
        put_bytes(out,bytes);
    }
    fn read(from: &mut Input) -> Result<Row,SqlError> {
        let tid = take_tid(from)?;
        let id = RowId { incarnation: from.word()?, generation: from.long()?, slot: from.long()? };
        let version = from.long()?;
        Ok((tid,(id,version,Arc::new(take_bytes(from)?))))
    }
    fn hold(leaf: &Arc<Leaf<Row>>) -> Held { Held::Rows(Arc::downgrade(leaf)) }
}

impl Entry for Pair {
    type Key = (Vec<u8>,Tid);
    fn key(&self) -> &(Vec<u8>,Tid) { &self.0 }
    fn weight(&self) -> usize { self.0.0.len().saturating_add(112) }
    fn version(&self) -> u64 { 0 }
    fn write(&self, out: &mut Vec<u8>) {
        put_bytes(out,&self.0.0);
        put_tid(out,self.0.1);
    }
    fn read(from: &mut Input) -> Result<Pair,SqlError> {
        let key = take_bytes(from)?;
        Ok(((key,take_tid(from)?),()))
    }
    fn hold(leaf: &Arc<Leaf<Pair>>) -> Held { Held::Pairs(Arc::downgrade(leaf)) }
}

/// A published leaf with its entries in memory, without keeping it alive.
pub(crate) enum Held {
    Rows(Weak<Leaf<Row>>),
    Pairs(Weak<Leaf<Pair>>),
}

/// What became of a leaf whose turn it was. `Full`: the file has no room for it.
enum Turn { Out, Stays, Full }

impl Held {
    fn alive(&self) -> bool {
        match self { Held::Rows(l) => l.strong_count() != 0, Held::Pairs(l) => l.strong_count() != 0 }
    }
    fn turn(&self, scratch: Option<&Scratch>) -> Turn {
        match self {
            Held::Rows(l) => l.upgrade().map_or(Turn::Out, |l| l.turn(scratch)),
            Held::Pairs(l) => l.upgrade().map_or(Turn::Out, |l| l.turn(scratch)),
        }
    }
}

#[derive(Default)]
struct Ring {
    held: VecDeque<Held>,
    /// Look for the dead ones at this length.
    sweep: usize,
}

/// The published leaves of one database, and which of them to forget.
pub(crate) struct Cache {
    pub(crate) meter: Arc<Meter>,
    pub(crate) share: Arc<AtomicUsize>,
    pub(crate) scratch: Option<Arc<Scratch>>,
    ring: Mutex<Ring>,
    broken: AtomicBool,
}

impl Cache {
    pub(crate) fn new(meter: Arc<Meter>, share: Arc<AtomicUsize>, scratch: Option<Arc<Scratch>>) -> Cache {
        Cache { meter, share, scratch, ring: Mutex::default(), broken: AtomicBool::new(false) }
    }

    /// Whether a leaf could not be read back since the last time this was
    /// asked. The image that needs it has to be built again.
    pub(crate) fn failed(&self) -> bool { self.broken.swap(false,Ordering::Relaxed) }

    /// Whether fewer than `spare` bytes are left.
    fn over(&self, spare: usize) -> bool {
        self.meter.live().saturating_add(spare) > self.share.load(Ordering::Relaxed)
            || self.meter.parent.as_ref().map_or(false, |p| p.live().saturating_add(spare) > p.cap)
    }

    fn enter(&self, leaf: Held) {
        // Without a scratch file nothing ever leaves.
        if self.scratch.is_none() { return; }
        let mut ring = lock(&self.ring);
        ring.held.push_back(leaf);
        if ring.held.len() > ring.sweep {
            ring.held.retain(|l| l.alive());
            ring.sweep = ring.held.len().saturating_mul(2).saturating_add(1024);
        }
    }

    /// Forget leaves that nobody has read lately until the budget has some
    /// room again. False if it is still exceeded.
    pub(crate) fn trim(&self) -> bool {
        if !self.over(0) { return true; }
        if self.scratch.is_none() { return false; }
        // Once it is full, only leaves that it already holds can go, and a
        // reader doesn't look through all of them each time.
        let mut scratch = self.scratch.as_deref();
        let spare = self.share.load(Ordering::Relaxed) / 32;
        // Twice around: the first time takes the marks of recent use away.
        let mut left = lock(&self.ring).held.len().saturating_mul(2);
        while left > 0 && self.over(spare) {
            left = left.saturating_sub(1);
            let Some(leaf) = lock(&self.ring).held.pop_front() else { break; };
            match leaf.turn(scratch) {
                Turn::Out => {}
                Turn::Stays => lock(&self.ring).held.push_back(leaf),
                Turn::Full => { scratch = None; left = left.min(4096); lock(&self.ring).held.push_back(leaf); }
            }
        }
        !self.over(0)
    }
}

/// Whose leaves an image makes: `cache` is None for a private write set,
/// whose leaves stay in memory.
#[derive(Clone)]
pub(crate) struct Home {
    pub(crate) meter: Arc<Meter>,
    pub(crate) cache: Option<Arc<Cache>>,
}

struct Body<T> {
    items: Option<Arc<Vec<T>>>,
    place: Option<Place>,
}

pub(crate) struct Leaf<T: Entry> {
    last: T::Key,
    /// No entry has a later version.
    newest: u64,
    bytes: usize,
    home: Home,
    entered: AtomicBool,
    used: AtomicBool,
    body: Mutex<Body<T>>,
}

impl<T: Entry> Drop for Leaf<T> {
    fn drop(&mut self) {
        let body = self.body.get_mut().unwrap_or_else(|e| e.into_inner());
        let bytes = if body.items.is_some() { self.bytes } else { 0 };
        self.home.meter.sub(bytes.saturating_add(SHELL));
        let scratch = self.home.cache.as_ref().and_then(|c| c.scratch.as_ref());
        if let (Some(place),Some(scratch)) = (body.place,scratch) { scratch.free(place); }
    }
}

impl<T: Entry> Leaf<T> {
    fn new(items: Vec<T>, newest: u64, home: &Home) -> Result<Leaf<T>,SqlError> {
        let last = items.last().ok_or_else(corrupt)?.key().clone();
        let bytes = items.iter().try_fold(0usize, |n,e| n.checked_add(e.weight())).ok_or_else(corrupt)?;
        home.meter.add(bytes.saturating_add(SHELL));
        Ok(Leaf { last, newest, bytes, home: home.clone(), entered: AtomicBool::new(false), used: AtomicBool::new(true),
            body: Mutex::new(Body { items: Some(Arc::new(items)), place: None }) })
    }

    /// The entries. A scan leaves no mark of use, so that one pass over a
    /// large table doesn't push out what others read again and again.
    fn load(this: &Arc<Self>, scan: bool) -> Result<Arc<Vec<T>>,SqlError> {
        if !scan && !this.used.load(Ordering::Relaxed) { this.used.store(true,Ordering::Relaxed); }
        let mut body = lock(&this.body);
        if let Some(items) = &body.items { return Ok(items.clone()); }
        let cache = this.home.cache.as_ref().ok_or_else(corrupt)?;
        let scratch = cache.scratch.as_ref().ok_or_else(corrupt)?;
        let read = scratch.read(body.place.ok_or_else(corrupt)?).and_then(|bytes| decode(&bytes));
        if read.is_err() { cache.broken.store(true,Ordering::Relaxed); }
        let items = Arc::new(read?);
        this.home.meter.add(this.bytes);
        body.items = Some(items.clone());
        drop(body);
        cache.enter(T::hold(this));
        cache.trim();
        Ok(items)
    }

    /// Forget the entries, unless they were read since the last turn.
    fn turn(&self, scratch: Option<&Scratch>) -> Turn {
        if self.used.swap(false,Ordering::Relaxed) { return Turn::Stays; }
        // Somebody reads it just now.
        let Ok(mut body) = self.body.try_lock() else { return Turn::Stays; };
        let Some(items) = body.items.clone() else { return Turn::Out; };
        if body.place.is_none() {
            let Some(place) = scratch.and_then(|s| s.write(&encode(&items))) else { return Turn::Full; };
            body.place = Some(place);
        }
        body.items = None;
        drop(body);
        self.home.meter.sub(self.bytes);
        Turn::Out
    }
}

fn encode<T: Entry>(items: &[T]) -> Vec<u8> {
    let mut out = Vec::new();
    for e in items { e.write(&mut out); }
    out
}

fn decode<T: Entry>(bytes: &[u8]) -> Result<Vec<T>,SqlError> {
    let mut from = Input(bytes);
    let mut items = Vec::new();
    while !from.0.is_empty() { items.push(T::read(&mut from)?); }
    Ok(items)
}

/// Two binary searches for a point. Only the directory and touched
/// leaves are copied. Sequential inserts split the last leaf in half.
pub(crate) struct Pages<T: Entry> {
    list: Vec<Arc<Leaf<T>>>,
    /// Keys in the leaves made here that `publish` hasn't handed out yet.
    made: Vec<T::Key>,
}

impl<T: Entry> Clone for Pages<T> {
    fn clone(&self) -> Self { Pages { list: self.list.clone(), made: self.made.clone() } }
}

impl<T: Entry> Default for Pages<T> {
    fn default() -> Self { Pages { list: Vec::new(), made: Vec::new() } }
}

impl<T: Entry> Pages<T> {
    pub(crate) fn len(&self) -> usize { self.list.len() }

    /// What the entries weigh, in memory or not.
    pub(crate) fn bytes(&self) -> usize {
        let mut n = 0usize;
        for leaf in &self.list { n = n.saturating_add(leaf.bytes); }
        n
    }

    fn page(&self, key: &T::Key) -> usize {
        match self.list.binary_search_by(|l| l.last.cmp(key)) { Ok(i) | Err(i) => i }
    }

    pub(crate) fn get(&self, key: &T::Key) -> Result<Option<T>,SqlError> {
        let Some(leaf) = self.list.get(self.page(key)) else { return Ok(None); };
        let items = Leaf::load(leaf,false)?;
        let Ok(n) = items.binary_search_by(|e| e.key().cmp(key)) else { return Ok(None); };
        Ok(items.get(n).cloned())
    }

    /// Visit the entries in order while `each` returns true.
    pub(crate) fn scan<F>(&self, mut each: F) -> Result<(),SqlError> where F: FnMut(&T) -> Result<bool,SqlError> {
        for leaf in &self.list {
            for e in Leaf::load(leaf,true)?.iter() { if !each(e)? { return Ok(()); } }
        }
        Ok(())
    }

    /// Visit the entries of the leaves that may hold one later than
    /// `version` while `each` returns true.
    pub(crate) fn since<F>(&self, version: u64, mut each: F) -> Result<(),SqlError> where F: FnMut(&T) -> Result<bool,SqlError> {
        for leaf in &self.list {
            if leaf.newest <= version { continue; }
            for e in Leaf::load(leaf,false)?.iter() { if !each(e)? { return Ok(()); } }
        }
        Ok(())
    }

    /// Visit the entries from the leaf where `from` belongs while `each`
    /// returns true; backwards, from the end down to that leaf.
    pub(crate) fn walk<F>(&self, from: Option<&T::Key>, backward: bool, mut each: F) -> Result<(),SqlError>
    where F: FnMut(&T) -> Result<bool,SqlError> {
        let start = from.map_or(0, |k| self.page(k));
        let mut leaves = self.list.iter().skip(start);
        while let Some(leaf) = if backward { leaves.next_back() } else { leaves.next() } {
            let items = Leaf::load(leaf,false)?;
            let mut rows = items.iter();
            while let Some(e) = if backward { rows.next_back() } else { rows.next() } {
                if !each(e)? { return Ok(()); }
            }
        }
        Ok(())
    }

    /// The entries one by one, to compare with another order of them.
    pub(crate) fn cursor(&self) -> Cursor<'_,T> { Cursor { leaves: self.list.iter(), items: None, next: 0 } }

    /// Replace, add or take away the entry under `key`; the one before.
    pub(crate) fn change(&mut self, key: &T::Key, value: Option<T>, home: &Home) -> Result<Option<T>,SqlError> {
        let Some(end) = self.list.len().checked_sub(1) else {
            let value = value.ok_or_else(corrupt)?;
            let version = value.version();
            self.append(Leaf::new(vec![value],version,home)?);
            return Ok(None);
        };
        let i = self.page(key).min(end);
        let slot = self.list.get_mut(i).ok_or_else(corrupt)?;
        // A private directory copies a published leaf onto its own meter
        // before editing, even when it happens to hold the last reference.
        // One that was handed to the cache may be in the scratch file only,
        // so it is copied too, also by the image that made it.
        if !Arc::ptr_eq(&slot.home.meter,&home.meter) || slot.entered.load(Ordering::Relaxed) || Arc::get_mut(slot).is_none() {
            let copy = Leaf::new(Leaf::load(slot,false)?.to_vec(),slot.newest,home)?;
            self.made.push(copy.last.clone());
            *slot = Arc::new(copy);
        }
        let leaf = Arc::get_mut(slot).ok_or_else(corrupt)?;
        let version = value.as_ref().map_or(0, |e| e.version());
        let gain = value.as_ref().map_or(0, |e| e.weight());
        let body = leaf.body.get_mut().unwrap_or_else(|e| e.into_inner());
        let items = Arc::make_mut(body.items.as_mut().ok_or_else(corrupt)?);
        let old = match (items.binary_search_by(|e| e.key().cmp(key)),value) {
            (Ok(n),Some(v)) => Some(std::mem::replace(items.get_mut(n).ok_or_else(corrupt)?,v)),
            (Ok(n),None) if n < items.len() => Some(items.remove(n)),
            (Err(n),Some(v)) if n <= items.len() => { items.insert(n,v); None }
            _ => return Err(corrupt()),
        };
        let loss = old.as_ref().map_or(0, |e| e.weight());
        let bytes = leaf.bytes.checked_add(gain).and_then(|n| n.checked_sub(loss)).ok_or_else(corrupt)?;
        let end = items.last().map(|e| e.key().clone());
        let split = items.len() > ENTRIES || bytes > BYTES && items.len() > 1;
        leaf.home.meter.add(gain);
        leaf.home.meter.sub(loss);
        leaf.bytes = bytes;
        leaf.newest = leaf.newest.max(version);
        let Some(end) = end else { self.list.remove(i); return Ok(old); };
        if end != leaf.last {
            // The key by which `publish` finds this leaf may be gone.
            self.made.push(end.clone());
            leaf.last = end;
        }
        if split { self.split(i)?; }
        Ok(old)
    }

    fn append(&mut self, leaf: Leaf<T>) {
        self.made.push(leaf.last.clone());
        self.list.push(Arc::new(leaf));
    }

    /// Divide leaf `i`, which nobody else has.
    fn split(&mut self, i: usize) -> Result<(),SqlError> {
        let leaf = self.list.get(i).ok_or_else(corrupt)?;
        let items = Leaf::load(leaf,false)?;
        let (head,tail) = items.split_at_checked(items.len() / 2).ok_or_else(corrupt)?;
        let (newest,home) = (leaf.newest,leaf.home.clone());
        let head = Leaf::new(head.to_vec(),newest,&home)?;
        let tail = Leaf::new(tail.to_vec(),newest,&home)?;
        drop(items);
        self.made.push(head.last.clone());
        self.made.push(tail.last.clone());
        *self.list.get_mut(i).ok_or_else(corrupt)? = Arc::new(head);
        self.list.insert(i.saturating_add(1),Arc::new(tail));
        Ok(())
    }

    /// Let the leaves made since the last call leave memory. One that is
    /// changed after this is copied first, like any that others may read.
    pub(crate) fn publish(&mut self, cache: &Cache) {
        for key in std::mem::take(&mut self.made) {
            let Some(leaf) = self.list.get(self.page(&key)) else { continue; };
            if !leaf.entered.swap(true,Ordering::Relaxed) { cache.enter(T::hold(leaf)); }
        }
    }
}

pub(crate) struct Cursor<'a,T: Entry> {
    leaves: std::slice::Iter<'a,Arc<Leaf<T>>>,
    items: Option<Arc<Vec<T>>>,
    next: usize,
}

impl<T: Entry> Cursor<'_,T> {
    pub(crate) fn next(&mut self) -> Result<Option<T>,SqlError> {
        loop {
            if let Some(e) = self.items.as_ref().and_then(|v| v.get(self.next)) {
                self.next = self.next.saturating_add(1);
                return Ok(Some(e.clone()));
            }
            let Some(leaf) = self.leaves.next() else { return Ok(None); };
            self.items = Some(Leaf::load(leaf,true)?);
            self.next = 0;
        }
    }
}

/// Builds the leaves of a whole relation from its entries in order, half
/// full like those that inserts leave behind.
pub(crate) struct Builder<T: Entry> {
    pub(crate) pages: Pages<T>,
    items: Vec<T>,
    bytes: usize,
    newest: u64,
}

impl<T: Entry> Builder<T> {
    pub(crate) fn new() -> Self { Builder { pages: Pages::default(), items: Vec::new(), bytes: 0, newest: 0 } }

    pub(crate) fn add(&mut self, e: T, home: &Home) -> Result<(),SqlError> {
        let before = match (self.items.last(),self.pages.list.last()) {
            (Some(last),_) => Some(last.key()),
            (None,Some(leaf)) => Some(&leaf.last),
            (None,None) => None,
        };
        if let Some(k) = before { if k.cmp(e.key()) != Order::Less { return Err(corrupt()); } }
        self.bytes = self.bytes.saturating_add(e.weight());
        self.newest = self.newest.max(e.version());
        self.items.push(e);
        if self.items.len() >= ENTRIES / 2 || self.bytes > BYTES { self.flush(home)?; }
        Ok(())
    }

    fn flush(&mut self, home: &Home) -> Result<(),SqlError> {
        if self.items.is_empty() { return Ok(()); }
        let leaf = Leaf::new(std::mem::take(&mut self.items),self.newest,home)?;
        self.bytes = 0;
        // Nobody has read it, so it is the first to go.
        leaf.used.store(false,Ordering::Relaxed);
        self.pages.append(leaf);
        let Some(cache) = &home.cache else { return Ok(()); };
        self.pages.publish(cache);
        if cache.trim() { Ok(()) } else { Err(full()) }
    }

    pub(crate) fn finish(mut self, home: &Home) -> Result<Pages<T>,SqlError> {
        self.flush(home)?;
        Ok(self.pages)
    }
}
