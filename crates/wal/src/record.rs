//! Little-endian records. The CRC protects the length and all header fields.
use crate::{corrupt, no_memory, Lsn};
use types::SqlError;

pub(crate) const HEADER: usize = 26;
/// Includes the header. Bounds scratch space even for a plausible but false length.
pub const MAX_RECORD: usize = 4 * 1024 * 1024;

/// All page and catalog bytes belong to the caller.
#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    PageRedo { rel: u32, page_no: u32, payload: Vec<u8> },
    Commit,
    /// Version two decisions carry UTC microseconds since 2000.
    CommitAt(u64),
    RestorePoint(String),
    Padding(usize),
    Abort,
    /// redo_lsn is a scan boundary. rec_lsn and last_lsn are record ends.
    Checkpoint {
        redo_lsn: Lsn,
        dirty_pages: Vec<(u32, u32, Lsn)>,
        active_xids: Vec<(u64, Lsn)>,
        next_xid: u64,
        next_rel: u32,
    },
    Logical { payload: Vec<u8> },
    /// Redo the inverse of the record at original_start, then skip it during undo.
    Compensation { original_start: Lsn, undo_next_lsn: Lsn },
}

/// xid zero is nontransactional. Link each transaction's records with append's result.
#[derive(Debug, Clone, PartialEq)]
pub struct Record {
    pub xid: u64,
    pub prev_lsn: Lsn,
    pub flags: u8,
    pub kind: Kind,
}

fn too_large() -> SqlError {
    SqlError::new("54000", "WAL record exceeds 4 MiB".to_string())
}

impl Record {
    /// Flags are opaque and default to zero.
    pub fn new(xid: u64, prev_lsn: Lsn, kind: Kind) -> Record {
        Record { xid, prev_lsn, flags: 0, kind }
    }

    fn layout(&self) -> Result<(u8, usize), SqlError> {
        let (tag, size) = match &self.kind {
            Kind::PageRedo { payload, .. } => (1, payload.len().checked_add(8)),
            Kind::Commit => (2, Some(0)),
            Kind::CommitAt(_) => (7, Some(8)),
            Kind::RestorePoint(name) if !name.is_empty() && name.len() <= 63 => (8, Some(name.len())),
            Kind::RestorePoint(_) => return Err(bad_record()),
            Kind::Padding(n) => (9, Some(*n)),
            Kind::Abort => (3, Some(0)),
            Kind::Checkpoint { dirty_pages, active_xids, .. } => {
                let items = dirty_pages.len().checked_add(active_xids.len()).ok_or_else(too_large)?;
                (4, items.checked_mul(16).and_then(|n| n.checked_add(28)))
            }
            Kind::Logical { payload } => (5, Some(payload.len())),
            Kind::Compensation { .. } => (6, Some(16)),
        };
        let len = size.and_then(|n| n.checked_add(HEADER)).ok_or_else(too_large)?;
        if len > MAX_RECORD {
            return Err(too_large());
        }
        Ok((tag, len))
    }

    /// Encodes exactly one record, with no alignment padding between records.
    pub fn encode(&self) -> Result<Vec<u8>, SqlError> {
        let (tag, len) = self.layout()?;
        let mut out = Vec::new();
        out.try_reserve(len).map_err(|_| no_memory())?;
        out.extend_from_slice(&(len as u32).to_le_bytes());
        out.extend_from_slice(&[0, 0, 0, 0, tag, self.flags]);
        out.extend_from_slice(&self.xid.to_le_bytes());
        out.extend_from_slice(&self.prev_lsn.to_le_bytes());
        match &self.kind {
            Kind::PageRedo { rel, page_no, payload } => {
                out.extend_from_slice(&rel.to_le_bytes());
                out.extend_from_slice(&page_no.to_le_bytes());
                out.extend_from_slice(payload);
            }
            Kind::Logical { payload } => out.extend_from_slice(payload),
            Kind::Checkpoint { redo_lsn, dirty_pages, active_xids, next_xid, next_rel } => {
                out.extend_from_slice(&redo_lsn.to_le_bytes());
                out.extend_from_slice(&next_xid.to_le_bytes());
                out.extend_from_slice(&next_rel.to_le_bytes());
                out.extend_from_slice(&(dirty_pages.len() as u32).to_le_bytes());
                out.extend_from_slice(&(active_xids.len() as u32).to_le_bytes());
                for &(rel, page, rec) in dirty_pages {
                    out.extend_from_slice(&rel.to_le_bytes());
                    out.extend_from_slice(&page.to_le_bytes());
                    out.extend_from_slice(&rec.to_le_bytes());
                }
                for &(xid, last) in active_xids {
                    out.extend_from_slice(&xid.to_le_bytes());
                    out.extend_from_slice(&last.to_le_bytes());
                }
            }
            Kind::Compensation { original_start, undo_next_lsn } => {
                out.extend_from_slice(&original_start.to_le_bytes());
                out.extend_from_slice(&undo_next_lsn.to_le_bytes());
            }
            Kind::CommitAt(t) => out.extend_from_slice(&t.to_le_bytes()),
            Kind::RestorePoint(name) => out.extend_from_slice(name.as_bytes()),
            Kind::Padding(_) => out.resize(len, 0),
            Kind::Commit | Kind::Abort => {}
        }
        let crc = crc32c::crc32c(&out);
        out.get_mut(4..8).ok_or_else(bad_record)?.copy_from_slice(&crc.to_le_bytes());
        Ok(out)
    }

