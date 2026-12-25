//! The bytes of a prepared transaction's record. docs/catalog.md has the layout.
use super::*;
use crate::prepared::{Lock, Record};
use crate::private::Change;
use types::Value;

pub(super) fn put_word(out: &mut Vec<u8>, n: u32) { out.extend_from_slice(&n.to_le_bytes()); }
fn put_long(out: &mut Vec<u8>, n: u64) { out.extend_from_slice(&n.to_le_bytes()); }

fn put_count(out: &mut Vec<u8>, n: usize) -> Result<(), SqlError> {
    put_word(out, u32::try_from(n)
        .map_err(|_| SqlError::new("54000", "prepared transaction is too large".to_string()))?);
    Ok(())
}

fn put_bytes(out: &mut Vec<u8>, bytes: &[u8]) -> Result<(), SqlError> {
    put_count(out, bytes.len())?;
    out.extend_from_slice(bytes);
    Ok(())
}

fn put_tid(out: &mut Vec<u8>, tid: Tid) {
    put_word(out, tid.0);
    out.extend_from_slice(&tid.1.to_le_bytes());
}

fn get_long(input: &mut Input<'_>) -> Result<u64, SqlError> {
    let low = input.word()?;
    let high = input.word()?;
    Ok(u64::from(low) | (u64::from(high) << 32))
}

fn get_bytes<'a>(input: &mut Input<'a>) -> Result<&'a [u8], SqlError> {
    let n = usize::try_from(input.word()?).map_err(|_| corrupt())?;
    let (head, rest) = (input.0.get(..n).ok_or_else(corrupt)?, input.0.get(n..).ok_or_else(corrupt)?);
    input.0 = rest;
    Ok(head)
}

