//! Redo records for one page. Relation, block and LSN belong to the WAL envelope.

use types::SqlError;
use crate::{corrupt, heap_page, page, Page, PAGE_SIZE};

#[derive(Clone, Debug, PartialEq)]
pub enum PageOp {
    Init { page_type: u8 },
    Insert { slot: u16, tuple: Vec<u8> },
    Delete { slot: u16 },
    Update { slot: u16, tuple: Vec<u8> },
    Compact,
    FullImage(Box<Page>),
    /// Idempotent logical undo, retaining the old line pointer count.
    Restore { slot: u16, slots: u16, tuple: Option<Vec<u8>> },
}

impl PageOp {
    /// Append one payload. Lengths allow the decoder to reject even a
    /// one-byte truncation of a tuple, independently of WAL framing.
    pub fn encode(&self, out: &mut Vec<u8>) {
        match self {
            PageOp::Init { page_type } => out.extend_from_slice(&[1, *page_type]),
            PageOp::Insert { slot, tuple } | PageOp::Update { slot, tuple } => {
                out.push(if matches!(self, PageOp::Insert { .. }) { 2 } else { 4 });
                out.extend_from_slice(&slot.to_le_bytes());
                out.extend_from_slice(&(tuple.len() as u16).to_le_bytes());
                out.extend_from_slice(tuple);
            }
            PageOp::Delete { slot } => {
                out.push(3);
                out.extend_from_slice(&slot.to_le_bytes());
            }
            PageOp::Compact => out.push(5),
            PageOp::FullImage(image) => {
                out.push(6);
                out.extend_from_slice(image.as_slice());
            }
            PageOp::Restore { slot, slots, tuple } => {
                out.push(7);
                out.extend_from_slice(&slot.to_le_bytes());
                out.extend_from_slice(&slots.to_le_bytes());
                if let Some(bytes) = tuple {
                    out.extend_from_slice(&(bytes.len() as u16).to_le_bytes());
                    out.extend_from_slice(bytes);
                } else {
                    out.extend_from_slice(&u16::MAX.to_le_bytes());
                }
            }
        }
    }

    /// Consume exactly one payload. Validate an image's layout at apply time,
    /// since its in-memory checksum need not be current.
    pub fn decode(bytes: &[u8]) -> Result<PageOp, SqlError> {
        match bytes {
            [1, kind] if *kind == page::FREE || *kind == page::HEAP =>
                Ok(PageOp::Init { page_type: *kind }),
            [tag, a, b, c, d, data @ ..] if *tag == 2 || *tag == 4 => {
                let slot = u16::from_le_bytes([*a, *b]);
                if data.len() != u16::from_le_bytes([*c, *d]) as usize
                    || data.len() > heap_page::MAX_TUPLE_SIZE {
                    return Err(corrupt());
                }
                let tuple = data.to_vec();
                if *tag == 2 {
                    Ok(PageOp::Insert { slot, tuple })
                } else {
                    Ok(PageOp::Update { slot, tuple })
                }
            }
            [3, a, b] => Ok(PageOp::Delete { slot: u16::from_le_bytes([*a, *b]) }),
            [5] => Ok(PageOp::Compact),
            [6, data @ ..] if data.len() == PAGE_SIZE => {
                let mut image = Box::new([0; PAGE_SIZE]);
                image.copy_from_slice(data);
                Ok(PageOp::FullImage(image))
            }
            [7, a, b, c, d, rest @ ..] => {
                let slot = u16::from_le_bytes([*a, *b]);
                let slots = u16::from_le_bytes([*c, *d]);
                let tuple = match rest {
                    [255, 255] => None,
                    [lo, hi, data @ ..] if data.len() == u16::from_le_bytes([*lo, *hi]) as usize
                        && data.len() <= heap_page::MAX_TUPLE_SIZE => Some(data.to_vec()),
                    _ => return Err(corrupt()),
                };
                Ok(PageOp::Restore { slot, slots, tuple })
            }
            _ => Err(corrupt()),
        }
    }
}

