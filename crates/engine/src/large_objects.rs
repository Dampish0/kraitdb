//! The storage of large objects and the descriptors open on them. A database
//! keeps a heap of 2 kB pages and a heap of metadata, each with a unique
//! index, made by its first large object. They are ordinary heaps, so MVCC,
//! savepoints, the WAL, replication, recovery and database copies need
//! nothing of their own. One catalog record names them.
use super::*;
use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard};
use store::{SnapshotGuard, Tid};
use btree::{Bound, Direction};
use types::Value;

pub(super) const PAGE: u64 = 2048;
/// Page numbers are int4.
pub(super) const LIMIT: u64 = i32::MAX as u64 * PAGE;
/// The largest value one call returns, as PostgreSQL's allocation limit.
const READ_LIMIT: u64 = 0x3fff_ffff;
pub(super) const TAG: u8 = 155;

type Res<T> = Result<T,SqlError>;

#[derive(Clone,Copy)]
pub(super) struct Layout { pages: u32, page_index: u32, meta: u32, meta_index: u32 }

/// The metadata row of one large object.
#[derive(Clone)]
pub(super) struct Meta {
    pub tid: Tid,
    pub oid: u32,
    pub owner: u32,
    /// `None` until privileges are first granted or revoked.
    pub acl: Option<Vec<u8>>,
    pub comment: Option<String>,
}

impl Meta {
    fn row(&self) -> [Value; 4] {
        [Value::Int8(i64::from(self.oid)), Value::Int8(i64::from(self.owner)),
         self.acl.clone().map_or(Value::Null,Value::Bytea), self.comment.clone().map_or(Value::Null,Value::Text)]
    }
}

pub(super) fn corrupt() -> SqlError { SqlError::new("XX001","invalid large object storage".to_string()) }

fn invalid_descriptor(fd: i64) -> SqlError { SqlError::new("42704",format!("invalid large-object descriptor: {}",fd)) }

fn page_spec() -> btree::Spec {
    btree::Spec { name: "pg_largeobject_loid_pn_index".to_string(), unique: true,
        columns: vec![btree::Column::new(Type::Int8,false), btree::Column::new(Type::Int4,false)] }
}

fn meta_spec() -> btree::Spec {
    btree::Spec { name: "pg_largeobject_metadata_oid_index".to_string(), unique: true,
        columns: vec![btree::Column::new(Type::Int8,false)] }
}

/// The catalog record: tag, version, then the four relations.
fn encode(l: Layout) -> Vec<u8> {
    let mut v = vec![TAG,1];
    for n in [l.pages,l.page_index,l.meta,l.meta_index] { v.extend_from_slice(&n.to_le_bytes()); }
    v
}

fn decode(bytes: &[u8]) -> Res<Layout> {
    if bytes.len() != 18 || !bytes.starts_with(&[TAG,1]) { return Err(corrupt()); }
    let word = |i: usize| bytes.get(2 + 4 * i..6 + 4 * i).and_then(|b| <[u8; 4]>::try_from(b).ok())
        .map(u32::from_le_bytes).ok_or_else(corrupt);
    Ok(Layout { pages: word(0)?, page_index: word(1)?, meta: word(2)?, meta_index: word(3)? })
}

/// Opens the indexes that a catalog record names.
pub(super) fn open_record(tx: &store::Txn, bytes: &[u8]) -> Res<Layout> {
    let l = decode(bytes)?;
    tx.open_index(l.page_index,page_spec())?;
    tx.open_index(l.meta_index,meta_spec())?;
    Ok(l)
}

/// Where rows are read from: the transaction, or the root of a read-only
/// descriptor. Visitors only collect, since they may not reenter the store.
#[derive(Clone,Copy)]
pub(super) enum Source<'a> { Live(&'a store::Txn), Frozen(&'a SnapshotGuard) }

impl Source<'_> {
    fn row(self, rel: u32, tid: Tid) -> Res<Option<Vec<Value>>> {
        match self { Source::Live(tx) => tx.get(rel,tid), Source::Frozen(view) => view.read_row(rel,tid) }
    }

    fn tids(self, rel: u32, lo: &[Value], hi: &[Value], direction: Direction, most: usize) -> Res<Vec<Tid>> {
        let mut found = Vec::new();
        let bound = |v| if <[Value]>::is_empty(v) { Bound::Unbounded } else { Bound::Included(v) };
        let visit = |_: &[u8], tid: Tid| { found.push(tid); Ok(found.len() < most) };
        match self {
            Source::Live(tx) => tx.range(rel,bound(lo),bound(hi),direction,visit)?,
            Source::Frozen(view) => view.read_range(rel,bound(lo),bound(hi),direction,visit)?,
        }
        Ok(found)
    }
}

