//! CHECK runs on the proposed tuple. Foreign keys run on the completed
//! statement, so rows of one INSERT may reference one another.
use super::*;
use sql::{Action, Constraint};
use partitions::Spot;

#[derive(Clone)]
pub(super) struct Rule {
    pub oid: u32,
    pub name: String,
    pub valid: bool,
    /// `NO INHERIT`: only a check can have it.
    pub alone: bool,
    pub test: Test,
}

#[derive(Clone)]
pub(super) enum Test {
    Check(sql::Expr),
    Foreign(Foreign),
}

#[derive(Clone)]
pub(super) struct Foreign {
    pub mode: Option<bool>,
    pub parent: String,
    pub columns: Vec<String>,
    pub keys: Vec<String>,
    pub full: bool,
    pub delete: Action,
    pub update: Action,
}

/// A foreign key that refers to a table or to one above it.
pub(super) struct Referring {
    /// The table that it refers to.
    pub parent: Table,
    pub child: String,
    pub oid: u32,
    pub rule: String,
    pub key: Foreign,
}

fn names(table: &Table, slots: &[usize]) -> Result<Vec<String>,SqlError> {
    slots.iter().map(|&i| table.columns.get(i).map(|c| c.name.clone()).ok_or_else(no_transaction)).collect()
}

pub(super) fn slots(table: &Table, names: &[String]) -> Result<Vec<usize>,SqlError> {
    names.iter().map(|c| table.required_column(c)).collect()
}

pub(super) fn project(table: &Table, names: &[String], row: &[Value]) -> Result<Row,SqlError> {
    slots(table,names)?.iter().map(|&i| row.get(i).cloned().ok_or_else(no_transaction)).collect()
}

fn prefix(index: &index::Index, key: &[usize]) -> bool {
    index.eligible() && index.keys.len() >= key.len() && index.keys.iter().take(key.len()).all(|i| key.contains(i))
}

pub(super) fn same(a: &[Value], b: &[Value]) -> Result<bool,SqlError> {
    for (x,y) in a.iter().zip(b) {
        if x.is_null() && y.is_null() { continue; }
        if types::compare(x,y)? != Some(Ordering::Equal) { return Ok(false); }
    }
    Ok(a.len() == b.len())
}

pub(super) fn check(table: &Table, expr: &sql::Expr, db: literals::Session) -> Result<Bound,SqlError> {
    let name = QualifiedName { name:table.name.clone(),schema:None,position:0 };
    let r = sql::TableRef { sample: None, column_types:Vec::new(), item_columns: Vec::new(), lateral:false, rows_from:Vec::new(), name, alias:None, function:None, derived:None, columns:Vec::new(), system_columns:0, known: Vec::new(), only: false, nested: None };
    let scope = Scope::table(table,&r)?;
    let mut binder = Binder::new(Some(&scope),"check constraint");
    binder.engine = db;
    let b = binder.bind(expr)?;
    binder.require_bool(b,"CHECK")
}

pub(super) fn references(expr: &Bound) -> BTreeSet<usize> {
    let mut found = BTreeSet::new();
    let mut stack = vec![expr];
    while let Some(b) = stack.pop() {
        if let Some(i) = b.kind.column_slot() { found.insert(i); }
        stack.extend(b.children());
    }
    found
}

fn missing(name: &str, table: &Table) -> SqlError {
    SqlError::new("42704",format!("constraint \"{}\" of relation \"{}\" does not exist",name,table.name))
}

impl Engine {
    /// A stored check, bound to evaluate it. Only the database knows a range
    /// type's constructor or the fields of a composite value.
    pub(super) fn bound_check(&self,t: &Table,expr: &sql::Expr) -> Result<Bound,SqlError> {
        check(t,expr,None).or_else(|_| self.as_stored(|| check(t,expr,Some(self))))
    }

    /// `bound_check` of the constraint `oid`, for the rows of a table.
    fn row_check(&self,oid: u32,t: &Table,expr: &sql::Expr) -> Result<Bound,SqlError> {
        if self.engine_checks.try_borrow().map_or(false,|known| known.contains(&oid)) { return self.as_stored(|| check(t,expr,Some(self))); }
        check(t,expr,None).or_else(|_| {
            let bound = self.as_stored(|| check(t,expr,Some(self)))?;
            // Binding with the database works for any check, so an entry
            // that outlives its constraint costs nothing.
            if let Ok(mut known) = self.engine_checks.try_borrow_mut() { known.insert(oid); }
            Ok(bound)
        })
    }

