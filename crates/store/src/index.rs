//! Pair undo is independent of page splits, catalog visibility and slot reuse.
//! WAL tag 3 removes a pair, 4 restores it. PageRedo 43 carries the same
//! inverse across restart until the quiescent startup checkpoint.
use crate::{codec::Input, corrupt, decode_row, encode_row, Shared, State, Tid};
use btree::{Btree, BtreeOp, Column, Spec};
use std::sync::Arc;
use types::{SqlError, Type, Value};
use wal::{Kind, Record};

pub(super) fn append(db: &Shared, s: &mut State, rel: u32, page_no: u32, op: &BtreeOp)
    -> Result<u64, SqlError> {
    let mut payload = Vec::new();
    op.encode(&mut payload);
    let kind = Kind::PageRedo { rel, page_no, payload };
    let end = db.wal.append(&Record::new(0, 0, kind))?;
    s.dirty.entry((rel, page_no)).or_insert(end);
    Ok(end)
}

pub(super) fn open(db: &Shared, s: &mut State, rel: u32, spec: Spec) -> Result<Arc<Btree>, SqlError> {
    if let Some(tree) = s.trees.get(&rel) {
        let old = tree.specification();
        if old.unique != spec.unique || old.columns != spec.columns { return Err(corrupt()); }
        return Ok(tree.clone());
    }
    let tree = Arc::new(Btree::open(db.pool.clone(), rel, spec)?);
    tree.set_redo_lsn(s.horizon)?;
    s.trees.insert(rel, tree.clone());
    Ok(tree)
}

pub(super) fn pair(rel: u32, spec: &Spec, key: &[Value], tid: Tid, restore: bool)
    -> Result<Vec<u8>, SqlError> {
    spec.key(key)?;
    let mut bytes = vec![if restore { 4 } else { 3 }];
    bytes.extend_from_slice(&rel.to_le_bytes());
    bytes.extend_from_slice(&tid.0.to_le_bytes());
    bytes.extend_from_slice(&tid.1.to_le_bytes());
    bytes.push(spec.unique as u8);
    bytes.push(spec.columns.len() as u8);
    for c in &spec.columns {
        bytes.extend_from_slice(&c.ty.oid().to_le_bytes());
        bytes.push(c.desc as u8 | ((c.nulls_first as u8) << 1));
    }
    bytes.extend_from_slice(&encode_row(key)?);
    Ok(bytes)
}

/// Relation, address, whether the edit added the pair, and the key.
pub(super) type PairEdit = (u32, Tid, bool, Vec<Value>);

/// Read back an undo payload that `pair` wrote.
pub(super) fn parse_pair(bytes: &[u8]) -> Result<PairEdit, SqlError> {
    let mut input = Input(bytes);
    let added = match input.byte()? { 3 => true, 4 => false, _ => return Err(corrupt()) };
    let rel = input.word()?;
    let tid = (input.word()?, input.short()?);
    input.byte()?;
    for _ in 0..input.byte()? {
        input.word()?;
        input.byte()?;
    }
    Ok((rel, tid, added, decode_row(input.0)?))
}

pub(super) fn relation(bytes: &[u8]) -> Result<u32, SqlError> {
    let mut input = Input(bytes);
    if !matches!(input.byte()?, 3 | 4) { return Err(corrupt()); }
    let rel = input.word()?;
    if rel < crate::FIRST_REL { return Err(corrupt()); }
    Ok(rel)
}

pub(super) fn inverse(db: &Shared, s: &mut State, bytes: &[u8]) -> Result<(), SqlError> {
    let mut input = Input(bytes);
    let restore = input.byte()? == 4;
    let rel = input.word()?;
    let tid = (input.word()?, input.short()?);
    let unique = input.byte()?;
    let count = input.byte()?;
    if unique > 1 || count == 0 || count > 32 { return Err(corrupt()); }
    let mut columns = Vec::new();
    for _ in 0..count {
        let ty = match input.word()? {
            16 => Type::Bool, 20 => Type::Int8, 23 => Type::Int4, 25 => Type::Text,
            701 => Type::Float8, 1042 => Type::Bpchar, 1043 => Type::Varchar,
            oid => Type::extended(oid).ok_or_else(corrupt)?,
        };
        let flags = input.byte()?;
        if flags > 3 { return Err(corrupt()); }
        columns.push(Column { ty, desc: flags & 1 != 0, nulls_first: flags & 2 != 0 });
    }
    let key = decode_row(input.0)?;
    let tree = open(db, s, rel, Spec { name: rel.to_string(), unique: unique != 0, columns })?;
    let mut log = |r, n, op: &BtreeOp| append(db, s, r, n, op);
    if restore {
        tree.force(&key, tid, &mut log)?;
    } else {
        tree.delete(&key, tid, &mut log)?;
    }
    Ok(())
}

/// The WAL handler allows one redo record per CLR. Finish these logical
/// records with the regular writer so even split completion is WAL logged.
/// Repeating the entire inverse sequence sets each pair to the same state.
pub(super) fn restore(db: &Shared, inverses: Vec<Vec<u8>>) -> Result<(), SqlError> {
    let mut s = db.lock()?;
    for bytes in inverses {
        if s.heaps.contains_key(&relation(&bytes)?) {
            inverse(db, &mut s, &bytes)?;
        }
    }
    // Reopen with catalog names for diagnostics.
    s.trees.clear();
    Ok(())
}