pub(crate) fn validate(p: &Page) -> Result<(), SqlError> {
    match page::header(p)?.page_type {
        page::HEAP => heap_page::validate(p),
        page::FREE if p.get(12..).ok_or_else(corrupt)?.iter().all(|b| *b == 0) => Ok(()),
        _ => Err(corrupt()),
    }
}

/// Apply a record to a verified page, or to a fresh zero page for image repair.
/// A failed operation does not advance the LSN.
pub fn apply(p: &mut Page, op: &PageOp, lsn: u64) -> Result<(), SqlError> {
    if page::lsn(p) >= lsn {
        return Ok(());
    }
    match op {
        PageOp::Init { page_type } => match *page_type {
            page::FREE => *p = [0; PAGE_SIZE],
            page::HEAP => heap_page::init(p),
            _ => return Err(corrupt()),
        },
        PageOp::Insert { slot, tuple } => {
            heap_page::check_size(tuple.len())?;
            heap_page::validate(p)?;
            heap_page::insert_at(p, *slot, tuple)?.ok_or_else(corrupt)?;
        }
        PageOp::Delete { slot } => heap_page::delete(p, *slot)?,
        PageOp::Update { slot, tuple } => {
            if !heap_page::update_in_place(p, *slot, tuple)? {
                return Err(corrupt());
            }
        }
        PageOp::Compact => heap_page::compact(p)?,
        PageOp::Restore { slot, slots, tuple } => {
            heap_page::restore(p, *slot, *slots, tuple.as_deref())?;
        }
        PageOp::FullImage(image) => {
            validate(image)?;
            p.copy_from_slice(image.as_slice());
        }
    }
    page::set_lsn(p, lsn);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trip(op: &PageOp) {
        let mut bytes = Vec::new();
        op.encode(&mut bytes);
        assert!(PageOp::decode(&bytes).as_ref() == Ok(op));
        for n in 0..bytes.len() {
            if let Some(prefix) = bytes.get(..n) {
                assert!(PageOp::decode(prefix).is_err());
            }
        }
        bytes.push(0);
        assert!(PageOp::decode(&bytes).is_err());
    }

    #[test]
    fn replay() {
        round_trip(&PageOp::Restore { slot: 1, slots: 2, tuple: Some(b"old".to_vec()) });
        round_trip(&PageOp::Restore { slot: 0, slots: 0, tuple: None });
        let mut original = [0; PAGE_SIZE];
        heap_page::init(&mut original);
        assert!(heap_page::insert(&mut original, b"a") == Ok(Some(0)));
        assert!(heap_page::insert(&mut original, b"b") == Ok(Some(1)));
        assert!(heap_page::delete(&mut original, 0).is_ok());
        assert!(heap_page::update_in_place(&mut original, 1, b"long") == Ok(true));
        assert!(heap_page::compact(&mut original).is_ok());
        page::set_lsn(&mut original, 6);
        let ops = vec![
            PageOp::Init { page_type: page::HEAP },
            PageOp::Insert { slot: 0, tuple: b"a".to_vec() },
            PageOp::Insert { slot: 1, tuple: b"b".to_vec() },
            PageOp::Delete { slot: 0 },
            PageOp::Update { slot: 1, tuple: b"long".to_vec() },
            PageOp::Compact,
        ];
        let mut p = [0; PAGE_SIZE];
        for op in &ops {
            round_trip(op);
        }
        for _ in 0..2 {
            for (i, op) in ops.iter().enumerate() {
                assert!(apply(&mut p, op, i as u64 + 1).is_ok());
            }
            assert!(p == original);
        }
        let image = PageOp::FullImage(Box::new(original));
        round_trip(&image);
        let mut repaired = [0; PAGE_SIZE];
        assert!(apply(&mut repaired, &image, 6).is_ok());
        assert!(repaired == original);
    }

    #[test]
    fn random_inputs() {
        let mut seed = 41u32;
        for len in 0..256 {
            let mut input = Vec::new();
            for _ in 0..len {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                input.push((seed >> 24) as u8);
            }
            if let Ok(op) = PageOp::decode(&input) {
                round_trip(&op);
            }
            round_trip(&PageOp::Insert { slot: seed as u16, tuple: input });
        }
    }
}
