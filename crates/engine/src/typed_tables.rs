//! Typed tables: `CREATE TABLE t OF type`, `ALTER TABLE t OF type` and `NOT OF`, and what
//! `ALTER TYPE` and `DROP TYPE` do to them.
//!
//! A table's type is a catalog record of its own, so that a table's record doesn't change.

use super::*;
use crate::system::quote;
use sql::{Alter, CreateTable, QualifiedName, Statement, TypeAction};

pub(super) const TAG: u8 = 191;
const VERSION: u8 = 1;

type Res<T> = Result<T, SqlError>;

pub(super) fn load(objects: &mut functions_user::Catalog, record: u32, bytes: &[u8]) -> Res<bool> {
    let [TAG, rest @ ..] = bytes else { return Ok(false); };
    let invalid = || SqlError::new("XX001", "invalid typed table catalog entry".to_string());
    let [VERSION, a, b, c, d, e, f, g, h] = rest else { return Err(invalid()); };
    objects.typed.insert(u32::from_le_bytes([*a, *b, *c, *d]), (record, u32::from_le_bytes([*e, *f, *g, *h])));
    Ok(true)
}

fn refused(message: String) -> SqlError {
    SqlError::new("42809", message)
}

impl Engine {
    /// The type of a typed table, or 0.
    pub(super) fn type_of_table(&self, table: u32) -> u32 {
        self.objects.typed.get(&table).map_or(0, |t| t.1)
    }

    /// The typed tables of these types, with their type, oldest first.
    pub(super) fn tables_of_types(&self, types: &[u32]) -> Vec<(u32, u32)> {
        self.objects.typed.iter().filter(|(_, t)| types.contains(&t.1)).map(|(&table, t)| (table, t.1)).collect()
    }

    /// List the typed tables that go with their types, and what goes with those tables.
    pub(super) fn report_typed(&self, typed: &[(u32, u32)], found: &mut views::Cascade) {
        for &(table, of) in typed {
            let shown = format!("table {}", self.reg_name(2205, table));
            found.add(shown.clone(), &format!("type {}", self.reg_name(2206, of)));
            for (_, label, on) in self.view_dependents(table, shown.clone(), None) { found.add(label, &on); }
            let Some(t) = self.tables.values().find(|t| t.oid == table) else { continue; };
            for child in self.heirs(t).into_iter().filter(|c| c.part.parent.is_none()) {
                found.add(format!("table {}", self.reg_name(2205, child.oid)), &shown);
            }
        }
    }

    /// Drop the tables, as `tables_of_types` gives them, of types that are going.
    pub(super) fn drop_tables_of_types(&mut self, typed: &[(u32, u32)]) -> Res<()> {
        for &(table, _) in typed {
            let Some(t) = self.tables.values().find(|t| t.oid == table) else { continue; };
            let n = QualifiedName { name: t.name.clone(), schema: Some(self.space_name(t.schema).to_string()),
                position: 0 };
            self.drop_relations(&sql::DropTable { names: vec![n], if_exists: false, cascade: true }, "table")?;
        }
        Ok(())
    }

    fn record_typed(&mut self, table: u32, of: u32) -> Res<()> {
        let tx = self.batch.get_mut().as_mut().ok_or_else(no_transaction)?;
        let record = tx.catalog_oid()?;
        let mut bytes = vec![TAG, VERSION];
        bytes.extend_from_slice(&table.to_le_bytes());
        bytes.extend_from_slice(&of.to_le_bytes());
        tx.catalog_put(record, &bytes)?;
        self.objects.typed.insert(table, (record, of));
        self.invalidate();
        Ok(())
    }

    /// Removes the record of a table that is dropped or no longer typed.
    pub(super) fn forget_typed(&mut self, table: u32) -> Res<()> {
        let Some((record, _)) = self.objects.typed.remove(&table) else { return Ok(()); };
        self.batch.get_mut().as_mut().ok_or_else(no_transaction)?.catalog_delete(record)
    }

    /// The stand-alone composite type that a typed table is made from, and its columns.
    fn typed_source(&self, name: &QualifiedName) -> Res<(u32, Vec<ColumnDef>)> {
        let shown = namespace::display_name(name);
        if let Some((oid, found)) = self.named(&shown) {
            let named::Data::Composite(fields) = &found.kind else {
                return Err(refused(format!("type {shown} is not a composite type")));
            };
            let columns = fields.iter().enumerate().map(|(n, (name, ty))| ColumnDef {
                name: name.clone(), ty: *ty, dimensions: u16::from(ty.element().is_some()), generated: None,
                identity: None, small: false, domain: found.domains.get(n).copied().unwrap_or(0),
                max_length: found.modifiers.get(n).copied().flatten(),
                not_null: false, default: None, collation: 0, physical: Default::default(),
            }).collect();
            return Ok((oid, columns));
        }
        let table = self.tables.contains_key(&namespace::key(self.resolve_schema(name), &name.name));
        let written = sql::TypeName { dimensions: 0, name: name.name.clone(), modifiers: Vec::new(), position: 0 };
        let builtin = self.definition_type(&written).ok().map(|t| t.0);
        if table || builtin.is_some() {
            let shown = builtin.filter(|_| !table).map_or(shown, |t| self.type_name(t));
            return Err(refused(format!("type {shown} is not a composite type")));
        }
        Err(SqlError::new("42704", format!("type \"{shown}\" does not exist")))
    }

