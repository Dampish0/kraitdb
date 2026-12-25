//! A single heap relation. Share one Heap between sessions. Writers serialize
//! on its hints mutex. The buffer pool protects individual pages for readers.

use std::sync::{Arc, Mutex};
use types::SqlError;
use crate::free_space::FreeSpace;
use crate::{heap_page, internal, page, BufferPool, Page, PageOp, WriteGuard};

pub type Tid = (u32, u16);

/// Append (relation, block, operation) and return its strictly increasing
/// end LSN. WAL durability is handled separately by WalFlush.
pub type Append<'a> = dyn FnMut(u32, u32, &PageOp) -> Result<u64, SqlError> + 'a;

/// Also expose the affected slot and unmodified page, even when the redo
/// operation is a full image. A move visits the old page, then the new one.
pub type EditLog<'a> = dyn FnMut(Tid, &Page, &PageOp) -> Result<u64, SqlError> + 'a;

/// Receipt for a record already appended by the caller.
#[derive(Clone, Debug, PartialEq)]
pub struct LoggedOp {
    pub rel: u32,
    pub page_no: u32,
    pub op: PageOp,
    pub lsn: u64,
}

pub struct Heap {
    pool: Arc<BufferPool>,
    rel: u32,
    hints: Mutex<Hints>,
}

/// How many pages one insert that finds no room looks at to learn their
/// room, before it extends the file.
const SWEEP: u32 = 64;

struct Hints {
    last: Option<u32>,
    free: FreeSpace,
    /// The pages below this were looked at since the heap was opened. Those
    /// that an edit changed are known whether below it or not.
    surveyed: u32,
}

impl Hints {
    fn remember(&mut self, n: u32, space: Option<usize>) {
        let room = space.unwrap_or(0).min(heap_page::MAX_TUPLE_SIZE);
        self.free.set(n, u16::try_from(room).unwrap_or(0));
    }
}

/// What a page can still take.
fn room(p: &Page) -> Result<Option<usize>, SqlError> {
    match page::header(p)?.page_type {
        page::FREE => Ok(Some(heap_page::MAX_TUPLE_SIZE)),
        page::HEAP => heap_page::capacity(p),
        _ => Ok(None),
    }
}

/// A private working copy keeps failed appends out of the dirty page table.
/// In a move, both pages stay pinned through all appends.
struct Change<'a> {
    guard: WriteGuard<'a>,
    n: u32,
    next: Box<Page>,
    ops: Vec<PageOp>,
}

impl Change<'_> {
    fn log(&mut self, heap: &Heap, slot: u16, append: &mut EditLog<'_>, out: &mut Vec<LoggedOp>)
        -> Result<(), SqlError> {
        let before = self.guard.page()?;
        let mut last = page::lsn(before);
        if heap.pool.needs_image(before) {
            self.ops.clear();
            self.ops.push(PageOp::FullImage(self.next.clone()));
        }
        for op in std::mem::take(&mut self.ops) {
            let lsn = append((self.n, slot), before, &op)?;
            if lsn <= last || out.last().map_or(false, |prev| prev.lsn >= lsn) {
                return Err(SqlError::new("XX000", "WAL position did not advance".to_string()));
            }
            last = lsn;
            out.push(LoggedOp { rel: heap.rel, page_no: self.n, op, lsn });
        }
        page::set_lsn(&mut self.next, last);
        Ok(())
    }

    fn publish(&mut self, hints: &mut Hints) -> Result<(), SqlError> {
        hints.remember(self.n, heap_page::capacity(&self.next)?);
        self.guard.page_mut()?.copy_from_slice(self.next.as_slice());
        Ok(())
    }
}

fn absent() -> SqlError {
    SqlError::new("02000", "heap tuple not found".to_string())
}

impl Heap {
    /// The relation must already have been created or opened in pool.files().
    pub fn new(pool: Arc<BufferPool>, rel: u32) -> Heap {
        Heap { pool, rel, hints: Mutex::new(Hints { last: None, free: FreeSpace::new(), surveyed: 0 }) }
    }

