//! Prepared transactions (two-phase commit). PREPARE writes one durable
//! record: the transaction's logical edits and its locks. COMMIT PREPARED
//! replays the edits and deletes the record in one store transaction, so a
//! crash, a backup and a standby see the whole decision or none of it.
//!
//! The record is catalog rows of a partition that is no database's, so no
//! catalog load reads it. docs/catalog.md has the layout.
use super::*;
use crate::prepared_codec::{decode, encode, put_word};
use crate::private::Change;
use crate::spaces::{entry, Entry};
use crate::txn::heap;
use locks::Resource;
use types::Value;

/// First byte of a chunk row, and the version of the layout behind it.
const TAG: u8 = 154;
const VERSION: u8 = 1;
/// The catalog partition of the records. Database OIDs never reach it.
const PARTITION: u32 = u32::MAX;
/// Record bytes per chunk row, well inside a heap page.
const CHUNK: usize = 4000;

/// A lock as the record keeps it. A row is named by its physical address,
/// since row identities don't outlive the process.
#[derive(Clone)]
pub enum Lock {
    Schema,
    Writers,
    Table(u32),
    /// Relation and address; `key` is one unique index entry of the row,
    /// which finds it again if an update moved it under a key share lock.
    Row { rel: u32, tid: Tid, key: Option<(u32, Vec<u8>)> },
    Key(u32, Vec<u8>),
    Advisory(u32, u32, u8),
}

/// The logical edits of a prepared transaction, in order.
pub type Log = Vec<(CommandId, Change)>;

pub struct Record {
    pub gid: String,
    pub owner: u32,
    pub database: u32,
    /// Microseconds since the PostgreSQL epoch.
    pub at: i64,
    pub xid: u64,
    /// The log came from a physical writer: the commit takes a new ID.
    pub serialized: bool,
    pub log: Log,
    pub locks: Vec<(Lock, u8)>,
}

/// One row of `pg_prepared_xacts`.
pub struct Info {
    pub gid: String,
    pub owner: u32,
    pub database: u32,
    pub at: i64,
    pub xid: u64,
}

struct Slot {
    /// None while PREPARE is still writing it.
    record: Option<Arc<Record>>,
    keys: Vec<u32>,
    /// The lock owner that stands in for the session.
    holder: u32,
    busy: bool,
    /// The SSI transaction of a SERIALIZABLE one, lost in a restart.
    ssi: Option<u64>,
}

/// The prepared transactions of the cluster.
#[derive(Default)]
pub(crate) struct Registry {
    slots: BTreeMap<String, Slot>,
    holders: u32,
}

impl Registry {
    /// A lock owner that no backend's process ID can equal.
    fn holder(&mut self) -> u32 {
        self.holders = self.holders.wrapping_add(1);
        locks::STAND_IN.saturating_add(self.holders % locks::STAND_IN_SPAN)
    }
}

/// What `claim_prepared` hands to the session that finishes a transaction.
pub struct Claim {
    store: Store,
    pub record: Arc<Record>,
    pub keys: Vec<u32>,
    pub holder: u32,
    pub ssi: Option<u64>,
    done: bool,
}

impl Claim {
    /// The decision is durable: the transaction is gone.
    pub fn resolved(&mut self) {
        self.done = true;
        self.store.registry().slots.remove(&self.record.gid);
    }
}

impl Drop for Claim {
    /// Undecided: another session may try again.
    fn drop(&mut self) {
        if self.done { return; }
        if let Some(slot) = self.store.registry().slots.get_mut(&self.record.gid) { slot.busy = false; }
    }
}

/// A global identifier taken by a PREPARE that has not finished.
pub struct Reservation {
    store: Store,
    gid: String,
    pub holder: u32,
    done: bool,
}