    pub(super) fn create_typed(&mut self, s: &CreateTable, of: &QualifiedName, schema: u32,
        settings: parameters::Settings) -> Res<QueryResult> {
        let (type_oid, mut columns) = self.typed_source(of)?;
        let name = s.name.name.clone();
        let mut primary_key = Vec::new();
        for (n, c) in s.columns.iter().enumerate() {
            let at = columns.iter().position(|x| x.name == c.name.name).ok_or_else(||
                SqlError::new("42703", format!("column \"{}\" does not exist", c.name.name)))?;
            if s.columns.iter().take(n).any(|o| o.name.name == c.name.name) {
                return Err(SqlError::new("42701", format!("column \"{}\" specified more than once", c.name.name)));
            }
            if c.identity.is_some() || c.collation.is_some() {
                return Err(SqlError::new("0A000",
                    "identity and collation options are not supported on typed tables".to_string()));
            }
            let col = columns.get_mut(at).ok_or_else(no_transaction)?;
            col.not_null |= c.not_null || c.primary_key;
            col.generated = c.generated.clone();
            if let Some(e) = &c.default {
                col.default = Some(e.clone());
                self.resolve_default(col)?;
                self.check_default(col)?;
            }
            if c.primary_key { primary_key.push(at); }
        }
        for ident in s.primary_key.iter().flatten() {
            let at = columns.iter().position(|x| x.name == ident.name).ok_or_else(|| SqlError::at("42703",
                format!("column \"{}\" named in key does not exist", ident.name), ident.position))?;
            if primary_key.contains(&at) {
                return Err(SqlError::at("42701",
                    format!("column \"{}\" appears twice in primary key constraint", ident.name), ident.position));
            }
            primary_key.push(at);
        }
        for &at in &primary_key {
            if let Some(c) = columns.get_mut(at) { c.not_null = true; }
        }
        if self.relation_exists(schema, &name) {
            return Err(SqlError::new("42P07", format!("relation \"{name}\" already exists")));
        }
        let tx = self.batch.get_mut().as_mut().ok_or_else(no_transaction)?;
        let oid = if schema == temporary::TEMP { tx.temp.create()? } else { tx.create_relation()? };
        let key_name = s.key_name.clone().or_else(|| s.columns.iter().find_map(|c| c.key_name.clone()));
        let mut table = Table { unlogged: s.unlogged, generated: Vec::new(), rules: Vec::new(), view: None, schema,
            owner: self.sec().name(self.uid()).to_string(), comments: Default::default(), key_name, name, oid, columns,
            primary_key, indexes: Vec::new(), part: Default::default(), settings };
        self.settle_generated(&mut table)?;
        table.bind_generated()?;
        if let Some(by) = &s.partition { table.part.key = Some(self.bind_key(&table, by)?); }
        if !table.primary_key.is_empty() {
            let mode = s.primary_mode.or_else(|| s.columns.iter().find_map(|c| c.primary_mode));
            self.primary(&mut table, mode, &s.primary_include)?;
        }
        let result = self.finish_table(table, s, &[])?;
        self.record_typed(oid, type_oid)?;
        Ok(result)
    }

    /// What a typed table refuses, as it takes its columns from its type.
    pub(super) fn typed_guard(&self, name: &QualifiedName, action: &Alter) -> Res<()> {
        let mut pending = vec![action];
        while let Some(action) = pending.pop() {
            let message = match action {
                Alter::Multiple(all) => { pending.extend(all.iter()); continue; }
                Alter::Only(one) => { pending.push(one); continue; }
                Alter::Add(_) | Alter::AddMissing(_) => "cannot add column to typed table",
                Alter::Drop(..) | Alter::DropExisting(..) => "cannot drop column from typed table",
                Alter::ColumnType(..) => "cannot alter column type of typed table",
                Alter::Rename(..) => "cannot rename column of typed table",
                Alter::Inherit(_) | Alter::NoInherit(_) => "cannot change inheritance of typed table",
                _ => continue,
            };
            let key = namespace::key(self.resolve_schema(name), &name.name);
            if self.tables.get(&key).is_some_and(|t| self.type_of_table(t.oid) != 0) {
                return Err(refused(message.to_string()));
            }
        }
        Ok(())
    }

