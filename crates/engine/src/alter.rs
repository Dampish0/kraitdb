//! ALTER rewrites affected tuples and their definition under one store mark.
//! Preserve the heap OID so column origins stay stable across schema changes.

use super::*;
use sql::{Action,Alter};
use plpgsql::Spi;

pub(super) fn validate_default(column: &ColumnDef, db: literals::Session) -> Result<(), SqlError> {
    if let Some(e) = &column.default {
        let mut binder = default_binder(db);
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
    /// `validate_default` of a new definition. Only the database knows a
    /// range type's constructor.
    pub(super) fn check_default(&self,column: &ColumnDef) -> Result<(),SqlError> {
        validate_default(column,None).or_else(|e| if e.code == "42883" { validate_default(column,Some(self)) } else { Err(e) })
    }

    /// Utility statements report missing relations without a query cursor.
    pub(super) fn ddl_table(&self, name: &QualifiedName) -> Result<&Table, SqlError> {
        self.known_schema(name)?;
        self.writable(name).map_err(|mut e| { e.position = None; e })
    }

    pub(super) fn truncate(&mut self, names: &[QualifiedName], restart: bool, cascade: bool, only: &[bool]) -> Result<QueryResult, SqlError> {
        for (name,only) in names.iter().zip(only) {
            if *only && self.ddl_table(name)?.part.key.is_some() {
                let mut e = SqlError::new("42809","cannot truncate only a partitioned table".to_string());
                e.hint = Some("Do not specify the ONLY keyword, or use TRUNCATE ONLY on the partitions directly.".to_string());
                return Err(e);
            }
        }
        let named: BTreeSet<u32> = names.iter().filter_map(|n| self.ddl_table(n).ok()).map(|t| t.oid).collect();
        let names = &self.with_partitions(names,|n| only.get(n) == Some(&true));
        // The right to truncate a table covers the tables below it.
        let covered: BTreeSet<u32> = names.iter().filter_map(|n| self.ddl_table(n).ok()).map(|t| t.oid)
            .filter(|oid| !named.contains(oid)).collect();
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
            self.guard_events(t,"TRUNCATE")?;
            if !covered.contains(&t.oid) { self.require(t.oid,"table",&t.name,"truncate")?; }
        }
        // BEFORE triggers can have nontransactional effects (e.g. nextval).
        // Validate the entire cascade before starting any trigger queue.
        for name in names {
            events.push(self.events(name, "TRUNCATE", &[])?);
        }
        for name in names {
            let key = self.ddl_table(name)?.key();
            let cancel = self.cancel.clone();
            let table = self.tables.get(&key).ok_or_else(no_transaction)?;
            let rows = table.scan(&self.tx()?, cancel.as_deref())?;
            for (tid, row) in rows {
                params::check_cancel(cancel.as_deref())?;
                let row = table.keyed(self,&row)?;
                table.delete(self.writer(&key)?.1.as_mut().ok_or_else(no_transaction)?, self, tid, &row)?;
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
        self.alter_as(name,action,true)
    }

    /// The actions that only some kinds of relation take.
    pub(super) fn alter_kind(&self, name: &QualifiedName, action: &Alter) -> Result<(), SqlError> {
        let what = match action {
            Alter::Persistence(false) => "SET LOGGED",
            Alter::Persistence(true) => "SET UNLOGGED",
            Alter::Cluster(Some(_)) => "CLUSTER ON",
            Alter::Cluster(None) => "SET WITHOUT CLUSTER",
            Alter::UsingIndex { .. } => "ADD CONSTRAINT",
            Alter::Inherit(_) => "INHERIT",
            Alter::NoInherit(_) => "NO INHERIT",
            _ => return Ok(()),
        };
        let schema = self.resolve_schema(name);
        let kind = match self.tables.get(&namespace::key(schema,&name.name)) {
            Some(t) => t.kind(),
            None if self.tables.values().any(|t| t.schema == schema && t.indexes.iter().any(|x| x.spec.name == name.name)) => "index",
            None => return Ok(()),
        };
        // A materialized view can be clustered.
        if kind == "table" || kind == "materialized view" && what.contains("CLUSTER") { return Ok(()); }
        let plural = if kind == "index" { "indexes".to_string() } else { format!("{}s",kind) };
        Err(SqlError::new("42809",format!("ALTER action {} cannot be performed on relation \"{}\"",what,name.name))
            .with_detail(format!("This operation is not supported for {}.",plural)))
    }

    /// `owner` is false for the columns a cascading drop removes, which needs
    /// no right on their table.
    pub(super) fn alter_one(&mut self, name: &QualifiedName, action: &Alter, owner: bool) -> Result<QueryResult, SqlError> {
        if let Alter::Multiple(actions) = action {
            if actions.iter().filter(|a| matches!(a,Alter::Persistence(_))).count() > 1 {
                return Err(SqlError::new("0A000","cannot change persistence setting twice".to_string()));
            }
            let mut result = QueryResult::command("ALTER TABLE".to_string());
            for a in actions { result.notices.extend(self.alter(name,a)?.notices); }
            return Ok(result);
        }
        if let Alter::RenameIndex(id) = action { return self.alter_index(name,Some(id)); }
        let sequence = namespace::key(self.resolve_schema(name),&name.name);
        if let Some(seq) = self.objects.sequences.get(&sequence).cloned() { return self.alter_sequence_relation(seq,action); }
        if let Some(done) = self.alter_index_parameters(name,action)? { return Ok(done); }
        self.alter_kind(name,action)?;
        let mut table = self.ddl_table(name)?.clone();
        if owner { self.require_owner(table.oid,"table",&table.name)?; }
        self.guard_alter(&table,action)?;
        if let Alter::RenameConstraint(old,new) = action {
            if self.rename_trigger_constraint(&table,&old.name,&new.name)? { return Ok(QueryResult::command("ALTER TABLE".to_string())); }
        }
        if let Alter::Statistics(id,n) = action {
            table.required_column(&id.name)?;
            return self.set_statistics(table.oid,&id.name,*n);
        }
        if let Alter::AddMissing(c) = action {
            if table.column_index(&c.name.name).is_some() {
                return Ok(QueryResult::command("ALTER TABLE".to_string()).with_notice("NOTICE",
                    SqlError::new("42701",format!("column \"{}\" of relation \"{}\" already exists, skipping",c.name.name,table.name))));
            }
            return self.alter(name,&Alter::Add(c.clone()));
        }
        if let Alter::DropExisting(c,cascade) = action {
            if table.column_index(&c.name).is_none() {
                return Ok(QueryResult::command("ALTER TABLE".to_string()).with_notice("NOTICE",
                    SqlError::new("00000",format!("column \"{}\" of relation \"{}\" does not exist, skipping",c.name,table.name))));
            }
            return self.alter(name,&Alter::Drop(c.clone(),*cascade));
        }
        if let Alter::Rename(old,_) | Alter::Drop(old,_) = action {
            if let Some(mut a)=self.sec().acls.get(&table.oid).cloned() {
                if let Alter::Rename(_,new)=action {
                    for g in &mut a.items { if g.column==old.name { g.column=new.name.clone(); } }
                } else { a.items.retain(|g|g.column!=old.name); }
                self.put_acl(a)?;
            }
        }
        let old_key = table.key();
        let mut result = QueryResult::command("ALTER TABLE".to_string());
        if let Alter::ColumnType(c,..) = action {
            if let Some((_,label)) = self.column_policies(table.oid,&c.name)?.first() {
                return Err(SqlError::new("0A000","cannot alter type of a column used in a policy definition".to_string())
                    .with_detail(format!("{} depends on column \"{}\"",label,c.name)));
            }
        }
        match action {
            Alter::Drop(c,_) => self.statistics_column_dropped(table.oid,&c.name)?,
            Alter::ColumnType(c,..) => self.statistics_column_changed(table.oid,&c.name,None)?,
            Alter::Rename(old,new) => self.statistics_column_changed(table.oid,&old.name,Some(&new.name))?,
            _ => {}
        }
        match action {
            Alter::Drop(c,_) | Alter::ColumnType(c,..) => self.column_changed(table.oid,&c.name,None)?,
            Alter::Rename(old,new) => {
                self.column_changed(table.oid,&old.name,Some(&new.name))?;
                self.rename_policy_column(table.oid,&old.name,&new.name)?;
                self.rename_trigger_column(table.oid,&old.name,&new.name)?;
                self.keep_columns(&table,views::Change::Names)?;
            }
            _ => {}
        }
        match action {
            Alter::Multiple(_) | Alter::RenameIndex(_) | Alter::AddMissing(_) | Alter::DropExisting(..) | Alter::Statistics(..) |
                Alter::Only(_) | Alter::Attach(..) | Alter::Detach(..) | Alter::AttachIndex(_) | Alter::Inherit(_) | Alter::NoInherit(_) | Alter::Of(_) => return Err(no_transaction()),
            Alter::ColumnType(id,ty,using,collation) => self.change_type(&mut table,id,ty,using.as_ref(),collation.as_ref())?,
            Alter::RenameConstraint(old,new) => {
                if table.rules.iter().any(|r|r.name==new.name) || table.indexes.iter().any(|x|x.spec.name==new.name) {
                    return Err(SqlError::new("42710",format!("constraint \"{}\" for relation \"{}\" already exists",new.name,table.name)));
                }
                if let Some(r) = table.rules.iter_mut().find(|r|r.name==old.name) { r.name = new.name.clone(); }
                else if let Some(x) = table.indexes.iter_mut().find(|x|x.owner!=index::Owner::None && x.spec.name==old.name) {
                    if self.relation_exists(table.schema,&new.name) {
                        return Err(SqlError::new("42P07",format!("relation \"{}\" already exists",new.name)));
                    }
                    x.spec.name = new.name.clone();
                    if x.owner==index::Owner::Primary { table.key_name = Some(new.name.clone()); }
                } else {
                    return Err(SqlError::new("42704",format!("constraint \"{}\" for table \"{}\" does not exist",old.name,table.name)));
                }
            }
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
                if c.generated.is_some() {
                    return Err(SqlError::new("42601",format!("column \"{}\" of relation \"{}\" is a generated column",c.name,table.name)));
                }
                if c.identity.is_some() { return Err(sequence::identity_error(c,false)); }
                c.default = expr.clone();
                self.resolve_default(c)?;
                self.check_default(c)?;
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
                    return Err(SqlError::new("42P16",if c.identity.is_some() {
                        format!("column \"{}\" of relation \"{}\" is an identity column",id.name,table.name)
                    } else { format!("column \"{}\" is in a primary key",id.name) }));
                }
                if *set && table.scan(&self.tx()?,self.cancel.as_deref())?.iter().any(|(_,row)| row.get(i).map_or(true,Value::is_null)) {
                    return Err(self.contains_null(&table,&id.name));
                }
                table.columns.get_mut(i).ok_or_else(no_transaction)?.not_null = *set;
            }
            Alter::Constraint(rule,invalid) => self.add_rule(&mut table,rule,*invalid)?,
            Alter::Validate(id) => self.validate_rule(&mut table,&id.name)?,
            Alter::Persistence(unlogged) => self.set_persistence(&mut table,*unlogged)?,
            Alter::Set(_) | Alter::Reset(_) | Alter::Storage(..) | Alter::Compression(..) | Alter::ColumnSet(..) | Alter::ColumnReset(..) |
                Alter::Replica(_) => self.alter_parameters(&mut table,action)?,
            Alter::Cluster(index) => self.cluster_on(&mut table,index.as_ref().map(|i| i.name.as_str()))?,
            Alter::UsingIndex { name, index, primary, mode, position } =>
                self.using_index(&mut table,name.as_deref(),index,*primary,*mode,*position)?,
            Alter::PrimaryKey { name, columns, include, position, mode } => {
                table.add_key(name.clone(), columns, *position)?;
                self.primary(&mut table,*mode,include)?;
            }
            Alter::Unique { name, columns, options } => self.unique(&mut table, name.clone(), columns, options)?,
            Alter::DropConstraint(id,missing,cascade) => {
                if let Some(i) = table.rules.iter().position(|r| r.name == id.name) {
                    table.rules.remove(i);
                } else if *missing && !table.indexes.iter().any(|x| x.owner != index::Owner::None && x.spec.name == id.name) {
                    return Ok(result.with_notice("NOTICE",SqlError::new("00000",format!(
                        "constraint \"{}\" of relation \"{}\" does not exist, skipping",id.name,table.name))));
                } else {
                    self.key_dependents(&table,&id.name,*cascade,&mut result)?;
                    if *cascade { self.drop_referencing(&mut table,&id.name,&mut result)?; }
                    self.guard_index(table.schema,&id.name)?;
                    table.drop_constraint(self.batch.get_mut().as_mut().ok_or_else(no_transaction)?, &id.name)?;
                }
            }
            Alter::Add(c) => {
                table.check_new_name(&c.name.name)?;
                self.keep_columns(&table,views::Change::Names)?;
                if table.columns.len() >= MAX_COLUMNS {
                    return Err(SqlError::new(codes::TOO_MANY_COLUMNS, format!("tables can have at most {} columns", MAX_COLUMNS)));
                }
                let column = self.make_column(table.schema,&table.name,c)?;
                self.check_default(&column)?;
                self.append_column(&mut table,column,c.not_null)?;
                if c.primary_key {
                    table.add_key(c.key_name.clone(), &[c.name.clone()], c.name.position)?;
                    self.primary(&mut table,c.primary_mode,&[])?;
                }
                if c.unique { self.unique(&mut table, c.unique_name.clone(), &[c.name.clone()],&c.options)?; }
                for rule in &c.constraints { self.add_rule(&mut table,rule,false)?; }
            }
            Alter::Rename(old, new) => {
                let i = table.column_index(&old.name).ok_or_else(|| SqlError::new(codes::UNDEFINED_COLUMN,
                    format!("column \"{}\" does not exist", old.name)))?;
                table.check_new_name(&new.name)?;
                for (child,rule,_) in self.incoming(&old_key) {
                    let t = if child==old_key { &mut table } else { self.tables.get_mut(&child).ok_or_else(no_transaction)? };
                    if let Some(r) = t.rules.iter_mut().find(|r|r.name==rule) {
                        if let constraints::Test::Foreign(f) = &mut r.test { rename(&mut f.keys,&old.name,&new.name); }
                    }
                    if child!=old_key { t.save(self.batch.get_mut().as_mut().ok_or_else(no_transaction)?)?; }
                }
                for r in &mut table.rules {
                    if let constraints::Test::Foreign(f) = &mut r.test {
                        rename(&mut f.columns,&old.name,&new.name);
                        if let Action::SetNull(ids) | Action::SetDefault(ids) = &mut f.delete {
                            for id in ids.iter_mut().filter(|id| id.name == old.name) { id.name = new.name.clone(); }
                        }
                    }
                }
                for mut seq in self.owned_sequences(&old_key,Some(&old.name)) {
                    seq.owner = Some((old_key.clone(),new.name.clone()));
                    seq.save(self)?;
                }
                if let Some(c) = table.columns.get_mut(i) { c.name = new.name.clone(); }
                table.rename_stored(&old.name,&new.name,false);
            }
            Alter::RenameRelation(new) => {
                if self.relation_exists(table.schema,&new.name) {
                    return Err(SqlError::new("42P07",format!("relation \"{}\" already exists",new.name)));
                }
                table.rename_stored(&name.name,&new.name,true);
                table.name = new.name.clone();
                let new_key = table.key();
                for mut seq in self.owned_sequences(&old_key,None) {
                    if let Some((owner,_)) = &mut seq.owner { *owner = new_key.clone(); }
                    seq.save(self)?;
                }
                for (child,rule,_) in self.incoming(&old_key) {
                    let t = if child==old_key { &mut table } else { self.tables.get_mut(&child).ok_or_else(no_transaction)? };
                    if let Some(r)=t.rules.iter_mut().find(|r|r.name==rule) {
                        if let constraints::Test::Foreign(f)=&mut r.test { f.parent = new_key.clone(); }
                    }
                    if child!=old_key { t.save(self.batch.get_mut().as_mut().ok_or_else(no_transaction)?)?; }
                }
            }
            Alter::Drop(old,cascade) => {
                let mut gone = sequence::Gone::default();
                gone.column = Some((table.oid,old.name.clone()));
                let owned: Vec<u32> = self.owned_sequences(&old_key,Some(&old.name)).iter().map(|s| s.id).collect();
                let mut found = views::Cascade::default();
                self.drop_dependents(&owned,&gone,*cascade,&mut found)?;
                self.dependents(&table,Some(&old.name),*cascade,&gone,&mut found)?;
                let root = format!("column {} of table {}",old.name,table.name);
                let mut policies = Vec::new();
                for (id,label) in self.column_policies(table.oid,&old.name)? {
                    found.add_at(id,label.clone(),&root);
                    policies.push(sequence::Found { what: sequence::Dependent::Policy { id },label,on: root.clone() });
                }
                for (id,trigger) in self.column_triggers(table.oid,&old.name)? {
                    let label = format!("trigger {} on table {}",trigger,self.reg_name(2205,table.oid));
                    found.add_at(id,label.clone(),&root);
                    policies.push(sequence::Found { what: sequence::Dependent::Trigger { table: table.oid,name: trigger },label,on: root.clone() });
                }
                for (child,id,rule) in self.needing(&table,&old.name) {
                    let label = format!("constraint {} on table {}",rule,self.reg_name(2205,child));
                    found.add_at(id,label.clone(),&root);
                    for (table,rule) in self.copies(child,&rule) {
                        policies.push(sequence::Found { what: sequence::Dependent::Check { table,rule },label: label.clone(),on: root.clone() });
                    }
                    policies.push(sequence::Found { what: sequence::Dependent::Check { table: child,rule },label,on: root.clone() });
                }
                // An exclusion constraint needs the columns that its expressions
                // and predicate read; the loop below drops it with them.
                if let Some(i) = table.column_index(&old.name) {
                    for x in table.indexes.iter().filter(|x| x.extra.options.exclude) {
                        if x.extra.expressions.values().chain(x.extra.predicate.iter()).any(|(_,b)| constraints::references(b).contains(&i)) {
                            found.add_at(x.oid,format!("constraint {} on table {}",x.spec.name,self.reg_name(2205,table.oid)),&root);
                        }
                    }
                }
                if *cascade { self.remove_dependents(policies)?; }
                found.finish(*cascade,Some(&root),&mut result)?;
                // A default elsewhere in this table may just have been removed.
                table = self.tables.get(&old_key).cloned().ok_or_else(no_transaction)?;
                let index = table.required_column(&old.name)?;
                if let Some(col) = table.dependent(index) {
                    if !cascade {
                        let mut e = SqlError::new("2BP01",format!("cannot drop column {} of table {} because other objects depend on it",old.name,table.name))
                            .with_detail(format!("column {} of table {} depends on column {} of table {}",col,table.name,old.name,table.name));
                        e.hint = Some("Use DROP ... CASCADE to drop the dependent objects too.".to_string());
                        return Err(e);
                    }
                    let mut drops = Vec::new();
                    for (n,b) in &table.generated {
                        if constraints::references(b).contains(&index) {
                            let name = table.columns.get(*n).ok_or_else(no_transaction)?.name.clone();
                            drops.push(Alter::Drop(sql::Ident {name,position:0},false));
                        }
                    }
                    drops.push(action.clone());
                    let inner = self.alter_as(name,&Alter::Multiple(drops),owner)?;
                    result.notices.extend(inner.notices);
                    return Ok(result.with_notice("NOTICE",SqlError::new("00000",format!("drop cascades to column {} of table {}",col,table.name))));
                }
                self.drop_rule_column(table.oid,index)?;
                self.keep_columns(&table,views::Change::Drop(index))?;
                let rules = self.rules_of(&table,&old.name)?;
                table.rules.retain(|r| !rules.contains(&r.name));
                self.drop_owned_sequences(&old_key,Some(&old.name))?;
                for mut x in std::mem::take(&mut table.indexes) {
                    if x.keys.contains(&index) || x.extra.include.contains(&index) ||
                        x.extra.expressions.values().chain(x.extra.predicate.iter()).any(|(_,b)|constraints::references(b).contains(&index)) {
                        table.comments.remove(&(x.oid,0));
                        self.batch.get_mut().as_mut().ok_or_else(no_transaction)?.drop_relation(x.oid)?;
                    } else {
                        for i in x.keys.iter_mut().chain(&mut x.extra.include) { if *i != index::EXPR && *i > index { *i -= 1; } }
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
                for p in table.part.key.iter_mut().flat_map(|k| &mut k.parts) {
                    if p.slot != index::EXPR && p.slot > index { p.slot = p.slot.saturating_sub(1); }
                }
                table.rebind()?;
                let rows = table.scan(&self.tx()?, self.cancel.as_deref())?;
                for (tid, mut row) in rows {
                    self.check_cancel()?;
                    if index < row.len() { row.remove(index); }
                    let row = table.keyed(self,&row)?;
                    table.rewrite(self.batch.try_borrow_mut().map_err(|_|no_transaction())?.as_mut().ok_or_else(no_transaction)?,self, tid, &row)?;
                }
            }
        }
        table.rebind()?;
        table.tidy();
        table.save(self.batch.get_mut().as_mut().ok_or_else(no_transaction)?)?;
        self.tables.remove(&old_key);
        self.tables.insert(table.key(), table);
        Ok(result)
    }
}

impl Engine {
    /// Add a column and give the rows that are there its default.
    pub(super) fn append_column(&self, table: &mut Table, column: ColumnDef, required: bool) -> Result<(), SqlError> {
        let name = column.name.clone();
        let plain = column.generated.is_none();
        let default = self.column_default(&column)?;
        table.columns.push(column);
        self.settle_generated(table)?;
        table.bind_generated().map_err(|mut e| { e.position = None; e })?;
        let rows = table.scan(&self.tx()?, self.cancel.as_deref())?;
        for (tid, mut row) in rows {
            self.check_cancel()?;
            let value = eval(&Execution::new(self), &default, &[], &[])?;
            if plain && value.is_null() && required { return Err(self.contains_null(table,&name)); }
            row.push(value);
            table.generate(self,&mut row)?;
            let row = check_row(table, row,&self.visibility(table,&[]))?;
            let row = table.keyed(self,&row)?;
            table.rewrite(self.batch.try_borrow_mut().map_err(|_|no_transaction())?.as_mut().ok_or_else(no_transaction)?,self, tid, &row)?;
        }
        Ok(())
    }
}

fn rename(names: &mut [String], old: &str, new: &str) {
    for n in names.iter_mut().filter(|n| *n == old) { *n = new.to_string(); }
}

impl Table {
    pub(super) fn check_new_name(&self, name: &str) -> Result<(), SqlError> {
        crate::system_columns::reserved(name)?;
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

    pub(super) fn add_key(&mut self, name: Option<String>, columns: &[sql::Ident], at: usize) -> Result<(), SqlError> {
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

impl Engine {
    /// Views, triggers and policies keep a column's type from changing.
    fn fixed_type(&self,t:&Table,col:&str) -> Result<(),SqlError> {
        let view = self.tables.values().filter(|x| x.view.as_ref().map_or(false,|v| v.dependencies.contains(&t.oid) && self.view_uses(x.oid,v,t,col)))
            .min_by_key(|x| x.oid).map(|x| ("by a view or rule",format!("rule _RETURN on {} {}",x.kind(),self.reg_name(2205,x.oid))));
        let trigger = || -> Result<_,SqlError> { Ok(self.column_triggers(t.oid,col)?.into_iter().next()
            .map(|(_,name)| ("in a trigger definition",format!("trigger {} on table {}",name,self.reg_name(2205,t.oid))))) };
        let policy = || -> Result<_,SqlError> { Ok(self.column_policies(t.oid,col)?.into_iter().next()
            .map(|(_,label)| ("in a policy definition",label))) };
        let mut user = view;
        if user.is_none() { user = trigger()?; }
        if user.is_none() { user = policy()?; }
        let Some((how,label)) = user else { return Ok(()); };
        Err(SqlError::new("0A000",format!("cannot alter type of a column used {}",how))
            .with_detail(format!("{} depends on column \"{}\"",label,col)))
    }

    /// Evaluate USING against the old descriptor. Build trees from final
    /// tuples so a permutation of unique keys has no transient conflicts.
    fn change_type(&mut self,t:&mut Table,id:&sql::Ident,ty:&sql::TypeName,using:Option<&sql::Expr>,
        collation:Option<&sql::Ident>) -> Result<(),SqlError> {
        let i = t.required_column(&id.name)?;
        if let Some(name) = t.dependent(i) {
            return Err(SqlError::new("0A000","cannot alter type of a column used by a generated column".to_string())
                .with_detail(format!("Column \"{}\" is used by generated column \"{}\".",id.name,name)));
        }
        self.fixed_type(t,&id.name)?;
        let rules = self.rules_of(t,&id.name)?;
        let split = t.part.key.is_some() || t.part.parent.is_some();
        if split && !self.needing(t,&id.name).is_empty() {
            return Err(SqlError::new("0A000","changing the type of a partitioned table's column that a foreign key references is not supported".to_string()));
        }
        let (target,max,domain) = self.declared_column(ty)?;
        let mut c = t.columns.get(i).ok_or_else(no_transaction)?.clone();
        let value = match using {
            Some(e) => self.settled(t,e,"transform expression")?.1,
            None => Bound::new(Kind::Column(i),c.ty,id.position),
        };
        c.collation = match collation {
            Some(n) => self.column_collation(Some(&n.name),target)?,
            None => self.domain_collation(domain)?,
        };
        c.ty = target;
        c.max_length = max;
        c.domain = domain;
        c.dimensions = ty.dimensions;
        self.check_default(&c)?;
        let b = Binder::new(None,"ALTER TABLE").assign(value,&c).map_err(|_|SqlError::new("42804",
            format!("column \"{}\" cannot be cast automatically to type {}",id.name,target.name())))?;
        *t.columns.get_mut(i).ok_or_else(no_transaction)? = c;
        t.rebind()?;
        // An index over the column may now read a user type as text.
        for x in &t.indexes {
            for (clause,(_,b)) in x.extra.expressions.values().map(|e| ("index expression",e))
                .chain(x.extra.predicate.iter().map(|e| ("index predicate",e))) {
                if constraints::references(b).contains(&i) && stored_types::text_conversion(b) {
                    return Err(stored::volatility_error(clause));
                }
            }
        }
        let mut again: Vec<_> = t.rules.iter().filter(|r| rules.contains(&r.name)).collect();
        again.sort_by_key(|r| r.oid);
        for r in again {
            if let constraints::Test::Check(e) = &r.test {
                self.bound_check(t,e).map_err(|mut e| { e.position = None; e })?;
            }
        }
        let rows = t.scan(&self.tx()?,self.cancel.as_deref())?;
        for (tid,mut row) in rows {
            self.check_cancel()?;
            let next = eval(&Execution::new(self),&b,&row,&[])?;
            if domain!=0 { self.check_domain(domain,&next)?; }
            *row.get_mut(i).ok_or_else(no_transaction)? = next;
            t.generate(self,&mut row)?;
            let row = check_row(t,row,&self.visibility(t,&[]))?;
            self.batch.get_mut().as_mut().ok_or_else(no_transaction)?.update(t.oid,tid,&row)?;
        }
        for n in 0..t.indexes.len() { self.rebuild(t,n)?; }
        let col = t.columns.get(i).ok_or_else(no_transaction)?.name.clone();
        self.recheck_column(t,&col,&rules)
    }
}

impl Table {
    pub(super) fn dependent(&self,i:usize) -> Option<String> {
        self.generated.iter().find(|(_,b)|constraints::references(b).contains(&i))
            .and_then(|(n,_)|self.columns.get(*n)).map(|c|c.name.clone())
    }

    pub(super) fn rename_stored(&mut self,old:&str,new:&str,relation:bool) {
        let mut pending:Vec<_> = self.columns.iter_mut().filter_map(|c|c.generated.as_mut()).collect();
        for x in &mut self.indexes {
            pending.extend(x.extra.expressions.values_mut().chain(x.extra.predicate.iter_mut()).map(|(e,_)|e));
        }
        for r in &mut self.rules {
            if let constraints::Test::Check(e) = &mut r.test { pending.push(e); }
        }
        for p in self.part.key.iter_mut().flat_map(|k| &mut k.parts) { pending.extend(p.expr.as_mut().map(|(e,_)| e)); }
        rename_columns(pending,old,new,relation);
    }

    pub(super) fn rebind(&mut self) -> Result<(),SqlError> {
        self.bind_generated()?;
        let mut key = self.part.key.take();
        for (e,b) in key.iter_mut().flat_map(|k| &mut k.parts).filter_map(|p| p.expr.as_mut()) {
            *b = self.stored(e,"partition key expression",None,None)?;
        }
        self.part.key = key;
        let mut indexes = std::mem::take(&mut self.indexes);
        for x in &mut indexes {
            if let Some((e,b)) = &mut x.extra.predicate { *b = self.stored(e,"index predicate",None,None)?; }
            if let Some(access) = x.extra.access.clone() {
                let mut types = Vec::new();
                let mut declared = Vec::new();
                for (n,&k) in x.keys.iter().enumerate() {
                    if let Some((e,b)) = x.extra.expressions.get_mut(&n) {
                        *b = self.stored(e,"index expression",None,None)?;
                        types.push(b.ty);
                        declared.push(b.wire().and_then(|d| crate::builtin_domains::gin_input(d,b.ty)));
                    } else {
                        let c = self.columns.get(k).ok_or_else(no_transaction)?;
                        types.push(c.ty);
                        declared.push(crate::builtin_domains::gin_input(c.domain,c.ty));
                    }
                }
                let access = crate::methods::retyped(&access,&types,&declared)?;
                if !crate::methods::stored(&access,&types) {
                    return Err(SqlError::new("0A000",format!("cannot change the type of a column used by {} index \"{}\"",
                        access.method.name(),x.spec.name)));
                }
                x.spec.columns = access.spec(&types);
                x.extra.access = Some(std::sync::Arc::new(access));
                continue;
            }
            for (n,(&k,col)) in x.keys.iter().zip(&mut x.spec.columns).enumerate() {
                if let Some((e,b)) = x.extra.expressions.get_mut(&n) {
                    *b = self.stored(e,"index expression",None,None)?;
                    col.ty = b.ty;
                } else { col.ty = self.columns.get(k).ok_or_else(no_transaction)?.ty; }
                if let Some(&class) = x.extra.classes.get(&n) { syscat::methods::check_class(class,col.ty)?; }
            }
        }
        self.indexes = indexes;
        Ok(())
    }
}

/// Follow a new name of a column, or with `relation` of a table.
pub(super) fn rename_columns(expressions: Vec<&mut sql::Expr>, old: &str, new: &str, relation: bool) {
    let mut pending = expressions;
    while let Some(e) = pending.pop() {
        if let ExprKind::Column { table,name } = &mut e.kind {
            if relation {
                if let Some(t) = table.as_mut() {
                    // A qualified reference keeps its schema and database parts.
                    let (head,last) = t.rsplit_once('\0').map_or(("",t.as_str()),|(h,l)|(h,l));
                    if last==old { *t = if head.is_empty() { new.to_string() } else { format!("{}\0{}",head,new) }; }
                }
            } else if name==old { *name = new.to_string(); }
        }
        views::children(e,&mut pending,&mut Vec::new());
    }
}

impl Engine {
    /// An existing row holds a NULL where a column may no longer have one.
    pub(super) fn contains_null(&self, table: &Table, column: &str) -> SqlError {
        SqlError::new(codes::NOT_NULL_VIOLATION, format!("column \"{}\" of relation \"{}\" contains null values", column, table.name))
            .with_column(self.space_name(table.schema), &table.name, column)
    }
}