    pub(super) fn add_rule(&mut self, t: &mut Table, spec: &Constraint, invalid: bool) -> Result<(),SqlError> {
        let mut alone = false;
        let (given,base,suffix,test) = match spec {
            Constraint::Check(name,expr,only) => {
                if *only && t.part.key.is_some() {
                    return Err(SqlError::new("42P16",format!("cannot add NO INHERIT constraint to partitioned table \"{}\"",t.name)));
                }
                alone = *only;
                let mut stored=expr.clone();
                self.pin_literals(&mut stored)?;
                self.settle_expr(&mut stored,|e,db|check(t,e,db))?;
                let cols = references(&self.bound_check(t,&stored)?);
                let label = if cols.len() == 1 {
                    cols.iter().next().and_then(|i| t.columns.get(*i)).map(|c| c.name.clone()).unwrap_or_default()
                } else { String::new() };
                (name,label,"check",Test::Check(stored))
            }
            Constraint::Foreign { mode,name,columns,parent,keys,full,delete,update } => {
                let schema = if parent.schema.is_none() && self.resolve_schema(parent) == 0 {
                    self.creation_schema(parent)?
                } else { self.resolve_schema(parent) };
                let p = if parent.name == t.name && schema == t.schema { &*t } else { self.ddl_table(parent)? };
                if p.oid != t.oid { persistence::reference_allowed(t,p)?; }
                let cols: Vec<_> = columns.iter().map(|c| c.name.clone()).collect();
                let mut labels: Vec<_> = keys.iter().map(|c| c.name.clone()).collect();
                if labels.is_empty() {
                    if p.primary_key.is_empty() {
                        return Err(SqlError::new("42830",format!("there is no primary key for referenced table \"{}\"",p.name)));
                    }
                    labels = names(p,&p.primary_key)?;
                }
                let child = slots(t,&cols)?;
                let target = slots(p,&labels)?;
                // A fresh table can reference itself before its ACL exists.
                if p.oid != t.oid || self.sec().acls.contains_key(&p.oid) {
                    self.table_right_as(self.uid(),p,"references",&target)?;
                }
                if !p.indexes.iter().any(|x| x.spec.unique && x.keys.len() == target.len() && prefix(x,&target)) {
                    return Err(SqlError::new("42830",format!("there is no unique constraint matching given keys for referenced table \"{}\"",p.name)));
                }
                if cols.len() != labels.len() {
                    return Err(SqlError::new("42830","number of referencing and referenced columns for foreign key disagree".to_string()));
                }
                self.comparable(name.as_deref().unwrap_or(&index::generated(&t.name,&cols.join("_"),"fkey")),t,&child,p,&target)?;
                if let Action::SetNull(ids) | Action::SetDefault(ids) = delete {
                    for id in ids {
                        t.required_column(&id.name)?;
                        if !cols.contains(&id.name) { return Err(SqlError::new("42830",format!(
                            "column \"{}\" referenced in ON DELETE SET action must be part of foreign key",id.name))); }
                    }
                }
                (name,cols.join("_"),"fkey",Test::Foreign(Foreign { mode:*mode,parent:p.key(),columns:cols,keys:labels,
                    full:*full,delete:delete.clone(),update:update.clone() }))
            }
        };
        if let (Some(name),Test::Check(_)) = (given,&test) {
            let new = Rule { oid:0,name:name.clone(),test:test.clone(),valid:!invalid,alone };
            if self.join_rule(t,&new,false)? { return Ok(()); }
        }
        let taken = |n: &str| t.rules.iter().any(|r| r.name == n) ||
            t.indexes.iter().any(|x| x.owner != index::Owner::None && x.spec.name == n);
        let mut name = given.clone().unwrap_or_else(|| index::generated(&t.name,&base,suffix));
        if given.is_some() && taken(&name) {
            return Err(SqlError::new("42710",format!("constraint \"{}\" for relation \"{}\" already exists",name,t.name)));
        }
        let mut n = 1usize;
        while taken(&name) {
            name = index::generated(&t.name,&base,&format!("{}{}",suffix,n));
            n = n.checked_add(1).ok_or_else(no_transaction)?;
        }
        let oid = self.batch.get_mut().as_mut().ok_or_else(no_transaction)?.catalog_oid()?;
        t.rules.push(Rule { oid,name:name.clone(),test,valid:false,alone });
        t.rules.sort_by(|a,b| a.name.cmp(&b.name));
        if !invalid { self.validate_rule(t,&name)?; }
        Ok(())
    }

    pub(super) fn validate_rule(&self, t: &mut Table, name: &str) -> Result<(),SqlError> {
        let i = t.rules.iter().position(|r| r.name == name).ok_or_else(|| missing(name,t))?;
        let rule = t.rules.get(i).ok_or_else(no_transaction)?;
        if rule.valid { return Ok(()); }
        // A check may call a function, which needs the transaction.
        let rows = t.scan(&self.tx()?,self.cancel.as_deref())?;
        for (_,row) in rows {
            self.check_cancel()?;
            match &rule.test {
                Test::Check(expr) => {
                    if matches!(eval(&Execution::new(self),&self.row_check(rule.oid,t,expr)?,&row,&[])?,Value::Bool(false)) {
                        return Err(SqlError::new("23514",format!("check constraint \"{}\" of relation \"{}\" is violated by some row",name,t.name))
                            .with_constraint(self.space_name(t.schema),&t.name,name));
                    }
                }
                Test::Foreign(f) => self.check_foreign(t,&row,f,name)?,
            }
        }
        t.rules.get_mut(i).ok_or_else(no_transaction)?.valid = true;
        Ok(())
    }

    pub(super) fn checks(&self, t: &Table, row: &[Value], visible:&Visibility) -> Result<(),SqlError> {
        for rule in &t.rules {
            if let Test::Check(expr) = &rule.test {
                if matches!(eval(&Execution::new(self),&self.row_check(rule.oid,t,expr)?,row,&[])?,Value::Bool(false)) {
                    return Err(visible.failure(SqlError::new("23514",format!("new row for relation \"{}\" violates check constraint \"{}\"",t.name,rule.name))
                        .with_constraint(self.space_name(t.schema),&t.name,&rule.name),t,row));
                }
            }
        }
        Ok(())
    }

    /// Existence, RESTRICT and NO ACTION are raw key probes. They run no
    /// user expressions and must see every row, even under FORCE RLS.
    /// Probe an equality prefix in index order, even when REFERENCES
    /// lists the columns in a different order from the unique constraint.
    pub(super) fn matches_key(&self, t: &Table, columns: &[String], values: &[Value], parent: bool)
        -> Result<Vec<(Spot,Row)>,SqlError> {
        self.matches_from(t,columns,values,parent,true)
    }

    /// `matches_key` in the `latest` commits or in what the statement reads.
    pub(super) fn matches_from(&self, t: &Table, columns: &[String], values: &[Value], parent: bool, latest: bool)
        -> Result<Vec<(Spot,Row)>,SqlError> {
        if t.part.key.is_none() { return self.matches_in(t,columns,values,parent,latest); }
        self.tx()?.relation(t.oid,locks::ROW_SHARE,locks::WAIT,&t.name)?;
        let mut rows = Vec::new();
        for leaf in self.leaves(t) {
            rows.append(&mut self.matches_in(leaf,columns,values,parent,latest)?);
            if parent && !rows.is_empty() { break; }
        }
        Ok(rows)
    }

