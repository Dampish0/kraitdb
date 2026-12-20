//! Constraint ownership, relation naming and transactional index maintenance.
use super::*;
use store::Tid;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Owner { None, Primary, Unique }

#[derive(Clone)]
pub(super) struct Index {
    pub oid: u32,
    pub keys: Vec<usize>,
    pub spec: btree::Spec,
    pub owner: Owner,
}

fn invalid() -> SqlError {
    SqlError::new("XX001", "index does not match heap".to_string())
}

impl Index {
    pub(super) fn key(&self, row: &[Value]) -> Result<Row, SqlError> {
        self.keys.iter().map(|&i| row.get(i).cloned().ok_or_else(invalid)).collect()
    }

    fn duplicate(&self, table: &Table, key: &[Value], settings: &Settings, building: bool, visible:&Visibility) -> SqlError {
        let message = if building {
            format!("could not create unique index \"{}\"", self.spec.name)
        } else {
            format!("duplicate key value violates unique constraint \"{}\"", self.spec.name)
        };
        if !visible.key(&self.keys) { return SqlError::new("23505",message); }
        let names: Vec<_> = self.keys.iter().filter_map(|&i| table.columns.get(i).map(|c| c.name.clone())).collect();
        let values: Vec<_> = key.iter().map(|v| settings.format(v).unwrap_or_default()).collect();
        let reason = if building { "is duplicated" } else { "already exists" };
        SqlError::new("23505", message).with_constraint("",&table.name,&self.spec.name)
            .with_detail(format!("Key ({})=({}) {}.", names.join(", "), values.join(", "), reason))
    }

    /// Keep only sort bytes, projected keys and row locators during construction.
    fn entries(&self, table: &Table, tx: &Txn, settings: &Settings, visible:&Visibility, cancel: Option<&std::sync::atomic::AtomicBool>) -> Result<Vec<(Vec<u8>, Tid, Row)>, SqlError> {
        let mut entries = Vec::new();
        tx.visit(table.oid, |tid, row| {
            params::check_cancel(cancel)?;
            let key = self.key(&row)?;
            entries.push((self.spec.key(&key)?, tid, key));
            Ok(true)
        })?;
        entries.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
        params::check_cancel(cancel)?;
        if self.spec.unique {
            for (prev, next) in entries.iter().zip(entries.iter().skip(1)) {
                if prev.0 == next.0 && !next.2.iter().any(Value::is_null) {
                    return Err(self.duplicate(table, &prev.2, settings, true,visible));
                }
            }
        }
        // An index build can report a duplicate before ALTER validates NOT NULL.
        if self.owner == Owner::Primary {
            for (_, _, key) in &entries {
                for (value, &i) in key.iter().zip(&self.keys) {
                    if value.is_null() {
                        return Err(table.contains_null(&table.columns.get(i).ok_or_else(invalid)?.name));
                    }
                }
            }
        }
        Ok(entries)
    }

    /// Opt-in startup audit compares exact (encoded key,TID) pairs, including NULLs.
    pub fn check(&self, table: &Table, tx: &Txn) -> Result<(), SqlError> {
        tx.check_index(self.oid)?;
        let mut entries = self.entries(table, tx, &Settings::new(""), &Visibility::default(), None)?.into_iter();
        tx.range(self.oid, btree::Bound::Unbounded, btree::Bound::Unbounded, btree::Direction::Forward, |k, t| {
            let (key, tid, _) = entries.next().ok_or_else(invalid)?;
            if k != key || t != tid { return Err(invalid()); }
            Ok(true)
        })?;
        if entries.next().is_some() { return Err(invalid()); }
        Ok(())
    }
}

impl Table {
    pub fn edit_indexes(&self, tx: &mut Txn, tid: Tid, row: &[Value], insert: bool, settings: &Settings,visible:&Visibility) -> Result<(), SqlError> {
        for index in &self.indexes {
            let key = index.key(row)?;
            if !tx.index_edit(index.oid, &key, tid, insert)? {
                if insert { return Err(index.duplicate(self, &key, settings, false,visible)); }
                return Err(invalid());
            }
        }
        Ok(())
    }

    pub fn drop_constraint(&mut self, tx: &mut Txn, name: &str) -> Result<(), SqlError> {
        let i = self.indexes.iter().position(|x| x.owner != Owner::None && x.spec.name == name)
            .ok_or_else(|| SqlError::new("42704",
                format!("constraint \"{}\" of relation \"{}\" does not exist", name, self.name)))?;
        let index = self.indexes.remove(i);
        self.comments.remove(&(index.oid,0));
        if index.owner == Owner::Primary {
            self.primary_key.clear();
            self.key_name = None;
        }
        tx.drop_relation(index.oid)
    }
}

/// Reserve space for the suffix and clip both identifiers at UTF-8 boundaries.
pub(super) fn generated(table: &str, columns: &str, suffix: &str) -> String {
    let mut a = table.to_string();
    let mut b = columns.to_string();
    let extra = suffix.len().saturating_add(if b.is_empty() { 1 } else { 2 });
    while a.len().saturating_add(b.len()).saturating_add(extra) > 63 {
        if a.len() > b.len() { a.pop(); } else { b.pop(); }
    }
    if b.is_empty() { format!("{}_{}", a, suffix) } else { format!("{}_{}_{}", a, b, suffix) }
}

