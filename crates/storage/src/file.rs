//! One seekable file per relation. Serialize seek plus transfer, since the
//! Rattle dialect exposes a shared file cursor and no positional read/write.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use types::SqlError;
use crate::{internal, ops, page, Page, PAGE_SIZE};

const EXTENT: u64 = 1024 * 1024;

/// How many files `sync_all` syncs at a time. Each waits for the disk, and
/// the file system can serve several of them with one write of its journal.
const SYNCS: usize = 8;

struct Relation {
    file: File,
    pages: u32,
    allocated: u64,
    /// Whether the file may hold changes that no sync has covered. A file
    /// that was found at startup may: a killed server left them behind.
    unsynced: bool,
}

/// Own the directory lock for as long as any relation can be accessed.
pub struct DataFiles {
    base: String,
    relations: Mutex<BTreeMap<u32, Relation>>,
    _lock: File,
}

fn io_error(error: io::Error) -> SqlError {
    SqlError::new("58030", format!("data file I/O error: {}", error))
}

fn invalid(rel: u32, n: u32) -> SqlError {
    SqlError::new("XX001", format!("invalid page in block {} of relation base/{}", n, rel))
}

fn missing(rel: u32) -> SqlError {
    SqlError::new("42P01", format!("relation base/{} is not open", rel))
}

fn too_large() -> SqlError {
    SqlError::new("54000", "relation too large".to_string())
}

fn offset(n: u32) -> u64 {
    n as u64 * PAGE_SIZE as u64
}

fn read(file: &mut File, rel: u32, n: u32, p: &mut Page) -> Result<(), SqlError> {
    file.seek(SeekFrom::Start(offset(n))).map_err(io_error)?;
    file.read_exact(p).map_err(|e| {
        if e.kind() == io::ErrorKind::UnexpectedEof { invalid(rel, n) } else { io_error(e) }
    })
}

impl DataFiles {
    /// Create a directory if needed. A second opener must fail without waiting.
    pub fn open(root: &str) -> Result<DataFiles, SqlError> {
        if root.is_empty() {
            return Err(SqlError::new("22023", "empty data directory".to_string()));
        }
        let base = format!("{}/base", root);
        fs::create_dir_all(base.as_str()).map_err(io_error)?;
        let path = format!("{}/krait.pid", root);
        let lock = OpenOptions::new().read(true).write(true).create(true)
            .open(path.as_str()).map_err(io_error)?;
        lock.try_lock().map_err(|e| match e {
            TryLockError::WouldBlock => SqlError::new("55P03",
                "lock file \"krait.pid\" already exists".to_string()),
            TryLockError::Error(err) => io_error(err),
        })?;
        Ok(DataFiles { base, relations: Mutex::new(BTreeMap::new()), _lock: lock })
    }