    fn change(&self, n: u32) -> Result<Change<'_>, SqlError> {
        let guard = self.pool.pin_write(self.rel, n)?;
        let next = Box::new(*guard.page()?);
        Ok(Change { guard, n, next, ops: Vec::new() })
    }

    fn existing(&self, tid: Tid) -> Result<Change<'_>, SqlError> {
        if tid.0 >= self.pool.files().num_pages(self.rel)? {
            return Err(absent());
        }
        let c = self.change(tid.0)?;
        if page::header(&c.next)?.page_type == page::FREE
            || heap_page::get(&c.next, tid.1)?.is_none() {
            return Err(absent());
        }
        Ok(c)
    }

    /// Check the hint against the actual page. Pack only if it will make
    /// enough room, to avoid logging a change to an unsuitable page.
    fn try_insert(&self, n: u32, bytes: &[u8], hints: &mut Hints)
        -> Result<Option<(Change<'_>, u16)>, SqlError> {
        let mut c = self.change(n)?;
        if page::header(&c.next)?.page_type == page::FREE {
            heap_page::init(&mut c.next);
            c.ops.push(PageOp::Init { page_type: page::HEAP });
        }
        let slot = match heap_page::insert(&mut c.next, bytes)? {
            Some(slot) => slot,
            None => {
                let space = heap_page::capacity(&c.next)?;
                if !space.map_or(false, |size| size >= bytes.len()) {
                    hints.remember(n, space);
                    return Ok(None);
                }
                heap_page::compact(&mut c.next)?;
                c.ops.push(PageOp::Compact);
                heap_page::insert(&mut c.next, bytes)?.ok_or_else(internal)?
            }
        };
        c.ops.push(PageOp::Insert { slot, tuple: bytes.to_vec() });
        Ok(Some((c, slot)))
    }

    /// Read a page and note its room. A page that fails its checksum takes
    /// nothing: the scan that reads it reports it.
    fn look(&self, n: u32, hints: &mut Hints) -> Result<usize, SqlError> {
        let found = self.pool.pin_read(self.rel, n).and_then(|g| room(g.page()?));
        let space = match found {
            Ok(space) => space,
            Err(e) if e.code == "XX001" => None,
            Err(e) => return Err(e),
        };
        hints.remember(n, space);
        Ok(space.unwrap_or(0))
    }

    /// The last page used, the last of the file, then the lowest page known
    /// to have room. After a restart nothing is known, so a few more pages
    /// are looked at each time before the file grows.
    fn place(&self, bytes: &[u8], hints: &mut Hints, skip: Option<u32>)
        -> Result<(Change<'_>, u16), SqlError> {
        let files = self.pool.files();
        let end = files.num_pages(self.rel)?;
        let tail = end.checked_sub(1).filter(|&n| Some(n) != hints.last);
        for n in [hints.last, tail] {
            if let Some(n) = n.filter(|&n| Some(n) != skip) {
                if let Some(found) = self.try_insert(n, bytes, hints)? {
                    return Ok(found);
                }
            }
        }
        let need = u16::try_from(bytes.len()).map_err(|_| internal())?;
        let mut from = 0;
        while let Some(n) = hints.free.first(need, from) {
            if n >= end { break; }
            if Some(n) != skip {
                if let Some(found) = self.try_insert(n, bytes, hints)? {
                    return Ok(found);
                }
            }
            from = n.saturating_add(1);
        }
        let mut left = SWEEP;
        while left > 0 && hints.surveyed < end {
            let n = hints.surveyed;
            hints.surveyed = n.saturating_add(1);
            // The caller holds the skipped page, and notes its room itself.
            if Some(n) == skip { continue; }
            left -= 1;
            if self.look(n, hints)? >= bytes.len() {
                if let Some(found) = self.try_insert(n, bytes, hints)? {
                    return Ok(found);
                }
            }
        }
        let n = files.extend(self.rel)?;
        self.try_insert(n, bytes, hints)?.ok_or_else(internal)
    }

    /// Learn the room of every page, as VACUUM does. Nothing is written.
    /// `check` runs before each page and may cancel.
    pub fn survey(&self, check: &mut dyn FnMut() -> Result<(), SqlError>) -> Result<(), SqlError> {
        let end = self.pool.files().num_pages(self.rel)?;
        for n in 0..end {
            check()?;
            // The hints are locked before a pin, as in an edit.
            let mut hints = self.hints.lock().map_err(|_| internal())?;
            self.look(n, &mut hints)?;
        }
        let mut hints = self.hints.lock().map_err(|_| internal())?;
        hints.surveyed = hints.surveyed.max(end);
        Ok(())
    }

    /// Append while pinned and publish the stamped image before returning.
    pub fn insert(&self, bytes: &[u8], append: &mut Append<'_>)
        -> Result<(Tid, Vec<LoggedOp>), SqlError> {
        self.edit(None, Some(bytes), &mut |tid, _, op| append(self.rel, tid.0, op))
    }

    pub fn get(&self, tid: Tid) -> Result<Option<Vec<u8>>, SqlError> {
        if tid.0 >= self.pool.files().num_pages(self.rel)? {
            return Ok(None);
        }
        let guard = self.pool.pin_read(self.rel, tid.0)?;
        let p = guard.page()?;
        if page::header(p)?.page_type == page::FREE {
            return Ok(None);
        }
        Ok(heap_page::get(p, tid.1)?.map(|row| row.to_vec()))
    }

    /// Try the original slot first. A move requires two available frames.
    pub fn update(&self, tid: Tid, bytes: &[u8], append: &mut Append<'_>)
        -> Result<(Tid, Vec<LoggedOp>), SqlError> {
        self.edit(Some(tid), Some(bytes), &mut |t, _, op| append(self.rel, t.0, op))
    }

    pub fn delete(&self, tid: Tid, append: &mut Append<'_>) -> Result<Vec<LoggedOp>, SqlError> {
        Ok(self.edit(Some(tid), None, &mut |t, _, op| append(self.rel, t.0, op))?.1)
    }

    /// Like insert (no old TID), delete (no new bytes) or update, with a
    /// before-image callback. Delete returns the vacated TID.
    pub fn edit(&self, target: Option<Tid>, value: Option<&[u8]>, append: &mut EditLog<'_>)
        -> Result<(Tid, Vec<LoggedOp>), SqlError> {
        if let Some(bytes) = value {
            heap_page::check_size(bytes.len())?;
        }
        let mut hints = self.hints.lock().map_err(|_| internal())?;
        let mut ops = Vec::new();
        let tid = match target {
            Some(tid) => tid,
            None => {
                let (mut c, slot) = self.place(value.ok_or_else(internal)?, &mut hints, None)?;
                c.log(self, slot, append, &mut ops)?;
                c.publish(&mut hints)?;
                hints.last = Some(c.n);
                return Ok(((c.n, slot), ops));
            }
        };
        let mut old = self.existing(tid)?;
        let bytes = match value {
            Some(bytes) => bytes,
            None => {
                heap_page::delete(&mut old.next, tid.1)?;
                old.ops.push(PageOp::Delete { slot: tid.1 });
                old.log(self, tid.1, append, &mut ops)?;
                old.publish(&mut hints)?;
                return Ok((tid, ops));
            }
        };
        if heap_page::update_in_place(&mut old.next, tid.1, bytes)? {
            old.ops.push(PageOp::Update { slot: tid.1, tuple: bytes.to_vec() });
            old.log(self, tid.1, append, &mut ops)?;
            old.publish(&mut hints)?;
            return Ok((tid, ops));
        }
        let (mut new, slot) = self.place(bytes, &mut hints, Some(tid.0))?;
        heap_page::delete(&mut old.next, tid.1)?;
        old.ops.push(PageOp::Delete { slot: tid.1 });
        old.log(self, tid.1, append, &mut ops)?;
        new.log(self, slot, append, &mut ops)?;
        old.publish(&mut hints)?;
        new.publish(&mut hints)?;
        hints.last = Some(new.n);
        Ok(((new.n, slot), ops))
    }

    /// Visit rows in TID order. Release each pin before calling engine code.
    /// This is a page-by-page scan. M2's engine lock provides statement isolation.
    pub fn scan<F>(&self, mut row: F) -> Result<(), SqlError>
    where F: FnMut(Tid, &[u8]) -> Result<(), SqlError> {
        for n in 0..self.pool.files().num_pages(self.rel)? {
            let p = *self.pool.pin_read(self.rel, n)?.page()?;
            if page::header(&p)?.page_type == page::HEAP {
                heap_page::visit(&p, |slot, bytes| row((n, slot), bytes))?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;
    use crate::{apply, DataFiles, WalFlush, PAGE_SIZE};

    struct TestWal(Mutex<u64>);

    impl TestWal {
        fn append(&self) -> Result<u64, SqlError> {
            let mut last = self.0.lock().map_err(|_| internal())?;
            *last += 1;
            Ok(*last)
        }
    }

    impl WalFlush for TestWal {
        fn flush_to(&self, lsn: u64) -> Result<(), SqlError> {
            assert!(lsn <= *self.0.lock().unwrap());
            Ok(())
        }
    }

    fn open(path: &str, create: bool, wal: Arc<TestWal>) -> Heap {
        let files = Arc::new(DataFiles::open(path).unwrap());
        if create {
            files.create(7).unwrap();
        } else {
            files.open_relation(7).unwrap();
        }
        Heap::new(Arc::new(BufferPool::new(files, 4, wal).unwrap()), 7)
    }

    #[test]
    fn move_replay_and_failed_append() {
        let wal = Arc::new(TestWal(Mutex::new(0)));
        let heap = open(&crate::scratch("move"), true, wal.clone());
        let mut log = |_: u32, _: u32, _: &PageOp| wal.append();
        let (a, mut records) = heap.insert(b"a", &mut log).unwrap();
        assert!(matches!(records.first().map(|r| &r.op), Some(PageOp::FullImage(_))));
        let (b, ops) = heap.insert(&[2; 6000], &mut log).unwrap();
        records.extend(ops);
        let (same, ops) = heap.update(a, b"abc", &mut log).unwrap();
        assert!(same == a);
        records.extend(ops);
        let mut calls = 0;
        assert!(heap.update(a, &[1; 4000], &mut |_, _, _| {
            calls += 1;
            if calls == 2 { Err(internal()) } else { wal.append() }
        }).is_err());
        assert!(calls == 2);
        assert!(heap.get(a) == Ok(Some(b"abc".to_vec())));
        let (moved, ops) = heap.update(a, &[1; 4000], &mut log).unwrap();
        assert!(moved.0 != a.0 && heap.get(a) == Ok(None));
        assert!(heap.get(moved) == Ok(Some(vec![1; 4000])));
        records.extend(ops);
        records.extend(heap.delete(b, &mut log).unwrap());
        let (reuse, ops) = heap.insert(&[3; 7000], &mut log).unwrap();
        assert!(reuse == a && ops.iter().any(|r| r.op == PageOp::Compact));
        records.extend(ops);
        heap.pool.set_redo_lsn(*wal.0.lock().unwrap());
        let ops = heap.delete(moved, &mut log).unwrap();
        assert!(matches!(ops.first().map(|r| &r.op), Some(PageOp::FullImage(_))));
        records.extend(ops);
        for n in 0..2 {
            let mut p = [0; PAGE_SIZE];
            for record in &records {
                if record.page_no == n {
                    assert!(apply(&mut p, &record.op, record.lsn).is_ok());
                }
            }
            let guard = heap.pool.pin_read(7, n).unwrap();
            assert!(guard.page().unwrap() == &p);
        }
    }

    #[test]
    fn shared_heap() {
        let wal = Arc::new(TestWal(Mutex::new(0)));
        let heap = Arc::new(open(&crate::scratch("threads"), true, wal.clone()));
        let mut threads = Vec::new();
        for worker in 0..4u32 {
            let h = heap.clone();
            let log = wal.clone();
            let thread = thread::Builder::new().stack_size(8 * 1024 * 1024).spawn(move || {
                for i in 0..2000 {
                    let bytes = (worker * 2000 + i).to_le_bytes();
                    h.insert(&bytes, &mut |_, _, _| log.append()).unwrap();
                }
            }).unwrap();
            threads.push(thread);
        }
        for thread in threads {
            assert!(thread.join().is_ok());
        }
        let mut ids = Vec::new();
        let mut previous = None;
        heap.scan(|tid, row| {
            assert!(previous < Some(tid));
            previous = Some(tid);
            let mut id = [0; 4];
            assert!(row.len() == 4);
            id.copy_from_slice(row);
            ids.push(u32::from_le_bytes(id));
            Ok(())
        }).unwrap();
        ids.sort();
        assert!(ids.len() == 8000);
        for (i, &id) in ids.iter().enumerate() {
            assert!(id as usize == i);
        }
    }

    #[test]
    fn restart() {
        let path = crate::scratch("restart");
        let wal = Arc::new(TestWal(Mutex::new(0)));
        let heap = open(&path, true, wal.clone());
        let mut expected = Vec::new();
        for i in 0..15u8 {
            let row = vec![i; 5000];
            let (tid, _) = heap.insert(&row, &mut |_, _, _| wal.append()).unwrap();
            expected.push((tid, row));
        }
        heap.pool.flush_all().unwrap();
        heap.pool.files().sync(7).unwrap();
        drop(heap);
        let reopened = open(&path, false, wal);
        let mut rows = Vec::new();
        reopened.scan(|tid, bytes| {
            rows.push((tid, bytes.to_vec()));
            Ok(())
        }).unwrap();
        assert!(expected == rows);
    }

    #[test]
    fn room_is_found_again() {
        let path = crate::scratch("room");
        let wal = Arc::new(TestWal(Mutex::new(0)));
        let heap = open(&path, true, wal.clone());
        let mut tids = Vec::new();
        for i in 0..200u8 {
            let (tid, _) = heap.insert(&[i; 4000], &mut |_, _, _| wal.append()).unwrap();
            tids.push(tid);
        }
        let pages = heap.pool.files().num_pages(7).unwrap();
        for &tid in tids.iter().take(150) {
            heap.delete(tid, &mut |_, _, _| wal.append()).unwrap();
        }
        heap.pool.flush_all().unwrap();
        heap.pool.files().sync(7).unwrap();
        drop(heap);
        // Nothing is remembered, and more than one look is needed.
        let reopened = open(&path, false, wal.clone());
        for i in 0..150u8 {
            reopened.insert(&[i; 4000], &mut |_, _, _| wal.append()).unwrap();
        }
        assert!(reopened.pool.files().num_pages(7).unwrap() == pages);
        for &tid in tids.iter().skip(150) {
            reopened.delete(tid, &mut |_, _, _| wal.append()).unwrap();
        }
        drop(reopened);
        let surveyed = open(&path, false, wal.clone());
        surveyed.survey(&mut || Ok(())).unwrap();
        assert!(surveyed.survey(&mut || Err(crate::internal())).is_err());
    }
}
