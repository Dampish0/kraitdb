//! Durable planner statistics: `pg_statistic` rows, per-relation ANALYZE and
//! VACUUM bookkeeping, and `ALTER COLUMN ... SET STATISTICS` targets.
//!
//! Four catalog tags are used, all versioned (see docs/statistics.md):
//! 240 one column's statistics, 245 one relation's counters, 246 one column's
//! statistics target, 247 one installed extension. Records are keyed by catalog OIDs like every other
//! catalog entry and are read back by `definition::load`, so they follow the
//! transaction, the write-ahead log and replication without extra machinery.
//! A record whose relation or column no longer exists is ignored.
use std::collections::BTreeMap;
use std::sync::Arc;
pub mod analyze;
pub mod counters;
pub mod statements;
use store::{decode_row, encode_row};
use types::{SqlError, Type, Value};

pub const COLUMN: u8 = 240;
pub const RELATION: u8 = 245;
pub const TARGET: u8 = 246;
/// One installed extension: name and version (`CREATE EXTENSION`).
pub const EXTENSION: u8 = 247;
/// The schema of an installed extension that is not in `public`. An older
/// server does not know the tag, and so refuses the directory.
pub const PLACED: u8 = 159;
const VERSION: u8 = 1;
/// A heap tuple holds at most 8160 bytes; leave room for the tuple header.
pub const LIMIT: usize = 7600;

fn invalid() -> SqlError {
    SqlError::new("XX001", "invalid statistics record in rattleDB catalog".to_string())
}

