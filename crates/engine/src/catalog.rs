//! Table definitions and primary keys are caches. Only the store owns rows.

use std::collections::BTreeSet;
use std::sync::atomic::AtomicBool;

use sql::Expr;
use store::{Tid, Txn};
use types::SqlError;
use types::{format_text, Type, Value};

/// A column as `CREATE TABLE` defined it.
#[derive(Debug, Clone)]
pub(crate) struct ColumnDef {
    pub name: String,
    pub ty: Type,
    /// Character count or packed numeric precision and scale, before VARHDRSZ.
    pub max_length: Option<usize>,
    pub not_null: bool,
    /// The `DEFAULT` expression, bound again each time it's used.
    pub default: Option<Expr>,
}

impl ColumnDef {
    /// The type modifier PostgreSQL reports in a `RowDescription`: `n + 4` for `varchar(n)`.
    pub fn typmod(&self) -> i32 {
        match self.max_length {
            Some(n) => i32::try_from(n).ok().and_then(|n| n.checked_add(4)).unwrap_or(-1),
            None => -1,
        }
    }

    /// The type as PostgreSQL's messages spell it: `character varying(3)`.
    pub fn type_display(&self) -> String {
        match self.max_length {
            Some(n) if self.ty == Type::Numeric => {
                let (p,s) = crate::bind::precision(n);
                format!("numeric({},{})",p,s)
            }
            Some(n) => format!("{}({})", self.ty.name(), n),
            None => String::from(self.ty.name()),
        }
    }
}

pub(crate) type Row = Vec<Value>;

#[derive(Clone)]
pub(crate) struct Table {
    pub key_name: Option<String>,
    pub name: String,
    pub oid: u32,
    pub columns: Vec<ColumnDef>,
    /// The columns of the primary key, in key order; empty if the table has none.
    pub primary_key: Vec<usize>,
    /// The encoded primary key of every row, which makes uniqueness checks fast.
    pub keys: BTreeSet<Vec<u8>>,
}

impl Table {
    /// Snapshot the original TIDs before any update can move a tuple.
    pub fn scan(&self, tx: &Txn, cancel: Option<&AtomicBool>) -> Result<Vec<(Tid, Row)>, SqlError> {
        tx.scan_checked(self.oid, || crate::params::check_cancel(cancel))
    }

    fn remember(&mut self, row: &[Value]) -> Result<(), SqlError> {
        if let Some(key) = self.key_of(row) {
            if !self.keys.insert(key) {
                return Err(crate::duplicate_key(self, row));
            }
        }
        Ok(())
    }

    pub fn insert(&mut self, tx: &mut Txn, row: Row) -> Result<(), SqlError> {
        self.remember(&row)?;
        tx.insert(self.oid, &row)?;
        Ok(())
    }

    /// No row locator survives a statement. A later scan picks up moved TIDs.
    pub fn update(&mut self, tx: &mut Txn, tid: Tid, old: &[Value], row: &[Value]) -> Result<(), SqlError> {
        if let Some(key) = self.key_of(old) {
            self.keys.remove(&key);
            self.remember(row)?;
        }
        self.rewrite(tx, tid, row)
    }

    /// ALTER may change the tuple layout while leaving every key intact.
    pub fn rewrite(&self, tx: &mut Txn, tid: Tid, row: &[Value]) -> Result<(), SqlError> {
        tx.update(self.oid, tid, row)?;
        Ok(())
    }

    pub fn delete(&mut self, tx: &mut Txn, tid: Tid, row: &[Value]) -> Result<(), SqlError> {
        tx.delete(self.oid, tid)?;
        if let Some(key) = self.key_of(row) {
            self.keys.remove(&key);
        }
        Ok(())
    }

    pub fn column_index(&self, name: &str) -> Option<usize> {
        self.columns.iter().position(|c| c.name == name)
    }

    /// The encoded primary key of `row`, or `None` if the table has no primary key.
    pub fn key_of(&self, row: &[Value]) -> Option<Vec<u8>> {
        if self.primary_key.is_empty() {
            return None;
        }
        let mut key = Vec::new();
        for &i in &self.primary_key {
            encode_key_part(row.get(i).unwrap_or(&Value::Null), &mut key);
        }
        Some(key)
    }

