//! An 8192-byte page. Little-endian header offsets in bytes:
//! 0 LSN (8), 8 CRC32C (4), 12 type (1), 13 flags (1), 14 lower (2),
//! 16 upper (2), 18..24 reserved. The contiguous gap is [lower, upper).
//! Type 0 is free, 1 heap. 2 and 3 are reserved for tree and metadata pages.

use types::SqlError;
use crate::corrupt;

pub const PAGE_SIZE: usize = 8192;
pub const HEADER_SIZE: usize = 24;
pub type Page = [u8; PAGE_SIZE];
pub const FREE: u8 = 0;
pub const HEAP: u8 = 1;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Header {
    pub lsn: u64,
    pub page_type: u8,
    pub flags: u8,
    pub lower: u16,
    pub upper: u16,
}

/// All callers use fixed offsets or bounded line pointer numbers.
pub(crate) fn put(p: &mut Page, at: usize, bytes: &[u8]) {
    if let Some(dst) = p.get_mut(at..at.saturating_add(bytes.len())) {
        dst.copy_from_slice(bytes);
    }
}

pub(crate) fn word(p: &Page, at: usize) -> u16 {
    let mut bytes = [0; 2];
    if let Some(src) = p.get(at..at.saturating_add(2)) {
        bytes.copy_from_slice(src);
    }
    u16::from_le_bytes(bytes)
}

/// Read the LSN independently of page type, including on an uninitialized page.
pub fn lsn(p: &Page) -> u64 {
    let mut bytes = [0; 8];
    if let Some(src) = p.get(..8) {
        bytes.copy_from_slice(src);
    }
    u64::from_le_bytes(bytes)
}

/// Check the common layout. A dirty in-memory page may have a stale CRC.
pub fn header(p: &Page) -> Result<Header, SqlError> {
    let h = Header {
        lsn: lsn(p),
        page_type: *p.get(12).ok_or_else(corrupt)?,
        flags: *p.get(13).ok_or_else(corrupt)?,
        lower: word(p, 14),
        upper: word(p, 16),
    };
    match h.page_type {
        FREE if h.lower == 0 && h.upper == 0 => Ok(h),
        HEAP if h.lower >= HEADER_SIZE as u16 && h.lower <= h.upper
            && h.upper <= PAGE_SIZE as u16 => Ok(h),
        _ => Err(corrupt()),
    }
}

pub(crate) fn set_header(p: &mut Page, h: Header) {
    set_lsn(p, h.lsn);
    put(p, 12, &[h.page_type, h.flags]);
    put(p, 14, &h.lower.to_le_bytes());
    put(p, 16, &h.upper.to_le_bytes());
}

/// The CRC is computed only on write-out. Clear any old CRC so redo and
/// normal execution agree even across a flush and reload.
pub fn set_lsn(p: &mut Page, value: u64) {
    put(p, 0, &value.to_le_bytes());
    put(p, 8, &[0; 4]);
}

fn checksum(p: &Page) -> u32 {
    let start = crc32c::crc32c(p.get(..8).unwrap_or_default());
    crc32c::extend(crc32c::extend(start, &[0; 4]), p.get(12..).unwrap_or_default())
}

/// Sparse extension yields zero pages without a stored checksum.
pub fn checksum_ok(p: &Page) -> bool {
    p.iter().all(|b| *b == 0) || p.get(8..12) == Some(checksum(p).to_le_bytes().as_slice())
}

pub fn set_checksum(p: &mut Page) {
    let crc = checksum(p);
    put(p, 8, &crc.to_le_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_and_crc() {
        let mut p = [0; PAGE_SIZE];
        assert!(checksum_ok(&p));
        let h = Header { lsn: u64::MAX, page_type: HEAP, flags: 7, lower: 32, upper: 8100 };
        set_header(&mut p, h);
        set_checksum(&mut p);
        assert!(checksum_ok(&p));
        assert!(header(&p) == Ok(h));
        put(&mut p, 8191, &[1]);
        assert!(!checksum_ok(&p));
        put(&mut p, 14, &[255, 255]);
        assert!(header(&p).is_err());
    }
}
