//! One copier per primary. Only its fsynced prefix can be pruned.
//! The segment name binds a cluster, a branch and an absolute offset.
use super::*;
use wal::DEFAULT_SEGMENT_SIZE as SIZE;
use std::io::ErrorKind;

#[derive(Default, Clone)]
pub struct Stats {
    pub archived: i64,
    pub failed: i64,
    pub last: Option<String>,
    pub time: u64,
    pub failure: Option<String>,
    pub failed_at: u64,
}

pub(super) fn prefix(h: &History) -> String {
    format!("KA1-{:016X}-{:08X}-{:016X}-", h.id, h.timeline(), h.forks.last().map_or(0, |p| p.1))
}

pub(super) fn sync_dir(dir: &str) -> Result<(), SqlError> {
    File::open(dir).and_then(|d| d.sync_all()).map_err(io)
}

pub(super) fn atomic(dir: &str, name: &str, bytes: &[u8]) -> Result<(), SqlError> {
    let path = format!("{}/{}", dir, name);
    let tmp = format!("{}.tmp", path);
    let mut f = File::create(&tmp).map_err(io)?;
    f.write_all(bytes).map_err(io)?;
    f.sync_all().map_err(io)?;
    fs::rename(tmp, path).map_err(io)?;
    sync_dir(dir)
}

/// Recover the pin from retained files, including one whose rename
/// succeeded just before a crash. Never skip a hole in the local prefix.
pub(super) fn begin(dir: &str, archive: Option<&str>, end: u64) -> Result<u64, SqlError> {
    let path = format!("{}/krait.archive", dir);
    match File::open(path) {
        Ok(f) => {
            let mut configured = String::new();
            f.take(8193).read_to_string(&mut configured).map_err(io)?;
            if archive != configured.strip_prefix("KA1\n") || archive.is_none() {
                return Err(error("restart with the original --wal-archive directory"));
            }
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {
            if let Some(dest) = archive {
                if dest.is_empty() || dest.len() > 4096 { return Err(invalid()); }
                fs::create_dir_all(dest).map_err(io)?;
                atomic(dir, "krait.archive", format!("KA1\n{}", dest).as_bytes())?;
            } else { return Ok(u64::MAX); }
        }
        Err(e) => return Err(io(e)),
    }
    let mut at = end.saturating_sub(end % SIZE);
    for entry in fs::read_dir(format!("{}/wal", dir)).map_err(io)? {
        // Foreign names that are not UTF-8 are never WAL segments.
        let Ok(name) = entry.map_err(io)?.file_name().into_string() else { continue };
        if let Ok(n) = u64::from_str_radix(&name, 16) {
            if name == format!("{:016X}", n) && n % SIZE == 0 { at = at.min(n); }
        }
    }
    Ok(at)
}

/// The archive has a fixed-length payload and a CRC over name and data.
/// On retry compare every byte, refusing to replace conflicting history.
fn save(dir: &str, dest: &str, name: &str, at: u64) -> Result<(), SqlError> {
    let mut src = File::open(transport::segment(dir, at)).map_err(io)?;
    if src.metadata().map_err(io)?.len() != SIZE { return Err(invalid()); }
    let path = format!("{}/{}", dest, name);
    let tmp = format!("{}.tmp", path);
    let (mut f, exists) = match File::open(&path) {
        Ok(f) => {
            if f.metadata().map_err(io)?.len() != SIZE + 4 { return Err(invalid()); }
            (f, true)
        }
        Err(e) if e.kind() == ErrorKind::NotFound => (File::create(&tmp).map_err(io)?, false),
        Err(e) => return Err(io(e)),
    };
    let mut buf = vec![0; 65536];
    let mut prior = vec![0; 65536];
    let mut crc = crc32c::crc32c(name.as_bytes());
    for _ in 0..SIZE / 65536 {
        src.read_exact(&mut buf).map_err(io)?;
        crc = crc32c::extend(crc, &buf);
        if exists {
            f.read_exact(&mut prior).map_err(io)?;
            if prior != buf { return Err(error("conflicting archived WAL")); }
        } else {
            f.write_all(&buf).map_err(io)?;
        }
    }
    if exists {
        let mut bytes = [0; 4];
        f.read_exact(&mut bytes).map_err(io)?;
        if crc.to_le_bytes() != bytes { return Err(invalid()); }
    } else {
        f.write_all(&crc.to_le_bytes()).map_err(io)?;
    }
    f.sync_all().map_err(io)?;
    if !exists { fs::rename(tmp, path).map_err(io)?; }
    sync_dir(dest)
}

impl Node {
    pub fn archiver_stats(&self) -> Result<Stats, SqlError> { Ok(self.lock()?.stats.clone()) }

    fn copy_next(&self, dest: &str) -> Result<bool, SqlError> {
        let s = self.lock()?;
        let at = s.archived;
        if s.meta.received.is_some() || s.end.saturating_sub(at) < SIZE { return Ok(false); }
        let name = format!("{}{:016X}", prefix(&s.meta.history), at);
        drop(s);
        let result = save(&self.dir, dest, &name, at);
        let mut s = self.lock()?;
        if let Err(e) = result {
            s.stats.failed = s.stats.failed.saturating_add(1);
            s.stats.failure = Some(name);
            s.stats.failed_at = now();
            return Err(e);
        }
        s.archived = at.checked_add(SIZE).ok_or_else(invalid)?;
        s.stats.archived = s.stats.archived.saturating_add(1);
        s.stats.time = now();
        s.stats.last = Some(name);
        Ok(true)
    }

    pub fn archive(&self, dest: &str) {
        loop {
            match self.copy_next(dest) {
                Ok(true) => continue,
                Ok(false) => std::thread::sleep(Duration::from_millis(50)),
                Err(e) => {
                    eprintln!("archive failure: {} {} (retrying)", e.code, e.message);
                    std::thread::sleep(Duration::from_secs(1));
                }
            }
        }
    }
}