fn page_key(loid: u32, page: i32) -> [Value; 2] { [Value::Int8(i64::from(loid)),Value::Int4(page)] }

fn page_row(source: Source, rel: u32, tid: Tid) -> Res<Option<(i32,Vec<u8>)>> {
    let Some(row) = source.row(rel,tid)? else { return Ok(None); };
    match (row.get(1),row.get(2)) {
        (Some(Value::Int4(n)),Some(Value::Bytea(data))) if *n >= 0 && data.len() as u64 <= PAGE => Ok(Some((*n,data.clone()))),
        _ => Err(corrupt()),
    }
}

/// The stored pages of `loid` numbered `first` to `last`, in order.
fn page_rows(source: Source, l: Layout, loid: u32, first: i32, last: i32) -> Res<Vec<(Tid,i32,Vec<u8>)>> {
    let mut rows = Vec::new();
    for tid in source.tids(l.page_index,&page_key(loid,first),&page_key(loid,last),Direction::Forward,usize::MAX)? {
        if let Some((n,data)) = page_row(source,l.pages,tid)? { rows.push((tid,n,data)); }
    }
    Ok(rows)
}

fn find_page(source: Source, l: Layout, loid: u32, page: i32) -> Res<Option<(Tid,Vec<u8>)>> {
    Ok(page_rows(source,l,loid,page,page)?.into_iter().next().map(|(tid,_,data)| (tid,data)))
}

/// One past the last byte that was written or truncated to.
pub(super) fn size(source: Source, l: Layout, loid: u32) -> Res<u64> {
    let key = [Value::Int8(i64::from(loid))];
    let Some(tid) = source.tids(l.page_index,&key,&key,Direction::Backward,1)?.into_iter().next() else { return Ok(0); };
    Ok(page_row(source,l.pages,tid)?.map_or(0,|(n,data)| n as u64 * PAGE + data.len() as u64))
}

fn page_of(offset: u64) -> Res<i32> { i32::try_from(offset / PAGE).map_err(|_| corrupt()) }

/// At most `length` bytes from `offset`, with zeros where no page is stored.
pub(super) fn read(source: Source, l: Layout, loid: u32, offset: u64, length: u64, end: u64) -> Res<Vec<u8>> {
    let n = length.min(end.saturating_sub(offset));
    if n == 0 { return Ok(Vec::new()); }
    if n > READ_LIMIT { return Err(SqlError::new("54000","large object read request is too large".to_string())); }
    let mut out = vec![0u8; n as usize];
    let last = offset.saturating_add(n - 1);
    for (_,page,data) in page_rows(source,l,loid,page_of(offset)?,page_of(last)?)? {
        let start = page as u64 * PAGE;
        let skip = offset.saturating_sub(start) as usize;
        let at = start.saturating_sub(offset) as usize;
        for (to,from) in out.iter_mut().skip(at).zip(data.iter().skip(skip)) { *to = *from; }
    }
    Ok(out)
}

pub(super) fn meta(source: Source, l: Layout, oid: u32) -> Res<Option<Meta>> {
    let key = [Value::Int8(i64::from(oid))];
    let Some(tid) = source.tids(l.meta_index,&key,&key,Direction::Forward,1)?.into_iter().next() else { return Ok(None); };
    meta_at(source,l,tid)
}

fn meta_at(source: Source, l: Layout, tid: Tid) -> Res<Option<Meta>> {
    let Some(row) = source.row(l.meta,tid)? else { return Ok(None); };
    let id = |v: Option<&Value>| match v { Some(Value::Int8(n)) => u32::try_from(*n).map_err(|_| corrupt()), _ => Err(corrupt()) };
    Ok(Some(Meta { tid, oid: id(row.get(0))?, owner: id(row.get(1))?,
        acl: match row.get(2) { Some(Value::Bytea(b)) => Some(b.clone()), _ => None },
        comment: match row.get(3) { Some(Value::Text(s)) => Some(s.clone()), _ => None } }))
}

/// Every large object, in OID order.
pub(super) fn all(source: Source, l: Layout) -> Res<Vec<Meta>> {
    let mut v = Vec::new();
    for tid in source.tids(l.meta_index,&[],&[],Direction::Forward,usize::MAX)? {
        if let Some(m) = meta_at(source,l,tid)? { v.push(m); }
    }
    Ok(v)
}

