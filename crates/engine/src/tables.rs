//! CREATE TABLE and DROP of relations.

use super::*;

impl Engine {
    pub(crate) fn create_table(&mut self, s: &CreateTable) -> Result<QueryResult, SqlError> {
        let schema = self.creation_schema(&s.name)?;
        let name = s.name.name.clone();
        let exists = self.relation_exists(schema,&name);
        if exists && s.if_not_exists {
            return Ok(QueryResult::command(String::from("CREATE TABLE")).with_notice(
                "NOTICE",
                SqlError::new(codes::DUPLICATE_OBJECT_NOTICE, format!("relation \"{}\" already exists, skipping", name)),
            ));
        }

        if s.partition.is_some() && s.parameters.iter().any(|p| p.0 != access_methods::CLAUSE) { return Err(parameters::partitioned()); }
        let settings = parameters::Settings { options: parameters::heap(&s.parameters)?, ..Default::default() };

        if let Some(of) = &s.parent { return self.create_partition(s,of,schema); }
        if let Some(of) = &s.of_type { return self.create_typed(s,of,schema,settings); }

        let (slots,origins) = self.slots(s)?;
        let (slots,lineage) = self.inherit_slots(s,schema,slots)?;
        // The primary key, from a column constraint or a table constraint.
        let mut primary_key: Vec<usize> = Vec::new();
        for (i, slot) in slots.iter().enumerate() {
            if matches!(slot,like::Slot::Written(c) | like::Slot::Merged(_,c) if c.primary_key) {
                primary_key.push(i);
            }
        }
        if let Some(key) = &s.primary_key {
            for ident in key {
                let index = match slots.iter().position(|c| c.name() == ident.name) {
                    Some(i) => i,
                    None => {
                        return Err(SqlError::at(
                            codes::UNDEFINED_COLUMN,
                            format!("column \"{}\" named in key does not exist", ident.name),
                            ident.position,
                        ))
                    }
                };
                if primary_key.contains(&index) {
                    return Err(SqlError::at(
                        codes::DUPLICATE_COLUMN,
                        format!("column \"{}\" appears twice in primary key constraint", ident.name),
                        ident.position,
                    ));
                }
                primary_key.push(index);
            }
        }

        if slots.len() > MAX_COLUMNS {
            return Err(SqlError::new(
                codes::TOO_MANY_COLUMNS,
                format!("tables can have at most {} columns", MAX_COLUMNS),
            ));
        }
        for (i, c) in slots.iter().enumerate() {
            crate::system_columns::reserved(c.name())?;
            if slots.iter().take(i).any(|other| other.name() == c.name()) {
                return Err(SqlError::new(
                    codes::DUPLICATE_COLUMN,
                    format!("column \"{}\" specified more than once", c.name()),
                ));
            }
        }
        let mut columns: Vec<ColumnDef> = Vec::new();
        for (i, slot) in slots.into_iter().enumerate() {
            let mut column = match slot {
                like::Slot::Written(c) => self.make_column(schema,&name,c)?,
                like::Slot::Merged(base,c) => inherit_ddl::overlay(base,self.make_column(schema,&name,c)?)?,
                like::Slot::Copied(c,sequence) => {
                    let mut c = c;
                    if let Some(options) = sequence { self.attach_sequence(schema,&name,&mut c,&options)?; }
                    c
                }
            };
            column.not_null |= primary_key.contains(&i);
            columns.push(column);
        }
        if exists {
            return Err(SqlError::new(codes::DUPLICATE_TABLE, format!("relation \"{}\" already exists", name)));
        }
        for column in &columns {
            self.check_default(column)?;
        }

        let tx = self.batch.get_mut().as_mut().ok_or_else(no_transaction)?;
        let oid = if schema == temporary::TEMP { tx.temp.create()? } else { tx.create_relation()? };
        let key_name = s.key_name.clone().or_else(|| s.columns.iter().find_map(|c| c.key_name.clone()));
        let mut table = Table { unlogged: s.unlogged, generated:Vec::new(), rules: Vec::new(), view: None, schema, owner: self.sec().name(self.uid()).to_string(), comments: BTreeMap::new(), key_name, name: name.clone(), oid, columns, primary_key, indexes: Vec::new(), part: Default::default(), settings };
        self.like_names(&mut table,&origins);
        self.descend_from(&mut table,lineage)?;
        self.settle_generated(&mut table)?;
        table.bind_generated()?;
        for (_,b) in &table.generated {
            if constraints::references(b).is_empty() { eval(&Execution::new(self),b,&[],&[])?; }
        }
        if let Some(by) = &s.partition { table.part.key = Some(self.bind_key(&table,by)?); }
        if !table.primary_key.is_empty() {
            self.primary(&mut table,s.primary_mode.or_else(|| s.columns.iter().find_map(|c| c.primary_mode)),&s.primary_include)?;
        }
        self.finish_table(table,s,&origins)
    }

