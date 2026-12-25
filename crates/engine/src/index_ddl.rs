//! Statements about existing indexes: `REINDEX`, `CLUSTER`, the
//! `CONCURRENTLY` forms and constraints built `USING INDEX`. Every one takes
//! the ordinary locks; `CONCURRENTLY` only keeps PostgreSQL's transaction rules.
use super::*;
use plpgsql::Spi;
use sql::{Cluster, Reindex, ReindexKind};

fn relation_missing(name: &str) -> SqlError {
    SqlError::new("42P01", format!("relation \"{}\" does not exist", name))
}

fn not_a_table(name: &str) -> SqlError {
    SqlError::new("42809", format!("\"{}\" is not a table or materialized view", name))
}

fn catalogs_concurrently() -> SqlError {
    SqlError::new("0A000", "cannot reindex system catalogs concurrently".to_string())
}

impl Engine {
    pub(super) fn create_index_statement(&mut self, s: &sql::CreateIndex) -> Result<QueryResult, SqlError> {
        if s.concurrently { self.standalone("CREATE INDEX CONCURRENTLY")?; }
        self.create_index(s)
    }

    pub(super) fn drop_index_statement(&mut self, s: &DropTable, concurrently: bool) -> Result<QueryResult, SqlError> {
        if concurrently {
            self.standalone("DROP INDEX CONCURRENTLY")?;
            let refused = if s.names.len() > 1 { Some("dropping multiple objects") }
                else if s.cascade { Some("CASCADE") } else { None };
            if let Some(what) = refused {
                return Err(SqlError::new("0A000", format!("DROP INDEX CONCURRENTLY does not support {}", what)));
            }
        }
        self.drop_index(s)
    }

    pub(super) fn reindex(&mut self, s: &Reindex) -> Result<QueryResult, SqlError> {
        if s.concurrently { self.standalone("REINDEX CONCURRENTLY")?; }
        let result = QueryResult::command("REINDEX".to_string());
        if let (ReindexKind::Index | ReindexKind::Table, Some(name)) = (s.kind, &s.name) { self.known_schema(name)?; }
        let keys: Vec<String> = match (s.kind, &s.name) {
            (ReindexKind::Index, Some(name)) => {
                let schema = self.resolve_schema(name);
                if self.tables.values().any(|t| t.schema == schema && t.indexes.iter().any(|x| x.spec.name == name.name)) {
                    self.alter_index(name, None)?;
                    return Ok(result);
                }
                return Err(if self.relation_exists(schema, &name.name) {
                    SqlError::new("42809", format!("\"{}\" is not an index", name.name))
                } else { relation_missing(&name.name) });
            }
            (ReindexKind::Table, Some(name)) => {
                let schema = self.resolve_schema(name);
                if schema == 11 {
                    if s.concurrently { return Err(catalogs_concurrently()); }
                    return Ok(result);
                }
                let key = namespace::key(schema, &name.name);
                let Some(t) = self.tables.get(&key) else {
                    return Err(if self.relation_exists(schema, &name.name) { not_a_table(&name.name) }
                        else { relation_missing(&name.name) });
                };
                if t.kind() == "view" { return Err(not_a_table(&name.name)); }
                self.require_owner(t.oid, "table", &t.name)?;
                if t.indexes.is_empty() {
                    let message = if s.concurrently {
                        format!("table \"{}\" has no indexes that can be reindexed concurrently", t.name)
                    } else { format!("table \"{}\" has no indexes to reindex", t.name) };
                    return Ok(result.with_notice("NOTICE", SqlError::new("00000", message)));
                }
                vec![key]
            }
            (ReindexKind::Schema, Some(name)) => {
                self.standalone("REINDEX SCHEMA")?;
                let id = self.required_schema(&name.name)?;
                self.require_owner(id, "schema", &name.name)?;
                self.tables.iter().filter(|(_, t)| t.schema == id).map(|(k, _)| k.clone()).collect()
            }
            (kind, name) => {
                let system = kind == ReindexKind::System;
                self.standalone(if system { "REINDEX SYSTEM" } else { "REINDEX DATABASE" })?;
                if system && s.concurrently { return Err(catalogs_concurrently()); }
                let current = self.sec().databases.get(&self.sec().database)
                    .map_or_else(|| self.settings.database.clone(), |d| d.name.clone());
                if name.as_ref().map_or(false, |n| n.name != current) {
                    return Err(SqlError::new("0A000", "can only reindex the currently open database".to_string()));
                }
                // The catalogs are held in memory: there is nothing to rebuild.
                if system { Vec::new() } else {
                    self.tables.iter().filter(|(_, t)| self.require_owner(t.oid, "table", &t.name).is_ok())
                        .map(|(k, _)| k.clone()).collect()
                }
            }
        };
        for key in keys {
            let Some(mut t) = self.tables.get(&key).cloned() else { continue };
            if t.indexes.is_empty() { continue; }
            for n in 0..t.indexes.len() {
                self.check_cancel()?;
                if let Some(x) = t.indexes.get(n).filter(|x| s.concurrently && x.extra.invalid) {
                    let mut warning = SqlError::new("55000",format!("skipping reindex of invalid index \"{}.{}\"",
                        self.space_name(t.schema),x.spec.name));
                    warning.hint = Some("Use DROP INDEX or REINDEX INDEX.".to_string());
                    self.notice("WARNING",warning);
                    continue;
                }
                self.rebuild(&mut t, n)?;
            }
            if s.concurrently && t.indexes.iter().all(|x| x.extra.invalid) {
                self.notice("NOTICE",SqlError::new("00000",
                    format!("table \"{}\" has no indexes that can be reindexed concurrently",t.name)));
            }
            t.save(self.batch.get_mut().as_mut().ok_or_else(no_transaction)?)?;
            self.tables.insert(key, t);
        }
        Ok(result)
    }

