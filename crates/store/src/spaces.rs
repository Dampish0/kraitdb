//! Databases inside one store: the system heap row encodings, relation
//! membership (`Names`), catalog partitions and whole-database copy, drop
//! and move. `txn.rs` keeps only the hooks (`Ddl` undo, `resolve`).
//! See docs/databases.md.
use crate::txn::{heap, missing};
use crate::entries::{self, Name};
use crate::private::Change;
use crate::snapshot::{Definitions, Edit};
use crate::{codec::Input, corrupt, recovery, Shared, State, Tid, Txn, SYSTEM, SHARED_SPACE, DEFAULT_SPACE};
use std::collections::BTreeMap;
use std::sync::Arc;
use storage::{apply, Heap, PageOp};
use types::SqlError;
use wal::Record;

/// Relation membership changes a statement made, undone with its heap
/// step during rollback.
pub(crate) enum Ddl {
    Created(u32),
    /// Physical relation, database and logical OID.
    Dropped(u32, u32, u32),
    /// Physical relation, logical OID, and the database it came from.
    Moved(u32, u32, u32),
}

impl Ddl {
    pub(crate) fn created(&self) -> bool { matches!(self, Ddl::Created(_)) }

    /// Called after the step's compensation record is logged.
    pub(crate) fn undo(&self, db: &Shared, s: &mut State) -> Result<(), SqlError> {
        match *self {
            Ddl::Created(rel) => {
                // The file may go before that record is durable: recovery
                // undoes the same step of the loser, and skips its pages.
                s.trees.remove(&rel);
                s.heaps.remove(&rel);
                s.names.remove(rel);
                db.unlink(rel)?;
            }
            Ddl::Dropped(rel, space, logical) => {
                s.names.insert(rel, space, logical)?;
                s.heaps.insert(rel, Arc::new(Heap::new(db.pool.clone(), rel)));
            }
            Ddl::Moved(rel, logical, from) => {
                s.names.remove(rel);
                s.names.insert(rel, from, logical)?;
            }
        }
        Ok(())
    }

    /// A dropped relation, unlinked after the durable commit.
    pub(crate) fn dropped(&self) -> Option<u32> {
        match *self { Ddl::Dropped(rel, ..) => Some(rel), _ => None }
    }
}

pub(crate) fn allocate(s: &mut State) -> Result<u32, SqlError> {
    let rel = s.next_rel;
    s.next_rel = rel.checked_add(1).ok_or_else(|| SqlError::new("54000", "OID exhausted".to_string()))?;
    Ok(rel)
}

/// Relation membership: physical file number to (database, logical OID)
/// and back. Physical numbers are cluster unique; logical OIDs are
/// unique within a database. See docs/databases.md.
#[derive(Default, Clone)]
pub(crate) struct Names {
    by_phys: BTreeMap<u32, (u32, u32)>,
    by_name: BTreeMap<(u32, u32), u32>,
}

impl Names {
    pub(crate) fn insert(&mut self, phys: u32, space: u32, logical: u32) -> Result<(), SqlError> {
        if space == SHARED_SPACE || self.by_phys.contains_key(&phys) || self.by_name.contains_key(&(space, logical)) {
            return Err(corrupt());
        }
        self.by_phys.insert(phys, (space, logical));
        self.by_name.insert((space, logical), phys);
        Ok(())
    }

    pub(crate) fn remove(&mut self, phys: u32) -> Option<(u32, u32)> {
        let name = self.by_phys.remove(&phys)?;
        self.by_name.remove(&name);
        Some(name)
    }

    pub(crate) fn phys(&self, space: u32, logical: u32) -> Option<u32> {
        self.by_name.get(&(space, logical)).copied()
    }

    pub(crate) fn of(&self, phys: u32) -> Option<(u32, u32)> {
        self.by_phys.get(&phys).copied()
    }

    /// (logical, physical) pairs of one database in logical order.
    pub(crate) fn space(&self, space: u32) -> impl Iterator<Item = (u32, u32)> + '_ {
        self.by_name.range((space, 0)..=(space, u32::MAX)).map(|(&(_, l), &p)| (l, p))
    }
}