/// One of the five `stakind`/`stanumbers`/`stavalues` groups of a `pg_statistic` row.
#[derive(Clone, Debug, PartialEq)]
pub struct Slot {
    pub kind: i16,
    pub op: u32,
    pub coll: u32,
    pub numbers: Option<Vec<f32>>,
    /// Element type of `values`.
    pub element: Type,
    pub values: Option<Vec<Value>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ColumnStat {
    pub id: u32,
    pub relid: u32,
    pub column: String,
    pub inherited: bool,
    pub nullfrac: f32,
    pub width: i32,
    pub distinct: f32,
    pub slots: Vec<Slot>,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct RelationStat {
    pub id: u32,
    pub relid: u32,
    pub reltuples: f32,
    pub relpages: i32,
    /// Microseconds since 2000-01-01, zero when never.
    pub analyzed: i64,
    pub analyze_count: i64,
    pub vacuumed: i64,
    pub vacuum_count: i64,
}

#[derive(Clone, Default)]
pub struct Statistics {
    pub columns: Arc<BTreeMap<(u32, String, bool), Arc<ColumnStat>>>,
    pub relations: Arc<BTreeMap<u32, Arc<RelationStat>>>,
    pub targets: Arc<BTreeMap<(u32, String), (u32, i32)>>,
    /// Installed extensions: name to (catalog key, version).
    pub extensions: Arc<BTreeMap<String, (u32, String)>>,
    /// Extensions outside `public`: name to (catalog key, schema OID).
    pub placed: Arc<BTreeMap<String, (u32, u32)>>,
}

struct Writer(Vec<u8>);

impl Writer {
    fn word(&mut self, n: u32) { self.0.extend_from_slice(&n.to_le_bytes()); }
    fn long(&mut self, n: i64) { self.0.extend_from_slice(&n.to_le_bytes()); }
    fn float(&mut self, n: f32) { self.0.extend_from_slice(&n.to_le_bytes()); }
    fn text(&mut self, s: &str) -> Result<(), SqlError> {
        let n = u16::try_from(s.len()).map_err(|_| invalid())?;
        self.0.extend_from_slice(&n.to_le_bytes());
        self.0.extend_from_slice(s.as_bytes());
        Ok(())
    }
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], SqlError> {
        if self.0.len() < n { return Err(invalid()); }
        let (head, tail) = self.0.split_at(n);
        self.0 = tail;
        Ok(head)
    }
    fn byte(&mut self) -> Result<u8, SqlError> { self.take(1)?.first().copied().ok_or_else(invalid) }
    fn short(&mut self) -> Result<u16, SqlError> {
        let b: [u8; 2] = self.take(2)?.try_into().map_err(|_| invalid())?;
        Ok(u16::from_le_bytes(b))
    }
    fn word(&mut self) -> Result<u32, SqlError> {
        let b: [u8; 4] = self.take(4)?.try_into().map_err(|_| invalid())?;
        Ok(u32::from_le_bytes(b))
    }
    fn long(&mut self) -> Result<i64, SqlError> {
        let b: [u8; 8] = self.take(8)?.try_into().map_err(|_| invalid())?;
        Ok(i64::from_le_bytes(b))
    }
    fn float(&mut self) -> Result<f32, SqlError> {
        let b: [u8; 4] = self.take(4)?.try_into().map_err(|_| invalid())?;
        Ok(f32::from_le_bytes(b))
    }
    fn text(&mut self) -> Result<String, SqlError> {
        let n = usize::from(self.short()?);
        String::from_utf8(self.take(n)?.to_vec()).map_err(|_| invalid())
    }
}

impl ColumnStat {
    pub fn encode(&self) -> Result<Vec<u8>, SqlError> {
        let mut w = Writer(vec![COLUMN, VERSION]);
        w.word(self.relid);
        w.text(&self.column)?;
        w.0.push(u8::from(self.inherited));
        w.float(self.nullfrac);
        w.word(self.width as u32);
        w.float(self.distinct);
        w.0.push(u8::try_from(self.slots.len()).map_err(|_| invalid())?);
        for s in &self.slots {
            w.0.extend_from_slice(&s.kind.to_le_bytes());
            w.word(s.op);
            w.word(s.coll);
            match &s.numbers {
                None => w.0.extend_from_slice(&u16::MAX.to_le_bytes()),
                Some(v) => {
                    let n = u16::try_from(v.len()).map_err(|_| invalid())?;
                    if n == u16::MAX { return Err(invalid()); }
                    w.0.extend_from_slice(&n.to_le_bytes());
                    for f in v { w.float(*f); }
                }
            }
            match s.element.element() {
                Some(e) => { w.0.push(1); w.word(e.oid()); }
                None => { w.0.push(0); w.word(s.element.oid()); }
            }
            match &s.values {
                None => w.word(u32::MAX),
                Some(v) => {
                    let bytes = encode_row(v)?;
                    w.word(u32::try_from(bytes.len()).map_err(|_| invalid())?);
                    w.0.extend_from_slice(&bytes);
                }
            }
        }
        Ok(w.0)
    }

    pub fn decode(id: u32, bytes: &[u8]) -> Result<ColumnStat, SqlError> {
        let mut r = Reader(bytes);
        if r.byte()? != COLUMN || r.byte()? != VERSION { return Err(invalid()); }
        let relid = r.word()?;
        let column = r.text()?;
        let inherited = r.byte()? != 0;
        let nullfrac = r.float()?;
        let width = r.word()? as i32;
        let distinct = r.float()?;
        let count = usize::from(r.byte()?);
        if count > 5 { return Err(invalid()); }
        let mut slots = Vec::new();
        for _ in 0..count {
            let kind = i16::from_le_bytes(r.take(2)?.try_into().map_err(|_| invalid())?);
            let op = r.word()?;
            let coll = r.word()?;
            let n = r.short()?;
            let numbers = if n == u16::MAX { None } else {
                let mut v = Vec::new();
                for _ in 0..n { v.push(r.float()?); }
                Some(v)
            };
            let array = r.byte()? != 0;
            let element = Type::scalar(r.word()?).ok_or_else(invalid)?;
            let element = if array { element.array() } else { element };
            let len = r.word()?;
            let values = if len == u32::MAX { None } else {
                let bytes = r.take(usize::try_from(len).map_err(|_| invalid())?)?;
                Some(decode_row(bytes)?)
            };
            slots.push(Slot { kind, op, coll, numbers, element, values });
        }
        if !r.0.is_empty() { return Err(invalid()); }
        Ok(ColumnStat { id, relid, column, inherited, nullfrac, width, distinct, slots })
    }
}

impl RelationStat {
    pub fn encode(&self) -> Vec<u8> {
        let mut w = Writer(vec![RELATION, VERSION]);
        w.word(self.relid);
        w.float(self.reltuples);
        w.word(self.relpages as u32);
        w.long(self.analyzed);
        w.long(self.analyze_count);
        w.long(self.vacuumed);
        w.long(self.vacuum_count);
        w.0
    }