impl Engine {
    pub fn relation_exists(&self, schema: u32, name: &str) -> bool {
        let key = namespace::key(schema,name);
        self.objects.sequences.contains_key(&key) || self.tables.contains_key(&key) || self.virtuals.contains_key(&key) ||
            self.tables.values().any(|t| t.schema == schema && t.indexes.iter().any(|x| x.spec.name == name))
    }

    /// Old text arrays lack dimension tie breakers. DML's small keys used
    /// int4 tuples and trees. Upgrade the heap and all affected trees under
    /// the startup transaction, before a client can see the new types.
    pub(super) fn upgrade_keys(&mut self) -> Result<(), SqlError> {
        if !self.tables.values().any(|t| t.columns.iter().any(|c| c.small) || t.indexes.iter().any(|i|
            i.spec.columns.iter().any(|c| c.ty == Type::Array(25)))) { return Ok(()); }
        let records = self.tx()?.catalog_scan()?;
        for (oid,bytes) in records {
            if !crate::definition::legacy_keys(oid,&bytes)? { continue; }
            let mut table = self.tables.values().find(|t| t.oid == oid).cloned().ok_or_else(invalid)?;
            let small:Vec<_> = table.columns.iter().enumerate().filter(|(_,c)| c.small).map(|(i,_)| i).collect();
            let mut changed = !small.is_empty();
            if changed {
                let rows = table.scan(&self.tx()?,None)?;
                let tx = self.batch.get_mut().as_mut().ok_or_else(no_transaction)?;
                for (tid,mut row) in rows {
                    for &slot in &small {
                        let value = row.get_mut(slot).ok_or_else(invalid)?;
                        if let Value::Int4(n) = value {
                            *value = Value::Int2(i16::try_from(*n).map_err(|_| invalid())?);
                        } else if !value.is_null() { return Err(invalid()); }
                    }
                    tx.update(table.oid,tid,&row)?;
                }
                for &slot in &small {
                    let c = table.columns.get_mut(slot).ok_or_else(invalid)?;
                    c.ty = Type::Int2;
                    c.small = false;
                }
                // Updating a heap row can change its TID, including in
                // indexes that do not contain the converted key.
                for index in &mut table.indexes {
                    for (slot,col) in index.keys.iter().zip(&mut index.spec.columns) {
                        if small.contains(slot) { col.ty = Type::Int2; }
                    }
                }
            }
            for (i,index) in table.indexes.clone().into_iter().enumerate() {
                if small.is_empty() && !index.spec.columns.iter().any(|c| c.ty == Type::Array(25)) { continue; }
                let entries = index.entries(&table,&self.tx()?,&self.settings,&Visibility::default(),None)?;
                let rows: Vec<_> = entries.into_iter().map(|(_,tid,key)| (key,tid)).collect();
                let tx = self.batch.get_mut().as_mut().ok_or_else(no_transaction)?;
                let tree = tx.build_index(index.spec.clone(),&rows)?;
                tx.drop_relation(index.oid)?;
                if let Some(comment) = table.comments.remove(&(index.oid,0)) {
                    table.comments.insert((tree,0),comment);
                }
                table.indexes.get_mut(i).ok_or_else(invalid)?.oid = tree;
                changed = true;
            }
            if changed {
                table.save(self.batch.get_mut().as_mut().ok_or_else(no_transaction)?)?;
                self.tables.insert(table.key(),table);
            }
        }
        Ok(())
    }

    pub fn primary(&mut self, table: &mut Table) -> Result<(), SqlError> {
        let keys = table.primary_key.iter().map(|&i| (i, false, false)).collect();
        self.build(table, table.key_name.clone(), keys, true, Owner::Primary)
    }

    pub fn unique(&mut self, table: &mut Table, name: Option<String>, ids: &[sql::Ident]) -> Result<(), SqlError> {
        let mut keys = Vec::new();
        for id in ids {
            let i = table.column_index(&id.name).ok_or_else(|| SqlError::at("42703",
                format!("column \"{}\" named in key does not exist", id.name), id.position))?;
            if keys.contains(&(i, false, false)) {
                return Err(SqlError::at("42701", format!("column \"{}\" appears twice in unique constraint", id.name), id.position));
            }
            keys.push((i, false, false));
        }
        self.build(table, name, keys, true, Owner::Unique)
    }