/// Every stored page of `loid`.
pub(super) fn pages(source: Source, l: Layout, loid: u32) -> Res<Vec<(Tid,i32,Vec<u8>)>> {
    page_rows(source,l,loid,0,i32::MAX)
}

/// Writes one row in place of `old`, keeping the index on its address.
fn put(tx: &mut store::Txn, heap: u32, index: u32, key: &[Value], old: Option<Tid>, row: &[Value]) -> Res<()> {
    match old {
        Some(tid) => {
            let moved = tx.update(heap,tid,row)?;
            if moved != tid {
                tx.index_edit(index,key,tid,false)?;
                tx.index_edit(index,key,moved,true)?;
            }
        }
        None => {
            let tid = tx.insert(heap,row)?;
            tx.index_edit(index,key,tid,true)?;
        }
    }
    Ok(())
}

fn put_page(tx: &mut store::Txn, l: Layout, loid: u32, page: i32, old: Option<Tid>, data: Vec<u8>) -> Res<()> {
    let row = [Value::Int8(i64::from(loid)),Value::Int4(page),Value::Bytea(data)];
    put(tx,l.pages,l.page_index,&page_key(loid,page),old,&row)
}

pub(super) fn put_meta(tx: &mut store::Txn, l: Layout, m: &Meta, new: bool) -> Res<()> {
    put(tx,l.meta,l.meta_index,&[Value::Int8(i64::from(m.oid))],if new { None } else { Some(m.tid) },&m.row())
}

/// Removes the metadata row and every page.
pub(super) fn remove(tx: &mut store::Txn, l: Layout, m: &Meta) -> Res<()> {
    for (tid,page,_) in pages(Source::Live(tx),l,m.oid)? {
        tx.index_edit(l.page_index,&page_key(m.oid,page),tid,false)?;
        tx.delete(l.pages,tid)?;
    }
    tx.index_edit(l.meta_index,&[Value::Int8(i64::from(m.oid))],m.tid,false)?;
    tx.delete(l.meta,m.tid)
}

/// What a read-only descriptor keeps to go on seeing the object as it was
/// opened: the root of a reader, or in a writer the pages that this
/// transaction has overwritten since.
pub(super) struct Frozen {
    view: Option<SnapshotGuard>,
    size: u64,
    saved: BTreeMap<i32,Option<Vec<u8>>>,
}

pub(super) struct Open {
    pub loid: u32,
    pub offset: u64,
    pub write: bool,
    seq: u64,
    pub frozen: Option<Frozen>,
}

#[derive(Default)]
pub(super) struct State {
    slots: Vec<Option<Open>>,
    opened: u64,
    layout: Option<Layout>,
}

/// The open descriptors of the session's transaction.
#[derive(Default)]
pub(super) struct Descriptors { state: Mutex<State> }

impl Descriptors {
    fn lock(&self) -> MutexGuard<'_,State> { self.state.lock().unwrap_or_else(|e| e.into_inner()) }

    /// Descriptors opened from here on are closed by `rewind`.
    pub(super) fn mark(&self) -> u64 { self.lock().opened }

    pub(super) fn rewind(&self, mark: u64) {
        for slot in self.lock().slots.iter_mut() {
            if slot.as_ref().is_some_and(|o| o.seq >= mark) { *slot = None; }
        }
    }

    pub(super) fn close_all(&self) { self.lock().slots.clear(); }

    /// Positions, for a statement that runs again under the installer.
    pub(super) fn offsets(&self) -> Vec<(u64,u64)> {
        self.lock().slots.iter().flatten().map(|o| (o.seq,o.offset)).collect()
    }

    pub(super) fn restore_offsets(&self, offsets: &[(u64,u64)]) {
        for open in self.lock().slots.iter_mut().flatten() {
            if let Some(&(_,at)) = offsets.iter().find(|(seq,_)| *seq == open.seq) { open.offset = at; }
        }
    }

    pub(super) fn open(&self, loid: u32, write: bool, frozen: Option<Frozen>) -> Res<i32> {
        let mut state = self.lock();
        let at = state.slots.iter().position(|s| s.is_none()).unwrap_or(state.slots.len());
        let fd = i32::try_from(at).map_err(|_| corrupt())?;
        let open = Some(Open { loid, offset: 0, write, seq: state.opened, frozen });
        state.opened += 1;
        match state.slots.get_mut(at) { Some(slot) => *slot = open, None => state.slots.push(open) }
        Ok(fd)
    }