    fn files(&self) -> Result<MutexGuard<'_, BTreeMap<u32, Relation>>, SqlError> {
        self.relations.lock().map_err(|_| internal())
    }

    /// Create and open a new relation. Never truncate an existing file.
    pub fn create(&self, rel: u32) -> Result<(), SqlError> {
        let mut files = self.files()?;
        let path = format!("{}/{}", self.base, rel);
        let file = OpenOptions::new().read(true).write(true).create_new(true)
            .open(path.as_str()).map_err(io_error)?;
        files.insert(rel, Relation { file, pages: 0, allocated: 0, unsynced: true });
        Ok(())
    }

    /// Recover the logical end from the last written page. The unwritten
    /// part of a preallocated extent consists of all-zero blocks.
    pub fn open_relation(&self, rel: u32) -> Result<(), SqlError> {
        let mut files = self.files()?;
        if files.contains_key(&rel) {
            return Ok(());
        }
        let path = format!("{}/{}", self.base, rel);
        let mut file = OpenOptions::new().read(true).write(true)
            .open(path.as_str()).map_err(io_error)?;
        let allocated = file.metadata().map_err(io_error)?.len();
        let count = allocated / PAGE_SIZE as u64;
        if count > u32::MAX as u64 + 1 {
            return Err(too_large());
        }
        if allocated % PAGE_SIZE as u64 != 0 {
            return Err(invalid(rel, count as u32));
        }
        let mut pages = count;
        let mut p = [0; PAGE_SIZE];
        while pages > 0 {
            read(&mut file, rel, (pages - 1) as u32, &mut p)?;
            if p.iter().any(|b| *b != 0) {
                break;
            }
            pages -= 1;
        }
        if pages > u32::MAX as u64 {
            return Err(too_large());
        }
        files.insert(rel, Relation { file, pages: pages as u32, allocated, unsynced: true });
        Ok(())
    }

    /// The caller must retire cached pages before unlinking the relation.
    pub fn drop_relation(&self, rel: u32) -> Result<(), SqlError> {
        let mut files = self.files()?;
        let path = format!("{}/{}", self.base, rel);
        fs::remove_file(path.as_str()).map_err(io_error)?;
        files.remove(&rel);
        Ok(())
    }

    pub fn num_pages(&self, rel: u32) -> Result<u32, SqlError> {
        Ok(self.files()?.get(&rel).ok_or_else(|| missing(rel))?.pages)
    }

    /// Reserve one zero block and return its number. Grow the backing file
    /// in 1 MiB increments. Unwritten trailing reservations vanish on restart.
    pub fn extend(&self, rel: u32) -> Result<u32, SqlError> {
        let mut files = self.files()?;
        let r = files.get_mut(&rel).ok_or_else(|| missing(rel))?;
        let n = r.pages;
        let next = n.checked_add(1).ok_or_else(too_large)?;
        if offset(next) > r.allocated {
            let size = ((offset(next) - 1) / EXTENT + 1) * EXTENT;
            r.unsynced = true;
            r.file.set_len(size).map_err(io_error)?;
            r.allocated = size;
        }
        r.pages = next;
        Ok(n)
    }

    /// Reject bad CRCs and malformed layouts before admission to the cache.
    pub fn read_page(&self, rel: u32, n: u32) -> Result<Box<Page>, SqlError> {
        let mut files = self.files()?;
        let r = files.get_mut(&rel).ok_or_else(|| missing(rel))?;
        if n >= r.pages {
            return Err(invalid(rel, n));
        }
        let mut p = Box::new([0; PAGE_SIZE]);
        read(&mut r.file, rel, n, &mut p)?;
        if !page::checksum_ok(&p) || ops::validate(&p).is_err() {
            return Err(invalid(rel, n));
        }
        Ok(p)
    }

    /// Write a checksummed copy. The buffer pool enforces WAL ordering.
    pub fn write_page(&self, rel: u32, n: u32, p: &Page) -> Result<(), SqlError> {
        let mut image = *p;
        page::set_checksum(&mut image);
        let mut files = self.files()?;
        let r = files.get_mut(&rel).ok_or_else(|| missing(rel))?;
        if n >= r.pages {
            return Err(invalid(rel, n));
        }
        r.unsynced = true;
        r.file.seek(SeekFrom::Start(offset(n))).map_err(io_error)?;
        r.file.write_all(&image).map_err(io_error)
    }

    pub fn sync(&self, rel: u32) -> Result<(), SqlError> {
        self.sync_file(rel, false)
    }

    /// Make every write that finished before this call durable, in the
    /// files that `chosen` accepts. Files without new writes cost nothing.
    pub fn sync_all(files: &Arc<DataFiles>, chosen: &dyn Fn(u32) -> bool) -> Result<(), SqlError> {
        let mut parts: Vec<Vec<u32>> = Vec::new();
        for (n, rel) in files.unsynced()?.into_iter().filter(|rel| chosen(*rel)).enumerate() {
            match parts.get_mut(n % SYNCS) {
                Some(part) => part.push(rel),
                None => parts.push(vec![rel]),
            }
        }
        let own = parts.pop().unwrap_or_default();
        let mut workers = Vec::new();
        let mut result = Ok(());
        for part in parts {
            let shared = files.clone();
            let list = part.clone();
            match thread::Builder::new().spawn(move || shared.sync_list(&list)) {
                Ok(worker) => workers.push(worker),
                // Without a thread to spare this one does the work.
                Err(_) => result = result.and(files.sync_list(&part)),
            }
        }
        result = result.and(files.sync_list(&own));
        for worker in workers {
            result = result.and(worker.join().unwrap_or_else(|_| Err(internal())));
        }
        result
    }

    /// The relations whose files have writes that no sync has covered.
    fn unsynced(&self) -> Result<Vec<u32>, SqlError> {
        Ok(self.files()?.iter().filter(|(_, r)| r.unsynced).map(|(&rel, _)| rel).collect())
    }

    fn sync_list(&self, list: &[u32]) -> Result<(), SqlError> {
        for &rel in list { self.sync_file(rel, true)?; }
        Ok(())
    }

    /// Sync one file while others are read and written. `listed` allows it to
    /// have been dropped since. A failure leaves the file marked.
    fn sync_file(&self, rel: u32, listed: bool) -> Result<(), SqlError> {
        let file = {
            let mut files = self.files()?;
            let r = match files.get_mut(&rel) {
                Some(r) => r,
                None if listed => return Ok(()),
                None => return Err(missing(rel)),
            };
            match r.file.try_clone() {
                Ok(file) => {
                    // A write from here on marks it again.
                    r.unsynced = false;
                    file
                }
                // No descriptor to spare: the others wait meanwhile.
                Err(_) => {
                    r.file.sync_data().map_err(io_error)?;
                    r.unsynced = false;
                    return Ok(());
                }
            }
        };
        if let Err(e) = file.sync_data() {
            if let Some(r) = self.files()?.get_mut(&rel) { r.unsynced = true; }
            return Err(io_error(e));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::heap_page;

    #[test]
    fn directory_lock_corruption_and_restart() {
        let path = crate::scratch("files");
        let files = DataFiles::open(&path).unwrap();
        assert!(DataFiles::open(&path).err().unwrap().code == "55P03");
        files.create(42).unwrap();
        assert!(files.extend(42) == Ok(0));
        let mut p = [0; PAGE_SIZE];
        heap_page::init(&mut p);
        page::set_lsn(&mut p, 12);
        files.write_page(42, 0, &p).unwrap();
        assert!(files.unsynced() == Ok(vec![42]));
        files.sync(42).unwrap();
        assert!(files.unsynced() == Ok(vec![]));
        drop(files);

        let files = DataFiles::open(&path).unwrap();
        files.open_relation(42).unwrap();
        assert!(files.num_pages(42) == Ok(1));
        // A killed server may have left writes that only the cache holds.
        assert!(files.unsynced() == Ok(vec![42]));
        page::set_checksum(&mut p);
        assert!(*files.read_page(42, 0).unwrap() == p);
        let name = format!("{}/base/42", path);
        let mut file = OpenOptions::new().write(true).open(name.as_str()).unwrap();
        assert!(file.metadata().unwrap().len() == EXTENT);
        file.seek(SeekFrom::Start(600)).unwrap();
        file.write_all(&[1]).unwrap();
        assert!(files.read_page(42, 0).err() == Some(invalid(42, 0)));
        files.drop_relation(42).unwrap();
        assert!(files.open_relation(42).is_err());
    }

    #[test]
    fn sync_covers_the_files_that_changed() {
        let files = Arc::new(DataFiles::open(&crate::scratch("sync_all")).unwrap());
        let mut p = [0; PAGE_SIZE];
        heap_page::init(&mut p);
        for rel in 1..=20 {
            files.create(rel).unwrap();
            files.extend(rel).unwrap();
            files.write_page(rel, 0, &p).unwrap();
        }
        DataFiles::sync_all(&files, &|rel| rel != 3).unwrap();
        assert!(files.unsynced() == Ok(vec![3]));
        files.write_page(7, 0, &p).unwrap();
        // The extent is there already, so only the end of the pages moves.
        assert!(files.extend(9) == Ok(1));
        assert!(files.unsynced() == Ok(vec![3, 7]));
        files.write_page(9, 1, &p).unwrap();
        files.drop_relation(7).unwrap();
        assert!(files.unsynced() == Ok(vec![3, 9]));
        DataFiles::sync_all(&files, &|_| true).unwrap();
        assert!(files.unsynced() == Ok(vec![]));
        assert!(files.sync(7).err().map(|e| e.code) == Some("42P01"));
    }
}