    pub fn decode(id: u32, bytes: &[u8]) -> Result<RelationStat, SqlError> {
        let mut r = Reader(bytes);
        if r.byte()? != RELATION || r.byte()? != VERSION { return Err(invalid()); }
        let s = RelationStat { id, relid: r.word()?, reltuples: r.float()?, relpages: r.word()? as i32,
            analyzed: r.long()?, analyze_count: r.long()?, vacuumed: r.long()?, vacuum_count: r.long()? };
        if !r.0.is_empty() { return Err(invalid()); }
        Ok(s)
    }
}

pub fn encode_target(relid: u32, column: &str, target: i32) -> Result<Vec<u8>, SqlError> {
    let mut w = Writer(vec![TARGET, VERSION]);
    w.word(relid);
    w.text(column)?;
    w.word(target as u32);
    Ok(w.0)
}

pub fn encode_extension(name: &str, version: &str) -> Result<Vec<u8>, SqlError> {
    let mut w = Writer(vec![EXTENSION, VERSION]);
    w.text(name)?;
    w.text(version)?;
    Ok(w.0)
}

pub fn encode_placed(name: &str, schema: u32) -> Result<Vec<u8>, SqlError> {
    let mut w = Writer(vec![PLACED, VERSION]);
    w.text(name)?;
    w.word(schema);
    Ok(w.0)
}

impl Statistics {
    /// Reads one catalog record; `false` if it is not a statistics record.
    pub fn load(&mut self, id: u32, bytes: &[u8]) -> Result<bool, SqlError> {
        match bytes.first() {
            Some(&COLUMN) => {
                let s = ColumnStat::decode(id, bytes)?;
                Arc::make_mut(&mut self.columns).insert((s.relid, s.column.clone(), s.inherited), Arc::new(s));
            }
            Some(&RELATION) => {
                let s = RelationStat::decode(id, bytes)?;
                Arc::make_mut(&mut self.relations).insert(s.relid, Arc::new(s));
            }
            Some(&TARGET) => {
                let mut r = Reader(bytes);
                r.byte()?;
                if r.byte()? != VERSION { return Err(invalid()); }
                let relid = r.word()?;
                let column = r.text()?;
                let target = r.word()? as i32;
                if !r.0.is_empty() { return Err(invalid()); }
                Arc::make_mut(&mut self.targets).insert((relid, column), (id, target));
            }
            Some(&EXTENSION) => {
                let mut r = Reader(bytes);
                r.byte()?;
                if r.byte()? != VERSION { return Err(invalid()); }
                let name = r.text()?;
                let version = r.text()?;
                if !r.0.is_empty() { return Err(invalid()); }
                Arc::make_mut(&mut self.extensions).insert(name, (id, version));
            }
            Some(&PLACED) => {
                let mut r = Reader(bytes);
                r.byte()?;
                if r.byte()? != VERSION { return Err(invalid()); }
                let name = r.text()?;
                let schema = r.word()?;
                if !r.0.is_empty() { return Err(invalid()); }
                Arc::make_mut(&mut self.placed).insert(name, (id, schema));
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// Statistics rows of one relation, in column-name order.
    pub fn of(&self, relid: u32) -> Vec<Arc<ColumnStat>> {
        let low = (relid, String::new(), false);
        self.columns.range(low..).take_while(|(k, _)| k.0 == relid).map(|(_, v)| v.clone()).collect()
    }

    /// Catalog keys of every record about `relid`, for DROP TABLE.
    pub fn ids(&self, relid: u32) -> Vec<u32> {
        let mut ids: Vec<u32> = self.of(relid).iter().map(|s| s.id).collect();
        if let Some(r) = self.relations.get(&relid) { ids.push(r.id); }
        ids.extend(self.targets.range((relid, String::new())..).take_while(|(k, _)| k.0 == relid).map(|(_, v)| v.0));
        ids
    }

    /// Keeps only relations for which `keep` holds (session state of dropped temporary tables).
    pub fn retain(&mut self, keep: impl Fn(u32) -> bool) {
        if self.columns.keys().any(|k| !keep(k.0)) { Arc::make_mut(&mut self.columns).retain(|k, _| keep(k.0)); }
        if self.relations.keys().any(|k| !keep(*k)) { Arc::make_mut(&mut self.relations).retain(|k, _| keep(*k)); }
        if self.targets.keys().any(|k| !keep(k.0)) { Arc::make_mut(&mut self.targets).retain(|k, _| keep(k.0)); }
    }

    pub fn forget(&mut self, relid: u32) {
        let keys: Vec<_> = self.columns.keys().filter(|k| k.0 == relid).cloned().collect();
        for k in keys { Arc::make_mut(&mut self.columns).remove(&k); }
        Arc::make_mut(&mut self.relations).remove(&relid);
        let keys: Vec<_> = self.targets.keys().filter(|k| k.0 == relid).cloned().collect();
        for k in keys { Arc::make_mut(&mut self.targets).remove(&k); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> ColumnStat {
        ColumnStat { id: 7, relid: 42, column: "a".to_string(), inherited: false, nullfrac: 0.25, width: 4, distinct: -0.5,
            slots: vec![Slot { kind: 1, op: 96, coll: 0, numbers: Some(vec![0.5, 0.25]), element: Type::Int4,
                values: Some(vec![Value::Int4(1), Value::Int4(2)]) }] }
    }

    #[test]
    fn column_record_round_trips() {
        let s = sample();
        let bytes = s.encode().unwrap_or_default();
        assert!(bytes.first() == Some(&COLUMN));
        assert!(ColumnStat::decode(7, &bytes).ok() == Some(s));
    }

    #[test]
    fn truncated_or_wrong_records_are_refused() {
        let bytes = sample().encode().unwrap_or_default();
        let mut n = 0;
        while n < bytes.len() {
            assert!(ColumnStat::decode(1, bytes.get(..n).unwrap_or_default()).is_err());
            n += 1;
        }
        let mut longer = bytes.clone();
        longer.push(0);
        assert!(ColumnStat::decode(1, &longer).is_err());
        let mut future = bytes;
        if let Some(b) = future.get_mut(1) { *b = 9; }
        assert!(ColumnStat::decode(1, &future).is_err());
    }

    #[test]
    fn relation_record_round_trips() {
        let r = RelationStat { id: 3, relid: 9, reltuples: 12.5, relpages: 4, analyzed: 100, analyze_count: 2, vacuumed: 50, vacuum_count: 1 };
        assert!(RelationStat::decode(3, &r.encode()).ok() == Some(r));
        assert!(RelationStat::decode(3, &[RELATION, VERSION, 1]).is_err());
    }

    #[test]
    fn load_routes_by_tag_and_forget_drops_a_table() {
        let mut st = Statistics::default();
        assert!(st.load(1, &sample().encode().unwrap_or_default()).ok() == Some(true));
        assert!(st.load(2, &encode_target(42, "a", 5).unwrap_or_default()).ok() == Some(true));
        assert!(st.load(3, &encode_extension("pg_stat_statements", "1.11").unwrap_or_default()).ok() == Some(true));
        assert!(st.load(4, &[1, 1]).ok() == Some(false));
        assert!(st.of(42).len() == 1);
        assert!(st.extensions.len() == 1);
        st.forget(42);
        assert!(st.of(42).is_empty());
        assert!(st.targets.is_empty());
    }
}