impl Reservation {
    /// The record is durable: others may see and finish the transaction.
    pub fn publish(mut self, record: Record, keys: Vec<u32>, ssi: Option<u64>) {
        self.done = true;
        let holder = self.holder;
        self.store.registry().slots.insert(std::mem::take(&mut self.gid),
            Slot { record: Some(Arc::new(record)), keys, holder, busy: false, ssi });
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        if !self.done { self.store.registry().slots.remove(&self.gid); }
    }
}

fn absent(gid: &str) -> SqlError {
    SqlError::new("42704", format!("prepared transaction with identifier \"{}\" does not exist", gid))
}

impl Store {
    fn registry(&self) -> MutexGuard<'_, Registry> {
        self.inner.prepared.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Take `gid` for a PREPARE while fewer than `max` are in use.
    pub fn reserve_prepared(&self, gid: &str, max: usize) -> Result<Reservation, SqlError> {
        let mut registry = self.registry();
        if registry.slots.contains_key(gid) {
            return Err(SqlError::new("42710", format!("transaction identifier \"{}\" is already in use", gid)));
        }
        if registry.slots.len() >= max {
            return Err(SqlError::new("53200", "maximum number of prepared transactions reached".to_string())
                .with_hint(format!("Increase \"max_prepared_transactions\" (currently {}).", max)));
        }
        let holder = registry.holder();
        registry.slots.insert(gid.to_string(), Slot { record: None, keys: Vec::new(), holder, busy: true, ssi: None });
        Ok(Reservation { store: self.clone(), gid: gid.to_string(), holder, done: false })
    }

    /// Take the right to finish `gid`, if `allowed` accepts its record.
    pub fn claim_prepared<F>(&self, gid: &str, allowed: F) -> Result<Claim, SqlError>
    where F: FnOnce(&Record) -> Result<(), SqlError> {
        let mut registry = self.registry();
        let slot = registry.slots.get_mut(gid).ok_or_else(|| absent(gid))?;
        let record = slot.record.clone().ok_or_else(|| absent(gid))?;
        if slot.busy {
            return Err(SqlError::new("55000", format!("prepared transaction with identifier \"{}\" is busy", gid)));
        }
        allowed(&record)?;
        slot.busy = true;
        Ok(Claim { store: self.clone(), record, keys: slot.keys.clone(), holder: slot.holder, ssi: slot.ssi, done: false })
    }

    /// The transactions that PREPARE has finished.
    pub fn prepared(&self) -> Vec<Info> {
        self.registry().slots.values().filter_map(|slot| slot.record.as_ref())
            .map(|r| Info { gid: r.gid.clone(), owner: r.owner, database: r.database, at: r.at, xid: r.xid })
            .collect()
    }

    /// Read the records back, at startup and after WAL replay changed them,
    /// and return each with its lock owner.
    pub fn load_prepared(&self) -> Result<Vec<(Arc<Record>, u32)>, SqlError> {
        let rows = {
            let s = self.inner.lock()?;
            let mut rows = Vec::new();
            heap(&s, SYSTEM)?.scan(|_, row| {
                if let Entry::Catalog { space: PARTITION, key, bytes } = entry(row)? {
                    rows.push((key, bytes.to_vec()));
                }
                Ok(())
            })?;
            rows
        };
        let records = assemble(rows)?;
        let mut registry = self.registry();
        let mut old = std::mem::take(&mut registry.slots);
        let mut out = Vec::new();
        for (record, keys) in records {
            let kept = old.remove(&record.gid);
            let holder = kept.as_ref().map_or_else(|| registry.holder(), |s| s.holder);
            let record = Arc::new(record);
            out.push((record.clone(), holder));
            registry.slots.insert(record.gid.clone(), Slot { record: Some(record), keys, holder,
                busy: false, ssi: kept.and_then(|s| s.ssi) });
        }
        Ok(out)
    }
}