    /// The index of `t` that may be its clustering order, with PostgreSQL's refusals.
    fn clusterable(&self, t: &Table, name: &str) -> Result<usize, SqlError> {
        let Some(n) = t.indexes.iter().position(|x| x.spec.name == name) else {
            return Err(if self.relation_exists(t.schema, name) {
                SqlError::new("42809", format!("\"{}\" is not an index for table \"{}\"", name, t.name))
            } else {
                SqlError::new("42704", format!("index \"{}\" for table \"{}\" does not exist", name, t.name))
            });
        };
        let x = t.indexes.get(n).ok_or_else(no_transaction)?;
        if x.extra.access.as_ref().map_or(false, |a| !matches!(a.method, am::Method::Gist)) {
            return Err(SqlError::new("0A000", format!(
                "cannot cluster on index \"{}\" because access method does not support clustering", name)));
        }
        if x.extra.predicate.is_some() {
            return Err(SqlError::new("0A000", format!("cannot cluster on partial index \"{}\"", name)));
        }
        Ok(n)
    }

    /// `ALTER TABLE CLUSTER ON i`, or `SET WITHOUT CLUSTER` as `None`.
    pub(super) fn cluster_on(&self, t: &mut Table, index: Option<&str>) -> Result<(), SqlError> {
        let chosen = match index { Some(name) => Some(self.clusterable(t, name)?), None => None };
        for (n, x) in t.indexes.iter_mut().enumerate() { x.extra.clustered = chosen == Some(n); }
        Ok(())
    }

    /// `CLUSTER` records and checks the order. Rows are not moved.
    pub(super) fn cluster(&mut self, s: &Cluster) -> Result<QueryResult, SqlError> {
        let result = QueryResult::command("CLUSTER".to_string());
        let Some(name) = &s.table else {
            self.standalone("CLUSTER")?;
            return Ok(result);
        };
        self.known_schema(name)?;
        let schema = self.resolve_schema(name);
        let key = namespace::key(schema, &name.name);
        let Some(mut t) = self.tables.get(&key).cloned() else {
            return Err(if self.relation_exists(schema, &name.name) { not_a_table(&name.name) }
                else { relation_missing(&name.name) });
        };
        if t.kind() == "view" { return Err(not_a_table(&name.name)); }
        self.require_owner(t.oid, "table", &t.name)?;
        match &s.index {
            Some(index) => {
                self.cluster_on(&mut t, Some(&index.name))?;
                t.save(self.batch.get_mut().as_mut().ok_or_else(no_transaction)?)?;
                self.tables.insert(key, t);
            }
            None => if !t.indexes.iter().any(|x| x.extra.clustered) {
                return Err(SqlError::new("42704", format!("there is no previously clustered index for table \"{}\"", t.name)));
            }
        }
        Ok(result)
    }

