//! Heap line pointers are eight bytes each. A slot is a zero-based index
//! into that array, never a byte offset. Tuple contents are opaque.

use types::SqlError;
use crate::page::{self, Header, Page, HEADER_SIZE, HEAP, PAGE_SIZE};
use crate::corrupt;

const LINE: usize = 8;
const UNUSED: u16 = 0;
const NORMAL: u16 = 1;
const DEAD: u16 = 2;
pub const MAX_TUPLE_SIZE: usize = PAGE_SIZE - HEADER_SIZE - LINE;

/// PostgreSQL reports the aligned size of the whole tuple, including its header.
pub fn check_size(len: usize) -> Result<(), SqlError> {
    if len > MAX_TUPLE_SIZE {
        let aligned = (len as u128 + 7) & !7u128;
        return Err(SqlError::new("54000", format!(
            "row is too big: size {}, maximum size {}", aligned, MAX_TUPLE_SIZE)));
    }
    Ok(())
}

pub fn init(p: &mut Page) {
    *p = [0; PAGE_SIZE];
    page::set_header(p, Header {
        lsn: 0, page_type: HEAP, flags: 0, lower: HEADER_SIZE as u16, upper: PAGE_SIZE as u16,
    });
}

fn layout(p: &Page) -> Result<Header, SqlError> {
    let h = page::header(p)?;
    if h.page_type != HEAP || (h.lower as usize - HEADER_SIZE) % LINE != 0 {
        return Err(corrupt());
    }
    Ok(h)
}

fn count(h: Header) -> u16 {
    ((h.lower as usize - HEADER_SIZE) / LINE) as u16
}

// All arithmetic fits even for slot 65535 on the x86-64 target.
fn pointer(slot: u16) -> usize {
    HEADER_SIZE + slot as usize * LINE
}

fn state(p: &Page, slot: u16) -> u16 {
    page::word(p, pointer(slot) + 4)
}

fn set_line(p: &mut Page, slot: u16, off: u16, len: u16, kind: u16) {
    let at = pointer(slot);
    page::put(p, at, &off.to_le_bytes());
    page::put(p, at + 2, &len.to_le_bytes());
    page::put(p, at + 4, &kind.to_le_bytes());
}

fn bounds(p: &Page, slot: u16, h: Header) -> Result<std::ops::Range<usize>, SqlError> {
    let at = pointer(slot);
    let start = page::word(p, at) as usize;
    let end = start + page::word(p, at + 2) as usize;
    if start < h.upper as usize || end > PAGE_SIZE {
        return Err(corrupt());
    }
    Ok(start..end)
}

/// Check every pointer, including overlap, before trusting a disk or WAL image.
pub fn validate(p: &Page) -> Result<(), SqlError> {
    let h = layout(p)?;
    let mut used = [false; PAGE_SIZE];
    for slot in 0..count(h) {
        match state(p, slot) {
            NORMAL => {
                for bit in used.get_mut(bounds(p, slot, h)?).ok_or_else(corrupt)? {
                    if *bit {
                        return Err(corrupt());
                    }
                    *bit = true;
                }
            }
            UNUSED | DEAD if page::word(p, pointer(slot)) == 0
                && page::word(p, pointer(slot) + 2) == 0 => {}
            _ => return Err(corrupt()),
        }
    }
    Ok(())
}

/// Missing and deleted slots return None. Check the target pointer before reading.
pub fn get(p: &Page, slot: u16) -> Result<Option<&[u8]>, SqlError> {
    let h = layout(p)?;
    if slot >= count(h) {
        return Ok(None);
    }
    match state(p, slot) {
        UNUSED | DEAD => Ok(None),
        NORMAL => Ok(Some(p.get(bounds(p, slot, h)?).ok_or_else(corrupt)?)),
        _ => Err(corrupt()),
    }
}

/// Visit live slots in order without allocating a row list.
pub fn visit<F>(p: &Page, mut row: F) -> Result<(), SqlError>
where F: FnMut(u16, &[u8]) -> Result<(), SqlError> {
    validate(p)?;
    for slot in 0..count(layout(p)?) {
        if let Some(bytes) = get(p, slot)? {
            row(slot, bytes)?;
        }
    }
    Ok(())
}

/// Contiguous bytes including room needed for any new line pointer.
pub fn free_space(p: &Page) -> Result<usize, SqlError> {
    let h = layout(p)?;
    Ok((h.upper - h.lower) as usize)
}

/// M2 has no historic readers, so even a dead slot can be reused immediately.
fn candidate(p: &Page, h: Header) -> u16 {
    for slot in 0..count(h) {
        if state(p, slot) != NORMAL {
            return slot;
        }
    }
    count(h)
}

/// Capacity after packing. None means there isn't even room for an empty row.
pub(crate) fn capacity(p: &Page) -> Result<Option<usize>, SqlError> {
    let h = layout(p)?;
    let mut lower = h.lower as usize;
    if candidate(p, h) == count(h) {
        lower += LINE;
    }
    let mut total = 0;
    for slot in 0..count(h) {
        if state(p, slot) == NORMAL {
            total += page::word(p, pointer(slot) + 2) as usize;
        }
    }
    Ok(PAGE_SIZE.checked_sub(lower + total))
}

/// Insert at the lowest available slot. A fragmented page may need Compact first.
pub fn insert(p: &mut Page, bytes: &[u8]) -> Result<Option<u16>, SqlError> {
    check_size(bytes.len())?;
    validate(p)?;
    let h = layout(p)?;
    insert_at(p, candidate(p, h), bytes)
}

