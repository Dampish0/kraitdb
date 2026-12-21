//! The only authoritative checkpoint pointer. Never search for an unpublished checkpoint.
use crate::{corrupt, io_error, record::Input, Lsn};
use std::fs::{self, File};
use std::io::{ErrorKind, Read, Write};
use types::SqlError;

const MAGIC: u32 = 0x4b524149;
const VERSION: u32 = 3;
const UNKNOWN: u64 = u64::MAX;

/// Both pointers are scan starts. A checkpoint at byte zero is valid.
/// Version 2 adds the timestamp of the last commit record at or before
/// the WAL this pointer recovers (None: unknown, as for version 1).
/// Earlier builds reject version 2 files by length, failing closed.
/// Version 3 has the version 2 layout and marks the multi-database
/// system heap (docs/databases.md). Builds before it accept only
/// versions 1 and 2, so they refuse an upgraded directory.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Control {
    pub checkpoint_lsn: Lsn,
    pub redo_lsn: Lsn,
    pub clean_shutdown: bool,
    pub commit_time: Option<u64>,
}

impl Control {
    /// Missing means scan from zero. Never silently discard an unreadable pointer.
    pub fn read(dir: &str) -> Result<Option<Control>, SqlError> {
        let mut file = match File::open(format!("{}/krait.control", dir)) {
            Ok(f) => f,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(io_error(e)),
        };
        let mut buf = [0u8; 37];
        let len = file.metadata().map_err(io_error)?.len();
        let body = match len { 29 => 25, 37 => 33, _ => return Err(corrupt("wrong control file length")) };
        file.read_exact(buf.get_mut(..len as usize).ok_or_else(|| corrupt("short control file"))?).map_err(io_error)?;
        let bytes: &[u8] = buf.get(..len as usize).ok_or_else(|| corrupt("short control file"))?;
        let mut input = Input(bytes);
        let magic = input.word()?;
        let version = input.word()?;
        let known = if body == 25 { version == 1 } else { version == 2 || version == VERSION };
        if magic != MAGIC || !known {
            return Err(corrupt("invalid control file magic or version"));
        }
        let checkpoint_lsn = input.long()?;
        let redo_lsn = input.long()?;
        let flag = input.byte()?;
        let commit = if version == 1 { UNKNOWN } else { input.long()? };
        let data = bytes.get(..body).ok_or_else(|| corrupt("short control file"))?;
        if flag > 1 || redo_lsn > checkpoint_lsn || input.word()? != crc32c::crc32c(data) {
            return Err(corrupt("invalid control file"));
        }
        let commit_time = if commit == UNKNOWN { None } else { Some(commit) };
        Ok(Some(Control { checkpoint_lsn, redo_lsn, clean_shutdown: flag == 1, commit_time }))
    }

    /// Online backups use the same bytes as local publication.
    pub fn encode(&self) -> Result<Vec<u8>, SqlError> {
        if self.redo_lsn > self.checkpoint_lsn {
            return Err(crate::invalid("redo starts after checkpoint"));
        }
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&MAGIC.to_le_bytes());
        bytes.extend_from_slice(&VERSION.to_le_bytes());
        bytes.extend_from_slice(&self.checkpoint_lsn.to_le_bytes());
        bytes.extend_from_slice(&self.redo_lsn.to_le_bytes());
        bytes.push(self.clean_shutdown as u8);
        bytes.extend_from_slice(&self.commit_time.map_or(UNKNOWN, |t| t.min(UNKNOWN - 1)).to_le_bytes());
        let crc = crc32c::crc32c(&bytes);
        bytes.extend_from_slice(&crc.to_le_bytes());
        Ok(bytes)
    }

    /// The caller serializes control updates and flushes the referenced WAL first.
    pub fn write(&self, dir: &str) -> Result<(), SqlError> {
        let bytes = self.encode()?;
        let tmp = format!("{}/krait.control.tmp", dir);
        let mut file = File::create(&tmp).map_err(io_error)?;
        file.write_all(&bytes).map_err(io_error)?;
        file.sync_data().map_err(io_error)?;
        fs::rename(tmp, format!("{}/krait.control", dir)).map_err(io_error)?;
        File::open(dir).and_then(|f| f.sync_all()).map_err(io_error)
    }
}