/// Join the chunk rows of every record, with the keys that hold them.
fn assemble(rows: Vec<(u32, Vec<u8>)>) -> Result<Vec<(Record, Vec<u32>)>, SqlError> {
    let mut parts: BTreeMap<u32, (u32, BTreeMap<u32, (u32, Vec<u8>)>)> = BTreeMap::new();
    for (key, bytes) in rows {
        let mut input = Input(&bytes);
        if input.byte()? != TAG || input.byte()? != VERSION {
            return Err(SqlError::new("XX001", "unknown prepared transaction record".to_string()));
        }
        let first = input.word()?;
        let index = input.word()?;
        let total = input.word()?;
        let slot = parts.entry(first).or_insert((total, BTreeMap::new()));
        if slot.0 != total || slot.1.insert(index, (key, input.0.to_vec())).is_some() { return Err(corrupt()); }
    }
    let mut out = Vec::new();
    for (total, chunks) in parts.into_values() {
        if u32::try_from(chunks.len()).ok() != Some(total) { return Err(corrupt()); }
        let mut bytes = Vec::new();
        let mut keys = Vec::new();
        for (key, chunk) in chunks.into_values() {
            keys.push(key);
            bytes.extend_from_slice(&chunk);
        }
        out.push((decode(&bytes)?, keys));
    }
    Ok(out)
}

/// The locks of `pid` in the form the record keeps. Rows are looked up in
/// `image`; `unique` names the unique indexes of a relation.
pub fn export_locks(held: Vec<(Resource, u8)>, image: Option<&SnapshotGuard>,
    unique: &dyn Fn(u32) -> Vec<u32>) -> Result<Vec<(Lock, u8)>, SqlError> {
    let mut out = Vec::new();
    let mut rows: BTreeMap<u32, BTreeMap<(u64, u64), u8>> = BTreeMap::new();
    for (resource, mode) in held {
        match resource {
            Resource::Schema => out.push((Lock::Schema, mode)),
            Resource::Writers => out.push((Lock::Writers, mode)),
            Resource::Table(rel) => out.push((Lock::Table(rel), mode)),
            // Nothing of that name was defined, or PREPARE had refused.
            Resource::Name(..) => {}
            Resource::Key(index, key) => out.push((Lock::Key(index, key), mode)),
            Resource::Advisory(a, b, c) => out.push((Lock::Advisory(a, b, c), mode)),
            // The strongest mode of a row is all that needs keeping.
            Resource::Row(rel, generation, slot) => {
                let held = rows.entry(rel).or_default().entry((generation, slot)).or_insert(mode);
                *held = (*held).max(mode);
            }
        }
    }
    for (rel, wanted) in rows {
        let image = image.ok_or_else(corrupt)?;
        let places = image.places(rel, &wanted)?;
        // Only a weak lock lets others move the row before it is released.
        let weak: BTreeSet<Tid> = places.iter().filter(|p| p.1 == locks::KEY_SHARE).map(|p| p.0).collect();
        let mut keys = BTreeMap::new();
        for index in unique(rel) {
            if weak.is_empty() { break; }
            for (tid, key) in image.keys_of(index, &weak)? { keys.entry(tid).or_insert((index, key)); }
        }
        for (tid, mode) in places {
            out.push((Lock::Row { rel, tid, key: keys.remove(&tid) }, mode));
        }
    }
    Ok(out)
}

impl Txn {
    /// Write the chunk rows of `record` and return their keys.
    pub fn put_prepared(&mut self, record: &Record) -> Result<Vec<u32>, SqlError> {
        // Durable before PREPARE returns, whatever synchronous_commit says.
        self.force_sync = true;
        let bytes = encode(record)?;
        let total = u32::try_from(bytes.len().div_ceil(CHUNK)).map_err(|_| corrupt())?;
        let mut keys = Vec::new();
        for (index, chunk) in bytes.chunks(CHUNK).enumerate() {
            let key = self.catalog_oid()?;
            keys.push(key);
            let mut row = vec![TAG, VERSION];
            put_word(&mut row, *keys.first().ok_or_else(corrupt)?);
            put_word(&mut row, u32::try_from(index).map_err(|_| corrupt())?);
            put_word(&mut row, total);
            row.extend_from_slice(chunk);
            let db = self.shared()?;
            let mut s = db.lock()?;
            self.put_row(&db, &mut s, PARTITION, key, None, &row)?;
        }
        Ok(keys)
    }

