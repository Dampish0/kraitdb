//! The only authoritative checkpoint pointer. Never search for an unpublished checkpoint.
use crate::{corrupt, io_error, record::Input, Lsn};
use std::fs::{self, File};
use std::io::{ErrorKind, Read, Write};
use types::SqlError;

const MAGIC: u32 = 0x4b524149;
const VERSION: u32 = 1;

/// Both pointers are scan starts. A checkpoint at byte zero is valid.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Control {
    pub checkpoint_lsn: Lsn,
    pub redo_lsn: Lsn,
    pub clean_shutdown: bool,
}

impl Control {
    /// Missing means scan from zero. Never silently discard an unreadable pointer.
    pub fn read(dir: &str) -> Result<Option<Control>, SqlError> {
        let mut file = match File::open(format!("{}/krait.control", dir)) {
            Ok(f) => f,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(io_error(e)),
        };
        let mut bytes = [0; 29];
        if file.metadata().map_err(io_error)?.len() != bytes.len() as u64 {
            return Err(corrupt("wrong control file length"));
        }
        file.read_exact(&mut bytes).map_err(io_error)?;
        let mut input = Input(&bytes);
        if input.word()? != MAGIC || input.word()? != VERSION {
            return Err(corrupt("invalid control file magic or version"));
        }
        let checkpoint_lsn = input.long()?;
        let redo_lsn = input.long()?;
        let flag = input.byte()?;
        let data = bytes.get(..25).ok_or_else(|| corrupt("short control file"))?;
        if flag > 1 || redo_lsn > checkpoint_lsn || input.word()? != crc32c::crc32c(data) {
            return Err(corrupt("invalid control file"));
        }
        Ok(Some(Control { checkpoint_lsn, redo_lsn, clean_shutdown: flag == 1 }))
    }

    /// The caller serializes control updates and flushes the referenced WAL first.
    pub fn write(&self, dir: &str) -> Result<(), SqlError> {
        if self.redo_lsn > self.checkpoint_lsn {
            return Err(crate::invalid("redo starts after checkpoint"));
        }
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&MAGIC.to_le_bytes());
        bytes.extend_from_slice(&VERSION.to_le_bytes());
        bytes.extend_from_slice(&self.checkpoint_lsn.to_le_bytes());
        bytes.extend_from_slice(&self.redo_lsn.to_le_bytes());
        bytes.push(self.clean_shutdown as u8);
        let crc = crc32c::crc32c(&bytes);
        bytes.extend_from_slice(&crc.to_le_bytes());
        let tmp = format!("{}/krait.control.tmp", dir);
        let mut file = File::create(&tmp).map_err(io_error)?;
        file.write_all(&bytes).map_err(io_error)?;
        file.sync_data().map_err(io_error)?;
        fs::rename(tmp, format!("{}/krait.control", dir)).map_err(io_error)?;
        File::open(dir).and_then(|f| f.sync_all()).map_err(io_error)
    }
}