    fn matches_in(&self, t: &Table, columns: &[String], values: &[Value], parent: bool, latest: bool)
        -> Result<Vec<(Spot,Row)>,SqlError> {
        let key = slots(t,columns)?;
        let current = self.tx()?;
        current.relation(t.oid,locks::ROW_SHARE,locks::WAIT,&t.name)?;
        let latest = if latest { current.constraint_view(t.oid)? } else { None };
        let tx = latest.as_ref().unwrap_or(&current);
        let mut rows = Vec::new();
        if let Some(ix) = t.indexes.iter().find(|x| prefix(x,&key) && (!parent || x.spec.unique && x.keys.len() == key.len())) {
            let mut probe = Vec::new();
            for &slot in ix.keys.iter().take(key.len()) {
                let n = key.iter().position(|i| *i == slot).ok_or_else(no_transaction)?;
                let ty = t.columns.get(slot).ok_or_else(no_transaction)?.ty;
                let v = values.get(n).ok_or_else(no_transaction)?;
                let Some(v) = access::compatible(v.clone(),ty) else { return Ok(rows); };
                probe.push(v);
            }
            let probed = tx.range(ix.oid,btree::Bound::Included(&probe),btree::Bound::Included(&probe),btree::Direction::Forward,|_,tid| {
                self.check_cancel()?;
                if parent {
                    let Some((id,replacement)) = tx.lock_row(t.oid,tid,locks::KEY_SHARE,locks::WAIT,&t.name)?
                        else { return Ok(true); };
                    if let Some(row) = replacement {
                        if !same(&project(t,columns,&row)?,values)? { return Ok(true); }
                        rows.push(((t.oid,id),row));
                        return Ok(false);
                    }
                }
                rows.push(((t.oid,tid),tx.get(t.oid,tid)?.ok_or_else(no_transaction)?));
                Ok(!parent)
            });
            // A probe on the latest view that had to leave private
            // execution denies the transaction itself, so it reruns.
            if latest.as_ref().map_or(false,Txn::denied) { current.deny(); }
            probed?;
        } else {
            if parent { return Err(SqlError::new("42830","missing referenced index".to_string())); }
            tx.visit(t.oid,|tid,row| {
                self.check_cancel()?;
                if same(&project(t,columns,&row)?,values)? { rows.push(((t.oid,tid),row)); }
                Ok(true)
            })?;
        }
        Ok(rows)
    }

    fn key_text(&self, names: &[String], row: &[Value]) -> String {
        let vals: Vec<_> = row.iter().map(|v| self.settings.format(v).unwrap_or_default()).collect();
        format!("Key ({})=({})",names.join(", "),vals.join(", "))
    }

    fn check_foreign(&self, t: &Table, row: &[Value], f: &Foreign, name: &str) -> Result<(),SqlError> {
        let key = project(t,&f.columns,row)?;
        let violation = || SqlError::new("23503",format!(
            "insert or update on table \"{}\" violates foreign key constraint \"{}\"",t.name,name)).with_constraint(self.space_name(t.schema),&t.name,name);
        if key.iter().any(Value::is_null) {
            if f.full && !key.iter().all(Value::is_null) {
                return Err(violation().with_detail("MATCH FULL does not allow mixing of null and nonnull key values.".to_string()));
            }
            return Ok(());
        }
        let parent = if f.parent == t.key() { t } else { self.tables.get(&f.parent).ok_or_else(no_transaction)? };
        if self.matches_key(parent,&f.keys,&key,true)?.is_empty() {
            self.parent_still_seen(parent,&f.keys,&key)?;
            if !self.visibility(t,&[]).key(&slots(t,&f.columns)?) { return Err(violation()); }
            return Err(violation().with_detail(format!("{} is not present in table \"{}\".",self.key_text(&f.columns,&key),parent.name)));
        }
        Ok(())
    }

    /// Under repeatable read, a parent that the latest commits no longer have
    /// but the snapshot still shows was taken away by a concurrent
    /// transaction: PostgreSQL's serialization failure, not a violation.
    fn parent_still_seen(&self, parent: &Table, keys: &[String], key: &[Value]) -> Result<(),SqlError> {
        if self.settings.isolation() != "read committed" && !self.matches_from(parent,keys,key,false,false)?.is_empty() {
            return Err(locks::stale());
        }
        Ok(())
    }

    pub(super) fn incoming(&self, name: &str) -> Vec<(String,String,Foreign)> {
        let mut result = Vec::new();
        for table in self.tables.referring(name) {
            for rule in &table.rules {
                if let Test::Foreign(f) = &rule.test {
                    if f.parent == name { result.push((table.key(),rule.name.clone(),f.clone())); }
                }
            }
        }
        result
    }

    pub(super) fn foreign_changes(&mut self, edits: &[trigger::Edit]) -> Result<(),SqlError> {
        if edits.is_empty() { return Ok(()); }
        let marker = 0u8;
        let saved = self.stack;
        self.stack = saved.enter(&marker)?;
        let result = self.apply_changes(edits);
        self.stack = saved;
        result
    }

    /// Include statement and queued AFTER triggers in the same restricted
    /// frame as the child write. Pop one frame even on errors and recursion.
    fn as_referencing_owner(&mut self, table:u32, action:impl FnOnce(&mut Engine) -> Result<(),SqlError>) -> Result<(),SqlError> {
        self.as_owner(table,action)
    }

    /// Run `action` with the rights of the table's owner, and no way out of them.
    fn as_owner<T>(&mut self, table:u32, action:impl FnOnce(&mut Engine) -> Result<T,SqlError>) -> Result<T,SqlError> {
        let owner=self.owner_id(table);
        if !self.sec().roles.contains_key(&owner) { return Err(no_transaction()); }
        let saved=self.settings.clone();
        let [login,session,_]=saved.identities;
        self.settings.identities=[login,session,owner];
        self.settings.user=self.sec().name(owner).to_string();
        self.settings.is_superuser=self.sec().admin(owner);
        self.settings.restricted=true;
        // PostgreSQL's action is itself a trigger function.
        self.settings.trigger_depth=self.settings.trigger_depth.saturating_add(1);
        self.settings.maintaining=false;
        let result=action(self);
        self.settings=saved;
        result
    }