    /// PostgreSQL's name for the primary key's constraint.
    pub fn primary_key_name(&self) -> String {
        self.key_name.clone().unwrap_or_else(|| format!("{}_pkey", self.name))
    }

    /// PostgreSQL's `DETAIL` for a duplicate key: `Key (id)=(1) already exists.`
    pub fn duplicate_detail(&self, row: &[Value]) -> String {
        let mut names = Vec::new();
        let mut values = Vec::new();
        for &i in &self.primary_key {
            if let Some(column) = self.columns.get(i) {
                names.push(column.name.clone());
            }
            values.push(display(row.get(i).unwrap_or(&Value::Null)));
        }
        format!("Key ({})=({}) already exists.", names.join(", "), values.join(", "))
    }

    /// Recovery and rollback both restore the heap before rebuilding this cache.
    pub fn rebuild_keys(&mut self, tx: &Txn, cancel: Option<&AtomicBool>) -> Result<(), SqlError> {
        self.keys.clear();
        for (_, row) in self.scan(tx, cancel)? {
            crate::params::check_cancel(cancel)?;
            if row.len() != self.columns.len() || self.columns.iter().zip(&row).any(|(c, v)| {
                if v.is_null() { return c.not_null; }
                c.ty != types::type_of(v) && !matches!((c.ty, v),
                    (Type::Bool, Value::Bool(_)) | (Type::Int4, Value::Int4(_)) |
                    (Type::Int8, Value::Int8(_)) | (Type::Float8, Value::Float8(_)) |
                    (Type::Text | Type::Varchar, Value::Text(_)) | (Type::Bpchar, Value::Bpchar(_)))
            }) {
                return Err(SqlError::new("XX001", format!("invalid heap row in {}", self.name)));
            }
            self.remember(&row)?;
        }
        Ok(())
    }
}

/// A value as PostgreSQL shows it in a `DETAIL`: its text form, or `null`.
pub(crate) fn display(value: &Value) -> String {
    format_text(value).unwrap_or_else(|| String::from("null"))
}

/// Appends an encoding of `value` under which two values are equal exactly when SQL's `=` says
/// they are: `-0` equals `0`, and every NaN equals every other NaN, as in PostgreSQL.
pub(crate) fn encode_key_part(value: &Value, out: &mut Vec<u8>) {
    match value {
        Value::Null => out.push(0),
        Value::Bool(b) => {
            out.push(1);
            out.push(u8::from(*b));
        }
        Value::Int4(n) => {
            out.push(2);
            out.extend_from_slice(&(*n as i64).to_be_bytes());
        }
        Value::Int8(n) => {
            out.push(2);
            out.extend_from_slice(&n.to_be_bytes());
        }
        Value::Float8(f) => {
            out.push(3);
            let canonical = if f.is_nan() {
                f64::NAN.to_bits()
            } else if *f == 0.0 {
                0u64
            } else {
                f.to_bits()
            };
            out.extend_from_slice(&canonical.to_be_bytes());
        }
        Value::Bpchar(s) => {
            out.push(6);
            let text = s.trim_end_matches(' ');
            out.extend_from_slice(&(text.len() as u64).to_be_bytes());
            out.extend_from_slice(text.as_bytes());
        }
        Value::Text(s) => {
            out.push(4);
            out.extend_from_slice(&(s.len() as u64).to_be_bytes());
            out.extend_from_slice(s.as_bytes());
        }
        Value::Number(d) => { out.push(5); out.extend_from_slice(&d.key()); }
        Value::Temporal(t) => { out.push(7); out.extend_from_slice(&t.key()); }
        Value::Jsonb(j) => { out.push(8); out.extend_from_slice(&j.key()); }
        other => {
            out.push(9);
            let text = format_text(other).unwrap_or_default();
            out.extend_from_slice(&(text.len() as u64).to_be_bytes());
            out.extend_from_slice(text.as_bytes());
        }
    }
}
