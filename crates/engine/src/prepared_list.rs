//! What `pg_prepared_statements` shows. The statements belong to the server's
//! session, which keeps this list of the named ones in step with them.
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use super::{Engine, SqlError, Value};
use std::sync::{Arc, Mutex, MutexGuard};

#[derive(Clone)]
pub struct PreparedRow {
    /// The query string that prepared it.
    pub statement: String,
    /// When, as `micros` tells the time.
    pub prepared: i64,
    pub parameters: Vec<u32>,
    /// The types of its result columns; none if it returns no rows.
    pub results: Option<Vec<u32>>,
    /// Prepared by `PREPARE`, not by a Parse message.
    pub from_sql: bool,
    /// How often it has run, counted by the session.
    pub runs: Arc<AtomicU64>,
}

impl PreparedRow {
    /// `generic_plans` and `custom_plans`. Every execution plans anew; as
    /// PostgreSQL mostly does, one with parameters counts as custom.
    pub(crate) fn plans(&self) -> (i64,i64) {
        let runs = i64::try_from(self.runs.load(Ordering::Relaxed)).unwrap_or(i64::MAX);
        if self.parameters.is_empty() { (runs,0) } else { (0,runs) }
    }
}

/// A handle shared by the session and its engine.
#[derive(Clone, Default)]
pub struct PreparedList(Arc<Mutex<BTreeMap<String, PreparedRow>>>);

impl PreparedList {
    fn lock(&self) -> MutexGuard<'_, BTreeMap<String, PreparedRow>> { self.0.lock().unwrap_or_else(|e| e.into_inner()) }
    /// The unnamed statement is not listed.
    pub fn insert(&self, name: &str, row: PreparedRow) {
        if !name.is_empty() { self.lock().insert(name.to_string(), row); }
    }
    pub fn remove(&self, name: &str) { self.lock().remove(name); }
    pub fn clear(&self) { self.lock().clear(); }
    pub(crate) fn list(&self) -> Vec<(String, PreparedRow)> {
        self.lock().iter().map(|(name, row)| (name.clone(), row.clone())).collect()
    }
}

impl Engine {
    /// The rows of `pg_prepared_statements`, in the view's column order.
    pub(super) fn prepared_statement_rows(&self) -> Result<Vec<Vec<Value>>,SqlError> {
        let types = |all: &[u32]| types::arrays::vector(types::Type::Int8,all.iter().map(|&t| Value::Int8(i64::from(t))).collect());
        let mut rows = Vec::new();
        for (name,p) in self.temporary.statements.list() {
            let (generic,custom) = p.plans();
            let results = match &p.results { Some(all) => types(all)?, None => Value::Null };
            rows.push(vec![Value::Text(name),Value::Text(p.statement),super::system::stamp(p.prepared),types(&p.parameters)?,
                results,Value::Bool(p.from_sql),Value::Int8(generic),Value::Int8(custom)]);
        }
        Ok(rows)
    }
}