    /// Work on a whole table that runs functions of its index and statistics
    /// expressions. They are the owner's choice, so they get the owner's
    /// rights, not those of the superuser who maintains the table, and a safe
    /// search_path, as in PostgreSQL.
    pub(super) fn maintaining<T>(&mut self, table:u32, action:impl FnOnce(&mut Engine) -> Result<T,SqlError>) -> Result<T,SqlError> {
        // A table that is being created belongs to the current user.
        if self.owner_id(table) == 0 { return action(self); }
        self.as_owner(table,|db| {
            db.settings.maintaining=true;
            db.settings.run("set","search_path",Some("pg_catalog, pg_temp"))?;
            action(db)
        })
    }

    /// PostgreSQL has a constraint of its own for every partition that a
    /// foreign key refers to; this is its name for the one on `part`.
    fn partition_rule(&self,part:&Table,c:&Table,f:&Foreign,rule:&str) -> String {
        let Some(parent) = self.tables.get(&f.parent).filter(|p| p.oid != part.oid) else { return rule.to_string(); };
        let Some(at) = self.tree(parent).iter().skip(1).position(|t| t.oid == part.oid) else { return rule.to_string(); };
        let base = format!("{}_{}_fkey",c.name,f.columns.join("_"));
        let mut next = 0usize;
        std::iter::repeat_with(|| {
            let name = if next == 0 { base.clone() } else { format!("{}{}",base,next) };
            next = next.saturating_add(1);
            name
        }).filter(|n| !c.rules.iter().any(|r| &r.name == n)).nth(at).unwrap_or(base.clone())
    }

    fn referenced(&self,t:&Table,c:&Table,f:&Foreign,rule:&str,key:&[Value]) -> Result<SqlError,SqlError> {
        let rule = &self.partition_rule(t,c,f,rule);
        let violation = SqlError::new("23503",format!(
            "update or delete on table \"{}\" violates foreign key constraint \"{}\" on table \"{}\"",t.name,rule,c.name))
            .with_constraint(self.space_name(c.schema),&c.name,rule);
        let violation = if self.visibility(t,&[]).key(&slots(t,&f.keys)?) {
            violation.with_detail(format!("{} is still referenced from table \"{}\".",self.key_text(&f.keys,key),c.name))
        } else { violation };
        Ok(violation)
    }

    /// The foreign keys that refer to the table or to one above it, with the
    /// table each refers to. The one of a partitioned table acts for those
    /// that it hands down.
    pub(super) fn referring(&self, t: &Table) -> Vec<Referring> {
        let mut all = Vec::new();
        for parent in std::iter::once(t).chain(self.above(t)) {
            for (child,rule,f) in self.incoming(&parent.key()) {
                let Some(c) = self.tables.get(&child) else { continue; };
                let Some(r) = c.rules.iter().find(|r| r.name == rule) else { continue; };
                if !self.handed_down(c,r) { all.push(Referring { parent:parent.clone(),child,oid:r.oid,rule,key:f }); }
            }
        }
        all
    }

    fn apply_changes(&mut self, edits: &[trigger::Edit]) -> Result<(),SqlError> {
        let mut known = BTreeMap::new();
        for (oid,_,_) in edits {
            if known.contains_key(oid) { continue; }
            let t = self.trigger_table(*oid)?;
            let mut incoming = self.referring(t);
            incoming.retain(|r| !t.settings.silent.contains(&(r.oid,true)));
            known.insert(*oid,(t.clone(),incoming));
        }
        for (oid,tid,old) in edits {
            let (t,incoming) = known.get(oid).ok_or_else(no_transaction)?;
            let new = match tid { Some((oid,id)) => self.tx()?.get(*oid,*id)?, None => None };
            if let Some(prev) = old {
                for Referring { parent,child,rule,key:f,.. } in incoming {
                    let key = project(t,&f.keys,prev)?;
                    if key.iter().any(Value::is_null) { continue; }
                    let mut replacement = None;
                    if let Some(row) = &new {
                        let after = project(t,&f.keys,row)?;
                        if same(&key,&after)? { continue; }
                        replacement = Some(after);
                    }
                    let action = if new.is_some() { &f.update } else { &f.delete };
                    if matches!(action,Action::NoAction) && !self.matches_key(parent,&f.keys,&key,true)?.is_empty() { continue; }
                    let c = self.tables.get(child).ok_or_else(no_transaction)?.clone();
                    if let Some(initial) = f.mode {
                        if matches!(action,Action::NoAction) {
                            let r = c.rules.iter().find(|r|&r.name==rule).ok_or_else(no_transaction)?;
                            if self.timing.deferred(r.oid,initial) {
                                self.timing.foreign(r.oid,initial,true,key);
                                continue;
                            }
                        }
                    }
                    let delete = matches!(action,Action::Cascade) && new.is_none();
                    let columns = match action {
                        Action::SetNull(ids) | Action::SetDefault(ids) if !ids.is_empty() => ids.iter().map(|i| i.name.clone()).collect(),
                        _ => f.columns.clone(),
                    };
                    let matches = if matches!(action,Action::NoAction | Action::Restrict) { self.matches_key(&c,&f.columns,&key,false)? }
                        else { self.referrers(&c,&f.columns,&key,if delete { None } else { Some(columns.as_slice()) })? };
                    if matches.is_empty() { continue; }
                    let violation = self.referenced(t,&c,f,rule,&key)?;
                    if matches!(action,Action::NoAction | Action::Restrict) { return Err(violation); }
                    // Each action is a statement of its own.
                    self.as_referencing_owner(c.oid, |db| db.writing(false, |db| {
                        let mut events = db.referential_events(&c,if delete { "DELETE" } else { "UPDATE" },&columns)?;
                        for (id,row) in matches {
                            let mut next = row.clone();
                            if !delete {
                                for (n,i) in slots(&c,&columns)?.into_iter().enumerate() {
                                    let col = c.columns.get(i).ok_or_else(no_transaction)?;
                                    let value = match action {
                                        Action::SetDefault(_) => eval(&Execution::new(db),&db.column_default(col)?,&[],&[])?,
                                        Action::Cascade => {
                                            let v = replacement.as_ref().and_then(|r| r.get(n)).ok_or_else(no_transaction)?;
                                            let k = f.keys.get(n).ok_or_else(no_transaction)?;
                                            let ty = t.columns.get(t.required_column(k)?).ok_or_else(no_transaction)?.ty;
                                            types::cast_in(v,ty,col.ty,db.clock()?)?
                                        }
                                        _ => Value::Null,
                                    };
                                    *next.get_mut(i).ok_or_else(no_transaction)? = value;
                                }
                            }
                            events.write(db,Some(id),Some(row),if delete { None } else { Some(next) })?;
                        }
                        events.fire(db)?;
                        Ok(())
                    }))?;
                    if !self.matches_key(&c,&f.columns,&key,false)?.is_empty() &&
                        self.matches_key(parent,&f.keys,&key,true)?.is_empty() { return Err(violation); }
                }
            }
            // A row that moved was checked in the partition it went to.
            if let Some(row) = new.filter(|_| t.part.key.is_none()) {
                for rule in &t.rules {
                    if let Test::Foreign(f) = &rule.test {
                        if t.settings.silent.contains(&(rule.oid,false)) { continue; }
                        if let Some(prev) = old {
                            if same(&project(t,&f.columns,prev)?,&project(t,&f.columns,&row)?)? { continue; }
                        }
                        if let Some(mode) = f.mode {
                            if self.timing.deferred(rule.oid,mode) {
                                self.timing.foreign(rule.oid,mode,false,project(t,&f.columns,&row)?);
                                continue;
                            }
                        }
                        self.check_foreign(t,&row,f,&rule.name)?;
                    }
                }
            }
        }
        Ok(())
    }

