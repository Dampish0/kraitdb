//! Schema changes for the in-memory catalog. Validate a replacement before
//! publishing it, then retain the previous table in the batch undo log.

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

    pub(super) fn truncate(&mut self, names: &[QualifiedName], undo: &mut Vec<Undo>) -> Result<QueryResult, SqlError> {
        for name in names {
            self.ddl_table(name)?;
            if let Some(t) = self.tables.get_mut(&name.name) {
                let keys = std::mem::take(&mut t.keys);
                let rows = t.replace(Vec::new());
                undo.push(Undo::Replaced { table: t.name.clone(), rows, keys });
            }
        }
        Ok(QueryResult::command(String::from("TRUNCATE TABLE")))
    }

    pub(super) fn alter(&mut self, name: &QualifiedName, action: &Alter, undo: &mut Vec<Undo>) -> Result<QueryResult, SqlError> {
        let mut table = self.ddl_table(name)?.clone();
        match action {
            Alter::PrimaryKey { name, columns, position } => table.add_key(name.clone(), columns, *position)?,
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
                let mut rows = Vec::new();
                for old in table.scan() {
                    let mut row = old.clone();
                    let value = eval(&Execution::new(self), &default, &[], &[])?;
                    if value.is_null() && c.not_null { return Err(table.contains_null(&c.name.name)); }
                    row.push(value);
                    rows.push(check_row(&table, row)?);
                }
                table.replace(rows);
                if c.primary_key { table.add_key(None, &[c.name.clone()], c.name.position)?; }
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
                let mut rows = table.replace(Vec::new());
                for row in &mut rows {
                    if index < row.len() { row.remove(index); }
                }
                table.replace(rows);
                table.rebuild_keys();
            }
        }
        if let Some(old) = self.tables.insert(name.name.clone(), table) {
            undo.push(Undo::Dropped(old));
        }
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

    fn add_key(&mut self, name: Option<String>, columns: &[sql::Ident], at: usize) -> Result<(), SqlError> {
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
        for row in self.scan() {
            for (&i, col) in self.primary_key.iter().zip(columns.iter()) {
                if row.get(i).map_or(true, Value::is_null) { return Err(self.contains_null(&col.name)); }
            }
            if let Some(key) = self.key_of(row) {
                if !keys.insert(key) {
                    return Err(SqlError::new(codes::UNIQUE_VIOLATION,
                        format!("could not create unique index \"{}\"", self.primary_key_name()))
                        .with_detail(self.duplicate_detail(row).replace("already exists.", "is duplicated.")));
                }
            }
        }
        self.keys = keys;
        Ok(())
    }
}
