//! CLOCK buffer pool. A guard takes the frame's box, leaving None as its
//! exclusive pin. No page-table lock survives a file or WAL call.

use std::collections::BTreeMap;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use types::SqlError;
use crate::{internal, page, DataFiles, Page, PAGE_SIZE};

pub type PageId = (u32, u32);

/// An adapter for the engine's WAL. Success promises durability through lsn.
pub trait WalFlush: Send + Sync {
    fn flush_to(&self, lsn: u64) -> Result<(), SqlError>;
}

struct Frame {
    key: Option<PageId>,
    data: Option<Box<Page>>,
    recent: bool,
    dirty: Option<u64>,
}

struct Table {
    frames: Vec<Frame>,
    index: BTreeMap<PageId, usize>,
    hand: usize,
    redo: u64,
}

impl Table {
    /// At most two revolutions, even when every frame is pinned.
    fn victim(&mut self) -> Result<usize, SqlError> {
        for _ in 0..2 {
            for _ in 0..self.frames.len() {
                let i = self.hand;
                self.hand = if i + 1 == self.frames.len() { 0 } else { i + 1 };
                let f = self.frames.get_mut(i).ok_or_else(internal)?;
                if f.data.is_some() {
                    if !f.recent {
                        return Ok(i);
                    }
                    f.recent = false;
                }
            }
        }
        Err(SqlError::new("53000", "no unpinned buffers available".to_string()))
    }
}

pub struct BufferPool {
    files: Arc<DataFiles>,
    wal: Arc<dyn WalFlush>,
    table: Mutex<Table>,
    available: Condvar,
}

/// Readers also pin exclusively in M2. Drop before pinning the same page again.
pub struct ReadGuard<'a> {
    pool: &'a BufferPool,
    index: usize,
    data: Option<Box<Page>>,
    dirty: bool,
}

impl ReadGuard<'_> {
    pub fn page(&self) -> Result<&Page, SqlError> {
        self.data.as_deref().ok_or_else(internal)
    }
}

impl Drop for ReadGuard<'_> {
    fn drop(&mut self) {
        let mut table = self.pool.lock();
        if let Some(frame) = table.frames.get_mut(self.index) {
            frame.data = self.data.take();
            frame.dirty = if self.dirty {
                frame.data.as_ref().map(|p| page::lsn(p))
            } else {
                None
            };
        }
        self.pool.available.notify_all();
    }
}

/// A mutable borrow marks the frame dirty, even if the caller changes no bytes.
pub struct WriteGuard<'a>(ReadGuard<'a>);

impl WriteGuard<'_> {
    pub fn page(&self) -> Result<&Page, SqlError> {
        self.0.page()
    }

    pub fn page_mut(&mut self) -> Result<&mut Page, SqlError> {
        self.0.dirty = true;
        self.0.data.as_deref_mut().ok_or_else(internal)
    }
}

impl BufferPool {
    pub fn new(files: Arc<DataFiles>, frames: usize, wal: Arc<dyn WalFlush>)
        -> Result<BufferPool, SqlError> {
        if frames == 0 {
            return Err(SqlError::new("22023", "empty buffer pool".to_string()));
        }
        let mut table = Table { frames: Vec::new(), index: BTreeMap::new(), hand: 0, redo: 0 };
        table.frames.try_reserve_exact(frames)
            .map_err(|_| SqlError::new("53200", "out of memory".to_string()))?;
        for _ in 0..frames {
            table.frames.push(Frame {
                key: None, data: Some(Box::new([0; PAGE_SIZE])), recent: false, dirty: None,
            });
        }
        Ok(BufferPool { files, wal, table: Mutex::new(table), available: Condvar::new() })
    }

    pub fn files(&self) -> &DataFiles {
        &self.files
    }

    /// Sync what was written to the files that `chosen` accepts.
    pub fn sync_files(&self, chosen: &dyn Fn(u32) -> bool) -> Result<(), SqlError> {
        DataFiles::sync_all(&self.files, chosen)
    }

    // Rattle aborts on panic, so the dialect's poison branch is unreachable.
    fn lock(&self) -> MutexGuard<'_, Table> {
        self.table.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Set the checkpoint horizon under the engine's writer lock.
    pub fn set_redo_lsn(&self, lsn: u64) {
        self.lock().redo = lsn;
    }

    pub(crate) fn needs_image(&self, p: &Page) -> bool {
        page::lsn(p) <= self.lock().redo
    }