    /// Drop the foreign keys that need a key which `CASCADE` drops.
    pub(super) fn drop_referencing(&mut self, t: &mut Table, index: &str, result: &mut QueryResult) -> Result<(),SqlError> {
        let Some(keys) = t.indexes.iter().find(|x| x.spec.name == index).map(|x| x.keys.clone()) else { return Ok(()); };
        for (child,rule,f) in self.incoming(&t.key()) {
            let mut target = slots(t,&f.keys)?;
            target.sort_unstable();
            let mut own = keys.clone();
            own.sort_unstable();
            if target != own { continue; }
            if child == t.key() { t.rules.retain(|r| r.name != rule); }
            let mut c = self.tables.get(&child).ok_or_else(no_transaction)?.clone();
            if !c.rules.iter().any(|r| r.name == rule) { continue; }
            c.rules.retain(|r| r.name != rule);
            let label = self.reg_name(2205,c.oid);
            let mut notice = QueryResult::command(String::new());
            std::mem::swap(result,&mut notice);
            *result = notice.with_notice("NOTICE",SqlError::new("00000",format!("drop cascades to constraint {} on table {}",rule,label)));
            self.keep_table(c)?;
        }
        Ok(())
    }

    /// Refuse to take a partition's rows out of a table they are referenced in.
    pub(super) fn guard_referenced(&self, parent: &Table, child: &Table) -> Result<(),SqlError> {
        for t in std::iter::once(parent).chain(self.above(parent)) {
            for (from,rule,f) in self.incoming(&t.key()) {
                let from = self.tables.get(&from).ok_or_else(no_transaction)?;
                if from.rules.iter().any(|r| r.name == rule && self.handed_down(from,r)) { continue; }
                for leaf in self.leaves(child) {
                    for (_,row) in leaf.scan(&*self.tx()?,self.cancel.as_deref())? {
                        let key = project(leaf,&f.keys,&row)?;
                        if key.iter().any(Value::is_null) || self.matches_key(from,&f.columns,&key,false)?.is_empty() { continue; }
                        let rule = self.partition_rule(child,from,&f,&rule);
                        return Err(SqlError::new("23503",format!("removing partition \"{}\" violates foreign key constraint \"{}\"",child.name,rule))
                            .with_constraint(self.space_name(from.schema),&from.name,&rule)
                            .with_detail(format!("{} is still referenced from table \"{}\".",self.key_text(&f.keys,&key),from.name)));
                    }
                }
            }
        }
        Ok(())
    }

    pub(super) fn guard_index(&self, schema:u32, name: &str) -> Result<(),SqlError> {
        for t in self.tables.values() {
            if let Some(x) = t.indexes.iter().find(|x| t.schema == schema && x.spec.name == name && x.spec.unique) {
                for (_,_,f) in self.incoming(&t.key()) {
                    if x.keys.len() == f.keys.len() && prefix(x,&slots(t,&f.keys)?) {
                        return Err(SqlError::new("2BP01",format!("cannot drop index {} because other objects depend on it",name)));
                    }
                }
            }
        }
        Ok(())
    }

    /// Whether a foreign key can compare its columns with the keys.
    fn comparable(&self, name: &str, t: &Table, columns: &[usize], parent: &Table, keys: &[usize]) -> Result<(),SqlError> {
        for (&a,&b) in columns.iter().zip(keys) {
            let c = t.columns.get(a).ok_or_else(no_transaction)?;
            let k = parent.columns.get(b).ok_or_else(no_transaction)?;
            let (x,y) = (c.ty,k.ty);
            if x != y && !(x.is_text() && y.is_text()) && !matches!((x,y),(Type::Int4,Type::Int8)|(Type::Int8,Type::Int4)) {
                return Err(SqlError::new("42804",format!("foreign key constraint \"{}\" cannot be implemented",name))
                    .with_detail(format!("Key columns \"{}\" and \"{}\" are of incompatible types: {} and {}.",
                        c.name,k.name,self.type_name(x),self.type_name(y))));
            }
        }
        Ok(())
    }

