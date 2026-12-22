//! `CREATE TABLE .. PARTITION OF`, `ATTACH` and `DETACH PARTITION`, and how
//! a change to a partitioned table reaches its partitions.
//!
//! A partition owns its indexes and constraints. An index remembers the name
//! of the parent's index it belongs to; a rule is the parent's when the
//! parent has the same one, so nothing else needs to be kept in step.
use super::*;
use constraints::{Rule,Test};
use index::{Index,Owner};
use parameters::Settings;
use partitions::{Part,Span};
use sql::{Alter,IdentityChange,PartitionBound};

const ONLY: &str = "Do not specify the ONLY keyword.";

fn hinted(code: &'static str, message: String) -> SqlError {
    let mut e = SqlError::new(code,message);
    e.hint = Some(ONLY.to_string());
    e
}

/// Whether a partition's rule is the one its parent hands down.
pub(super) fn inherits(parent: &Rule, child: &Rule) -> bool {
    match (&parent.test,&child.test) {
        (Test::Check(_),Test::Check(_)) => parent.name == child.name,
        (Test::Foreign(a),Test::Foreign(b)) => a.parent == b.parent && a.columns == b.columns && a.keys == b.keys &&
            a.mode == b.mode && a.full == b.full && a.delete == b.delete && a.update == b.update,
        _ => false,
    }
}

/// Whether two indexes of tables with the same columns are alike.
fn alike(a: &Index, b: &Index) -> bool {
    let bounds = |x: &Index| -> Vec<Bound> { x.extra.expressions.values().chain(&x.extra.predicate).map(|(_,b)| b.clone()).collect() };
    let access = match (&a.extra.access,&b.extra.access) {
        (None,None) => true,
        (Some(a),Some(b)) => a.method.code() == b.method.code() && a.classes == b.classes && a.operators == b.operators,
        _ => false,
    };
    access && a.keys == b.keys && a.spec.unique == b.spec.unique && a.spec.columns == b.spec.columns &&
        a.extra.include == b.extra.include && a.extra.classes == b.extra.classes && a.extra.options == b.extra.options &&
        a.extra.expressions.len() == b.extra.expressions.len() && a.extra.predicate.is_some() == b.extra.predicate.is_some() &&
        bounds(a) == bounds(b) && (a.owner == Owner::None || a.owner == b.owner)
}

impl Engine {
    /// The name that finds a table whatever the search path is.
    pub(super) fn table_name(&self, t: &Table) -> QualifiedName {
        QualifiedName { name:t.name.clone(),schema:Some(self.space_name(t.schema).to_string()),position:0 }
    }

    pub(super) fn keep_table(&mut self, t: Table) -> Result<(),SqlError> {
        t.save(self.batch.get_mut().as_mut().ok_or_else(no_transaction)?)?;
        self.tables.insert(t.key(),t);
        Ok(())
    }

    /// The parent of a partition.
    pub(super) fn parent(&self, t: &Table) -> Option<&Table> {
        let (oid,_) = t.part.parent.as_ref()?;
        self.tables.values().find(|p| p.oid == *oid)
    }

    /// Whether a partition has this rule from its parent.
    pub(super) fn handed_down(&self, t: &Table, rule: &Rule) -> bool {
        self.parent(t).map_or(false,|p| self.model(p,rule).is_some())
    }

