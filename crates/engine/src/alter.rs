//! ALTER rewrites affected tuples and their definition under one store mark.
//! Preserve the heap OID so column origins stay stable across schema changes.

use super::*;
use sql::Alter;
use plpgsql::Spi;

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
        self.writable(name).map_err(|mut e| { e.position = None; e })
    }

    pub(super) fn truncate(&mut self, names: &[QualifiedName], restart: bool, cascade: bool) -> Result<QueryResult, SqlError> {
        let expanded = self.truncate_tables(names,cascade)?;
        let result = QueryResult::command(String::from("TRUNCATE TABLE"));
        for child in expanded.iter().skip(names.len()) {
            self.notice("NOTICE",SqlError::new("00000",
                format!("truncate cascades to table \"{}\"",child.name)));
        }
        let names = &expanded;
        let mut events = Vec::new();
        for name in names {
            let t=self.ddl_table(name)?;
            // As in PostgreSQL, TRUNCATE never applies to views: routing it
            // through a view would fire the base table's TRUNCATE triggers.
            if t.kind() != "table" {
                return Err(SqlError::new("42809",format!("\"{}\" is not a table",t.name)));
            }
            self.require(t.oid,"table",&t.name,"truncate")?;
        }
        // BEFORE triggers can have nontransactional effects (e.g. nextval).
        // Validate the entire cascade before starting any trigger queue.
        for name in names {
            events.push(self.events(name, "TRUNCATE", &[])?);
        }
        for name in names {
            let key = self.ddl_table(name)?.key();
            let cancel = self.cancel.clone();
            let (table, tx, settings) = self.writer(&key)?;
            for (tid, row) in table.scan(tx, cancel.as_deref())? {
                params::check_cancel(cancel.as_deref())?;
                table.delete(tx, settings, tid, &row)?;
            }
        }
        if restart {
            for name in names {
                for seq in self.owned_sequences(&self.ddl_table(name)?.key(),None) { self.restart(&seq,None)?; }
            }
        }
        for e in &mut events { e.fire(self)?; }
        Ok(result)
    }

    pub(super) fn alter(&mut self, name: &QualifiedName, action: &Alter) -> Result<QueryResult, SqlError> {
        let mut table = self.ddl_table(name)?.clone();
        self.require_owner(table.oid,"table",&table.name)?;
        if let Alter::Rename(old,_) | Alter::Drop(old,_) = action {
            if self.sec().policies.values().any(|p|p.table==table.oid) {
                return Err(SqlError::new("2BP01","cannot change column while policies depend on table".to_string()));
            }
            if let Some(mut a)=self.sec().acls.get(&table.oid).cloned() {
                if let Alter::Rename(_,new)=action {
                    for g in &mut a.items { if g.column==old.name { g.column=new.name.clone(); } }
                } else { a.items.retain(|g|g.column!=old.name); }
                self.put_acl(a)?;
            }
        }
        let old_key = table.key();
        let mut result = QueryResult::command("ALTER TABLE".to_string());
        match action {
            Alter::SetSchema(dest) => {
                let id = self.required_schema(dest)?;
                namespace::allow(id)?;
                if (table.schema == temporary::TEMP) != (id == temporary::TEMP) {
                    return Err(SqlError::new("0A000","cannot move objects into or out of temporary schemas".to_string()));
                }
                self.require(id,"schema",dest,"create")?;
                if table.schema != id {
                    for n in std::iter::once(&table.name).chain(table.indexes.iter().map(|x| &x.spec.name)) {
                        if self.relation_exists(id,n) {
                            return Err(SqlError::new("42P07",format!("relation \"{}\" already exists in schema \"{}\"",n,dest)));
                        }
                    }
                    table.schema = id;
                    let new_key = table.key();
                    for mut seq in self.owned_sequences(&old_key,None) {
                        if self.relation_exists(id,&seq.name) {
                            return Err(SqlError::new("42P07",format!("relation \"{}\" already exists in schema \"{}\"",seq.name,dest)));
                        }
                        self.objects.sequences.remove(&seq.key());
                        seq.schema = id;
                        if let Some((owner,_)) = &mut seq.owner { *owner = new_key.clone(); }
                        seq.save(self)?;
                    }
                    // Both self references and incoming references follow the move.
                    for (child,rule,_) in self.incoming(&old_key) {
                        let t = if child == old_key { &mut table }
                            else { self.tables.get_mut(&child).ok_or_else(no_transaction)? };
                        for r in &mut t.rules {
                            if r.name == rule {
                                if let constraints::Test::Foreign(f) = &mut r.test { f.parent = new_key.clone(); }
                            }
                        }
                        if child != old_key { t.save(self.batch.get_mut().as_mut().ok_or_else(no_transaction)?)?; }
                    }
                }
            }
            Alter::Default(id,expr) => {
                let i = table.required_column(&id.name)?;
                let c = table.columns.get_mut(i).ok_or_else(no_transaction)?;
                if c.identity.is_some() { return Err(sequence::identity_error(c,false)); }
                c.default = expr.clone();
                self.resolve_default(c)?;
                validate_default(c)?;
            }
            Alter::Identity(id,change) => {
                if matches!(change,sql::IdentityChange::Drop(true)) {
                    let i = table.required_column(&id.name)?;
                    if table.columns.get(i).ok_or_else(no_transaction)?.identity.is_none() {
                        result = result.with_notice("NOTICE",SqlError::new("00000",format!(
                            "column \"{}\" of relation \"{}\" is not an identity column, skipping",id.name,table.name)));
                    }
                }
                self.identity(&mut table,id,change)?;
            }
            Alter::NotNull(id,set) => {
                let i = table.required_column(&id.name)?;
                let c = table.columns.get(i).ok_or_else(no_transaction)?;
                if !set && (table.primary_key.contains(&i) || c.identity.is_some()) {
                    let why = if c.identity.is_some() { "an identity column" } else { "in a primary key" };
                    return Err(SqlError::new("42P16",format!("column \"{}\" of relation \"{}\" is {}",id.name,table.name,why)));
                }
                if *set && table.scan(&self.tx()?,self.cancel.as_deref())?.iter().any(|(_,row)| row.get(i).map_or(true,Value::is_null)) {
                    return Err(table.contains_null(&id.name));
                }
                table.columns.get_mut(i).ok_or_else(no_transaction)?.not_null = *set;
            }
            Alter::Constraint(rule,invalid) => self.add_rule(&mut table,rule,*invalid)?,
            Alter::Validate(id) => self.validate_rule(&mut table,&id.name)?,
            Alter::PrimaryKey { name, columns, position } => {
                table.add_key(name.clone(), columns, *position)?;
                self.primary(&mut table)?;
            }
            Alter::Unique { name, columns } => self.unique(&mut table, name.clone(), columns)?,
            Alter::DropConstraint(id) => {
                if let Some(i) = table.rules.iter().position(|r| r.name == id.name) {
                    table.rules.remove(i);
                } else {
                    self.guard_index(table.schema,&id.name)?;
                    table.drop_constraint(self.batch.get_mut().as_mut().ok_or_else(no_transaction)?, &id.name)?;
                }
            }
            Alter::Add(c) => {
                table.check_new_name(&c.name.name)?;
                if table.columns.len() >= MAX_COLUMNS {
                    return Err(SqlError::new(codes::TOO_MANY_COLUMNS, format!("tables can have at most {} columns", MAX_COLUMNS)));
                }
                let column = self.make_column(table.schema,&table.name,c)?;
                validate_default(&column)?;
                let default = self.column_default(&column)?;
                table.columns.push(column);
                let rows = table.scan(&self.tx()?, self.cancel.as_deref())?;
                for (tid, mut row) in rows {
                    self.check_cancel()?;
                    let value = eval(&Execution::new(self), &default, &[], &[])?;
                    if value.is_null() && c.not_null { return Err(table.contains_null(&c.name.name)); }
                    row.push(value);
                    let row = check_row(&table, row,&self.visibility(&table,&[]))?;
                    table.rewrite(self.batch.get_mut().as_mut().ok_or_else(no_transaction)?, &self.settings, tid, &row)?;
                }
                if c.primary_key {
                    table.add_key(c.key_name.clone(), &[c.name.clone()], c.name.position)?;
                    self.primary(&mut table)?;
                }
                if c.unique { self.unique(&mut table, c.unique_name.clone(), &[c.name.clone()])?; }
                for rule in &c.constraints { self.add_rule(&mut table,rule,false)?; }
            }
            Alter::Rename(old, new) => {
                let i = table.column_index(&old.name).ok_or_else(|| SqlError::new(codes::UNDEFINED_COLUMN,
                    format!("column \"{}\" does not exist", old.name)))?;
                table.check_new_name(&new.name)?;
                self.guard_column(&table,&old.name)?;
                for mut seq in self.owned_sequences(&old_key,Some(&old.name)) {
                    seq.owner = Some((old_key.clone(),new.name.clone()));
                    seq.save(self)?;
                }
                if let Some(c) = table.columns.get_mut(i) { c.name = new.name.clone(); }
            }
            Alter::RenameRelation(new) => {
                if self.relation_exists(table.schema,&new.name) {
                    return Err(SqlError::new("42P07",format!("relation \"{}\" already exists",new.name)));
                }
                table.name = new.name.clone();
            }
            Alter::Drop(old,cascade) => {
                self.dependents(&table,Some(&old.name),*cascade,&mut result)?;
                let index = table.required_column(&old.name)?;
                self.guard_column(&table,&old.name)?;
                self.drop_owned_sequences(&old_key,Some(&old.name))?;
                for mut x in std::mem::take(&mut table.indexes) {
                    if x.keys.contains(&index) {
                        table.comments.remove(&(x.oid,0));
                        self.batch.get_mut().as_mut().ok_or_else(no_transaction)?.drop_relation(x.oid)?;
                    } else {
                        for i in &mut x.keys { if *i > index { *i -= 1; } }
                        table.indexes.push(x);
                    }
                }
                if table.primary_key.contains(&index) {
                    table.primary_key.clear();
                    table.key_name = None;
                } else {
                    for i in &mut table.primary_key {
                        if *i > index { *i -= 1; }
                    }
                }
                for ((oid,num),v) in std::mem::take(&mut table.comments) {
                    if oid != table.oid || num <= index { table.comments.insert((oid,num),v); }
                    else if num > index.saturating_add(1) { table.comments.insert((oid,num.saturating_sub(1)),v); }
                }
                if index < table.columns.len() { table.columns.remove(index); }
                let rows = table.scan(&self.tx()?, self.cancel.as_deref())?;
                for (tid, mut row) in rows {
                    self.check_cancel()?;
                    if index < row.len() { row.remove(index); }
                    table.rewrite(self.batch.get_mut().as_mut().ok_or_else(no_transaction)?, &self.settings, tid, &row)?;
                }
            }
        }
        table.save(self.batch.get_mut().as_mut().ok_or_else(no_transaction)?)?;
        self.tables.remove(&old_key);
        self.tables.insert(table.key(), table);
        Ok(result)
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

    pub(super) fn required_column(&self, name: &str) -> Result<usize, SqlError> {
        self.column_index(name).ok_or_else(|| SqlError::new(codes::UNDEFINED_COLUMN,
            format!("column \"{}\" of relation \"{}\" does not exist", name, self.name)))
    }

    pub fn contains_null(&self, name: &str) -> SqlError {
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
        Ok(())
    }
}