    /// The constraints of a table that go with one of its columns.
    pub(super) fn rules_of(&self, t: &Table, col: &str) -> Result<Vec<String>,SqlError> {
        let slot = t.required_column(col)?;
        let mut names = Vec::new();
        for r in &t.rules {
            let hit = match &r.test {
                Test::Check(e) => references(&self.bound_check(t,e)?).contains(&slot),
                Test::Foreign(f) => f.columns.iter().any(|c| c == col),
            };
            if hit { names.push(r.name.clone()); }
        }
        Ok(names)
    }

    /// The foreign keys elsewhere, or on other columns, that need this one:
    /// their table, OID and name.
    pub(super) fn needing(&self, t: &Table, col: &str) -> Vec<(u32,u32,String)> {
        let mut found = Vec::new();
        for (child,rule,f) in self.incoming(&t.key()) {
            if !f.keys.iter().any(|c| c == col) || child == t.key() && f.columns.iter().any(|c| c == col) { continue; }
            let Some(c) = self.tables.get(&child) else { continue; };
            let Some(r) = c.rules.iter().find(|r| r.name == rule) else { continue; };
            if !self.handed_down(c,r) { found.push((c.oid,r.oid,rule)); }
        }
        found
    }

    /// The copies of a constraint on the partitions of its table.
    pub(super) fn copies(&self, table: u32, rule: &str) -> Vec<(u32,String)> {
        let mut found: Vec<(u32,String)> = Vec::new();
        let mut pending = vec![(table,rule.to_string())];
        while let Some((id,name)) = pending.pop() {
            let Some(t) = self.tables.of(id) else { continue; };
            let Some(r) = t.rules.iter().find(|r| r.name == name) else { continue; };
            for c in self.partitions(t) {
                for x in c.rules.iter().filter(|x| attach::inherits(r,x)) {
                    found.push((c.oid,x.name.clone()));
                    pending.push((c.oid,x.name.clone()));
                }
            }
        }
        found
    }

    /// Check the constraints of a column again after its type changed.
    /// `own` are those that `rules_of` found before.
    pub(super) fn recheck_column(&mut self, t: &mut Table, col: &str, own: &[String]) -> Result<(),SqlError> {
        let mut again = own.to_vec();
        let mut others = Vec::new();
        for (child,rule,f) in self.incoming(&t.key()) {
            if !f.keys.iter().any(|c| c == col) { continue; }
            if child == t.key() { if !again.contains(&rule) { again.push(rule); } } else { others.push((child,rule,f)); }
        }
        for name in &again {
            let Some(r) = t.rules.iter_mut().find(|r| &r.name == name) else { continue; };
            let valid = std::mem::take(&mut r.valid);
            if let Test::Foreign(f) = &r.test {
                let f = f.clone();
                let parent = if f.parent == t.key() { &*t } else { self.tables.get(&f.parent).ok_or_else(no_transaction)? };
                self.comparable(name,t,&slots(t,&f.columns)?,parent,&slots(parent,&f.keys)?)?;
            }
            if valid { self.validate_rule(t,name)?; }
        }
        if others.is_empty() { return Ok(()); }
        self.keep_table(t.clone())?;
        for (child,rule,f) in others {
            let mut c = self.tables.get(&child).ok_or_else(no_transaction)?.clone();
            self.comparable(&rule,&c,&slots(&c,&f.columns)?,t,&slots(t,&f.keys)?)?;
            let Some(r) = c.rules.iter_mut().find(|r| r.name == rule) else { continue; };
            // Only the check matters; the constraint of the other table stays as it is.
            if std::mem::take(&mut r.valid) { self.validate_rule(&mut c,&rule)?; }
        }
        Ok(())
    }

    /// The foreign keys of other tables that reference the dropped ones.
    /// A key that references a partitioned table depends on each partition.
    pub(super) fn drop_dependencies(&mut self, s: &DropTable, found: &mut views::Cascade) -> Result<(),SqlError> {
        for name in &s.names {
            let key = namespace::key(self.resolve_schema(name),&name.name);
            let mut incoming = self.incoming(&key);
            if let Some(t) = self.tables.get(&key) {
                for up in self.above(t) { incoming.extend(self.incoming(&up.key())); }
            }
            for (child,rule,_) in incoming {
                let Some(r) = self.tables.get(&child).and_then(|t| t.rules.iter().find(|r| r.name == rule).map(|r| (t,r))) else { continue; };
                if self.handed_down(r.0,r.1) { continue; }
                if s.names.iter().any(|n| namespace::key(self.resolve_schema(n),&n.name) == child) { continue; }
                let label = self.reg_name(2205,self.tables.get(&child).ok_or_else(no_transaction)?.oid);
                let oid = self.tables.get(&child).and_then(|t| t.rules.iter().find(|r| r.name == rule)).map_or(0,|r| r.oid);
                found.add_at(oid,format!("constraint {} on table {}",rule,label),
                    &format!("table {}",namespace::display_name(name)));
                if !s.cascade { continue; }
                let mut holders = vec![(child,rule)];
                while let Some((child,rule)) = holders.pop() {
                    let t = self.tables.get(&child).ok_or_else(no_transaction)?;
                    if let Some(r) = t.rules.iter().find(|r| r.name == rule) {
                        for c in self.partitions(t) {
                            holders.extend(c.rules.iter().filter(|x| attach::inherits(r,x)).map(|x| (c.key(),x.name.clone())));
                        }
                    }
                    let t = self.tables.get_mut(&child).ok_or_else(no_transaction)?;
                    t.rules.retain(|r| r.name != rule);
                    t.save(self.batch.get_mut().as_mut().ok_or_else(no_transaction)?)?;
                }
            }
        }
        Ok(())
    }

    fn qualified(&self, table:&Table) -> QualifiedName {
        QualifiedName { name:table.name.clone(), schema:Some(self.space_name(table.schema).to_string()), position:0 }
    }