    /// Runs `f` on the descriptor `fd`.
    pub(super) fn with<T>(&self, fd: i64, f: impl FnOnce(&mut Open) -> Res<T>) -> Res<T> {
        let mut state = self.lock();
        let open = usize::try_from(fd).ok().and_then(|i| state.slots.get_mut(i)).and_then(|s| s.as_mut())
            .ok_or_else(|| invalid_descriptor(fd))?;
        f(open)
    }

    pub(super) fn close(&self, fd: i64) -> Res<()> {
        let mut state = self.lock();
        match usize::try_from(fd).ok().and_then(|i| state.slots.get_mut(i)) {
            Some(slot) if slot.is_some() => { *slot = None; Ok(()) }
            _ => Err(invalid_descriptor(fd)),
        }
    }

    fn close_object(&self, loid: u32) {
        for slot in self.lock().slots.iter_mut() {
            if slot.as_ref().is_some_and(|o| o.loid == loid) { *slot = None; }
        }
    }

    /// Before pages of `loid` change, the frozen descriptors without a root
    /// of their own keep what they saw.
    fn preserve(&self, loid: u32, before: &[(i32,Option<Vec<u8>>)]) {
        for open in self.lock().slots.iter_mut().flatten() {
            if open.loid != loid { continue; }
            let Some(frozen) = &mut open.frozen else { continue; };
            if frozen.view.is_some() { continue; }
            for (page,data) in before {
                if !frozen.saved.contains_key(page) { frozen.saved.insert(*page,data.clone()); }
            }
        }
    }
}

impl Frozen {
    pub(super) fn new(tx: &store::Txn, l: Layout, loid: u32) -> Res<Frozen> {
        let view = tx.root();
        let size = size(Source::Live(tx),l,loid)?;
        Ok(Frozen { view, size, saved: BTreeMap::new() })
    }

    pub(super) fn size(&self) -> u64 { self.size }

    pub(super) fn read(&self, tx: &store::Txn, l: Layout, loid: u32, offset: u64, length: u64) -> Res<Vec<u8>> {
        if let Some(view) = &self.view { return read(Source::Frozen(view),l,loid,offset,length,self.size); }
        let mut out = read(Source::Live(tx),l,loid,offset,length.min(self.size.saturating_sub(offset)),u64::MAX)?;
        for (&page,data) in &self.saved {
            let start = page as u64 * PAGE;
            let skip = offset.saturating_sub(start) as usize;
            let at = start.saturating_sub(offset) as usize;
            if skip as u64 >= PAGE { continue; }
            let count = PAGE as usize - skip;
            let data = data.as_deref().unwrap_or(&[]);
            for (i,to) in out.iter_mut().skip(at).take(count).enumerate() {
                *to = data.get(skip + i).copied().unwrap_or(0);
            }
        }
        Ok(out)
    }
}

impl Engine {
    /// The relations of this database's large objects, once it has one.
    pub(super) fn large_layout(&self) -> Res<Option<Layout>> {
        let tx = self.tx()?;
        if let Some(l) = self.temporary.large.lock().layout {
            if tx.has_relation(l.meta) { return Ok(Some(l)); }
        }
        for (_,bytes) in tx.catalog_scan()? {
            if bytes.first() != Some(&TAG) { continue; }
            // A reader's root may be older than the record.
            if !tx.has_relation(decode(&bytes)?.meta) { return Ok(None); }
            let l = open_record(&tx,&bytes)?;
            self.temporary.large.lock().layout = Some(l);
            return Ok(Some(l));
        }
        Ok(None)
    }

    /// As `large_layout`, making the relations on the first use. Only the
    /// installer writes large objects, so no two can make them at once.
    fn large_layout_new(&self) -> Res<Layout> {
        if let Some(l) = self.large_layout()? { return Ok(l); }
        let mut slot = self.batch.try_borrow_mut().map_err(|_| no_transaction())?;
        let tx = slot.as_mut().ok_or_else(no_transaction)?;
        let pages = tx.create_relation()?;
        let meta = tx.create_relation()?;
        let page_index = tx.build_index(page_spec(),&[])?;
        let meta_index = tx.build_index(meta_spec(),&[])?;
        let l = Layout { pages, page_index, meta, meta_index };
        let key = tx.catalog_oid()?;
        tx.catalog_put(key,&encode(l))?;
        self.temporary.large.lock().layout = Some(l);
        Ok(l)
    }