    /// `ADD CONSTRAINT .. {PRIMARY KEY|UNIQUE} USING INDEX`: an existing
    /// plain unique btree index becomes the constraint's own.
    pub(super) fn using_index(&mut self, t: &mut Table, name: Option<&str>, index: &sql::Ident,
        primary: bool, mode: Option<bool>, position: usize) -> Result<(), SqlError> {
        let at = |code: &'static str, message: String| SqlError::at(code, message, position);
        let associated = || at("55000", format!("index \"{}\" is already associated with a constraint", index.name));
        let Some(n) = t.indexes.iter().position(|x| x.spec.name == index.name) else {
            let other = self.tables.values().filter(|o| o.schema == t.schema)
                .find_map(|o| o.indexes.iter().find(|x| x.spec.name == index.name));
            return Err(match other {
                Some(x) if x.owner != index::Owner::None => associated(),
                Some(_) => at("55000", format!("index \"{}\" does not belong to table \"{}\"", index.name, t.name)),
                None if self.relation_exists(t.schema, &index.name) =>
                    SqlError::new("42809", format!("\"{}\" is not an index", index.name)),
                None => at("42704", format!("index \"{}\" does not exist", index.name)),
            });
        };
        let x = t.indexes.get(n).ok_or_else(no_transaction)?;
        if x.owner != index::Owner::None { return Err(associated()); }
        if x.extra.invalid { return Err(at("55000", format!("index \"{}\" is not valid", index.name))); }
        let unusable = if !x.spec.unique || x.extra.access.is_some() { Some(format!("\"{}\" is not a unique index", index.name)) }
            else if !x.extra.expressions.is_empty() { Some(format!("index \"{}\" contains expressions", index.name)) }
            else if x.extra.predicate.is_some() { Some(format!("\"{}\" is a partial index", index.name)) }
            else {
                x.spec.columns.iter().position(|c| c.desc || c.nulls_first).map(|i| format!(
                    "index \"{}\" column number {} does not have default sorting behavior", index.name, i.saturating_add(1)))
            };
        if let Some(message) = unusable {
            return Err(at("42809", message)
                .with_detail("Cannot create a primary key or unique constraint using such an index.".to_string()));
        }
        let keys = x.keys.clone();
        let new = name.unwrap_or(&index.name).to_string();
        if new != index.name {
            self.notice("NOTICE", SqlError::new("00000", format!(
                "ALTER TABLE / ADD CONSTRAINT USING INDEX will rename index \"{}\" to \"{}\"", index.name, new)));
            if self.relation_exists(t.schema, &new) || t.rules.iter().any(|r| r.name == new) {
                return Err(SqlError::new("42P07", format!("relation \"{}\" already exists", new)));
            }
        }
        if primary && !t.primary_key.is_empty() {
            return Err(SqlError::new("42P16", format!("multiple primary keys for table \"{}\" are not allowed", t.name)));
        }
        if primary {
            for (i, &slot) in keys.iter().enumerate() {
                let column = t.columns.get(slot).ok_or_else(no_transaction)?.name.clone();
                if keys.iter().take(i).any(|&k| k == slot) {
                    return Err(SqlError::new("42701", format!("column \"{}\" appears twice in primary key constraint", column)));
                }
                if t.scan(&self.tx()?, self.cancel.as_deref())?.iter().any(|(_, row)| row.get(slot).map_or(true, Value::is_null)) {
                    return Err(self.contains_null(&t,&column));
                }
                t.columns.get_mut(slot).ok_or_else(no_transaction)?.not_null = true;
            }
            t.primary_key = keys;
            t.key_name = Some(new.clone());
        }
        let x = t.indexes.get_mut(n).ok_or_else(no_transaction)?;
        x.owner = if primary { index::Owner::Primary } else { index::Owner::Unique };
        x.spec.name = new;
        x.extra.options.mode = mode;
        if mode.is_some() {
            // Deferred checks allow transient duplicates in the physical tree.
            x.spec.unique = false;
            self.rebuild(t, n)?;
        }
        Ok(())
    }
}