    pub(super) fn truncate_tables(&self, names: &[QualifiedName], cascade: bool) -> Result<Vec<QualifiedName>,SqlError> {
        let mut all = names.to_vec();
        let mut i = 0usize;
        while let Some(table) = all.get(i).cloned() {
            let t = self.ddl_table(&table)?;
            for (child,_,_) in std::iter::once(t).chain(self.above(t)).flat_map(|t| self.incoming(&t.key())) {
                if all.iter().any(|n| namespace::key(self.resolve_schema(n),&n.name) == child) { continue; }
                let relation = self.tables.get(&child).ok_or_else(no_transaction)?;
                if !cascade {
                    return Err(SqlError::new("0A000","cannot truncate a table referenced in a foreign key constraint".to_string())
                        .with_detail(format!("Table \"{}\" references \"{}\".",relation.name,table.name)));
                }
                all.push(self.qualified(relation));
            }
            i = i.saturating_add(1);
        }
        Ok(all)
    }
}

/// What `SET CONSTRAINTS` chose, by OID and never by reference into a
/// reloadable catalog.
#[derive(Clone,Default)]
pub(super) struct Modes {
    all:Option<bool>,
    each:BTreeMap<u32,bool>,
}

impl Modes {
    fn deferred(&self,id:u32,initial:bool) -> bool {
        self.each.get(&id).copied().or(self.all).unwrap_or(initial)
    }
}

/// The checks that a transaction still has to make. They look at the rows as
/// they are by then, so one that is not needed any more does no harm: a
/// rollback to a savepoint or a passed `SET CONSTRAINTS` removes none.
#[derive(Default)]
struct Pending {
    modes:Modes,
    constraints:BTreeMap<u32,bool>,
    // Parent removals and child writes need different diagnostics. Keep
    // keys instead of TIDs so later updates and repairs are visible.
    foreign:BTreeMap<u32,Vec<(bool,Row)>>,
    /// Unlike the checks, each of these has to fire exactly once.
    queue:constraint_triggers::Queue,
}

/// The deferred constraints of a transaction, which the routines that a
/// statement calls share with it.
#[derive(Default)]
pub(super) struct Timing {
    state:std::sync::Arc<std::sync::Mutex<Pending>>,
    /// This transaction's exclusion constraint token, once it has one.
    pub exclusion:std::cell::Cell<Option<u64>>,
}

/// What a rollback to a savepoint or out of an exception block restores.
#[derive(Clone)]
pub struct Moment {
    modes:Modes,
    queue:constraint_triggers::QueueMark,
    pub exclusion:(Option<u64>,u64),
}

impl Timing {
    fn state(&self) -> std::sync::MutexGuard<'_,Pending> { self.state.lock().unwrap_or_else(|e| e.into_inner()) }

    /// For the engine of a called routine.
    pub fn share(&self) -> Timing { Timing { state:self.state.clone(),exclusion:Default::default() } }

    /// `exclusion` is what `exclusion::enter` returned.
    pub fn moment(&self,exclusion:(Option<u64>,u64)) -> Moment {
        let state = self.state();
        Moment { modes:state.modes.clone(),queue:state.queue.mark(),exclusion }
    }

    pub fn rewind(&self,to:&Moment) {
        let mut state = self.state();
        state.modes = to.modes.clone();
        state.queue.rewind(to.queue);
    }

    /// For a statement that fails, which leaves the modes as they were.
    pub fn queue_mark(&self) -> constraint_triggers::QueueMark { self.state().queue.mark() }

    pub fn rewind_queue(&self,to:constraint_triggers::QueueMark) { self.state().queue.rewind(to); }

    pub fn queued(&self) -> usize { self.state().queue.len() }

    pub fn waiting(&self) -> bool { self.state().queue.waiting() }

    pub fn holds(&self,wanted:impl Fn(&constraint_triggers::Deferral) -> bool) -> bool { self.state().queue.holds(wanted) }

    /// Queue an event of a trigger that is deferred now. Gives the variables
    /// back when it is not.
    pub fn defer(&self,of:constraint_triggers::Deferral,function:u32,vars:Vec<plpgsql::Var>) -> Option<Vec<plpgsql::Var>> {
        let mut state = self.state();
        if !state.modes.deferred(of.trigger,of.initial) { return Some(vars); }
        state.queue.push(of,function,vars);
        None
    }

    /// See `Queue::take`. The event has left the lock when its function runs.
    pub fn next_event(&self,from:usize,to:usize,commit:bool) -> Option<(usize,u32,u32,Vec<plpgsql::Var>)> {
        let mut state = self.state();
        let Pending { modes,queue,.. } = &mut *state;
        queue.take(from,to,|id,initial| commit || !modes.deferred(id,initial))
    }

    pub fn mark(&self,id:u32,initial:bool) { self.state().constraints.insert(id,initial); }

    fn foreign(&self,oid:u32,initial:bool,parent:bool,key:Row) {
        let mut state = self.state();
        state.constraints.insert(oid,initial);
        state.foreign.entry(oid).or_default().push((parent,key));
    }

    fn deferred(&self,id:u32,initial:bool) -> bool { self.state().modes.deferred(id,initial) }

    /// The constraints to check now, or all of them for a commit.
    fn due(&self,commit:bool) -> Vec<u32> {
        let state = self.state();
        state.constraints.iter().filter(|(&id,&initial)| commit || !state.modes.deferred(id,initial)).map(|(&id,_)| id).collect()
    }

    /// Lend the keys of a foreign key. Its check may call functions, which
    /// can use the state themselves.
    fn lend(&self,oid:u32) -> Vec<(bool,Row)> { self.state().foreign.remove(&oid).unwrap_or_default() }

    fn give_back(&self,oid:u32,mut keys:Vec<(bool,Row)>) {
        if keys.is_empty() { return; }
        let mut state = self.state();
        if let Some(mut later) = state.foreign.remove(&oid) { keys.append(&mut later); }
        state.foreign.insert(oid,keys);
    }

    fn clear(&self) {
        let mut state = self.state();
        state.constraints.clear();
        state.foreign.clear();
        state.queue = Default::default();
    }

    /// A replacement tree has already validated every existing key. The old
    /// one stays pending, since a rollback can bring it back.
    pub fn rebuilt(&self,old:u32,new:u32) {
        let mut state = self.state();
        if let Some(mode) = state.modes.each.remove(&old) { state.modes.each.insert(new,mode); }
    }
}