/// A system heap row. Tags 0 and 1 are the pre-databases format and
/// belong to `postgres`; tags 2 and 3 name their database explicitly.
/// See docs/databases.md.
pub(crate) enum Entry<'a> {
    Relation { phys: u32, space: u32, logical: u32 },
    Catalog { space: u32, key: u32, bytes: &'a [u8] },
}

pub(crate) fn entry(row: &[u8]) -> Result<Entry<'_>, SqlError> {
    let mut input = Input(row);
    let tag = input.byte()?;
    let key = input.word()?;
    match tag {
        0 if input.0.is_empty() => Ok(Entry::Relation { phys: key, space: DEFAULT_SPACE, logical: key }),
        1 => Ok(Entry::Catalog { space: DEFAULT_SPACE, key, bytes: input.0 }),
        2 => {
            let space = input.word()?;
            let logical = input.word()?;
            if !input.0.is_empty() || space == SHARED_SPACE { return Err(corrupt()); }
            Ok(Entry::Relation { phys: key, space, logical })
        }
        3 => {
            let id = input.word()?;
            Ok(Entry::Catalog { space: key, key: id, bytes: input.0 })
        }
        _ => Err(corrupt()),
    }
}

/// The canonical encoding: `postgres` keeps the original tags.
fn relation_row(phys: u32, space: u32, logical: u32) -> Vec<u8> {
    let mut row = Vec::with_capacity(13);
    if space == DEFAULT_SPACE && phys == logical {
        row.push(0);
        row.extend_from_slice(&phys.to_le_bytes());
    } else {
        row.push(2);
        row.extend_from_slice(&phys.to_le_bytes());
        row.extend_from_slice(&space.to_le_bytes());
        row.extend_from_slice(&logical.to_le_bytes());
    }
    row
}

fn catalog_row(space: u32, key: u32, value: &[u8]) -> Vec<u8> {
    let mut row = Vec::with_capacity(value.len().saturating_add(9));
    if space == DEFAULT_SPACE {
        row.push(1);
    } else {
        row.push(3);
        row.extend_from_slice(&space.to_le_bytes());
    }
    row.extend_from_slice(&key.to_le_bytes());
    row.extend_from_slice(value);
    row
}

/// The catalog entries of `space` and the cluster, for a snapshot image.
pub(crate) fn definitions(s: &State, space: u32) -> Result<Definitions, SqlError> {
    let mut out = Definitions::new();
    heap(s, SYSTEM)?.scan(|_, row| {
        if let Entry::Catalog { space: part, key, bytes } = entry(row)? {
            if (part == space || part == SHARED_SPACE) && out.insert(key, Arc::new(bytes.to_vec())).is_some() { return Err(corrupt()); }
        }
        Ok(())
    })?;
    Ok(out)
}

impl Txn {
    /// The database this writer belongs to.
    pub fn space(&self) -> u32 { self.space }
    /// Whether a row of the shared catalog partition changed.
    pub fn wrote_shared(&self) -> bool { self.shared_write }
    /// Whether a catalog row or relation of this database changed.
    pub fn wrote_local(&self) -> bool { self.local_write }

    fn touched(&mut self, space: u32) {
        if space == SHARED_SPACE { self.shared_write = true; }
        if space == self.space { self.local_write = true; }
    }

    /// Translate a logical OID of this database to its physical relation.
    pub(crate) fn resolve(&self, s: &State, rel: u32) -> Result<u32, SqlError> {
        if rel == SYSTEM { return Err(missing()); }
        s.names.phys(self.space, rel).ok_or_else(missing)
    }

