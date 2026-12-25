//! What an error may show: only values in columns that the caller can read or is writing.

use super::*;

/// Only caller-visible columns may appear in an error. For a failing
/// row PostgreSQL also includes columns targeted by this write. A unique
/// key, in contrast, must be readable in its entirety.
#[derive(Default,Clone)]
pub(crate) struct Visibility {
    /// The table's schema, for the errors that name it.
    pub(crate) schema: String,
    pub(crate) all: bool,
    pub(crate) readable: BTreeSet<usize>,
    pub(crate) written: BTreeSet<usize>,
}

impl Engine {
    pub(crate) fn visibility(&self,t:&Table,written:&[String]) -> Visibility {
        let mut v=Visibility { schema: self.space_name(t.schema).to_string(), ..Visibility::default() };
        if self.protected(t) { return v; }
        v.all=self.allowed(self.uid(),t.oid,"table","select","",false);
        if !v.all {
            for (i,c) in t.columns.iter().enumerate() {
                if self.allowed(self.uid(),t.oid,"table","select",&c.name,false) { v.readable.insert(i); }
                if written.contains(&c.name) { v.written.insert(i); }
            }
        }
        v
    }
}

impl Visibility {
    pub(crate) fn key(&self,keys:&[usize]) -> bool {
        self.all || keys.iter().all(|i|self.readable.contains(i))
    }

    pub(crate) fn failure(&self,error:SqlError,t:&Table,row:&[Value]) -> SqlError {
        let mut names=Vec::new();
        let mut values=Vec::new();
        for (i,(c,v)) in t.columns.iter().zip(row).enumerate() {
            if self.all || self.readable.contains(&i) || self.written.contains(&i) {
                names.push(c.name.clone());
                values.push(display(v));
            }
        }
        if values.is_empty() { return error; }
        let prefix=if self.all { String::new() } else { format!("({}) = ",names.join(", ")) };
        error.with_detail(format!("Failing row contains {}({}).",prefix,values.join(", ")))
    }
}

/// Applies a column's length limit and the table's `NOT NULL` constraints to a new row.
pub(crate) fn check_row(table: &Table, mut row: Row, visible:&Visibility) -> Result<Row, SqlError> {
    for (column, value) in table.columns.iter().zip(&mut row) {
        apply_modifier(value, column.max_length)?;
        if column.small && matches!(value, Value::Int4(n) if i16::try_from(*n).is_err()) {
            return Err(SqlError::new("22003","smallint out of range".to_string()));
        }
    }
    for (i, column) in table.columns.iter().enumerate() {
        if column.not_null && row.get(i).map_or(true, |v| v.is_null()) {
            return Err(visible.failure(SqlError::new(
                codes::NOT_NULL_VIOLATION,
                format!(
                    "null value in column \"{}\" of relation \"{}\" violates not-null constraint",
                    column.name, table.name
                ),
            ).with_column(&visible.schema,&table.name,&column.name),table,&row));
        }
    }
    Ok(row)
}