impl Engine {
    /// Whether `name` in schema `space` means this index of a table: by its
    /// own name, or by that of an index above it.
    fn handed_from(&self, t: &Table, x: &index::Index, space: u32, name: &str) -> bool {
        let (mut at,mut index) = (t,x);
        loop {
            if at.schema == space && index.spec.name == name { return true; }
            let Some(up) = &index.extra.parent else { return false; };
            let Some(p) = self.parent(at) else { return false; };
            let Some(next) = p.indexes.iter().find(|x| &x.spec.name == up) else { return false; };
            at = p;
            index = next;
        }
    }

    /// The constraints of this name in a schema, and for each whether it
    /// starts out deferred, if it can be.
    fn constraints_named(&self, space: u32, name: &str) -> Vec<(u32,Option<bool>)> {
        let mut found = Vec::new();
        for table in self.tables.values() {
            found.extend(table.indexes.iter().filter(|x| x.owner!=index::Owner::None && self.handed_from(table,x,space,name))
                .map(|x| (x.oid,x.extra.options.mode)));
            if table.schema != space { continue; }
            found.extend(table.rules.iter().filter(|r| r.name == name)
                .map(|r| (r.oid,match &r.test { Test::Foreign(f)=>f.mode,_=>None })));
        }
        found.extend(self.objects.triggers.values().map(|(t,_)| t).filter(|t| t.constraint && t.constraint_name() == name
            && self.tables.of(t.table_oid).map_or(false,|on| on.schema == space)).map(|t| (t.oid,t.mode)));
        found
    }

    /// A name without a schema means the constraints in the first schema on
    /// the search path that has any of that name.
    pub(super) fn set_constraints(&mut self,ids:&[sql::QualifiedName],mode:bool) -> Result<QueryResult,SqlError> {
        let mut next = self.timing.state().modes.clone();
        if ids.is_empty() {
            next.each.clear();
            next.all = Some(mode);
        }
        for id in ids {
            let spaces = match &id.schema { Some(s) => vec![self.required_schema(s)?],None => self.path_ids(true) };
            let found = spaces.iter().map(|&s| self.constraints_named(s,&id.name)).find(|all| !all.is_empty())
                .ok_or_else(|| SqlError::new("42704",format!("constraint \"{}\" does not exist",id.name)))?;
            for (oid,initial) in found {
                if initial.is_some() { next.each.insert(oid,mode); }
                else if mode { return Err(SqlError::new("42809",format!("constraint \"{}\" is not deferrable",id.name))); }
            }
        }
        let saved = std::mem::replace(&mut self.timing.state().modes,next);
        if let Err(e) = self.recheck(false).and_then(|_| self.fire_events(false)) { self.timing.state().modes = saved; return Err(e); }
        let mut result = QueryResult::command("SET CONSTRAINTS".to_string());
        if !self.explicit {
            result = result.with_notice("WARNING",SqlError::new("25P01","SET CONSTRAINTS can only be used in transaction blocks".to_string()));
        }
        Ok(result)
    }

    /// Validate under logical locks before claiming the installer. A
    /// successful check retains the row and key grants until publication.
    /// Deferred triggers fire here too, so what they write is part of the
    /// transaction. One that does what a private writer can't leaves
    /// `snapshot_denied` set and all of the work for the installer.
    pub fn validate_private(&mut self,client:locks::Client) -> Result<(),SqlError> {
        let events = self.timing.waiting();
        if !events && self.timing.due(true).is_empty() { return Ok(()); }
        self.participate(client,false)?;
        let mark = if events { Some(plpgsql::Spi::mark(self)?) } else { None };
        let mut result = self.recheck(true);
        if let Some(mark) = mark.filter(|_| self.snapshot_denied()) {
            drop(self.runtime.take_notices());
            plpgsql::Spi::rollback(self,mark)?;
            if result.is_ok() { result = Err(SqlError::new("25006","cannot execute a write in a snapshot reader".to_string())); }
        }
        self.clear_probe();
        result
    }

    /// The transaction sees the final state after a swap or repair. A
    /// constraint dropped before the check no longer appears in the catalog.
    pub(super) fn recheck(&mut self,commit:bool) -> Result<(),SqlError> {
        loop {
            self.recheck_rows(commit)?;
            // The functions may have written rows that need another look.
            if !commit || !self.fire_events(true)? { break; }
        }
        if commit && !self.snapshot_denied() { self.timing.clear(); }
        Ok(())
    }

    fn recheck_rows(&mut self,commit:bool) -> Result<(),SqlError> {
        for oid in self.timing.due(commit) {
            let keys = self.timing.lend(oid);
            let result = self.recheck_one(oid,&keys);
            self.timing.give_back(oid,keys);
            result?;
        }
        Ok(())
    }

    fn recheck_one(&self,oid:u32,keys:&[(bool,Row)]) -> Result<(),SqlError> {
        for t in self.tables.values() {
            if let Some(x) = t.indexes.iter().find(|x|x.oid==oid) {
                x.validate_unique(self,t)?;
            }
            let Some(r) = t.rules.iter().find(|r|r.oid==oid) else { continue; };
            let Test::Foreign(f) = &r.test else { continue; };
            // NOT VALID may have pre-existing orphans. Only keys touched
            // since the last check are pending.
            let parent = self.tables.get(&f.parent).ok_or_else(no_transaction)?;
            for (removed,key) in keys {
                if key.iter().any(Value::is_null) {
                    if !f.full || key.iter().all(Value::is_null) { continue; }
                } else if !self.matches_key(parent,&f.keys,key,true)?.is_empty() { continue; }
                let rows = self.matches_key(t,&f.columns,key,false)?;
                if let Some(((oid,_),row)) = rows.first() {
                    if *removed { return Err(self.referenced(parent,t,f,&r.name,key)?); }
                    self.check_foreign(if *oid == t.oid { t } else { self.trigger_table(*oid)? },row,f,&r.name)?;
                }
            }
        }
        Ok(())
    }
}