    /// `ALTER TABLE .. OF type` and `NOT OF`.
    pub(super) fn alter_of(&mut self, name: &QualifiedName, of: Option<&QualifiedName>) -> Res<QueryResult> {
        let table = self.ddl_table(name)?.clone();
        self.require_owner(table.oid, "table", &table.name)?;
        if table.kind() != "table" {
            return Err(refused(format!("\"{}\" is not a table", table.name)));
        }
        let done = QueryResult::command("ALTER TABLE".to_string());
        let Some(of) = of else {
            if self.type_of_table(table.oid) == 0 {
                return Err(refused(format!("\"{}\" is not a typed table", table.name)));
            }
            self.forget_typed(table.oid)?;
            self.invalidate();
            return Ok(done);
        };
        let (type_oid, columns) = self.typed_source(of)?;
        if table.part.parent.is_some() || self.above(&table).into_iter().next().is_some() {
            return Err(refused("typed tables cannot inherit".to_string()));
        }
        let wrong = |message: String| SqlError::new("42804", message);
        let mut have = table.columns.iter();
        for wanted in &columns {
            let Some(c) = have.next() else { return Err(wrong(format!("table is missing column \"{}\"", wanted.name))); };
            if c.name != wanted.name {
                return Err(wrong(format!("table has column \"{}\" where type requires \"{}\"", c.name, wanted.name)));
            }
            if c.ty != wanted.ty || c.domain != wanted.domain || c.max_length != wanted.max_length {
                return Err(wrong(format!("table \"{}\" has different type for column \"{}\"", table.name, c.name)));
            }
        }
        if let Some(extra) = have.next() {
            return Err(wrong(format!("table has extra column \"{}\"", extra.name)));
        }
        self.forget_typed(table.oid)?;
        self.record_typed(table.oid, type_oid)?;
        Ok(done)
    }

    /// Change the typed tables of a composite type as `action` changes the type, which each
    /// action of the statement has to ask for with CASCADE.
    pub(super) fn alter_typed_tables(&mut self, type_oid: u32, type_name: &str, action: &TypeAction) -> Res<()> {
        let tables = self.tables_of_types(&[type_oid]);
        if tables.is_empty() { return Ok(()); }
        let changes: &[TypeAction] = match action {
            TypeAction::Attributes(changes) => changes,
            _ => std::slice::from_ref(action),
        };
        let cascade = changes.iter().all(|c| matches!(c, TypeAction::AddAttribute(_, _, true)
            | TypeAction::DropAttribute(_, _, true) | TypeAction::AlterAttribute(_, _, true)
            | TypeAction::RenameAttribute(_, _, true)));
        if !cascade {
            return Err(SqlError::new("2BP01", format!("cannot alter type \"{type_name}\" because it is the type of a typed table"))
                .with_hint("Use ALTER ... CASCADE to alter the typed tables too.".to_string()));
        }
        for change_of_type in changes {
            // A statement of the same shape, whose names and type are then filled in.
            let template = match change_of_type {
                TypeAction::AddAttribute(..) => "ALTER TABLE t ADD COLUMN c int",
                TypeAction::DropAttribute(..) => "ALTER TABLE t DROP COLUMN IF EXISTS c CASCADE",
                TypeAction::AlterAttribute(..) => "ALTER TABLE t ALTER COLUMN c TYPE int",
                TypeAction::RenameAttribute(..) => "ALTER TABLE t RENAME COLUMN c TO d",
                _ => continue,
            };
            for &(table, _) in &tables {
                let Some(found) = self.tables.values().find(|t| t.oid == table) else { continue; };
                let (schema, table) = (self.space_name(found.schema).to_string(), found.name.clone());
                let Some(Statement::Alter(mut name, mut change)) = sql::parse(template)?.pop() else { continue; };
                name.schema = Some(schema);
                name.name = table;
                match (&mut change, change_of_type) {
                    (Alter::Add(column), TypeAction::AddAttribute(field, ty, _)) => {
                        column.name.name = field.clone();
                        column.type_name = ty.clone();
                    }
                    (Alter::Drop(column, _) | Alter::DropExisting(column, _), TypeAction::DropAttribute(field, _, _)) => column.name = field.clone(),
                    (Alter::ColumnType(column, to, _, _), TypeAction::AlterAttribute(field, ty, _)) => {
                        column.name = field.clone();
                        *to = ty.clone();
                    }
                    (Alter::Rename(column, to), TypeAction::RenameAttribute(field, new, _)) => {
                        column.name = field.clone();
                        to.name = new.clone();
                    }
                    _ => continue,
                }
                let done = self.alter(&name, &change)?;
                self.keep_notices(done.notices);
            }
        }
        Ok(())
    }
}
