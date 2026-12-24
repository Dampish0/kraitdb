//! Where each row of the system heap is.
//!
//! Every catalog change first finds the row it replaces, or that there is
//! none. Without this index each search reads the whole system heap, so
//! creating n tables takes n² steps. The first search builds it.
//! `Txn::edit` keeps it current, and whatever else changes the heap (a
//! rollback, replay on a standby) forgets it.

use crate::{corrupt, spaces::{entry, Entry}, State, Tid, SYSTEM};
use std::collections::BTreeMap;
use types::SqlError;

/// What names a system heap row: a relation's physical number, or a
/// catalog entry's database and key.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Name {
    Relation(u32),
    /// An entry's first row, which is its only one unless it is large.
    Catalog(u32, u32),
    /// A later row of an entry, counted from 1.
    Part(u32, u32, u32),
}

impl Name {
    fn of(row: &[u8]) -> Result<Name, SqlError> {
        Ok(match entry(row)? {
            Entry::Relation { phys, .. } => Name::Relation(phys),
            Entry::Catalog { space, key, .. } | Entry::Part { space, key, index: 0, .. } => Name::Catalog(space, key),
            Entry::Part { space, key, index, .. } => Name::Part(space, key, index),
        })
    }
}

#[derive(Default)]
pub(crate) struct Entries {
    places: BTreeMap<Name, Tid>,
    names: BTreeMap<Tid, Name>,
}

impl Entries {
    fn add(&mut self, tid: Tid, name: Name) -> Result<(), SqlError> {
        if self.places.insert(name, tid).is_some() { return Err(corrupt()); }
        self.names.insert(tid, name);
        Ok(())
    }

    /// Follow one edit: the row at `old`, if any, became `row` at `tid`.
    pub fn follow(&mut self, old: Option<Tid>, tid: Tid, row: Option<&[u8]>) -> Result<(), SqlError> {
        if let Some(name) = old.and_then(|t| self.names.remove(&t)) { self.places.remove(&name); }
        match row {
            Some(row) => self.add(tid, Name::of(row)?),
            None => Ok(()),
        }
    }
}

/// The row with this name. Two of them are corruption.
pub(crate) fn find(s: &mut State, name: Name) -> Result<Option<Tid>, SqlError> {
    if s.entries.is_none() {
        let mut all = Entries::default();
        s.heaps.get(&SYSTEM).ok_or_else(corrupt)?.scan(|tid, row| all.add(tid, Name::of(row)?))?;
        s.entries = Some(all);
    }
    Ok(s.entries.as_ref().and_then(|e| e.places.get(&name)).copied())
}