    /// Delete a record, in the transaction that decides it.
    pub fn delete_prepared(&mut self, keys: &[u32]) -> Result<(), SqlError> {
        self.force_sync = true;
        let wanted: BTreeSet<u32> = keys.iter().copied().collect();
        let db = self.shared()?;
        let mut s = db.lock()?;
        let mut found = Vec::new();
        heap(&s, SYSTEM)?.scan(|tid, row| {
            if let Entry::Catalog { space: PARTITION, key, .. } = entry(row)? {
                if wanted.contains(&key) { found.push(tid); }
            }
            Ok(())
        })?;
        if found.len() != wanted.len() { return Err(corrupt()); }
        for tid in found { self.edit(&db, &mut s, SYSTEM, SYSTEM, Some(tid), None)?; }
        Ok(())
    }

    /// The private write set, as the record keeps it.
    pub fn private_log(&self) -> Result<Log, SqlError> {
        if self.private.log.len() != self.private.edits.len() { return Err(corrupt()); }
        Ok(self.private.edits.iter().zip(&self.private.log).map(|(e, c)| (e.0, c.clone())).collect())
    }

    /// The journal of a physical writer as the same log. Addresses that the
    /// writer chose are replaced, since its rollback frees them: a replay
    /// follows each row from the address it had before the transaction.
    /// `heap_of` names the relation of an index. None if the journal was
    /// not kept.
    pub fn journal_log(&self, heap_of: &dyn Fn(u32) -> Option<u32>) -> Result<Option<Log>, SqlError> {
        if self.journal.limit == 0 || self.journal.overflowed() { return Ok(None); }
        let mut pairs = self.pair_steps();
        let mut names: BTreeMap<(u32, Tid), Tid> = BTreeMap::new();
        let mut inserted = 0u32;
        let mut log = Vec::new();
        for (command, edit) in &self.journal.edits {
            let change = match edit {
                Edit::Row(rel, old, new) => {
                    let name = match old {
                        Some(tid) => names.remove(&(*rel, *tid)).unwrap_or(*tid),
                        None => {
                            inserted = inserted.checked_add(1).ok_or_else(corrupt)?;
                            (inserted, u16::MAX)
                        }
                    };
                    let row = match new {
                        Some((tid, bytes)) => {
                            names.insert((*rel, *tid), name);
                            Some(decode_row(bytes)?)
                        }
                        None => None,
                    };
                    Change::Row(*rel, name, old.is_none(), row)
                }
                Edit::Pair(index, bytes, tid, add) => {
                    let heap = heap_of(*index).ok_or_else(corrupt)?;
                    let db = self.shared()?;
                    let s = db.lock()?;
                    let phys = self.resolve(&s, *index)?;
                    let spec = s.trees.get(&phys).ok_or_else(corrupt)?.specification();
                    // Steps also hold the edits that changed nothing.
                    let key = loop {
                        let (p, t, a, key) = pairs.next().ok_or_else(corrupt)??;
                        if p == phys && t == *tid && a == *add && spec.key(&key)? == *bytes { break key; }
                    };
                    let name = names.get(&(heap, *tid)).copied().unwrap_or(*tid);
                    Change::Pair(heap, *index, name, key, *add)
                }
                // Only a private set holds these.
                Edit::Create(..) | Edit::Drop(_) | Edit::Define(..) => return Err(corrupt()),
            };
            log.push((*command, change));
        }
        Ok(Some(log))
    }

    /// Apply a prepared transaction's log to this physical writer.
    pub fn replay_log(&mut self, log: &Log) -> Result<(), SqlError> {
        let mut moved = BTreeMap::new();
        for (command, change) in log {
            self.journal.command = *command;
            self.apply_change(&mut moved, change)?;
        }
        Ok(())
    }
}
