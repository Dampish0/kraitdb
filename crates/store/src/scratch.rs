//! The scratch file that holds what a snapshot image has no memory for.
//!
//! It has no name once it is open, so it ends with the process, and nothing
//! in it is needed again: the image is built from the store at each start.
//! Each piece is written once, checked by a CRC32C when it is read, and its
//! room is used again when the last root that needed it is gone.
use crate::corrupt;
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard};
use types::SqlError;

/// Handles to the one file: Rattle's std has no positioned reads, so each
/// can serve one reader at a time.
const HANDLES: usize = 16;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_,T> { m.lock().unwrap_or_else(|e| e.into_inner()) }

/// Where a piece is, and what it must hold.
#[derive(Clone, Copy)]
pub(crate) struct Place {
    at: u64,
    len: usize,
    sum: u32,
}

/// The room a piece of `len` bytes takes. Few sizes, so that a freed place
/// fits a later piece, and at most an eighth of it unused.
fn room(len: usize) -> Option<u64> {
    let unit = (len.checked_next_power_of_two()? / 8).max(512);
    u64::try_from(len.div_ceil(unit).checked_mul(unit)?).ok()
}

#[derive(Default)]
struct Rooms {
    end: u64,
    used: usize,
    free: BTreeMap<u64,Vec<u64>>,
}

pub(crate) struct Scratch {
    files: Vec<Mutex<File>>,
    next: AtomicUsize,
    rooms: Mutex<Rooms>,
    /// The most bytes that the file may take.
    cap: u64,
}

impl Scratch {
    pub(crate) fn open(path: &str, cap: u64) -> Result<Scratch,SqlError> {
        let failed = |e: std::io::Error| SqlError::new("58030", format!("could not open file \"{}\": {}", path, e));
        // One left by a crash between the two steps below.
        let _ = fs::remove_file(path);
        let mut files = Vec::new();
        files.push(Mutex::new(OpenOptions::new().read(true).write(true).create_new(true).mode(0o600).open(path).map_err(failed)?));
        while files.len() < HANDLES {
            files.push(Mutex::new(OpenOptions::new().read(true).write(true).open(path).map_err(failed)?));
        }
        fs::remove_file(path).map_err(failed)?;
        Ok(Scratch { files, next: AtomicUsize::new(0), rooms: Mutex::default(), cap })
    }

    pub(crate) fn cap(&self) -> u64 { self.cap }

    /// The bytes that the file takes now.
    pub(crate) fn size(&self) -> u64 { lock(&self.rooms).end }

    fn file(&self) -> Result<MutexGuard<'_,File>,SqlError> {
        let start = self.next.fetch_add(1,Ordering::Relaxed);
        let n = start.checked_rem(self.files.len()).ok_or_else(corrupt)?;
        Ok(lock(self.files.get(n).ok_or_else(corrupt)?))
    }

    /// None if there is no room, or the disk refuses it.
    pub(crate) fn write(&self, bytes: &[u8]) -> Option<Place> {
        let size = room(bytes.len())?;
        let at = {
            let mut rooms = lock(&self.rooms);
            let at = match rooms.free.get_mut(&size).and_then(|v| v.pop()) {
                Some(at) => at,
                None => {
                    let at = rooms.end;
                    let end = at.checked_add(size).filter(|end| *end <= self.cap)?;
                    rooms.end = end;
                    at
                }
            };
            rooms.used = rooms.used.saturating_add(1);
            at
        };
        let place = Place { at, len: bytes.len(), sum: crc32c::crc32c(bytes) };
        let written = self.file().ok().and_then(|mut f| {
            f.seek(SeekFrom::Start(at)).ok()?;
            f.write_all(bytes).ok()
        });
        if written.is_none() { self.free(place); return None; }
        Some(place)
    }

    pub(crate) fn read(&self, place: Place) -> Result<Vec<u8>,SqlError> {
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(place.len).map_err(|_| SqlError::new("53200", "out of memory".to_string()))?;
        bytes.resize(place.len,0);
        {
            let mut f = self.file()?;
            f.seek(SeekFrom::Start(place.at)).and_then(|_| f.read_exact(&mut bytes))
                .map_err(|e| SqlError::new("58030", format!("could not read the snapshot scratch file: {}", e)))?;
        }
        if crc32c::crc32c(&bytes) != place.sum {
            return Err(SqlError::new("XX001", "the snapshot scratch file is damaged".to_string()));
        }
        Ok(bytes)
    }

    pub(crate) fn free(&self, place: Place) {
        let Some(size) = room(place.len) else { return; };
        let mut rooms = lock(&self.rooms);
        rooms.used = rooms.used.saturating_sub(1);
        if rooms.used != 0 { rooms.free.entry(size).or_default().push(place.at); return; }
        // Nobody needs any of it: give the disk space back.
        rooms.free.clear();
        rooms.end = 0;
        if let Ok(f) = self.file() { let _ = f.set_len(0); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open(name: &str, cap: u64) -> Scratch {
        let dir = std::env::var("TEST_TMPDIR").unwrap_or_else(|_| "/tmp".to_string());
        match Scratch::open(&format!("{}/{}", dir, name),cap) { Ok(s) => s, Err(e) => panic!("{}", e.message) }
    }

    #[test]
    fn places_are_used_again_and_given_back() {
        let s = open("scratch_places",4096);
        let write = |n: usize, b: u8| s.write(&vec![b; n]);
        let (Some(a),Some(b)) = (write(1000,1),write(3000,2)) else { panic!("no room"); };
        assert!(s.size() == 1024 + 3072);
        assert!(write(1,3).is_none());
        assert!(s.read(a).ok() == Some(vec![1; 1000]) && s.read(b).ok() == Some(vec![2; 3000]));
        s.free(a);
        let Some(c) = write(700,4) else { panic!("the place is lost"); };
        assert!(s.size() == 4096 && s.read(c).ok() == Some(vec![4; 700]));
        s.free(b);
        s.free(c);
        assert!(s.size() == 0 && write(4000,5).is_some());
    }

    #[test]
    fn damage_is_noticed() {
        let s = open("scratch_damage",4096);
        let Some(place) = s.write(&[7; 100]) else { panic!("no room"); };
        {
            let Ok(mut f) = s.file() else { panic!("no file"); };
            assert!(f.seek(SeekFrom::Start(50)).and_then(|_| f.write_all(&[8])).is_ok());
        }
        assert!(matches!(s.read(place), Err(e) if e.code == "XX001"));
        // A file that lost its end.
        if let Ok(f) = s.file() { assert!(f.set_len(10).is_ok()); }
        assert!(matches!(s.read(place), Err(e) if e.code == "58030"));
    }
}