    /// The rule of `parent` that a partition's rule comes from.
    pub(super) fn model<'a>(&self, parent: &'a Table, rule: &Rule) -> Option<&'a Rule> {
        parent.rules.iter().find(|r| inherits(r,rule))
    }

    /// Give a partition the rules and indexes of its parent that it lacks.
    fn inherit(&mut self, parent: &Table, child: &mut Table) -> Result<(),SqlError> {
        for rule in &parent.rules {
            if let Some(own) = child.rules.iter().find(|r| inherits(rule,r)) {
                if let (Test::Check(a),Test::Check(b)) = (&rule.test,&own.test) {
                    if constraints::check(parent,a,None)? != constraints::check(child,b,None)? {
                        return Err(SqlError::new("42804",format!("child table \"{}\" has different definition for check constraint \"{}\"",child.name,rule.name)));
                    }
                }
                continue;
            }
            let taken = |n: &str| child.rules.iter().any(|r| r.name == n) ||
                child.indexes.iter().any(|x| x.owner != Owner::None && x.spec.name == n);
            let mut name = rule.name.clone();
            if taken(&name) {
                let Test::Foreign(f) = &rule.test else {
                    return Err(SqlError::new("42710",format!("constraint \"{}\" for relation \"{}\" already exists",name,child.name)));
                };
                let mut n = 0usize;
                while taken(&name) {
                    let suffix = if n == 0 { "fkey".to_string() } else { format!("fkey{}",n) };
                    name = index::generated(&child.name,&f.columns.join("_"),&suffix);
                    n = n.checked_add(1).ok_or_else(no_transaction)?;
                }
            }
            let oid = self.batch.get_mut().as_mut().ok_or_else(no_transaction)?.catalog_oid()?;
            child.rules.push(Rule { oid,name:name.clone(),valid:false,alone:false,test:rule.test.clone() });
            child.rules.sort_by(|a,b| a.name.cmp(&b.name));
            child.rename_stored(&parent.name,&child.name.clone(),true);
            if rule.valid { self.validate_rule(child,&name)?; }
        }
        for x in &parent.indexes { self.adopt(parent,x,child)?; }
        Ok(())
    }

    /// Give a partition its part of one index: an index of its own that is
    /// alike, or a new one.
    fn adopt(&mut self, parent: &Table, x: &Index, child: &mut Table) -> Result<(),SqlError> {
        if child.indexes.iter().any(|c| c.extra.parent.as_ref() == Some(&x.spec.name)) { return Ok(()); }
        if let Some(own) = child.indexes.iter_mut().find(|c| c.extra.parent.is_none() && alike(x,c)) {
            own.extra.parent = Some(x.spec.name.clone());
            return Ok(());
        }
        let order = x.keys.iter().enumerate().map(|(n,&slot)| {
            let c = if x.extra.access.is_some() { None } else { x.spec.columns.get(n) };
            (slot,c.map_or(false,|c| c.desc),c.map_or(false,|c| c.nulls_first))
        }).collect();
        let mut extra = x.extra.clone();
        extra.clustered = false;
        extra.replica = false;
        extra.parent = Some(x.spec.name.clone());
        if x.owner == Owner::Primary {
            if !child.primary_key.is_empty() {
                return Err(SqlError::new(codes::INVALID_TABLE_DEFINITION,format!("multiple primary keys for table \"{}\" are not allowed",child.name)));
            }
            child.primary_key = x.keys.clone();
            for &slot in &x.keys { child.columns.get_mut(slot).ok_or_else(no_transaction)?.not_null = true; }
        }
        self.build(child,None,order,x.spec.unique || x.owner != Owner::None,x.owner,extra)?;
        child.rename_stored(&parent.name,&child.name.clone(),true);
        Ok(())
    }

    /// Bring every table under `key` up to date with its parent.
    pub(super) fn spread(&mut self, key: &str) -> Result<(),SqlError> {
        let parent = self.tables.get(key).ok_or_else(no_transaction)?.clone();
        for mut child in self.partitions(&parent).into_iter().cloned().collect::<Vec<_>>() {
            self.check_cancel()?;
            self.inherit(&parent,&mut child)?;
            let key = child.key();
            self.keep_table(child)?;
            self.spread(&key)?;
        }
        Ok(())
    }

    /// `CREATE TABLE .. PARTITION OF`.
    pub(super) fn create_partition(&mut self, s: &CreateTable, of: &(QualifiedName,PartitionBound), schema: u32) -> Result<QueryResult,SqlError> {
        let name = s.name.name.clone();
        let parent = self.ddl_table(&of.0)?.clone();
        self.require_owner(parent.oid,"table",&parent.name)?;
        if parent.part.key.is_none() { return Err(SqlError::new("42P17",format!("\"{}\" is not partitioned",parent.name))); }
        if (schema == temporary::TEMP) != (parent.schema == temporary::TEMP) {
            return Err(SqlError::new("42809",if schema == temporary::TEMP {
                format!("cannot create a temporary relation as partition of permanent relation \"{}\"",parent.name)
            } else { format!("cannot create a permanent relation as partition of temporary relation \"{}\"",parent.name) }));
        }
        let mut columns = parent.columns.clone();
        for (n,c) in s.columns.iter().enumerate() {
            let slot = parent.column_index(&c.name.name).ok_or_else(||
                SqlError::new("42703",format!("column \"{}\" does not exist",c.name.name)))?;
            if s.columns.iter().take(n).any(|o| o.name.name == c.name.name) {
                return Err(SqlError::new("42701",format!("column \"{}\" specified more than once",c.name.name)));
            }
            let col = columns.get_mut(slot).ok_or_else(no_transaction)?;
            if c.identity.is_some() { return Err(SqlError::new("0A000","identity columns are not supported on partitions".to_string())); }
            if let Some(e) = &c.generated {
                if col.generated.is_none() {
                    let mut e = SqlError::new("42611",format!("child column \"{}\" specifies generation expression",col.name));
                    e.hint = Some("A child table column cannot be generated unless its parent column is.".to_string());
                    return Err(e);
                }
                col.generated = Some(e.clone());
            }
            if let Some(e) = &c.default {
                if col.generated.is_some() {
                    return Err(SqlError::new("42611",format!("column \"{}\" inherits from generated column but specifies default",col.name)));
                }
                col.default = Some(e.clone());
                col.identity = None;
                self.resolve_default(col)?;
                alter::validate_default(col)?;
            }
            col.not_null |= c.not_null;
        }
        if self.relation_exists(schema,&name) {
            return Err(SqlError::new(codes::DUPLICATE_TABLE,format!("relation \"{}\" already exists",name)));
        }
        let span = self.bind_span(&parent,&of.1,&name)?;
        self.guard_default(&parent,&span)?;
        let tx = self.batch.get_mut().as_mut().ok_or_else(no_transaction)?;
        let oid = if schema == temporary::TEMP { tx.temp.create()? } else { tx.create_relation()? };
        let mut table = Table { unlogged:s.unlogged,generated:Vec::new(),rules:Vec::new(),view:None,schema,
            owner:self.sec().name(self.uid()).to_string(),comments:BTreeMap::new(),key_name:None,name,oid,columns,
            primary_key:Vec::new(),indexes:Vec::new(),part:Part { parent:Some((parent.oid,span)),..Default::default() },
            settings:Settings { options:parameters::heap(&s.parameters)?,..Default::default() } };
        self.settle_generated(&mut table)?;
        table.bind_generated()?;
        if let Some(by) = &s.partition { table.part.key = Some(self.bind_key(&table,by)?); }
        self.inherit(&parent,&mut table)?;
        let own: Vec<sql::Ident> = match &s.primary_key {
            Some(key) => key.clone(),
            None => s.columns.iter().filter(|c| c.primary_key).map(|c| c.name.clone()).collect(),
        };
        if !own.is_empty() {
            table.add_key(s.key_name.clone().or_else(|| s.columns.iter().find_map(|c| c.key_name.clone())),&own,0)?;
            self.primary(&mut table,s.primary_mode.or_else(|| s.columns.iter().find_map(|c| c.primary_mode)),&s.primary_include)?;
        }
        table.rename_stored(&parent.name,&table.name.clone(),true);
        self.finish_table(table,s,&[])
    }

    /// The columns and rules a table needs before it can become a partition.
    fn compatible_partition(&self, parent: &Table, child: &Table) -> Result<(),SqlError> {
        if let Some(c) = child.columns.iter().find(|c| parent.column_index(&c.name).is_none()) {
            return Err(SqlError::new("42804",format!("table \"{}\" contains column \"{}\" not found in parent \"{}\"",child.name,c.name,parent.name))
                .with_detail("The new partition may contain only the columns present in parent.".to_string()));
        }
        if let Some(c) = child.columns.iter().find(|c| c.identity.is_some()) {
            return Err(SqlError::new("42P17",format!("table \"{}\" being attached contains an identity column \"{}\"",child.name,c.name))
                .with_detail("The new partition may not contain an identity column.".to_string()));
        }
        for c in &parent.columns {
            let Some(own) = child.column_index(&c.name).and_then(|i| child.columns.get(i)) else {
                return Err(SqlError::new("42804",format!("child table is missing column \"{}\"",c.name)));
            };
            if own.ty != c.ty || own.max_length != c.max_length || own.domain != c.domain {
                return Err(SqlError::new("42804",format!("child table \"{}\" has different type for column \"{}\"",child.name,c.name)));
            }
            if c.not_null && !own.not_null {
                return Err(SqlError::new("42804",format!("column \"{}\" in child table must be marked NOT NULL",c.name)));
            }
            if c.generated.is_some() != own.generated.is_some() {
                return Err(SqlError::new("42804",format!("column \"{}\" in child table must {}be a generated column",
                    c.name,if c.generated.is_some() { "" } else { "not " })));
            }
        }
        if parent.columns.iter().zip(&child.columns).any(|(a,b)| a.name != b.name) {
            return Err(SqlError::new("0A000",format!("cannot attach table \"{}\" because its columns are in another order than those of \"{}\"",child.name,parent.name)));
        }
        for rule in &parent.rules {
            if matches!(rule.test,Test::Check(_)) && !child.rules.iter().any(|r| inherits(rule,r)) {
                return Err(SqlError::new("42804",format!("child table is missing constraint \"{}\"",rule.name)));
            }
        }
        Ok(())
    }

    fn attach_partition(&mut self, parent: &Table, name: &QualifiedName, bound: &PartitionBound) -> Result<QueryResult,SqlError> {
        if parent.part.key.is_none() { return Err(SqlError::new("42P17",format!("table \"{}\" is not partitioned",parent.name))); }
        let mut child = self.ddl_table(name)?.clone();
        self.require_owner(child.oid,"table",&child.name)?;
        if child.kind() != "table" {
            return Err(SqlError::new("42809",format!("ALTER action ATTACH PARTITION cannot be performed on relation \"{}\"",child.name))
                .with_detail(format!("This operation is not supported for {}s.",child.kind())));
        }
        if child.part.parent.is_some() { return Err(SqlError::new("42809",format!("\"{}\" is already a partition",child.name))); }
        if !child.part.inherits.is_empty() { return Err(SqlError::new("42809","cannot attach inheritance child as partition".to_string())); }
        if !self.heirs(&child).is_empty() { return Err(SqlError::new("42809","cannot attach inheritance parent as partition".to_string())); }
        child.part.heirs = false;
        if child.oid == parent.oid || self.above(parent).iter().any(|t| t.oid == child.oid) {
            return Err(SqlError::new("42P07","circular inheritance not allowed".to_string())
                .with_detail(format!("\"{}\" is already a child of \"{}\".",parent.name,child.name)));
        }
        if (child.schema == temporary::TEMP) != (parent.schema == temporary::TEMP) {
            let (a,b) = if child.schema == temporary::TEMP { ("temporary","permanent") } else { ("permanent","temporary") };
            return Err(SqlError::new("42809",format!("cannot attach a {} relation as partition of {} relation \"{}\"",a,b,parent.name)));
        }
        self.compatible_partition(parent,&child)?;
        self.guard_triggers(parent,&child)?;
        let span = self.bind_span(parent,bound,&child.name)?;
        child.part.parent = Some((parent.oid,span.clone()));
        for (c,p) in child.columns.iter_mut().zip(&parent.columns) {
            if p.identity.is_some() { c.identity = p.identity; c.default = p.default.clone(); }
        }
        // Its own rows must be within the new bounds, and the default
        // partition must hold none of them.
        self.inherit(parent,&mut child)?;
        let key = child.key();
        self.guard_default(parent,&span)?;
        self.keep_table(child)?;
        let child = self.tables.get(&key).ok_or_else(no_transaction)?;
        let fences = self.fences(child)?;
        for leaf in self.leaves(child) {
            for (_,row) in leaf.scan(&*self.tx()?,self.cancel.as_deref())? {
                self.check_cancel()?;
                for (node,part) in &fences {
                    if node.find(self,&row)? != Some(*part) {
                        return Err(SqlError::new("23514",format!("partition constraint of relation \"{}\" is violated by some row",leaf.name))
                            .with_constraint(self.space_name(leaf.schema),&leaf.name,""));
                    }
                }
            }
        }
        self.spread(&key)?;
        Ok(QueryResult::command("ALTER TABLE".to_string()))
    }

    fn detach_partition(&mut self, parent: &Table, name: &QualifiedName, concurrently: bool) -> Result<QueryResult,SqlError> {
        if parent.part.key.is_none() { return Err(SqlError::new("42P17",format!("table \"{}\" is not partitioned",parent.name))); }
        let mut child = self.ddl_table(name)?.clone();
        if child.part.parent.as_ref().map(|p| p.0) != Some(parent.oid) {
            return Err(SqlError::new("42P01",format!("relation \"{}\" is not a partition of relation \"{}\"",child.name,parent.name)));
        }
        if concurrently {
            self.standalone("ALTER TABLE ... DETACH CONCURRENTLY")?;
            if self.partitions(parent).iter().any(|c| matches!(c.part.parent,Some((_,Span::Default)))) {
                return Err(SqlError::new("55000","cannot detach partitions concurrently when a default partition exists".to_string()));
            }
        }
        self.guard_referenced(parent,&child)?;
        child.part.parent = None;
        for c in &mut child.columns { if c.identity.take().is_some() { c.default = None; } }
        for x in &mut child.indexes { x.extra.parent = None; }
        self.keep_table(child)?;
        Ok(QueryResult::command("ALTER TABLE".to_string()))
    }

    /// `ALTER INDEX parent ATTACH PARTITION child`.
    fn attach_index(&mut self, name: &QualifiedName, child: &QualifiedName) -> Result<QueryResult,SqlError> {
        let find = |db: &Engine, name: &QualifiedName| {
            db.known_schema(name)?;
            let schema = db.resolve_schema(name);
            db.tables.values().filter(|t| t.schema == schema)
                .find_map(|t| t.indexes.iter().position(|x| x.spec.name == name.name).map(|n| (t.clone(),n)))
                .ok_or_else(|| SqlError::new("42P01",format!("relation \"{}\" does not exist",name.name)))
        };
        let (parent,p) = find(self,name)?;
        let (mut table,c) = find(self,child)?;
        self.require_owner(parent.oid,"index",&name.name)?;
        self.require_owner(table.oid,"index",&child.name)?;
        let x = parent.indexes.get(p).ok_or_else(no_transaction)?;
        let done = QueryResult::command("ALTER INDEX".to_string());
        let refuse = |code: &'static str, detail: String| Err(SqlError::new(code,format!(
            "cannot attach index \"{}\" as a partition of index \"{}\"",child.name,name.name)).with_detail(detail));
        if table.part.parent.as_ref().map(|p| p.0) != Some(parent.oid) {
            return refuse("55000",format!("Index \"{}\" is not an index on any partition of table \"{}\".",child.name,parent.name));
        }
        let own = table.indexes.get(c).ok_or_else(no_transaction)?;
        if own.extra.parent.as_ref() == Some(&x.spec.name) { return Ok(done); }
        if own.extra.parent.is_some() {
            return refuse("55000",format!("Index \"{}\" is already attached to another index.",child.name));
        }
        if table.indexes.iter().any(|o| o.extra.parent.as_ref() == Some(&x.spec.name)) {
            return refuse("55000",format!("Another index is already attached for partition \"{}\".",table.name));
        }
        if !alike(x,own) {
            if x.owner != Owner::None && x.owner != own.owner {
                return refuse("42P17",format!("The index \"{}\" belongs to a constraint in table \"{}\" but no constraint exists for index \"{}\".",
                    name.name,parent.name,child.name));
            }
            return refuse("42P17","The index definitions do not match.".to_string());
        }
        table.indexes.get_mut(c).ok_or_else(no_transaction)?.extra.parent = Some(x.spec.name.clone());
        self.keep_table(table)?;
        Ok(done)
    }

    /// Follow a new name of a partitioned table's index.
    pub(super) fn relink(&mut self, parent: u32, old: &str, new: &str) -> Result<(),SqlError> {
        let linked: Vec<Table> = self.tables.values().filter(|t| t.part.parent.as_ref().map(|p| p.0) == Some(parent)).cloned().collect();
        for mut t in linked {
            for x in &mut t.indexes {
                if x.extra.parent.as_deref() == Some(old) { x.extra.parent = Some(new.to_string()); }
            }
            self.keep_table(t)?;
        }
        Ok(())
    }

    /// The indexes that partitions have for an index of `t`.
    pub(super) fn attached(&self, t: &Table, name: &str) -> Vec<(Table,String)> {
        self.partitions(t).into_iter().filter_map(|c| c.indexes.iter().find(|x| x.extra.parent.as_deref() == Some(name))
            .map(|x| (c.clone(),x.spec.name.clone()))).collect()
    }

    /// ALTER TABLE, on the table and on what is under it.
    pub(super) fn alter_as(&mut self, name: &QualifiedName, action: &Alter, owner: bool) -> Result<QueryResult,SqlError> {
        self.alter_family(name,action,owner,false,false)
    }

    /// `below`: the parent of this table is being altered in the same way.
    fn alter_family(&mut self, name: &QualifiedName, action: &Alter, owner: bool, only: bool, below: bool) -> Result<QueryResult,SqlError> {
        let mut result = QueryResult::command("ALTER TABLE".to_string());
        match action {
            Alter::Only(inner) => return self.alter_family(name,inner,owner,true,below),
            Alter::Multiple(actions) if only => {
                for a in actions { result.notices.extend(self.alter_family(name,a,owner,only,below)?.notices); }
                return Ok(result);
            }
            Alter::AttachIndex(child) => return self.attach_index(name,child),
            Alter::Multiple(_) | Alter::RenameIndex(_) | Alter::AddMissing(_) | Alter::DropExisting(..) => return self.alter_one(name,action,owner),
            _ => {}
        }
        let Ok(t) = self.ddl_table(name) else { return self.alter_one(name,action,owner); };
        let t = t.clone();
        if let Alter::Attach(..) | Alter::Detach(..) = action {
            self.require_owner(t.oid,"table",&t.name)?;
            return if let Alter::Attach(child,bound) = action { self.attach_partition(&t,child,bound) }
                else if let Alter::Detach(child,concurrently) = action { self.detach_partition(&t,child,*concurrently) } else { Err(no_transaction()) };
        }
        if let Alter::Inherit(_) | Alter::NoInherit(_) = action { self.alter_kind(name,action)?; }
        if t.part.key.is_none() && t.part.parent.is_none() || matches!(action,Alter::Inherit(_) | Alter::NoInherit(_)) {
            return if self.has_kin(&t,action) { self.alter_heirs(name,&t,action,owner,only) } else { self.alter_one(name,action,owner) };
        }
        if owner { self.require_owner(t.oid,"table",&t.name)?; }
        if !below { self.guard_inherited(&t,action)?; }
        let children: Vec<QualifiedName> = self.partitions(&t).into_iter().map(|c| self.table_name(c)).collect();
        if t.part.key.is_some() { self.guard_partitioned(&t,action,only && !children.is_empty())?; }
        let key = t.key();
        match action {
            Alter::Add(c) => {
                result = self.alter_one(name,action,owner)?;
                let column = self.tables.get(&key).and_then(|t| t.columns.last()).cloned().ok_or_else(no_transaction)?;
                self.add_below(&key,&column,c.not_null)?;
                self.spread(&key)?;
            }
            Alter::Drop(id,cascade) => {
                // A generated column that reads this one goes first, everywhere.
                if let Some(other) = t.column_index(&id.name).and_then(|i| t.dependent(i)).filter(|_| *cascade) {
                    self.alter_family(name,&Alter::Drop(sql::Ident { name:other.clone(),position:0 },true),owner,only,below)?;
                    result = result.with_notice("NOTICE",SqlError::new("00000",format!("drop cascades to column {} of table {}",other,t.name)));
                }
                for c in &children { result.notices.extend(self.alter_family(c,action,false,false,true)?.notices); }
                result.notices.extend(self.alter_one(name,action,owner)?.notices);
            }
            Alter::Identity(id,change) => {
                let slot = t.required_column(&id.name)?;
                let was = t.columns.get(slot).map_or(false,|c| c.identity.is_some());
                if was && matches!(change,IdentityChange::Drop(_)) { self.identity_below(&key,slot,None,None)?; }
                result = self.alter_one(name,action,owner)?;
                let c = self.tables.get(&key).and_then(|t| t.columns.get(slot)).cloned().ok_or_else(no_transaction)?;
                if c.identity.is_some() { self.identity_below(&key,slot,c.identity,c.default)?; }
            }
            Alter::Constraint(..) => {
                result = self.alter_one(name,action,owner)?;
                self.spread(&key)?;
            }
            Alter::PrimaryKey { .. } | Alter::Unique { .. } => {
                result = self.alter_one(name,action,owner)?;
                if !only {
                    let t = self.tables.get(&key).cloned().ok_or_else(no_transaction)?;
                    for slot in &t.primary_key { self.require_below(&key,*slot)?; }
                    self.spread(&key)?;
                }
            }
            Alter::DropConstraint(id,missing,cascade) => {
                let rule = t.rules.iter().find(|r| r.name == id.name);
                let mut next = Vec::new();
                for c in self.partitions(&t) {
                    let named = match rule {
                        Some(rule) => c.rules.iter().find(|r| inherits(rule,r)).map(|r| r.name.clone()),
                        None => c.indexes.iter().find(|x| x.extra.parent.as_ref() == Some(&id.name)).map(|x| x.spec.name.clone()),
                    };
                    if let Some(n) = named { next.push((self.table_name(c),n)); }
                }
                result = self.alter_one(name,action,owner)?;
                for (c,n) in next {
                    self.alter_family(&c,&Alter::DropConstraint(sql::Ident { name:n,position:0 },*missing,*cascade),false,false,true)?;
                }
            }
            Alter::RenameConstraint(old,new) => {
                let check = t.rules.iter().any(|r| r.name == old.name && matches!(r.test,Test::Check(_)));
                result = self.alter_one(name,action,owner)?;
                if check { for c in &children { self.alter_family(c,action,false,false,true)?; } }
                else { self.relink(t.oid,&old.name,&new.name)?; }
            }
            Alter::Rename(..) | Alter::ColumnType(..) | Alter::NotNull(..) | Alter::Default(..) => {
                result = self.alter_one(name,action,owner)?;
                if !only { for c in &children { self.alter_family(c,action,false,false,true)?; } }
            }
            Alter::Validate(id) => {
                result = self.alter_one(name,action,owner)?;
                if let Some(rule) = t.rules.iter().find(|r| r.name == id.name) {
                    let mut next = Vec::new();
                    for c in self.partitions(&t) {
                        if let Some(r) = c.rules.iter().find(|r| inherits(rule,r)) { next.push((self.table_name(c),r.name.clone())); }
                    }
                    for (c,n) in next { self.alter_family(&c,&Alter::Validate(sql::Ident { name:n,position:0 }),false,false,true)?; }
                }
            }
            _ => result = self.alter_one(name,action,owner)?,
        }
        Ok(result)
    }

    /// What can't be changed on a partition alone.
    fn guard_inherited(&self, t: &Table, action: &Alter) -> Result<(),SqlError> {
        let Some(parent) = self.parent(t) else { return Ok(()); };
        let column = |id: &sql::Ident, verb: &str| if parent.column_index(&id.name).is_some() {
            Err(SqlError::new("42P16",format!("cannot {} inherited column \"{}\"",verb,id.name)))
        } else { Ok(()) };
        let constraint = |id: &sql::Ident, verb: &str| {
            let ours = t.rules.iter().any(|r| r.name == id.name && self.handed_down(t,r)) ||
                t.indexes.iter().any(|x| x.spec.name == id.name && x.owner != Owner::None && x.extra.parent.is_some());
            let of = if verb == "drop" { format!(" of relation \"{}\"",t.name) } else { String::new() };
            if ours { Err(SqlError::new("42P16",format!("cannot {} inherited constraint \"{}\"{}",verb,id.name,of))) } else { Ok(()) }
        };
        match action {
            Alter::Add(_) => Err(SqlError::new("42809","cannot add column to a partition".to_string())),
            Alter::Drop(id,_) => column(id,"drop"),
            Alter::ColumnType(id,..) => column(id,"alter"),
            Alter::Rename(id,_) => column(id,"rename"),
            Alter::NotNull(id,false) if parent.column_index(&id.name).and_then(|i| parent.columns.get(i)).map_or(false,|c| c.not_null) =>
                Err(SqlError::new("42P16",format!("column \"{}\" is marked NOT NULL in parent table",id.name))),
            Alter::DropConstraint(id,..) => constraint(id,"drop"),
            Alter::RenameConstraint(id,_) => constraint(id,"rename"),
            Alter::Identity(_,change) => Err(SqlError::new("42P16",match change {
                IdentityChange::Add(..) => "cannot add identity to a column of a partition",
                IdentityChange::Drop(_) => "cannot drop identity from a column of a partition",
                _ => "cannot change identity column of a partition",
            }.to_string())),
            _ => Ok(()),
        }
    }

    /// What a partitioned table can't have changed, or not without its
    /// partitions when `alone`.
    fn guard_partitioned(&self, t: &Table, action: &Alter, alone: bool) -> Result<(),SqlError> {
        if let Alter::Drop(id,_) | Alter::ColumnType(id,..) = action {
            let verb = if matches!(action,Alter::Drop(..)) { "drop" } else { "alter" };
            for part in self.tree(t) {
                let (Some(key),Some(slot)) = (&part.part.key,part.column_index(&id.name)) else { continue; };
                if key.columns().contains(&slot) {
                    return Err(SqlError::new("42P16",format!(
                        "cannot {} column \"{}\" because it is part of the partition key of relation \"{}\"",verb,id.name,part.name)));
                }
            }
        }
        match action {
            Alter::UsingIndex { .. } => return Err(SqlError::new("0A000",
                "ALTER TABLE / ADD CONSTRAINT USING INDEX is not supported on partitioned tables".to_string())),
            Alter::Cluster(Some(_)) => return Err(SqlError::new("0A000","cannot mark index clustered in partitioned table".to_string())),
            Alter::Constraint(sql::Constraint::Foreign { parent,.. },true) => return Err(SqlError::new("42809",format!(
                "cannot add NOT VALID foreign key on partitioned table \"{}\" referencing relation \"{}\"",t.name,parent.name))
                .with_detail("This feature is not yet supported on partitioned tables.".to_string())),
            _ => {}
        }
        if !alone { return Ok(()); }
        match action {
            Alter::Add(_) => Err(SqlError::new("42P16","column must be added to child tables too".to_string())),
            Alter::Drop(..) => Err(hinted("42P16","cannot drop column from only the partitioned table when partitions exist".to_string())),
            Alter::Rename(old,_) => Err(SqlError::new("42P16",format!("inherited column \"{}\" must be renamed in child tables too",old.name))),
            Alter::ColumnType(id,..) => Err(SqlError::new("42P16",format!("type of inherited column \"{}\" must be changed in child tables too",id.name))),
            Alter::RenameConstraint(old,_) if t.rules.iter().any(|r| r.name == old.name) =>
                Err(SqlError::new("42P16",format!("inherited constraint \"{}\" must be renamed in child tables too",old.name))),
            Alter::DropConstraint(..) | Alter::NotNull(_,false) =>
                Err(hinted("42P16","cannot remove constraint from only the partitioned table when partitions exist".to_string())),
            Alter::NotNull(id,true) if self.partitions(t).iter().any(|c| c.column_index(&id.name).and_then(|i| c.columns.get(i)).map_or(true,|c| !c.not_null)) =>
                Err(hinted("42P16","constraint must be added to child tables too".to_string())),
            Alter::Constraint(sql::Constraint::Check(..),_) => Err(SqlError::new("42P16","constraint must be added to child tables too".to_string())),
            Alter::Constraint(sql::Constraint::Foreign { parent,.. },_) => Err(SqlError::new("42809",format!(
                "cannot use ONLY for foreign key on partitioned table \"{}\" referencing relation \"{}\"",t.name,parent.name))),
            Alter::Identity(_,change) => Err(hinted("42P16",match change {
                IdentityChange::Add(..) => "cannot add identity to a column of only the partitioned table",
                IdentityChange::Drop(_) => "cannot drop identity from a column of only the partitioned table",
                _ => "cannot change identity column of only the partitioned table",
            }.to_string())),
            _ => Ok(()),
        }
    }

    /// Give every table under `key` a column its parent has just got.
    fn add_below(&mut self, key: &str, column: &ColumnDef, required: bool) -> Result<(),SqlError> {
        let parent = self.tables.get(key).ok_or_else(no_transaction)?;
        for mut child in self.partitions(parent).into_iter().cloned().collect::<Vec<_>>() {
            child.check_new_name(&column.name)?;
            self.keep_columns(&child,views::Change::Names)?;
            self.append_column(&mut child,column.clone(),required)?;
            child.rebind()?;
            let key = child.key();
            self.keep_table(child)?;
            self.add_below(&key,column,required)?;
        }
        Ok(())
    }

    fn identity_below(&mut self, key: &str, slot: usize, identity: Option<bool>, default: Option<sql::Expr>) -> Result<(),SqlError> {
        let parent = self.tables.get(key).ok_or_else(no_transaction)?;
        for mut child in self.partitions(parent).into_iter().cloned().collect::<Vec<_>>() {
            let c = child.columns.get_mut(slot).ok_or_else(no_transaction)?;
            c.identity = identity;
            c.default = default.clone();
            let key = child.key();
            self.keep_table(child)?;
            self.identity_below(&key,slot,identity,default.clone())?;
        }
        Ok(())
    }

    /// Mark a column NOT NULL under `key`, as a primary key on it does.
    fn require_below(&mut self, key: &str, slot: usize) -> Result<(),SqlError> {
        let parent = self.tables.get(key).ok_or_else(no_transaction)?;
        for mut child in self.partitions(parent).into_iter().cloned().collect::<Vec<_>>() {
            let c = child.columns.get(slot).ok_or_else(no_transaction)?;
            if !c.not_null {
                if child.scan(&*self.tx()?,self.cancel.as_deref())?.iter().any(|(_,row)| row.get(slot).map_or(true,Value::is_null)) {
                    return Err(child.contains_null(&c.name));
                }
                child.columns.get_mut(slot).ok_or_else(no_transaction)?.not_null = true;
            }
            let key = child.key();
            self.keep_table(child)?;
            self.require_below(&key,slot)?;
        }
        Ok(())
    }

    /// The names of a statement with every partition of the tables added.
    /// A table is named once, after its parent.
    pub(super) fn with_partitions(&self, names: &[QualifiedName], only: impl Fn(usize) -> bool) -> Vec<QualifiedName> {
        let mut seen = BTreeSet::new();
        let mut all = Vec::new();
        for (n,name) in names.iter().enumerate() {
            let Some(t) = self.tables.get(&namespace::key(self.resolve_schema(name),&name.name)) else { all.push(name.clone()); continue; };
            if seen.insert(t.oid) { all.push(name.clone()); }
            if only(n) { continue; }
            for part in self.below(t,false).into_iter().skip(1) {
                if seen.insert(part.oid) { all.push(self.table_name(part)); }
            }
        }
        all
    }
}

/// Whether a partition holds the rows no other one does.
pub(super) fn is_default(t: &Table) -> bool {
    matches!(t.part.parent,Some((_,Span::Default)))
}