    /// Allocate a physical relation for a logical OID of `space` and
    /// publish its file and registry row. Rollback unlinks it.
    fn register(&mut self, db: &Shared, s: &mut State, phys: u32, space: u32, logical: u32) -> Result<(), SqlError> {
        // No disk sync here. Without the reservation, no later record of the
        // relation survives a crash either, and recovery removes the file.
        // Without the file, recovery skips the records of an uncommitted
        // relation; `commit` syncs the directory before it decides.
        db.wal.append(&Record::new(0, 0, recovery::allocation(phys)))?;
        db.pool.files().create(phys)?;
        let row = relation_row(phys, space, logical);
        if let Err(e) = self.edit(db, s, SYSTEM, SYSTEM, None, Some(&row)) {
            db.unlink(phys)?;
            return Err(e);
        }
        self.steps.last_mut().ok_or_else(corrupt)?.ddl = Some(Ddl::Created(phys));
        self.touched(space);
        s.names.insert(phys, space, logical)?;
        s.heaps.insert(phys, Arc::new(Heap::new(db.pool.clone(), phys)));
        Ok(())
    }

    /// Reserve a permanent OID before publishing the new file name. A new
    /// relation's physical number equals its logical OID.
    pub fn create_relation(&mut self) -> Result<u32, SqlError> {
        if self.private.definitions { return self.create_private(None); }
        let db = self.shared()?;
        let mut s = db.lock()?;
        let rel = allocate(&mut s)?;
        self.register(&db, &mut s, rel, self.space, rel)?;
        Ok(rel)
    }

    /// Hide the relation now. Unlink only after a durable commit.
    pub fn drop_relation(&mut self, rel: u32) -> Result<(), SqlError> {
        if self.temp.contains(rel) { return self.temp.remove(rel); }
        if self.private.definitions && self.created(rel) {
            return self.append_private(Edit::Drop(rel), Change::Drop(rel));
        }
        let db = self.shared()?;
        let mut s = db.lock()?;
        let phys = self.resolve(&s, rel)?;
        self.unregister(&db, &mut s, phys)
    }

    fn unregister(&mut self, db: &Shared, s: &mut State, phys: u32) -> Result<(), SqlError> {
        let tid = entries::find(s, Name::Relation(phys))?.ok_or_else(missing)?;
        let (space, logical) = s.names.of(phys).ok_or_else(missing)?;
        self.edit(db, s, SYSTEM, SYSTEM, Some(tid), None)?;
        self.steps.last_mut().ok_or_else(corrupt)?.ddl = Some(Ddl::Dropped(phys, space, logical));
        self.touched(space);
        s.heaps.remove(&phys);
        s.names.remove(phys);
        Ok(())
    }

    /// Insert or replace opaque engine metadata. A key already present
    /// in the shared partition is replaced there; a new key belongs to
    /// this database.
    pub fn catalog_put(&mut self, key: u32, value: &[u8]) -> Result<(), SqlError> {
        if self.temp.contains(key) { return self.temp.define(key,value); }
        if self.private.definitions { return self.define_private(key, Some(value)); }
        let db = self.shared()?;
        let mut s = db.lock()?;
        let (partition, old) = match entries::find(&mut s, Name::Catalog(self.space, key))? {
            Some(tid) => (self.space, Some(tid)),
            None => match entries::find(&mut s, Name::Catalog(SHARED_SPACE, key))? {
                Some(tid) => (SHARED_SPACE, Some(tid)),
                None => (self.space, None),
            },
        };
        self.put_row(&db, &mut s, partition, key, old, value)
    }

    pub(crate) fn put_row(&mut self, db: &Shared, s: &mut State, partition: u32, key: u32, old: Option<Tid>, value: &[u8])
        -> Result<(), SqlError> {
        self.touched(partition);
        self.edit(db, s, SYSTEM, SYSTEM, old, Some(&catalog_row(partition, key, value)))?;
        Ok(())
    }

    /// Insert or replace a cluster-wide catalog entry (roles, databases).
    pub fn catalog_put_shared(&mut self, key: u32, value: &[u8]) -> Result<(), SqlError> {
        let db = self.shared()?;
        let mut s = db.lock()?;
        if entries::find(&mut s, Name::Catalog(self.space, key))?.is_some() { return Err(corrupt()); }
        let old = entries::find(&mut s, Name::Catalog(SHARED_SPACE, key))?;
        self.put_row(&db, &mut s, SHARED_SPACE, key, old, value)
    }