    /// Makes an empty large object, with a new OID when `oid` is 0.
    pub(super) fn large_create(&self, oid: u32) -> Res<u32> {
        let l = self.large_layout_new()?;
        let owner = self.uid();
        let mut slot = self.batch.try_borrow_mut().map_err(|_| no_transaction())?;
        let tx = slot.as_mut().ok_or_else(no_transaction)?;
        let oid = if oid != 0 {
            if meta(Source::Live(tx),l,oid)?.is_some() {
                return Err(SqlError::new("23505","duplicate key value violates unique constraint \"pg_largeobject_metadata_oid_index\"".to_string())
                    .with_detail(format!("Key (oid)=({}) already exists.",oid))
                    .with_constraint("pg_catalog","pg_largeobject_metadata","pg_largeobject_metadata_oid_index"));
            }
            oid
        } else {
            loop {
                let next = tx.catalog_oid()?;
                if meta(Source::Live(tx),l,next)?.is_none() { break next; }
            }
        };
        let m = Meta { tid: (0,0), oid, owner, acl: None, comment: None };
        put_meta(tx,l,&m,true)?;
        Ok(oid)
    }

    /// Writes `data` at `offset`, leaving what surrounds it.
    pub(super) fn large_write(&self, l: Layout, loid: u32, offset: u64, data: &[u8]) -> Res<()> {
        let end = offset.checked_add(data.len() as u64).filter(|&e| e <= LIMIT).ok_or_else(||
            SqlError::new("22023",format!("invalid large object write request size: {}",data.len())))?;
        if data.is_empty() { return Ok(()); }
        let mut slot = self.batch.try_borrow_mut().map_err(|_| no_transaction())?;
        let tx = slot.as_mut().ok_or_else(no_transaction)?;
        let (first,last) = (page_of(offset)?,page_of(end - 1)?);
        let old = page_rows(Source::Live(tx),l,loid,first,last)?;
        let mut old = old.into_iter().map(|(tid,n,d)| (n,(tid,d))).collect::<BTreeMap<_,_>>();
        let before = (first..=last).map(|n| (n,old.get(&n).map(|(_,d)| d.clone()))).collect::<Vec<_>>();
        self.temporary.large.preserve(loid,&before);
        let mut rest = data.iter().copied();
        for page in first..=last {
            self.check_cancel()?;
            let start = page as u64 * PAGE;
            let from = offset.saturating_sub(start) as usize;
            let to = (end - start).min(PAGE) as usize;
            let (tid,mut buffer) = match old.remove(&page) { Some((tid,d)) => (Some(tid),d), None => (None,Vec::new()) };
            if buffer.len() < to { buffer.resize(to,0); }
            for byte in buffer.iter_mut().take(to).skip(from) { *byte = rest.next().ok_or_else(corrupt)?; }
            put_page(tx,l,loid,page,tid,buffer)?;
        }
        Ok(())
    }

    /// Cuts or extends the object to `length` bytes.
    pub(super) fn large_resize(&self, l: Layout, loid: u32, length: u64) -> Res<()> {
        let mut slot = self.batch.try_borrow_mut().map_err(|_| no_transaction())?;
        let tx = slot.as_mut().ok_or_else(no_transaction)?;
        let page = page_of(length)?;
        let old = page_rows(Source::Live(tx),l,loid,page,i32::MAX)?;
        let mut before = old.iter().map(|(_,n,d)| (*n,Some(d.clone()))).collect::<Vec<_>>();
        if !old.iter().any(|(_,n,_)| *n == page) { before.push((page,None)); }
        self.temporary.large.preserve(loid,&before);
        let mut kept = (None,Vec::new());
        for (tid,n,data) in old {
            self.check_cancel()?;
            if n == page { kept = (Some(tid),data); continue; }
            tx.index_edit(l.page_index,&page_key(loid,n),tid,false)?;
            tx.delete(l.pages,tid)?;
        }
        let (tid,mut data) = kept;
        data.resize((length % PAGE) as usize,0);
        put_page(tx,l,loid,page,tid,data)
    }

    /// Removes the object and closes this session's descriptors on it.
    pub(super) fn large_remove(&self, l: Layout, m: &Meta) -> Res<()> {
        let mut slot = self.batch.try_borrow_mut().map_err(|_| no_transaction())?;
        remove(slot.as_mut().ok_or_else(no_transaction)?,l,m)?;
        self.temporary.large.close_object(m.oid);
        Ok(())
    }
}
