//! Only definitions are cached. Store transactions own rows and index pairs.

use std::sync::atomic::AtomicBool;
use crate::index::{self, Index};
use crate::Engine;
use sql::Expr;
use store::{Tid, Txn};
use types::SqlError;
use types::{format_text, Type, Value};

/// A column as `CREATE TABLE` defined it.
#[derive(Debug, Clone)]
pub(crate) struct ColumnDef {
    pub domain: u32,
    pub dimensions: u16,
    pub generated: Option<Expr>,
    pub identity: Option<bool>,
    pub small: bool,
    pub name: String,
    pub ty: Type,
    /// Character count or packed numeric precision and scale, before VARHDRSZ.
    pub max_length: Option<usize>,
    pub not_null: bool,
    /// The pg_collation OID written for it, or 0 for none.
    pub collation: u32,
    /// The `DEFAULT` expression, bound again each time it's used.
    pub default: Option<Expr>,
    pub physical: crate::parameters::Physical,
}

impl ColumnDef {
    /// The type modifier PostgreSQL reports in a `RowDescription`: `n + 4` for `varchar(n)`.
    pub fn typmod(&self) -> i32 {
        crate::bind::typmod_of(self.ty, self.max_length)
    }

    /// The type as PostgreSQL's messages spell it: `character varying(3)`.
    pub fn type_display(&self) -> String {
        match self.max_length {
            Some(n) if self.ty == Type::Numeric => {
                let (p,s) = crate::bind::precision(n);
                format!("numeric({},{})",p,s)
            }
            Some(_) if self.ty.element().unwrap_or(self.ty) == Type::Interval || crate::bind::timed(self.ty.element().unwrap_or(self.ty)) =>
                crate::builtin::format_type(self.ty.oid(), Some(i64::from(self.typmod()))).unwrap_or_default(),
            Some(n) => format!("{}({})", self.ty.name(), n),
            None => String::from(self.ty.name()),
        }
    }
}

pub(crate) type Row = Vec<Value>;

#[derive(Clone)]
pub(crate) struct Table {
    /// Declared `UNLOGGED`; the data is logged all the same.
    pub unlogged: bool,
    pub generated: Vec<(usize,crate::bind::Bound)>,
    pub view: Option<crate::views::Definition>,
    pub schema: u32,
    pub owner: String,
    /// Relation or index OID and column number (zero for the relation).
    pub comments: std::collections::BTreeMap<(u32,usize),String>,
    pub rules: Vec<crate::constraints::Rule>,
    pub key_name: Option<String>,
    pub name: String,
    pub oid: u32,
    pub columns: Vec<ColumnDef>,
    /// The columns of the primary key, in key order; empty if the table has none.
    pub primary_key: Vec<usize>,
    pub indexes: Vec<Index>,
    pub part: crate::partitions::Part,
    pub settings: crate::parameters::Settings,
}

impl Table {
    pub fn key(&self) -> String { crate::namespace::key(self.schema,&self.name) }

    /// Snapshot the original TIDs before any update can move a tuple.
    pub fn scan(&self, tx: &Txn, cancel: Option<&AtomicBool>) -> Result<Vec<(Tid, Row)>, SqlError> {
        tx.scan_checked(self.oid, || crate::params::check_cancel(cancel))
    }

    pub fn insert(&self, tx: &mut Txn, db: &Engine, row: &index::Keyed, visible:&super::Visibility) -> Result<Tid, SqlError> {
        let tid = tx.insert(self.oid, row.row)?;
        self.edit_indexes(tx, tid, row, true, db,visible)?;
        db.counters.inserted(self.oid);
        Ok(tid)
    }

    pub fn update(&self, tx: &mut Txn, db: &Engine, tid: Tid, old: &index::Keyed, row: &index::Keyed, visible:&super::Visibility) -> Result<Tid, SqlError> {
        self.edit_indexes(tx, tid, old, false, db,visible)?;
        let new_tid = tx.update(self.oid, tid, row.row)?;
        self.edit_indexes(tx, new_tid, row, true, db,visible)?;
        let same_page = tid.0 == new_tid.0;
        let keys_kept = self.indexes.iter().all(|x| x.keys.iter().chain(&x.extra.include)
            .all(|&k| k != crate::index::EXPR && old.row.get(k) == row.row.get(k)));
        db.counters.updated(self.oid, same_page && keys_kept, same_page);
        Ok(new_tid)
    }

    /// Adding or dropping a column preserves surviving keys but may move a tuple.
    pub fn rewrite(&self, tx: &mut Txn, db: &Engine, tid: Tid, row: &index::Keyed) -> Result<(), SqlError> {
        let new_tid = tx.update(self.oid, tid, row.row)?;
        if new_tid != tid {
            self.edit_indexes(tx, tid, row, false, db,&super::Visibility::default())?;
            self.edit_indexes(tx, new_tid, row, true, db,&super::Visibility::default())?;
        }
        Ok(())
    }

    pub fn delete(&self, tx: &mut Txn, db: &Engine, tid: Tid, row: &index::Keyed) -> Result<(), SqlError> {
        self.edit_indexes(tx, tid, row, false, db,&super::Visibility::default())?;
        tx.delete(self.oid, tid)?;
        db.counters.deleted(self.oid);
        Ok(())
    }

    pub fn column_index(&self, name: &str) -> Option<usize> {
        self.columns.iter().position(|c| c.name == name)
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
        Value::Citext(s) => {
            out.push(4);
            out.extend_from_slice(&(s.len() as u64).to_be_bytes());
            out.extend(s.bytes().map(|b| b.to_ascii_lowercase()));
        }
        Value::Text(s) => {
            out.push(4);
            out.extend_from_slice(&(s.len() as u64).to_be_bytes());
            out.extend_from_slice(s.as_bytes());
        }
        Value::Number(d) => { out.push(5); out.extend_from_slice(&d.key()); }
        Value::Temporal(t) => { out.push(7); out.extend_from_slice(&t.key()); }
        Value::Jsonb(j) => { out.push(8); out.extend_from_slice(&j.key()); }
        Value::Bit(b) | Value::Varbit(b) => {
            out.push(16);
            out.extend_from_slice(&(b.len() as u64).to_be_bytes());
            out.extend_from_slice(b.bytes());
        }
        Value::Hstore(h) => {
            let bytes = h.send();
            out.push(17);
            out.extend_from_slice(&(bytes.len() as u64).to_be_bytes());
            out.extend_from_slice(&bytes);
        }
        Value::Ltree(p) => {
            out.push(18);
            out.extend_from_slice(&(p.as_str().len() as u64).to_be_bytes());
            out.extend_from_slice(p.as_str().as_bytes());
        }
        Value::Xid(x) => { out.push(14); out.extend_from_slice(&x.to_be_bytes()); }
        Value::Tid(block,line) => { out.push(15); out.extend_from_slice(&block.to_be_bytes()); out.extend_from_slice(&line.to_be_bytes()); }
        Value::Int2(n) => encode_key_part(&Value::Int4(*n as i32),out),
        Value::Float4(f) => encode_key_part(&Value::Float8(*f as f64),out),
        Value::Range(t,v) => { out.push(10); out.extend_from_slice(&v.key(t.multi())); }
        Value::Array(_,v) => {
            out.push(11);
            out.extend_from_slice(&v.key(|x| {
                let mut key = Vec::new();
                encode_key_part(x,&mut key);
                key
            }));
        }
        other => {
            out.push(9);
            let text = format_text(other).unwrap_or_default();
            out.extend_from_slice(&(text.len() as u64).to_be_bytes());
            out.extend_from_slice(text.as_bytes());
        }
    }
}