fn get_tid(input: &mut Input<'_>) -> Result<Tid, SqlError> { Ok((input.word()?, input.short()?)) }

fn put_change(out: &mut Vec<u8>, change: &Change) -> Result<(), SqlError> {
    match change {
        Change::Row(rel, tid, insert, row) => {
            out.push(u8::from(*insert) | if row.is_some() { 2 } else { 0 });
            put_word(out, *rel);
            put_tid(out, *tid);
            if let Some(row) = row { put_bytes(out, &encode_row(row)?)?; }
        }
        Change::Pair(heap, index, tid, key, add) => {
            out.push(4 | u8::from(*add));
            put_word(out, *heap);
            put_word(out, *index);
            put_tid(out, *tid);
            put_bytes(out, &encode_row(key)?)?;
        }
        Change::Create(..) | Change::Drop(_) | Change::Define(..) => return Err(SqlError::new("0A000",
            "cannot PREPARE a transaction that has changed definitions".to_string())),
    }
    Ok(())
}

fn get_change(input: &mut Input<'_>) -> Result<Change, SqlError> {
    let kind = input.byte()?;
    let rel = input.word()?;
    match kind {
        0..=3 => {
            let tid = get_tid(input)?;
            let row: Option<Vec<Value>> = if kind & 2 != 0 { Some(decode_row(get_bytes(input)?)?) } else { None };
            Ok(Change::Row(rel, tid, kind & 1 != 0, row))
        }
        4 | 5 => {
            let index = input.word()?;
            let tid = get_tid(input)?;
            Ok(Change::Pair(rel, index, tid, decode_row(get_bytes(input)?)?, kind == 5))
        }
        _ => Err(corrupt()),
    }
}

fn put_lock(out: &mut Vec<u8>, lock: &Lock, mode: u8) -> Result<(), SqlError> {
    out.push(mode);
    match lock {
        Lock::Schema => out.push(0),
        Lock::Writers => out.push(1),
        Lock::Table(rel) => { out.push(2); put_word(out, *rel); }
        Lock::Row { rel, tid, key } => {
            out.push(if key.is_some() { 4 } else { 3 });
            put_word(out, *rel);
            put_tid(out, *tid);
            if let Some((index, key)) = key { put_word(out, *index); put_bytes(out, key)?; }
        }
        Lock::Key(index, key) => { out.push(5); put_word(out, *index); put_bytes(out, key)?; }
        Lock::Advisory(class, object, sub) => {
            out.push(6);
            put_word(out, *class);
            put_word(out, *object);
            out.push(*sub);
        }
    }
    Ok(())
}

fn get_lock(input: &mut Input<'_>) -> Result<(Lock, u8), SqlError> {
    let mode = input.byte()?;
    let lock = match input.byte()? {
        0 => Lock::Schema,
        1 => Lock::Writers,
        2 => Lock::Table(input.word()?),
        kind @ (3 | 4) => {
            let rel = input.word()?;
            let tid = get_tid(input)?;
            let key = if kind == 4 { Some((input.word()?, get_bytes(input)?.to_vec())) } else { None };
            Lock::Row { rel, tid, key }
        }
        5 => Lock::Key(input.word()?, get_bytes(input)?.to_vec()),
        6 => Lock::Advisory(input.word()?, input.word()?, input.byte()?),
        _ => return Err(corrupt()),
    };
    if mode > 7 { return Err(corrupt()); }
    Ok((lock, mode))
}

pub(super) fn encode(r: &Record) -> Result<Vec<u8>, SqlError> {
    let mut out = Vec::new();
    put_bytes(&mut out, r.gid.as_bytes())?;
    put_word(&mut out, r.owner);
    put_word(&mut out, r.database);
    put_long(&mut out, r.at as u64);
    put_long(&mut out, r.xid);
    out.push(u8::from(r.serialized));
    put_count(&mut out, r.log.len())?;
    for (command, change) in &r.log {
        put_long(&mut out, *command);
        put_change(&mut out, change)?;
    }
    put_count(&mut out, r.locks.len())?;
    for (lock, mode) in &r.locks { put_lock(&mut out, lock, *mode)?; }
    Ok(out)
}

pub(super) fn decode(bytes: &[u8]) -> Result<Record, SqlError> {
    let mut input = Input(bytes);
    let gid = String::from_utf8(get_bytes(&mut input)?.to_vec()).map_err(|_| corrupt())?;
    let owner = input.word()?;
    let database = input.word()?;
    let at = get_long(&mut input)? as i64;
    let xid = get_long(&mut input)?;
    let serialized = input.byte()? != 0;
    let mut log = Vec::new();
    for _ in 0..input.word()? {
        let command = get_long(&mut input)?;
        log.push((command, get_change(&mut input)?));
    }
    let mut locks = Vec::new();
    for _ in 0..input.word()? { locks.push(get_lock(&mut input)?); }
    if !input.0.is_empty() { return Err(corrupt()); }
    Ok(Record { gid, owner, database, at, xid, serialized, log, locks })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn record_round_trip() {
        let row = vec![Value::Int4(7), Value::Text("a".repeat(9000)), Value::Null];
        let record = Record { gid: "it's".to_string(), owner: 10, database: 5, at: -3, xid: 1 << 40,
            serialized: true,
            log: vec![(1, Change::Row(16400, (1, u16::MAX), true, Some(row.clone()))),
                (2, Change::Pair(16400, 16401, (1, u16::MAX), vec![Value::Int4(7)], true)),
                (3, Change::Row(16400, (0, 4), false, None))],
            locks: vec![(Lock::Schema, 0), (Lock::Writers, 0), (Lock::Table(16400), 2),
                (Lock::Row { rel: 16400, tid: (0, 4), key: Some((16401, vec![1, 2])) }, 1),
                (Lock::Row { rel: 16400, tid: (0, 5), key: None }, 6),
                (Lock::Key(16401, vec![9]), 6), (Lock::Advisory(1, 2, 2), 6)] };
        let bytes = encode(&record).unwrap_or_default();
        let back = decode(&bytes);
        assert!(back.as_ref().map_or(false, |r| r.gid == "it's" && r.at == -3 && r.xid == 1 << 40
            && r.log.len() == 3 && r.locks.len() == 7 && encode(r).map_or(false, |b| b == bytes)));
        assert!(back.map_or(false, |r| matches!(r.log.first(),
            Some((1, Change::Row(16400, (1, u16::MAX), true, Some(values)))) if *values == row)));
        for end in 0..bytes.len().min(64) {
            assert!(decode(bytes.get(..end).unwrap_or_default()).is_err());
        }
    }
}
