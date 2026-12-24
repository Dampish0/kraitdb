//! Rows longer than a tuple. Such a row is split inside its own heap: a head,
//! whose TID is the row's address everywhere (indexes, `ctid`, snapshots),
//! and parts that only the head leads to.
//!
//! Head: 3, the row's length (u32), the first part's TID (u32, u16), the
//! first bytes of the row. Part: 4, the next part's TID (`END` in the last),
//! the following bytes. The joined bytes are the row as version 1 or 2
//! encodes it, and a row that fits one tuple is stored as that alone.
//!
//! A chain is file content: nothing about it is trusted.
use crate::corrupt;
use storage::heap_page::MAX_TUPLE_SIZE;
use storage::{Heap, Tid};
use types::SqlError;

const HEAD: u8 = 3;
const PART: u8 = 4;
/// The longest row, as for a PostgreSQL value.
const MAX_ROW: usize = 0x3fff_ffff;
/// No page has this address.
const END: Tid = (u32::MAX, u16::MAX);
const HEAD_HEADER: usize = 11;
const PART_HEADER: usize = 7;
/// What a head must hold of the row, so that its `xmin` needs no part.
const STAMP: usize = 5;

fn no_memory() -> SqlError {
    SqlError::new("53200", "out of memory".to_string())
}

/// The row a tuple starts: all of it, or the bytes that its head holds.
pub(crate) fn start(tuple: &[u8]) -> &[u8] {
    if tuple.first() == Some(&HEAD) { tuple.get(HEAD_HEADER..).unwrap_or_default() } else { tuple }
}

/// Whether a tuple is a later piece of a row, which no address names.
pub(crate) fn is_part(tuple: &[u8]) -> bool { tuple.first() == Some(&PART) }

fn address(bytes: &[u8]) -> Option<Tid> {
    let block = bytes.get(0..4)?.try_into().ok()?;
    let slot = bytes.get(4..6)?.try_into().ok()?;
    Some((u32::from_le_bytes(block), u16::from_le_bytes(slot)))
}

fn put_address(out: &mut Vec<u8>, tid: Tid) {
    out.extend_from_slice(&tid.0.to_le_bytes());
    out.extend_from_slice(&tid.1.to_le_bytes());
}

/// Follow the parts of a head, giving each one's address and bytes. The
/// lengths must add up to what the head says. Every part adds at least one
/// byte, so a chain that loops is refused too.
fn follow<F>(heap: &Heap, head: &[u8], mut each: F) -> Result<(), SqlError>
where F: FnMut(Tid, &[u8]) -> Result<(), SqlError> {
    let length = head.get(1..5).and_then(|b| b.try_into().ok()).map(u32::from_le_bytes).ok_or_else(corrupt)?;
    let length = usize::try_from(length).map_err(|_| corrupt())?;
    let mut seen = start(head).len();
    let mut next = head.get(5..HEAD_HEADER).and_then(address).ok_or_else(corrupt)?;
    if length > MAX_ROW || seen < STAMP || seen > length { return Err(corrupt()); }
    while next != END {
        let part = heap.get(next)?.ok_or_else(corrupt)?;
        let bytes = part.get(PART_HEADER..).ok_or_else(corrupt)?;
        if !is_part(&part) || bytes.is_empty() { return Err(corrupt()); }
        seen = seen.checked_add(bytes.len()).ok_or_else(corrupt)?;
        if seen > length { return Err(corrupt()); }
        each(next, bytes)?;
        next = part.get(1..PART_HEADER).and_then(address).ok_or_else(corrupt)?;
    }
    if seen != length { return Err(corrupt()); }
    Ok(())
}

/// The whole row of a tuple that is not a part.
fn join(heap: &Heap, tuple: &[u8]) -> Result<Vec<u8>, SqlError> {
    let mut row = Vec::new();
    row.try_reserve(start(tuple).len()).map_err(|_| no_memory())?;
    row.extend_from_slice(start(tuple));
    if tuple.first() == Some(&HEAD) {
        // The claimed length is not allocated before the parts show up.
        follow(heap, tuple, |_, bytes| {
            row.try_reserve(bytes.len()).map_err(|_| no_memory())?;
            row.extend_from_slice(bytes);
            Ok(())
        })?;
    }
    Ok(row)
}

/// The row at an address. A part is no row.
pub(crate) fn get(heap: &Heap, tid: Tid) -> Result<Option<Vec<u8>>, SqlError> {
    match heap.get(tid)? {
        Some(tuple) if tuple.first() == Some(&HEAD) => Ok(Some(join(heap, &tuple)?)),
        Some(tuple) if !is_part(&tuple) => Ok(Some(tuple)),
        _ => Ok(None),
    }
}

/// Every row in the order of its address.
pub(crate) fn scan<F>(heap: &Heap, mut row: F) -> Result<(), SqlError>
where F: FnMut(Tid, &[u8]) -> Result<(), SqlError> {
    heap.scan(|tid, tuple| {
        match tuple.first() {
            Some(&PART) => Ok(()),
            Some(&HEAD) => row(tid, &join(heap, tuple)?),
            _ => row(tid, tuple),
        }
    })
}

/// The parts of the row at `tid`, which must be one.
pub(crate) fn parts(heap: &Heap, tid: Tid) -> Result<Vec<Tid>, SqlError> {
    let tuple = match heap.get(tid)? {
        Some(tuple) if !is_part(&tuple) => tuple,
        _ => return Err(SqlError::new("02000", "heap tuple not found".to_string())),
    };
    let mut found = Vec::new();
    if tuple.first() == Some(&HEAD) { follow(heap, &tuple, |part, _| { found.push(part); Ok(()) })?; }
    Ok(found)
}

/// The tuple that stands for `row`. A long row's parts are written here
/// with `write`, the last first, so that each can name the next.
pub(crate) fn pack<F>(row: &[u8], mut write: F) -> Result<Vec<u8>, SqlError>
where F: FnMut(&[u8]) -> Result<Tid, SqlError> {
    if row.len() <= MAX_TUPLE_SIZE { return Ok(row.to_vec()); }
    if row.len() > MAX_ROW {
        return Err(SqlError::new("54000", format!("row is too big: size {}, maximum size {}", row.len(), MAX_ROW)));
    }
    let room = MAX_TUPLE_SIZE.saturating_sub(PART_HEADER);
    // The head takes what full parts leave over, so it can share a page.
    let first = (row.len() % room).clamp(STAMP, MAX_TUPLE_SIZE.saturating_sub(HEAD_HEADER));
    let mut next = END;
    for bytes in row.get(first..).ok_or_else(corrupt)?.chunks(room).rev() {
        let mut part = vec![PART];
        put_address(&mut part, next);
        part.extend_from_slice(bytes);
        next = write(&part)?;
    }
    let mut head = vec![HEAD];
    head.extend_from_slice(&u32::try_from(row.len()).map_err(|_| corrupt())?.to_le_bytes());
    put_address(&mut head, next);
    head.extend_from_slice(row.get(..first).ok_or_else(corrupt)?);
    Ok(head)
}