    fn take<'a>(&'a self, table: &mut Table, i: usize) -> Result<ReadGuard<'a>, SqlError> {
        let f = table.frames.get_mut(i).ok_or_else(internal)?;
        let data = f.data.take().ok_or_else(internal)?;
        Ok(ReadGuard { pool: self, index: i, data: Some(data), dirty: f.dirty.is_some() })
    }

    /// The only path from a dirty frame to disk. A failure leaves it dirty.
    fn write(&self, guard: &mut ReadGuard<'_>, key: Option<PageId>) -> Result<(), SqlError> {
        if guard.dirty {
            let (rel, n) = key.ok_or_else(internal)?;
            let p = guard.page()?;
            self.wal.flush_to(page::lsn(p))?;
            self.files.write_page(rel, n, p)?;
            guard.dirty = false;
        }
        Ok(())
    }

    /// On a miss reserve *both* names during I/O. Old-page readers must
    /// wait for write-out and new-page readers must not load a duplicate.
    pub fn pin_read(&self, rel: u32, n: u32) -> Result<ReadGuard<'_>, SqlError> {
        let key = (rel, n);
        let mut table = self.lock();
        while let Some(&i) = table.index.get(&key) {
            let f = table.frames.get_mut(i).ok_or_else(internal)?;
            if f.data.is_some() {
                f.recent = true;
                return self.take(&mut table, i);
            }
            table = self.available.wait(table).map_err(|_| internal())?;
        }
        let i = table.victim()?;
        let old = table.frames.get(i).ok_or_else(internal)?.key;
        let mut guard = self.take(&mut table, i)?;
        table.index.insert(key, i);
        drop(table);

        let loaded = self.write(&mut guard, old).and_then(|_| self.files.read_page(rel, n));
        let mut table = self.lock();
        match loaded {
            Err(error) => {
                table.index.remove(&key);
                drop(table);
                Err(error)
            }
            Ok(image) => {
                if let Some(previous) = old {
                    table.index.remove(&previous);
                }
                let f = table.frames.get_mut(i).ok_or_else(internal)?;
                f.key = Some(key);
                f.recent = true;
                f.dirty = None;
                drop(table);
                guard.data.as_mut().ok_or_else(internal)?.copy_from_slice(image.as_slice());
                self.available.notify_all();
                Ok(guard)
            }
        }
    }

    pub fn pin_write(&self, rel: u32, n: u32) -> Result<WriteGuard<'_>, SqlError> {
        Ok(WriteGuard(self.pin_read(rel, n)?))
    }

    /// Last published page LSNs, including dirty victims still in write-out.
    pub fn dirty_pages(&self) -> Vec<(PageId, u64)> {
        let table = self.lock();
        let mut pages = Vec::new();
        for f in &table.frames {
            if let (Some(key), Some(lsn)) = (f.key, f.dirty) {
                pages.push((key, lsn));
            }
        }
        pages
    }

    /// Visit each frame once. Call without any guards. Pages changed after
    /// their turn can remain dirty. The checkpoint must sync relation files.
    pub fn flush_all(&self) -> Result<(), SqlError> {
        let count = self.lock().frames.len();
        for i in 0..count {
            let mut table = self.lock();
            while table.frames.get(i).ok_or_else(internal)?.data.is_none() {
                table = self.available.wait(table).map_err(|_| internal())?;
            }
            let key = table.frames.get(i).ok_or_else(internal)?.key;
            let mut guard = self.take(&mut table, i)?;
            drop(table);
            self.write(&mut guard, key)?;
        }
        Ok(())
    }

    /// Forget a dropped relation under the engine's exclusive DDL lock.
    pub fn discard_relation(&self, rel: u32) -> Result<(), SqlError> {
        let mut table = self.lock();
        let mut gone = Vec::new();
        for (&key, &i) in &table.index {
            if key.0 == rel {
                if table.frames.get(i).ok_or_else(internal)?.data.is_none() {
                    return Err(SqlError::new("55006", "relation is in use".to_string()));
                }
                gone.push((key, i));
            }
        }
        for (key, i) in gone {
            table.index.remove(&key);
            let f = table.frames.get_mut(i).ok_or_else(internal)?;
            f.key = None;
            f.dirty = None;
            f.recent = false;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::heap_page;

    struct Recorder {
        calls: Mutex<Vec<u64>>,
        files: Arc<DataFiles>,
        fail: Mutex<bool>,
    }

    impl WalFlush for Recorder {
        fn flush_to(&self, lsn: u64) -> Result<(), SqlError> {
            // Each block is changed once. A premature write would be visible here.
            assert!(lsn > 0 && lsn <= 100);
            let before = self.files.read_page(1, (lsn - 1) as u32)?;
            assert!(page::lsn(&before) == 0);
            if *self.fail.lock().unwrap() {
                return Err(internal());
            }
            self.calls.lock().unwrap().push(lsn);
            Ok(())
        }
    }

    #[test]
    fn clock_and_wal_order() {
        let files = Arc::new(DataFiles::open(&crate::scratch("clock")).unwrap());
        files.create(1).unwrap();
        let wal = Arc::new(Recorder {
            calls: Mutex::new(Vec::new()), files: files.clone(), fail: Mutex::new(true),
        });
        let pool = BufferPool::new(files.clone(), 4, wal.clone()).unwrap();
        for n in 0..100 {
            assert!(files.extend(1) == Ok(n));
            if n == 4 {
                let mut pins = Vec::new();
                for k in 0..4 {
                    pins.push(pool.pin_read(1, k).unwrap());
                }
                assert!(pool.pin_read(1, n).err().unwrap().code == "53000");
                drop(pins);
                assert!(pool.pin_read(1, n).is_err());
                assert!(pool.dirty_pages().len() == 4);
                *wal.fail.lock().unwrap() = false;
            }
            let mut guard = pool.pin_write(1, n).unwrap();
            let p = guard.page_mut().unwrap();
            heap_page::init(p);
            page::set_lsn(p, n as u64 + 1);
        }
        assert!(pool.dirty_pages().len() == 4);
        pool.flush_all().unwrap();
        assert!(pool.dirty_pages().is_empty());
        for n in 0..100 {
            let guard = pool.pin_read(1, n).unwrap();
            assert!(page::lsn(guard.page().unwrap()) == n as u64 + 1);
        }
        let mut calls = wal.calls.lock().unwrap();
        calls.sort();
        assert!(calls.len() == 100);
        for (i, &lsn) in calls.iter().enumerate() {
            assert!(lsn == i as u64 + 1);
        }
    }
}
