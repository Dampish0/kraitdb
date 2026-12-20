//! ALTER rewrites affected tuples and their definition under one store mark.
//! Preserve the heap OID so column origins stay stable across schema changes.

use super::*;
use sql::Alter;

pub(super) fn validate_default(column: &ColumnDef) -> Result<(), SqlError> {
    if let Some(e) = &column.default {
        let mut binder = default_binder();
        let b = binder.bind(e)?;
        let (from, pos) = (b.ty, b.pos);
        if binder.try_coerce(b, column.ty, column.max_length, Coercion::Assignment, pos)?.is_none() {
            return Err(SqlError::at(
                codes::DATATYPE_MISMATCH,
                format!(
                    "column \"{}\" is of type {} but default expression is of type {}",
                    column.name,
                    column.ty.name(),
                    from.name()
                ),
                pos,
            ));
        }
    }
    Ok(())
}

impl Engine {
    /// Utility statements report missing relations without a query cursor.
    pub(super) fn ddl_table(&self, name: &QualifiedName) -> Result<&Table, SqlError> {
        self.lookup(name).map_err(|mut e| { e.position = None; e })
    }

    pub(super) fn truncate(&mut self, names: &[QualifiedName]) -> Result<QueryResult, SqlError> {
        for name in names {
            self.ddl_table(name)?;
            let cancel = self.cancel.clone();
            let (table, tx) = self.writer(&name.name)?;
            for (tid, row) in table.scan(tx, cancel.as_deref())? {
                params::check_cancel(cancel.as_deref())?;
                table.delete(tx, tid, &row)?;
            }
        }
        Ok(QueryResult::command(String::from("TRUNCATE TABLE")))
    }

    pub(super) fn alter(&mut self, name: &QualifiedName, action: &Alter) -> Result<QueryResult, SqlError> {
        let mut table = self.ddl_table(name)?.clone();
        match action {
            Alter::PrimaryKey { name, columns, position } => table.add_key(self, name.clone(), columns, *position)?,
            Alter::Add(c) => {
                table.check_new_name(&c.name.name)?;
                if table.columns.len() >= MAX_COLUMNS {
                    return Err(SqlError::new(codes::TOO_MANY_COLUMNS, format!("tables can have at most {} columns", MAX_COLUMNS)));
                }
                let (ty, max_length) = resolve_type(&c.type_name)?;
                let column = ColumnDef {
                    name: c.name.name.clone(), ty, max_length, not_null: c.not_null, default: c.default.clone(),
                };
                validate_default(&column)?;
                let default = bind_default(&column)?;
                table.columns.push(column);
                for (tid, mut row) in table.scan(self.tx()?, self.cancel.as_deref())? {
                    self.check_cancel()?;
                    let value = eval(&Execution::new(self), &default, &[], &[])?;
                    if value.is_null() && c.not_null { return Err(table.contains_null(&c.name.name)); }
                    row.push(value);
                    let row = check_row(&table, row)?;
                    table.rewrite(self.batch.as_mut().ok_or_else(no_transaction)?, tid, &row)?;
                }
                if c.primary_key { table.add_key(self, None, &[c.name.clone()], c.name.position)?; }
            }
            Alter::Rename(old, new) => {
                let i = table.column_index(&old.name).ok_or_else(|| SqlError::new(codes::UNDEFINED_COLUMN,
                    format!("column \"{}\" does not exist", old.name)))?;
                table.check_new_name(&new.name)?;
                if let Some(c) = table.columns.get_mut(i) { c.name = new.name.clone(); }
            }
            Alter::Drop(old) => {
                let index = table.required_column(&old.name)?;
                if table.primary_key.contains(&index) {
                    table.primary_key.clear();
                    table.key_name = None;
                } else {
                    for i in &mut table.primary_key {
                        if *i > index { *i -= 1; }
                    }
                }
                if index < table.columns.len() { table.columns.remove(index); }
                for (tid, mut row) in table.scan(self.tx()?, self.cancel.as_deref())? {
                    self.check_cancel()?;
                    if index < row.len() { row.remove(index); }
                    table.rewrite(self.batch.as_mut().ok_or_else(no_transaction)?, tid, &row)?;
                }
                if table.primary_key.is_empty() { table.keys.clear(); }
            }
        }
        table.save(self.batch.as_mut().ok_or_else(no_transaction)?)?;
        self.tables.insert(name.name.clone(), table);
        Ok(QueryResult::command(String::from("ALTER TABLE")))
    }
}

impl Table {
    fn check_new_name(&self, name: &str) -> Result<(), SqlError> {
        if self.column_index(name).is_some() {
            return Err(SqlError::new(codes::DUPLICATE_COLUMN,
                format!("column \"{}\" of relation \"{}\" already exists", name, self.name)));
        }
        Ok(())
    }

    fn required_column(&self, name: &str) -> Result<usize, SqlError> {
        self.column_index(name).ok_or_else(|| SqlError::new(codes::UNDEFINED_COLUMN,
            format!("column \"{}\" of relation \"{}\" does not exist", name, self.name)))
    }

    fn contains_null(&self, name: &str) -> SqlError {
        SqlError::new(codes::NOT_NULL_VIOLATION, format!("column \"{}\" of relation \"{}\" contains null values", name, self.name))
    }

    fn add_key(&mut self, engine: &Engine, name: Option<String>, columns: &[sql::Ident], at: usize) -> Result<(), SqlError> {
        if !self.primary_key.is_empty() {
            return Err(SqlError::new(codes::INVALID_TABLE_DEFINITION,
                format!("multiple primary keys for table \"{}\" are not allowed", self.name)));
        }
        self.key_name = name;
        for c in columns {
            let i = self.required_column(&c.name)?;
            if self.primary_key.contains(&i) {
                return Err(SqlError::at(codes::DUPLICATE_COLUMN,
                    format!("column \"{}\" appears twice in primary key constraint", c.name), at));
            }
            self.primary_key.push(i);
            if let Some(col) = self.columns.get_mut(i) { col.not_null = true; }
        }
        let mut keys = BTreeSet::new();
        for (_, row) in self.scan(engine.tx()?, engine.cancel.as_deref())? {
            engine.check_cancel()?;
            for (&i, col) in self.primary_key.iter().zip(columns.iter()) {
                if row.get(i).map_or(true, Value::is_null) { return Err(self.contains_null(&col.name)); }
            }
            if let Some(key) = self.key_of(&row) {
                if !keys.insert(key) {
                    return Err(SqlError::new(codes::UNIQUE_VIOLATION,
                        format!("could not create unique index \"{}\"", self.primary_key_name()))
                        .with_detail(self.duplicate_detail(&row).replace("already exists.", "is duplicated.")));
                }
            }
        }
        self.keys = keys;
        Ok(())
    }
}