    /// Removing a missing catalog key succeeds.
    pub fn catalog_delete(&mut self, key: u32) -> Result<(), SqlError> {
        if self.temp.contains(key) { return self.temp.define(key,&[]); }
        if self.private.definitions { return self.define_private(key, None); }
        let db = self.shared()?;
        let mut s = db.lock()?;
        for partition in [self.space, SHARED_SPACE] {
            if let Some(tid) = entries::find(&mut s, Name::Catalog(partition, key))? {
                self.touched(partition);
                self.edit(&db, &mut s, SYSTEM, SYSTEM, Some(tid), None)?;
                break;
            }
        }
        Ok(())
    }

    /// Scan this database's and the shared engine entries, in heap order.
    pub fn catalog_scan(&self) -> Result<Vec<(u32, Vec<u8>)>, SqlError> {
        let mut rows = match &self.snapshot {
            Some(view) => view.definitions().iter().map(|(k, v)| (*k, v.to_vec())).collect(),
            None => self.partition_rows(None)?,
        };
        self.temp.catalog(&mut rows);
        Ok(rows)
    }

    /// The committed and own entries of exactly one partition.
    pub fn catalog_partition(&self, partition: u32) -> Result<Vec<(u32, Vec<u8>)>, SqlError> {
        self.partition_rows(Some(partition))
    }

    /// Put a catalog entry in the private set. The value it replaces tells
    /// at COMMIT whether someone else changed the same object meanwhile.
    fn define_private(&mut self, key: u32, value: Option<&[u8]>) -> Result<(), SqlError> {
        let before = self.view()?.definitions().get(&key).cloned();
        let after = value.map(|v| Arc::new(v.to_vec()));
        if before.is_none() && after.is_none() { return Ok(()); }
        self.local_write = true;
        self.append_private(Edit::Define(key, before.clone(), after.clone()), Change::Define(key, before, after))
    }

    /// The bytes of one catalog entry of this database or the cluster.
    pub(crate) fn entry_bytes(&self, key: u32) -> Result<Option<Vec<u8>>, SqlError> {
        let db = self.shared()?;
        let mut s = db.lock()?;
        for partition in [self.space, SHARED_SPACE] {
            if let Some(tid) = entries::find(&mut s, Name::Catalog(partition, key))? {
                let row = heap(&s, SYSTEM)?.get(tid)?.ok_or_else(corrupt)?;
                return match entry(&row)? {
                    Entry::Catalog { bytes, .. } => Ok(Some(bytes.to_vec())),
                    Entry::Relation { .. } => Err(corrupt()),
                };
            }
        }
        Ok(None)
    }

    /// Create a relation under an OID that `reserve_oid` gave.
    pub(crate) fn create_reserved(&mut self, rel: u32) -> Result<(), SqlError> {
        let db = self.shared()?;
        let mut s = db.lock()?;
        self.register(&db, &mut s, rel, self.space, rel)
    }

    /// Log that OIDs up to `last` are taken, before what uses them.
    pub(crate) fn log_oids(&mut self, last: u32) -> Result<(), SqlError> {
        let db = self.shared()?;
        let _s = db.lock()?;
        db.wal.append(&wal::Record::new(0, 0, crate::recovery::allocation(last)))?;
        Ok(())
    }

    fn partition_rows(&self, only: Option<u32>) -> Result<Vec<(u32, Vec<u8>)>, SqlError> {
        let db = self.shared()?;
        let s = db.lock()?;
        let mut rows = Vec::new();
        heap(&s, SYSTEM)?.scan(|_, row| {
            if let Entry::Catalog { space, key, bytes } = entry(row)? {
                let wanted = match only { Some(p) => space == p, None => space == self.space || space == SHARED_SPACE };
                if wanted { rows.push((key, bytes.to_vec())); }
            }
            Ok(())
        })?;
        Ok(rows)
    }

