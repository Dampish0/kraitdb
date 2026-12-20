//! A segment is just a piece of the byte stream. No headers or boundary padding.
use crate::{advance, corrupt, invalid, io_error, Lsn};
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Seek, SeekFrom, Write};
use types::SqlError;

pub const DEFAULT_SEGMENT_SIZE: u64 = 64 * 1024 * 1024;

pub(crate) fn check_size(size: u64) -> Result<(), SqlError> {
    if size < 1024 || size > 1 << 30 {
        return Err(invalid("WAL segment size must be between 1 KiB and 1 GiB"));
    }
    Ok(())
}

pub(crate) fn path(dir: &str, start: Lsn) -> String {
    format!("{}/wal/{:016X}", dir, start)
}

/// Hold the directory lock for the writer's entire life, including tail discovery.
pub(crate) struct Segments {
    pub(crate) dir: String,
    pub(crate) size: u64,
    directory: File,
}

impl Segments {
    pub(crate) fn lock(dir: &str, size: u64) -> Result<Segments, SqlError> {
        check_size(size)?;
        let name = format!("{}/wal", dir);
        match fs::create_dir(&name) {
            Ok(()) => File::open(dir).and_then(|f| f.sync_all()).map_err(io_error)?,
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            Err(e) => return Err(io_error(e)),
        }
        let directory = File::open(&name).map_err(io_error)?;
        directory.try_lock().map_err(|_| SqlError::new("55P03", "cannot lock WAL directory".to_string()))?;
        Ok(Segments { dir: dir.to_string(), size, directory })
    }

    /// Drop every suffix file, even beyond a gap. Shrinking before extending ensures
    /// that a shorter replacement cannot expose a stale but checksum-valid record.
    pub(crate) fn repair(&self, end: Lsn) -> Result<(), SqlError> {
        let offset = end % self.size;
        let base = end.checked_sub(offset).ok_or_else(|| corrupt("invalid WAL offset"))?;
        let mut obsolete = Vec::new();
        for entry in fs::read_dir(format!("{}/wal", self.dir)).map_err(io_error)? {
            let item = entry.map_err(io_error)?;
            if let Ok(name) = item.file_name().into_string() {
                if name.len() == 16 {
                    if let Ok(start) = u64::from_str_radix(&name, 16) {
                        if name != format!("{:016X}", start) || start % self.size != 0 {
                            return Err(invalid("unexpected WAL segment name or segment size"));
                        }
                        if start > base || (start == base && offset == 0) {
                            obsolete.push(start);
                        }
                    }
                }
            }
        }
        if end > 0 {
            let start = if offset == 0 {
                base.checked_sub(self.size).ok_or_else(|| corrupt("invalid WAL end"))?
            } else {
                base
            };
            let last = OpenOptions::new().write(true).open(path(&self.dir, start)).map_err(io_error)?;
            if offset != 0 {
                last.set_len(offset).map_err(io_error)?;
                last.set_len(self.size).map_err(io_error)?;
            }
            // Also covers a process crash after write but before fdatasync.
            last.sync_data().map_err(io_error)?;
        }
        for start in obsolete {
            fs::remove_file(path(&self.dir, start)).map_err(io_error)?;
        }
        self.directory.sync_all().map_err(io_error)
    }

    /// The caller has durably advanced control and accounted for undo.
    pub(crate) fn prune(&self, before: Lsn) -> Result<(), SqlError> {
        let mut removed = false;
        for entry in fs::read_dir(format!("{}/wal", self.dir)).map_err(io_error)? {
            if let Ok(name) = entry.map_err(io_error)?.file_name().into_string() {
                if let Ok(start) = u64::from_str_radix(&name, 16) {
                    if start % self.size == 0 && name == format!("{:016X}", start)
                        && start.checked_add(self.size).map_or(false, |end| end <= before) {
                        fs::remove_file(path(&self.dir, start)).map_err(io_error)?;
                        removed = true;
                    }
                }
            }
        }
        if removed {
            self.directory.sync_all().map_err(io_error)?;
        }
        Ok(())
    }

    /// Seal each touched file in order. Even a multi-segment batch has only one
    /// sync_data call per file. Publish the end only after directory sync succeeds.
    pub(crate) fn write(&self, mut pos: Lsn, mut data: &[u8], calls: &mut u64) -> Result<(), SqlError> {
        let mut created = false;
        while !data.is_empty() {
            let offset = pos % self.size;
            let base = pos.checked_sub(offset).ok_or_else(|| corrupt("invalid WAL offset"))?;
            let room = self.size.checked_sub(offset).ok_or_else(|| corrupt("invalid WAL size"))?;
            let n = data.len().min(room as usize);
            let name = path(&self.dir, base);
            let mut file = OpenOptions::new().write(true).create_new(offset == 0).open(name).map_err(io_error)?;
            if offset == 0 {
                file.set_len(self.size).map_err(io_error)?;
                created = true;
            }
            file.seek(SeekFrom::Start(offset)).map_err(io_error)?;
            file.write_all(data.get(..n).ok_or_else(|| corrupt("short WAL buffer"))?).map_err(io_error)?;
            *calls = calls.saturating_add(1);
            file.sync_data().map_err(io_error)?;
            data = data.get(n..).ok_or_else(|| corrupt("short WAL buffer"))?;
            pos = advance(pos, n)?;
        }
        if created {
            self.directory.sync_all().map_err(io_error)?;
        }
        Ok(())
    }
}
