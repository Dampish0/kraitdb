//! Session-local heaps and ordered indexes. A separate undo stack shares
//! transaction marks with durable writes, without allocating an LSN or file.
use super::*;
use std::sync::atomic::{AtomicU32,Ordering};
use btree::{Bound,Direction,Spec};
use types::Value;

type Row = Vec<Value>;
type Pairs = BTreeMap<Vec<u8>,BTreeSet<Tid>>;

#[derive(Default)]
struct Relation {
    next: u32,
    rows: BTreeMap<Tid,Row>,
    /// Each row's `xmin`.
    stamps: BTreeMap<Tid,u32>,
    index: Option<(Spec,Pairs)>,
    definition: Vec<u8>,
}

enum Undo {
    Create(u32),
    Drop(u32,Relation),
    Definition(u32,Vec<u8>),
    Row(u32,Tid,Option<Row>,Option<u32>),
    Pair(u32,Vec<u8>,Tid,bool),
}

#[derive(Default)]
pub struct Temporary {
    next: u32,
    objects: BTreeMap<u32,Relation>,
    undo: Vec<Undo>,
    /// The transaction in progress used a temporary relation.
    used: std::cell::Cell<bool>,
}

/// Temporary OIDs are at least this, above every durable one.
pub const TEMPORARY_OIDS: u32 = 0xe000_0000;

/// Sequence identities are numbered for the whole process: a permanent
/// definition can name one, and it must not match another session's.
static SEQUENCES: AtomicU32 = AtomicU32::new(0);

fn exhausted() -> SqlError { SqlError::new("54000","temporary relation limit exceeded".to_string()) }