    fn build(&mut self, table: &mut Table, name: Option<String>, order: Vec<(usize, bool, bool)>,
        unique: bool, owner: Owner) -> Result<(), SqlError> {
        if order.len() > 32 { return Err(SqlError::new("54011", "cannot use more than 32 columns in an index".to_string())); }
        let mut keys = Vec::new();
        let mut columns = Vec::new();
        let mut labels = Vec::new();
        for (i, desc, nulls_first) in order {
            let c = table.columns.get(i).ok_or_else(invalid)?;
            if matches!(c.ty, Type::Json | Type::JsonPath) {
                return Err(SqlError::new("42704", format!(
                    "data type {} has no default operator class for access method \"btree\"", c.ty.name())));
            }
            keys.push(i);
            columns.push(btree::Column { ty: c.ty, desc, nulls_first });
            if owner != Owner::Primary { labels.push(c.name.clone()); }
        }
        let taken = |n: &str| (owner != Owner::None && table.rules.iter().any(|r| r.name==n)) || n == table.name || self.relation_exists(table.schema,n) || table.indexes.iter().any(|x| x.spec.name == n);
        let name = match name {
            Some(n) if taken(&n) => return Err(SqlError::new("42P07", format!("relation \"{}\" already exists", n))),
            Some(n) => n,
            None => {
                let base = match owner { Owner::Primary => "pkey", Owner::Unique => "key", Owner::None => "idx" };
                let label = labels.join("_");
                let mut n = generated(&table.name, &label, base);
                let mut serial = 0u32;
                while taken(&n) {
                    serial = serial.checked_add(1).ok_or_else(invalid)?;
                    n = generated(&table.name, &label, &format!("{}{}", base, serial));
                }
                n
            }
        };
        if owner == Owner::Primary { table.key_name = Some(name.clone()); }
        let spec = btree::Spec { name, unique, columns };
        let mut index = Index { spec, oid: 0, owner, keys };
        let entries = index.entries(table, &self.tx()?, &self.settings, &self.visibility(table,&[]),self.cancel.as_deref())?;
        let rows: Vec<_> = entries.into_iter().map(|(_, tid, key)| (key, tid)).collect();
        let cancel = self.cancel.clone();
        let tx = self.batch.get_mut().as_mut().ok_or_else(no_transaction)?;
        index.oid = if table.schema == temporary::TEMP { tx.temp.build(index.spec.clone(),&rows)? }
            else { tx.build_index_checked(index.spec.clone(), &rows, || params::check_cancel(cancel.as_deref()))? };
        table.indexes.push(index);
        Ok(())
    }

    pub fn create_index(&mut self, s: &sql::CreateIndex) -> Result<QueryResult, SqlError> {
        let mut table = self.ddl_table(&s.table)?.clone();
        self.require_owner(table.oid,"table",&table.name)?;
        if table.kind() == "view" {
            return Err(SqlError::new("42809",format!("cannot create index on relation \"{}\"",table.name))
                .with_detail("This operation is not supported for views.".to_string()));
        }
        let result = QueryResult::command("CREATE INDEX".to_string());
        if let Some(name) = &s.name {
            if s.if_not_exists && self.relation_exists(table.schema,name) {
                return Ok(result.with_notice("NOTICE", SqlError::new("42P07",
                    format!("relation \"{}\" already exists, skipping", name))));
            }
        }
        let mut keys = Vec::new();
        for (id, desc, first) in &s.columns {
            let i = table.column_index(&id.name).ok_or_else(|| SqlError::new("42703",
                format!("column \"{}\" does not exist", id.name)))?;
            keys.push((i, *desc, *first));
        }
        self.build(&mut table, s.name.clone(), keys, s.unique, Owner::None)?;
        table.save(self.batch.get_mut().as_mut().ok_or_else(no_transaction)?)?;
        self.tables.insert(table.key(), table);
        Ok(result)
    }

    pub fn drop_index(&mut self, s: &DropTable) -> Result<QueryResult, SqlError> {
        let mut result = QueryResult::command("DROP INDEX".to_string());
        for id in &s.names {
            let schema = self.resolve_schema(id);
            namespace::allow(schema)?;
            let name = &id.name;
            if self.tables.contains_key(&namespace::key(schema,name)) {
                return Err(SqlError::new("42809", format!("\"{}\" is not an index", name)));
            }
            self.guard_index(schema,name)?;
            if let Some(t)=self.tables.values().find(|t|t.schema==schema && t.indexes.iter().any(|x|&x.spec.name==name)) {
                self.require_owner(t.oid,"index",name)?;
            }
            let found = self.tables.values_mut().find_map(|t| {
                if t.schema != schema { return None; }
                let i = t.indexes.iter().position(|x| &x.spec.name == name)?;
                Some((t, i))
            });
            if let Some((table, i)) = found {
                if table.indexes.get(i).ok_or_else(invalid)?.owner != Owner::None {
                    return Err(SqlError::new("2BP01", format!(
                        "cannot drop index {} because constraint {} on table {} requires it", name, name, table.name)));
                }
                let tx = self.batch.get_mut().as_mut().ok_or_else(no_transaction)?;
                let oid = table.indexes.remove(i).oid;
                table.comments.remove(&(oid,0));
                tx.drop_relation(oid)?;
                table.save(tx)?;
            } else if s.if_exists {
                result = result.with_notice("NOTICE", SqlError::new("00000", format!("index \"{}\" does not exist, skipping", name)));
            } else {
                return Err(SqlError::new("42704", format!("index \"{}\" does not exist", name)));
            }
        }
        Ok(result)
    }
}