/// Redo can target any vacant existing slot or append the next slot.
pub(crate) fn insert_at(p: &mut Page, slot: u16, bytes: &[u8]) -> Result<Option<u16>, SqlError> {
    let mut h = layout(p)?;
    if slot > count(h) || (slot < count(h) && state(p, slot) == NORMAL) {
        return Err(corrupt());
    }
    if slot == count(h) {
        h.lower += LINE as u16;
    }
    if h.lower as usize + bytes.len() > h.upper as usize {
        return Ok(None);
    }
    h.upper -= bytes.len() as u16;
    page::put(p, h.upper as usize, bytes);
    set_line(p, slot, h.upper, bytes.len() as u16, NORMAL);
    page::set_header(p, h);
    Ok(Some(slot))
}

pub fn delete(p: &mut Page, slot: u16) -> Result<(), SqlError> {
    validate(p)?;
    get(p, slot)?.ok_or_else(corrupt)?;
    set_line(p, slot, 0, 0, DEAD);
    Ok(())
}

/// Repack in slot order, optionally replacing one row. Build the new image
/// separately so a failed growth leaves the old bytes intact.
fn pack(p: &mut Page, change: Option<(u16, &[u8])>) -> Result<bool, SqlError> {
    let mut h = layout(p)?;
    let mut next = [0; PAGE_SIZE];
    h.upper = PAGE_SIZE as u16;
    for slot in 0..count(h) {
        if let Some(old) = get(p, slot)? {
            let bytes = match change {
                Some((target, bytes)) if target == slot => bytes,
                _ => old,
            };
            if h.lower as usize + bytes.len() > h.upper as usize {
                return Ok(false);
            }
            h.upper -= bytes.len() as u16;
            page::put(&mut next, h.upper as usize, bytes);
            set_line(&mut next, slot, h.upper, bytes.len() as u16, NORMAL);
        }
    }
    page::set_header(&mut next, h);
    *p = next;
    Ok(true)
}

/// Preserve every live slot, turning dead pointers into unused pointers.
pub fn compact(p: &mut Page) -> Result<(), SqlError> {
    validate(p)?;
    if !pack(p, None)? {
        return Err(corrupt());
    }
    Ok(())
}

/// Slot count before a logged edit, including vacant slots.
pub fn slots(p: &Page) -> Result<u16, SqlError> {
    if page::header(p)?.page_type == page::FREE { Ok(0) } else { Ok(count(layout(p)?)) }
}

/// Restore one slot in a private page copy. Undoing an append also releases
/// its line pointer, or a preceding shrink might no longer be reversible.
/// Repeating the operation, including after a WAL prefix, is harmless.
pub fn restore(p: &mut Page, slot: u16, prior: u16, row: Option<&[u8]>) -> Result<(), SqlError> {
    let current = slots(p)?;
    if slot > prior || prior > current || (slot == prior && row.is_some())
        || (current > prior && (slot != prior || current - prior != 1)) {
        return Err(corrupt());
    }
    if slot == current {
        return Ok(());
    }
    if get(p, slot)?.is_some() {
        delete(p, slot)?;
    }
    if current > prior {
        let mut h = layout(p)?;
        h.lower -= LINE as u16;
        page::set_header(p, h);
    }
    if let Some(bytes) = row {
        check_size(bytes.len())?;
        compact(p)?;
        insert_at(p, slot, bytes)?.ok_or_else(corrupt)?;
    }
    Ok(())
}

/// Preserve the TID, packing on growth only. False means a page move is needed.
pub fn update_in_place(p: &mut Page, slot: u16, bytes: &[u8]) -> Result<bool, SqlError> {
    check_size(bytes.len())?;
    validate(p)?;
    let len = get(p, slot)?.ok_or_else(corrupt)?.len();
    if bytes.len() > len {
        return pack(p, Some((slot, bytes)));
    }
    let off = page::word(p, pointer(slot));
    page::put(p, off as usize, bytes);
    set_line(p, slot, off, bytes.len() as u16, NORMAL);
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fill_reuse_and_pack() {
        let mut p = [0; PAGE_SIZE];
        init(&mut p);
        for slot in 0..1021 {
            assert!(insert(&mut p, &[]) == Ok(Some(slot)));
        }
        assert!(insert(&mut p, &[]) == Ok(None));
        init(&mut p);
        assert!(insert(&mut p, &[1; 4000]) == Ok(Some(0)));
        assert!(insert(&mut p, &[2; 4152]) == Ok(Some(1)));
        assert!(free_space(&p) == Ok(0));
        assert!(delete(&mut p, 0).is_ok());
        assert!(get(&p, 0) == Ok(None));
        assert!(compact(&mut p).is_ok());
        assert!(get(&p, 1) == Ok(Some([2; 4152].as_slice())));
        assert!(insert(&mut p, b"new") == Ok(Some(0)));
        assert!(update_in_place(&mut p, 0, &[3; 4001]) == Ok(false));
        assert!(get(&p, 0) == Ok(Some(b"new".as_slice())));
        page::put(&mut p, pointer(0), &[0, 0]);
        assert!(validate(&p).is_err());
    }

    #[test]
    fn row_limit() {
        let mut p = [0; PAGE_SIZE];
        init(&mut p);
        assert!(insert(&mut p, &[1; 8160]) == Ok(Some(0)));
        assert!(insert(&mut p, &[1; 8161]) == Err(SqlError::new("54000",
            "row is too big: size 8168, maximum size 8160".to_string())));
    }
}