    /// Requires an exact length and a valid checksum before copying any payload.
    pub fn decode(bytes: &[u8]) -> Result<Record, SqlError> {
        let mut input = Input(bytes);
        let len = input.word()? as usize;
        if len != bytes.len() || len < HEADER || len > MAX_RECORD {
            return Err(bad_record());
        }
        let expected = input.word()?;
        let crc = crc32c::extend(crc32c::crc32c(&(len as u32).to_le_bytes()), &[0; 4]);
        if crc32c::extend(crc, input.0) != expected {
            return Err(bad_record());
        }
        let tag = input.byte()?;
        let flags = input.byte()?;
        let xid = input.long()?;
        let prev_lsn = input.long()?;
        let kind = match tag {
            1 => Kind::PageRedo { rel: input.word()?, page_no: input.word()?, payload: input.rest()? },
            2 => Kind::Commit,
            7 if xid != 0 => Kind::CommitAt(input.long()?),
            8 if xid == 0 && !input.0.is_empty() && input.0.len() <= 63 => {
                Kind::RestorePoint(String::from_utf8(input.rest()?).map_err(|_| bad_record())?)
            }
            9 if xid == 0 && input.0.iter().all(|b| *b == 0) => {
                let n = input.0.len();
                input.take(n)?;
                Kind::Padding(n)
            }
            7..=9 => return Err(bad_record()),
            3 => Kind::Abort,
            4 => input.checkpoint()?,
            5 => Kind::Logical { payload: input.rest()? },
            6 => Kind::Compensation { original_start: input.long()?, undo_next_lsn: input.long()? },
            _ => return Err(SqlError::new("0A000", format!("unknown WAL record type {}", tag))),
        };
        if !input.0.is_empty() {
            return Err(bad_record());
        }
        Ok(Record { xid, prev_lsn, flags, kind })
    }
}

fn bad_record() -> SqlError {
    corrupt("invalid WAL record")
}

/// A checked cursor shared with the control file decoder.
pub(crate) struct Input<'a>(pub(crate) &'a [u8]);

impl<'a> Input<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], SqlError> {
        let bytes = self.0.get(..n).ok_or_else(bad_record)?;
        self.0 = self.0.get(n..).ok_or_else(bad_record)?;
        Ok(bytes)
    }

    pub(crate) fn byte(&mut self) -> Result<u8, SqlError> {
        self.take(1)?.first().copied().ok_or_else(bad_record)
    }

    pub(crate) fn word(&mut self) -> Result<u32, SqlError> {
        let mut bytes = [0; 4];
        bytes.copy_from_slice(self.take(4)?);
        Ok(u32::from_le_bytes(bytes))
    }

    pub(crate) fn long(&mut self) -> Result<u64, SqlError> {
        let mut bytes = [0; 8];
        bytes.copy_from_slice(self.take(8)?);
        Ok(u64::from_le_bytes(bytes))
    }

    fn rest(&mut self) -> Result<Vec<u8>, SqlError> {
        let mut bytes = Vec::new();
        bytes.try_reserve(self.0.len()).map_err(|_| no_memory())?;
        bytes.extend_from_slice(self.0);
        self.0 = &[];
        Ok(bytes)
    }

    fn checkpoint(&mut self) -> Result<Kind, SqlError> {
        let redo_lsn = self.long()?;
        let next_xid = self.long()?;
        let next_rel = self.word()?;
        let pages = self.word()? as usize;
        let txns = self.word()? as usize;
        if pages.checked_add(txns).and_then(|n| n.checked_mul(16)) != Some(self.0.len()) {
            return Err(bad_record());
        }
        let mut dirty_pages = Vec::new();
        let mut active_xids = Vec::new();
        dirty_pages.try_reserve(pages).map_err(|_| no_memory())?;
        active_xids.try_reserve(txns).map_err(|_| no_memory())?;
        for _ in 0..pages {
            dirty_pages.push((self.word()?, self.word()?, self.long()?));
        }
        for _ in 0..txns {
            active_xids.push((self.long()?, self.long()?));
        }
        Ok(Kind::Checkpoint { redo_lsn, dirty_pages, active_xids, next_xid, next_rel })
    }
}
