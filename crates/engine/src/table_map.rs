//! The session's tables by key, with an index over them.
//!
//! Catalog code often knows a table's OID, or wants the tables that refer to
//! one. Searching every table for that makes a listing of n tables take n²
//! steps. The index is built by the first lookup that needs it, and any
//! change to the map drops it, so it can't go stale.

use super::catalog::Table;
use super::constraints::Test;
use std::collections::BTreeMap;
use std::ops::{Deref, DerefMut};
use std::sync::{Arc, OnceLock};

/// Keys of the map, by what they are looked up with.
#[derive(Default)]
struct Places {
    /// The table that has this OID, or that has an index with it.
    holders: BTreeMap<u32, String>,
    /// The partitions of a table.
    parts: BTreeMap<u32, Vec<String>>,
    /// The tables with a foreign key to the one with this key.
    referring: BTreeMap<String, Vec<String>>,
}

#[derive(Clone, Default)]
pub(super) struct Tables {
    map: BTreeMap<String, Table>,
    places: OnceLock<Arc<Places>>,
}

impl From<BTreeMap<String, Table>> for Tables {
    fn from(map: BTreeMap<String, Table>) -> Self { Tables { map, places: OnceLock::new() } }
}

impl Deref for Tables {
    type Target = BTreeMap<String, Table>;
    fn deref(&self) -> &BTreeMap<String, Table> { &self.map }
}

impl DerefMut for Tables {
    fn deref_mut(&mut self) -> &mut BTreeMap<String, Table> {
        self.places = OnceLock::new();
        &mut self.map
    }
}

impl Tables {
    fn places(&self) -> &Places {
        self.places.get_or_init(|| {
            let mut p = Places::default();
            for (key, t) in &self.map {
                p.holders.insert(t.oid, key.clone());
                for x in &t.indexes { p.holders.insert(x.oid, key.clone()); }
                if let Some((parent, _)) = &t.part.parent { p.parts.entry(*parent).or_default().push(key.clone()); }
                for rule in &t.rules {
                    let Test::Foreign(f) = &rule.test else { continue; };
                    let from = p.referring.entry(f.parent.clone()).or_default();
                    if from.last() != Some(key) { from.push(key.clone()); }
                }
            }
            Arc::new(p)
        })
    }

    /// The table with this OID.
    pub fn of(&self, oid: u32) -> Option<&Table> { self.holder(oid).filter(|t| t.oid == oid) }

    /// The table with this OID, or the one with this index.
    pub fn holder(&self, oid: u32) -> Option<&Table> { self.map.get(self.places().holders.get(&oid)?) }

    /// The partitions of a table, in the order of their keys.
    pub fn parts_of(&self, oid: u32) -> Vec<&Table> { self.named(self.places().parts.get(&oid)) }

    /// The tables with a foreign key to the table with this key, in the order of their keys.
    pub fn referring(&self, key: &str) -> Vec<&Table> { self.named(self.places().referring.get(key)) }

    fn named(&self, keys: Option<&Vec<String>>) -> Vec<&Table> {
        keys.map(|k| k.iter().filter_map(|k| self.map.get(k)).collect()).unwrap_or_default()
    }
}