    /// Copy every relation and catalog entry of `template` into the empty
    /// database `target`. Relations get new physical numbers and keep their
    /// logical OIDs. Pages travel as redo-only full images, so the copy
    /// needs no new WAL record kind and replays on standbys and in PITR.
    /// The caller excludes other sessions of the template.
    pub fn copy_space(&mut self, template: u32, target: u32) -> Result<(), SqlError> {
        let db = self.shared()?;
        let mut s = db.lock()?;
        if template == target || target == SHARED_SPACE || template == SHARED_SPACE
            || s.names.space(target).next().is_some() {
            return Err(SqlError::new("XX000", "invalid database copy".to_string()));
        }
        self.force_sync = true;
        let relations: Vec<(u32, u32)> = s.names.space(template).collect();
        for (logical, source) in relations {
            let phys = allocate(&mut s)?;
            self.register(&db, &mut s, phys, target, logical)?;
            let files = db.pool.files();
            for n in 0..files.num_pages(source)? {
                let image = {
                    let pin = db.pool.pin_read(source, n)?;
                    Box::new(*pin.page()?)
                };
                while files.num_pages(phys)? <= n { files.extend(phys)?; }
                let mut pin = db.pool.pin_write(phys, n)?;
                let op = PageOp::FullImage(image);
                let end = db.wal.append(&Record::new(0, 0, recovery::page_record(phys, n, &op)))?;
                s.dirty.entry((phys, n)).or_insert(end);
                apply(pin.page_mut()?, &op, end)?;
            }
            crate::sequence::copy_live(&db, &mut s, source, phys)?;
        }
        let mut rows = Vec::new();
        heap(&s, SYSTEM)?.scan(|_, row| {
            if let Entry::Catalog { space, key, bytes } = entry(row)? {
                if space == template { rows.push((key, bytes.to_vec())); }
            }
            Ok(())
        })?;
        for (key, bytes) in rows {
            self.edit(&db, &mut s, SYSTEM, SYSTEM, None, Some(&catalog_row(target, key, &bytes)))?;
        }
        Ok(())
    }

    /// Hide every relation and catalog entry of a database. Files are
    /// unlinked only after the durable commit; a rollback restores all.
    pub fn drop_space(&mut self, space: u32) -> Result<(), SqlError> {
        let db = self.shared()?;
        let mut s = db.lock()?;
        if space == SHARED_SPACE || space == self.space {
            return Err(SqlError::new("XX000", "invalid database drop".to_string()));
        }
        self.force_sync = true;
        let relations: Vec<u32> = s.names.space(space).map(|(_, p)| p).collect();
        for phys in relations { self.unregister(&db, &mut s, phys)?; }
        let mut tids = Vec::new();
        heap(&s, SYSTEM)?.scan(|tid, row| {
            if matches!(entry(row)?, Entry::Catalog { space: p, .. } if p == space) { tids.push(tid); }
            Ok(())
        })?;
        for tid in tids { self.edit(&db, &mut s, SYSTEM, SYSTEM, Some(tid), None)?; }
        Ok(())
    }

    /// Reassign every relation and catalog entry of database `from` to
    /// the empty database `to`, without copying pages: only system heap
    /// rows change. Used once, by the pre-databases upgrade.
    pub fn move_space(&mut self, from: u32, to: u32) -> Result<(), SqlError> {
        let db = self.shared()?;
        let mut s = db.lock()?;
        if from == to || from == SHARED_SPACE || to == SHARED_SPACE
            || s.names.space(to).next().is_some() {
            return Err(SqlError::new("XX000", "invalid database move".to_string()));
        }
        self.force_sync = true;
        self.touched(from);
        self.touched(to);
        let mut rows = Vec::new();
        heap(&s, SYSTEM)?.scan(|tid, row| {
            match entry(row)? {
                Entry::Relation { phys, space, logical } if space == from => rows.push((tid, relation_row(phys, to, logical), Some((phys, logical)))),
                Entry::Catalog { space, key, bytes } if space == from => rows.push((tid, catalog_row(to, key, bytes), None)),
                _ => {}
            }
            Ok(())
        })?;
        for (tid, row, relation) in rows {
            self.edit(&db, &mut s, SYSTEM, SYSTEM, Some(tid), Some(&row))?;
            if let Some((phys, logical)) = relation {
                self.steps.last_mut().ok_or_else(corrupt)?.ddl = Some(Ddl::Moved(phys, logical, from));
                s.names.remove(phys);
                s.names.insert(phys, to, logical)?;
            }
        }
        Ok(())
    }
}