impl Temporary {
    pub fn contains(&self, id: u32) -> bool { self.objects.contains_key(&id) }
    pub(super) fn touch(&self) { self.used.set(true); }
    /// The transaction is over.
    pub fn untouch(&self) { self.used.set(false); }
    /// Whether the transaction in progress used a temporary relation.
    pub fn touched(&self) -> bool { self.used.get() || !self.undo.is_empty() }
    pub(super) fn mark(&self) -> usize { self.undo.len() }
    pub fn commit(&mut self) { self.undo.clear(); }
    pub fn create(&mut self) -> Result<u32,SqlError> {
        let id = u32::MAX.checked_sub(self.next).filter(|id| *id > 0xf0000000).ok_or_else(exhausted)?;
        self.next = self.next.checked_add(1).ok_or_else(exhausted)?;
        self.objects.insert(id,Relation::default());
        self.undo.push(Undo::Create(id));
        Ok(id)
    }
    /// The catalog identity of a temporary sequence, below every identity
    /// that `create` hands out.
    pub fn create_sequence(&mut self) -> Result<u32,SqlError> {
        let n = SEQUENCES.fetch_add(1,Ordering::Relaxed);
        let id = TEMPORARY_OIDS.checked_add(n).filter(|id| *id < 0xf000_0000).ok_or_else(exhausted)?;
        self.objects.insert(id,Relation::default());
        self.undo.push(Undo::Create(id));
        Ok(id)
    }
    pub fn remove(&mut self,id: u32) -> Result<(),SqlError> {
        self.undo.push(Undo::Drop(id,self.objects.remove(&id).ok_or_else(corrupt)?));
        Ok(())
    }
    pub(super) fn define(&mut self,id: u32,bytes: &[u8]) -> Result<(),SqlError> {
        let object = self.objects.get_mut(&id).ok_or_else(corrupt)?;
        self.undo.push(Undo::Definition(id,std::mem::replace(&mut object.definition,bytes.to_vec())));
        Ok(())
    }
    pub(super) fn catalog(&self,rows: &mut Vec<(u32,Vec<u8>)>) {
        for (&id,rel) in &self.objects {
            if !rel.definition.is_empty() { rows.push((id,rel.definition.clone())); }
        }
    }
    pub fn clear(&mut self,id: u32) {
        if let Some(rel) = self.objects.get_mut(&id) {
            rel.rows.clear();
            rel.stamps.clear();
            rel.next = 0;
            if let Some((_,pairs)) = &mut rel.index { pairs.clear(); }
        }
    }
    pub(super) fn rows(&self,id: u32) -> Option<&BTreeMap<Tid,Row>> {
        self.objects.get(&id).map(|r| &r.rows)
    }
    pub(super) fn stamp(&self,id: u32,tid: Tid) -> Option<u32> {
        self.objects.get(&id)?.stamps.get(&tid).copied()
    }
    pub(super) fn edit(&mut self,id: u32,tid: Option<Tid>,row: Option<Row>,xmin: u32) -> Result<Tid,SqlError> {
        let rel = self.objects.get_mut(&id).ok_or_else(corrupt)?;
        let key = match tid {
            Some(t) if rel.rows.contains_key(&t) => t,
            Some(_) => return Err(corrupt()),
            None => {
                rel.next = rel.next.checked_add(1).ok_or_else(exhausted)?;
                (rel.next,0)
            }
        };
        let stamp = match &row { Some(_) => rel.stamps.insert(key,xmin),None => rel.stamps.remove(&key) };
        let old = match row { Some(r) => rel.rows.insert(key,r),None => rel.rows.remove(&key) };
        self.undo.push(Undo::Row(id,key,old,stamp));
        Ok(key)
    }
    pub fn build(&mut self,spec: Spec,rows: &[(Row,Tid)]) -> Result<u32,SqlError> {
        let mut pairs = Pairs::new();
        for (row,tid) in rows { pairs.entry(spec.key(row)?).or_default().insert(*tid); }
        let oid = self.create()?;
        self.objects.get_mut(&oid).ok_or_else(corrupt)?.index = Some((spec,pairs));
        Ok(oid)
    }
    pub(super) fn pair(&mut self,id: u32,row: &[Value],tid: Tid,insert: bool) -> Result<bool,SqlError> {
        let (spec,pairs) = self.objects.get_mut(&id).and_then(|r| r.index.as_mut()).ok_or_else(corrupt)?;
        let key = spec.key(row)?;
        if insert && spec.unique && !row.iter().any(Value::is_null) && pairs.contains_key(&key) { return Ok(false); }
        if !change(pairs,&key,tid,insert) { return Ok(false); }
        self.undo.push(Undo::Pair(id,key,tid,!insert));
        Ok(true)
    }
    pub(super) fn range<F>(&self,id: u32,lo: Bound,hi: Bound,direction: Direction,mut visit: F) -> Result<(),SqlError>
    where F: FnMut(&[u8],Tid) -> Result<bool,SqlError> {
        let (spec,pairs) = self.objects.get(&id).and_then(|r| r.index.as_ref()).ok_or_else(corrupt)?;
        let edge = |b: Bound| -> Result<Option<Vec<u8>>,SqlError> {
            match b { Bound::Unbounded => Ok(None),Bound::Included(v)|Bound::Excluded(v) => Ok(Some(btree::encode(&spec.columns,v)?)) }
        };
        let low = edge(lo)?;
        let high = edge(hi)?;
        let mut iter = pairs.iter();
        let backward = direction == Direction::Backward;
        while let Some((k,tids)) = if backward { iter.next_back() } else { iter.next() } {
            if let Some(a) = &low {
                if k < a || (matches!(lo,Bound::Excluded(_)) && k.starts_with(a)) { continue; }
            }
            if let Some(b) = &high {
                if k >= b && (!k.starts_with(b) || matches!(hi,Bound::Excluded(_))) { continue; }
            }
            let mut list = tids.iter();
            while let Some(&tid) = if backward { list.next_back() } else { list.next() } {
                if !visit(k,tid)? { return Ok(()); }
            }
        }
        Ok(())
    }
    pub fn rollback(&mut self,mark: usize) -> Result<(),SqlError> {
        while self.undo.len() > mark {
            match self.undo.pop().ok_or_else(corrupt)? {
                Undo::Create(id) => { self.objects.remove(&id); if id == u32::MAX { self.next = 0; } }
                Undo::Drop(id,rel) => { self.objects.insert(id,rel); }
                Undo::Definition(id,bytes) => self.objects.get_mut(&id).ok_or_else(corrupt)?.definition = bytes,
                Undo::Row(id,tid,old,stamp) => {
                    let rel = self.objects.get_mut(&id).ok_or_else(corrupt)?;
                    if let Some(row) = old { rel.rows.insert(tid,row); } else { rel.rows.remove(&tid); }
                    if let Some(xmin) = stamp { rel.stamps.insert(tid,xmin); } else { rel.stamps.remove(&tid); }
                }
                Undo::Pair(id,key,tid,add) => {
                    let (_,pairs) = self.objects.get_mut(&id).and_then(|r| r.index.as_mut()).ok_or_else(corrupt)?;
                    if !change(pairs,&key,tid,add) { return Err(corrupt()); }
                }
            }
        }
        Ok(())
    }
}

fn change(pairs: &mut Pairs,key: &[u8],tid: Tid,add: bool) -> bool {
    if add { return pairs.entry(key.to_vec()).or_default().insert(tid); }
    if let Some(tids) = pairs.get_mut(key) {
        let found = tids.remove(&tid);
        if tids.is_empty() { pairs.remove(key); }
        return found;
    }
    false
}