    /// Add what comes after the primary key, and save the new table.
    pub(crate) fn finish_table(&mut self, mut table: Table, s: &CreateTable, origins: &[like::Origin]) -> Result<QueryResult, SqlError> {
        let (oid,schema) = (table.oid,table.schema);
        for c in &s.columns {
            if c.unique { self.unique(&mut table, c.unique_name.clone(), &[c.name.clone()],&c.options)?; }
        }
        for (constraint, ids, opts) in &s.unique { self.unique(&mut table, constraint.clone(), ids,opts)?; }
        // PostgreSQL copies the constraints of LIKE before foreign keys.
        for foreign in [false,true] {
            if foreign { self.like_rest(&mut table,origins)?; }
            for rule in s.columns.iter().flat_map(|c| c.constraints.iter()).chain(s.constraints.iter()) {
                if matches!(rule,sql::Constraint::Foreign { .. }) == foreign { self.add_rule(&mut table, rule, false)?; }
            }
        }
        table.save(self.batch.get_mut().as_mut().ok_or_else(no_transaction)?)?;
        self.tables.insert(table.key(), table);
        self.initial_acl(oid,"table",schema,self.uid())?;
        Ok(QueryResult::command(String::from("CREATE TABLE")))
    }

    pub(crate) fn drop_table(&mut self, s: &DropTable) -> Result<QueryResult, SqlError> {
        self.drop_relations(s,"table")
    }

    pub(crate) fn drop_relations(&mut self, s: &DropTable, kind: &str) -> Result<QueryResult, SqlError> {
        let mut result = QueryResult::command(format!("DROP {}",kind.to_ascii_uppercase()));
        let single = s.names.len() == 1;
        // The partitions of a table go with it.
        let mut others = views::Cascade::default();
        let whole = |n: usize| s.names.get(n).and_then(|n| self.tables.get(&namespace::key(self.resolve_schema(n),&n.name)))
            .map_or(false,|t| t.part.key.is_some());
        let s = &DropTable { names: self.with_heirs(&self.with_partitions(&s.names,|n| !whole(n)),s.cascade,&mut others), ..s.clone() };
        // What a dropped table owns goes too; report what else depends on
        // those sequences, then on views, then on foreign keys.
        let mut gone = sequence::Gone::default();
        let mut owned = Vec::new();
        let mut root = None;
        for name in &s.names {
            let Some(t) = self.tables.get(&namespace::key(self.resolve_schema(name),&name.name)) else { continue; };
            gone.objects.insert(t.oid);
            owned.extend(self.owned_sequences(&t.key(),None).iter().map(|q| q.id));
            if root.is_none() { root = Some(format!("{} {}",t.kind(),namespace::display_name(name))); }
        }
        if !single { root = None; }
        // Foreign keys and views are reported together, in creation order.
        self.drop_dependencies(s, &mut others)?;
        let mut found = views::Cascade::default();
        self.drop_dependents(&owned,&gone,s.cascade,&mut found)?;
        // As in PostgreSQL, what depends on the table is reported first.
        let mut held = Ok(());
        for name in &s.names {
            if let Some(schema) = &name.schema {
                if self.space_id(schema).is_none() {
                    if s.if_exists {
                        result = result.with_notice(
                            "NOTICE",
                            SqlError::new(
                                codes::SUCCESSFUL_COMPLETION,
                                format!("schema \"{}\" does not exist, skipping", schema),
                            ),
                        );
                        continue;
                    }
                    return Err(SqlError::new(codes::INVALID_SCHEMA_NAME, format!("schema \"{}\" does not exist", schema)));
                }
            }
            let schema = self.resolve_schema(name);
            namespace::allow(schema)?;
            match self.tables.remove(&namespace::key(schema,&name.name)) {
                Some(table) => {
                    if !self.sec().has(self.uid(),self.owner_id(schema),"usage") &&
                        !self.sec().has(self.uid(),self.owner_id(table.oid),"usage") {
                        return Err(roles::denied(format!("must be owner of {} {}",table.kind(),table.name)));
                    }
                    if table.kind() != kind { return Err(SqlError::new("42809",format!("\"{}\" is not a {}",table.name,kind))); }
                    self.dependents(&table,None,s.cascade,&gone,&mut others)?;
                    if held.is_ok() { held = self.guard_events(&table,"DROP TABLE"); }
                    self.row_type_dependents(&table,s.cascade,&gone,&mut others)?;
                    self.remove_acl(table.oid)?;
                    self.drop_owned_sequences(&table.key(),None)?;
                    self.remove_triggers(table.oid, None)?;
                    let tx = self.batch.get_mut().as_mut().ok_or_else(no_transaction)?;
                    let index_ids: Vec<u32> = table.indexes.iter().map(|i| i.oid).collect();
                    for index in table.indexes { tx.drop_relation(index.oid)?; }
                    tx.catalog_delete(table.oid)?;
                    tx.drop_relation(table.oid)?;
                    self.forget_statistics(table.oid,&index_ids)?;
                    self.forget_access_method(table.oid)?;
                    self.forget_typed(table.oid)?;
                }
                None if self.relation_exists(schema,&name.name) => {
                    return Err(SqlError::new("42809", format!("\"{}\" is not a table", name.name)));
                }
                None => {
                    if s.if_exists {
                        result = result.with_notice(
                            "NOTICE",
                            SqlError::new(
                                codes::SUCCESSFUL_COMPLETION,
                                format!("{} \"{}\" does not exist, skipping",kind,name.name),
                            ),
                        );
                    } else {
                        return Err(SqlError::new(
                            codes::UNDEFINED_TABLE,
                            format!("{} \"{}\" does not exist",kind,name.name),
                        ));
                    }
                }
            }
        }
        others.sort();
        found.append(others);
        found.finish(s.cascade,root.as_deref(),&mut result)?;
        held?;
        Ok(result)
    }
}
