//! `VACUUM`: learn a heap's free space, free empty index pages, or write a table and its indexes
//! again into new files. A rewrite is a drop and a create of relations that
//! keep their OIDs, made of records that exist: rollback, recovery, standbys
//! and backups treat it like any other change of relations. See
//! docs/store.md "VACUUM".

use std::collections::BTreeMap;
use std::sync::Arc;
use btree::{Bound, Direction};
use storage::{apply, heap_page, page, Page, PageOp};
use types::SqlError;
use wal::Record;
use crate::txn::{heap, missing};
use crate::{corrupt, recovery, spaces, spill, Edit, Shared, State, Tid, Txn};

/// Fills the pages of a new heap one after another, in memory. A page is
/// logged once, whole and redo only: rollback drops the file.
struct Packer {
    rel: u32,
    n: u32,
    page: Box<Page>,
    filled: bool,
}

impl Packer {
    fn new(rel: u32) -> Packer {
        let mut p = Box::new([0; page::PAGE_SIZE]);
        heap_page::init(&mut p);
        Packer { rel, n: 0, page: p, filled: false }
    }

    fn insert(&mut self, db: &Shared, s: &mut State, tuple: &[u8]) -> Result<Tid, SqlError> {
        if let Some(slot) = heap_page::insert(&mut self.page, tuple)? {
            self.filled = true;
            return Ok((self.n, slot));
        }
        self.flush(db, s)?;
        self.n = self.n.checked_add(1).ok_or_else(corrupt)?;
        heap_page::init(&mut self.page);
        let slot = heap_page::insert(&mut self.page, tuple)?.ok_or_else(corrupt)?;
        self.filled = true;
        Ok((self.n, slot))
    }

    fn flush(&mut self, db: &Shared, s: &mut State) -> Result<(), SqlError> {
        if !self.filled { return Ok(()); }
        let files = db.pool.files();
        while files.num_pages(self.rel)? <= self.n { files.extend(self.rel)?; }
        let mut pin = db.pool.pin_write(self.rel, self.n)?;
        let op = PageOp::FullImage(self.page.clone());
        let end = db.wal.append(&Record::new(0, 0, recovery::page_record(self.rel, self.n, &op)))?;
        s.dirty.entry((self.rel, self.n)).or_insert(end);
        apply(pin.page_mut()?, &op, end)?;
        self.filled = false;
        Ok(())
    }
}

impl Txn {
    /// Look at every page of a table, so that inserts find all its room.
    /// Writes nothing.
    pub fn survey_relation<F>(&self, rel: u32, mut check: F) -> Result<(), SqlError>
    where F: FnMut() -> Result<(), SqlError> {
        if self.temp.contains(rel) { return Ok(()); }
        let db = self.shared()?;
        let found = {
            let s = db.lock()?;
            let phys = self.resolve(&s, rel)?;
            heap(&s, phys)?
        };
        found.survey(&mut check)
    }

    /// Free the pages of an index that deletions left empty, for its next page
    /// splits. The store's lock is given up after each inner page. Returns how
    /// many went. The caller excludes every other writer, so scans that take
    /// no latch cannot meet a page on its way out.
    pub fn sweep_index<F>(&mut self, rel: u32, mut check: F) -> Result<u32, SqlError>
    where F: FnMut() -> Result<(), SqlError> {
        if self.temp.contains(rel) { return Ok(0); }
        let db = self.shared()?;
        // The statement runs again as a writer.
        if self.snapshot.is_some() { return Ok(0); }
        let mut freed = 0u32;
        let mut from: Option<Vec<u8>> = None;
        loop {
            check()?;
            let mut s = db.lock()?;
            let phys = self.resolve(&s, rel)?;
            let tree = s.trees.get(&phys).cloned().ok_or_else(missing)?;
            let step = tree.sweep(from.as_deref(), &mut |r, n, op| crate::index::append(&db, &mut s, r, n, op))?;
            freed = freed.saturating_add(step.freed);
            if step.next.is_none() { return Ok(freed); }
            from = step.next;
        }
    }

    /// Give an OID an empty file in place of the one it has, which goes when
    /// the transaction commits. Returns the old and the new physical number.
    fn replace_file(&mut self, db: &Shared, s: &mut State, rel: u32) -> Result<(u32, u32), SqlError> {
        let old = self.resolve(s, rel)?;
        let new = spaces::allocate(s)?;
        self.unregister(db, s, old)?;
        self.register(db, s, new, self.space, rel)?;
        Ok((old, new))
    }

    /// Write a table's rows, packed and with their bytes unchanged (so with
    /// their `xmin`), into a new file, and build its indexes again from their
    /// own keys with the rows' new addresses. `indexes` must be all of them.
    /// The caller excludes every other writer of the table.
    pub fn rewrite_relation<F>(&mut self, rel: u32, indexes: &[(u32, btree::Spec)], mut check: F)
        -> Result<(), SqlError>
    where F: FnMut() -> Result<(), SqlError> {
        if self.temp.contains(rel) { return Ok(()); }
        if self.private.definitions || self.pending() {
            return Err(SqlError::new("XX000", "cannot rewrite a relation with private changes".to_string()));
        }
        let db = self.shared()?;
        let mut s = db.lock()?;
        // Rows move in the order of their addresses and each takes a later
        // address than the one before, so index entries keep their order.
        let old = heap(&s, self.resolve(&s, rel)?)?;
        let (_, target) = self.replace_file(&db, &mut s, rel)?;
        // The published image names rows by address. Dropping the relation
        // from it makes the commit read the new files.
        self.journal.push(Edit::Drop(rel));
        let mut packer = Packer::new(target);
        let mut moved = BTreeMap::new();
        spill::scan(&old, |tid, row| {
            check()?;
            let first = spill::pack(row, |part| packer.insert(&db, &mut s, part))?;
            moved.insert(tid, packer.insert(&db, &mut s, &first)?);
            Ok(())
        })?;
        packer.flush(&db, &mut s)?;
        for (index, spec) in indexes {
            check()?;
            let phys = self.resolve(&s, *index)?;
            let tree = crate::index::open(&db, &mut s, phys, spec.clone())?;
            let mut entries = Vec::new();
            tree.range_isolated(Bound::Unbounded, Bound::Unbounded, Direction::Forward, |key, tid| {
                check()?;
                let to = moved.get(&tid).copied().ok_or_else(|| {
                    SqlError::new("XX002", format!("index \"{}\" has an entry without a row", spec.name))
                })?;
                entries.push((key.to_vec(), to));
                Ok(true)
            })?;
            let (_, target) = self.replace_file(&db, &mut s, *index)?;
            self.journal.push(Edit::Drop(*index));
            let tree = Arc::new(btree::Btree::create(db.pool.clone(), target, spec.clone())?);
            tree.set_redo_lsn(s.horizon)?;
            tree.rebuild(entries, &mut |r, n, op| {
                check()?;
                crate::index::append(&db, &mut s, r, n, op)
            })?;
            if s.trees.insert(target, tree).is_some() { return Err(missing()); }
        }
        Ok(())
    }

    /// The physical file behind `rel` as this transaction reads it. It changes
    /// when the rows are rewritten, so an address is only good beside the file
    /// it was read from. Asking does not take a snapshot reader off its path.
    pub fn relation_file(&self, rel: u32) -> Option<u32> {
        if let Some(view) = &self.snapshot { return view.file(rel); }
        let s = self.owner.as_ref()?.lock().ok()?;
        self.resolve(&s, rel).ok()
    }
}
