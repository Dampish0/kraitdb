//! `CREATE TABLE .. INHERITS`, `INHERIT` and `NO INHERIT`, and how ALTER,
//! DROP and TRUNCATE of a table reach the ones that inherit from it.
//!
//! A child keeps which of its columns and checks it has only from its
//! parents. How many parents hand one down is counted from the parents'
//! own definitions, so nothing else needs to be kept in step. Reading and
//! writing such tables is `inherit`'s.
use super::*;
use constraints::{Rule,Test};
use plpgsql::Spi;
use sql::Alter;
use crate::like::Slot;

/// What a new table has from the tables that it `INHERITS`.
#[derive(Default)]
pub(super) struct Lineage {
    parents: Vec<Table>,
    handed: BTreeSet<String>,
}

fn fail<T>(code: &'static str, message: String) -> Result<T,SqlError> { Err(SqlError::new(code,message)) }

fn same_type(a: &ColumnDef, b: &ColumnDef) -> bool {
    a.ty == b.ty && a.max_length == b.max_length && a.domain == b.domain
}

fn versus(e: SqlError, a: &ColumnDef, b: &ColumnDef) -> SqlError {
    e.with_detail(format!("{} versus {}",a.type_display(),b.type_display()))
}

/// Whether a table's children get this check too.
fn hands_down(r: &Rule) -> bool { !r.alone && matches!(r.test,Test::Check(_)) }

/// A parent's check in terms of its child.
fn moved(e: &sql::Expr, parent: &str, child: &str) -> sql::Expr {
    let mut e = e.clone();
    alter::rename_columns(vec![&mut e],parent,child,true);
    e
}

/// A column that a new table both inherits and declares.
pub(super) fn overlay(base: ColumnDef, own: ColumnDef) -> Result<ColumnDef,SqlError> {
    let name = &base.name;
    if !same_type(&base,&own) {
        return Err(versus(SqlError::new("42804",format!("column \"{}\" has a type conflict",name)),&base,&own));
    }
    if base.collation != own.collation { return fail("42P21",format!("column \"{}\" has a collation conflict",name)); }
    if base.generated.is_some() {
        if own.identity.is_some() { return fail("42611",format!("column \"{}\" inherits from generated column but specifies identity",name)); }
        if own.default.is_some() { return fail("42611",format!("column \"{}\" inherits from generated column but specifies default",name)); }
    } else if own.generated.is_some() {
        return Err(SqlError::new("42611",format!("child column \"{}\" specifies generation expression",name))
            .with_hint("A child table column cannot be generated unless its parent column is.".to_string()));
    }
    let mut c = base;
    c.not_null |= own.not_null;
    if own.identity.is_some() || own.default.is_some() { c.default = own.default; }
    if own.generated.is_some() { c.generated = own.generated; }
    c.identity = own.identity;
    c.small = own.small;
    if own.physical != Default::default() { c.physical = own.physical; }
    Ok(c)
}

impl Table {
    /// Forget what is no longer there of the columns and checks it was handed.
    pub(super) fn tidy(&mut self) {
        if self.part.handed.is_empty() && self.part.rules.is_empty() { return; }
        let (mut handed,mut rules) = (std::mem::take(&mut self.part.handed),std::mem::take(&mut self.part.rules));
        handed.retain(|n| self.column_index(n).is_some());
        rules.retain(|n| self.rules.iter().any(|r| r.name == *n));
        self.part.handed = handed;
        self.part.rules = rules;
    }
}

impl Engine {
    /// The tables that `t` inherits from directly.
    pub(super) fn parents(&self, t: &Table) -> Vec<&Table> {
        t.part.inherits.iter().filter_map(|oid| self.tables.values().find(|p| p.oid == *oid)).collect()
    }

    /// How many parents of `t` have the column, and whether it is also its own.
    pub(super) fn column_lineage(&self, t: &Table, name: &str) -> (usize,bool) {
        if t.part.parent.is_some() { return (1,false); }
        let count = self.parents(t).into_iter().filter(|p| p.column_index(name).is_some()).count();
        // A generated column can go from the parent alone.
        (count,count == 0 || !t.part.handed.contains(name))
    }

    /// The same for a check.
    pub(super) fn rule_lineage(&self, t: &Table, name: &str) -> (usize,bool) {
        (self.parents(t).into_iter().filter(|p| p.rules.iter().any(|r| r.name == name && hands_down(r))).count(),!t.part.rules.contains(name))
    }

    /// What keeps `p` from being a parent.
    fn heritable(&self, p: &Table, temporary: bool) -> Result<(),SqlError> {
        if p.part.key.is_some() { return fail("42809",format!("cannot inherit from partitioned table \"{}\"",p.name)); }
        if p.part.parent.is_some() { return fail("42809",format!("cannot inherit from partition \"{}\"",p.name)); }
        if p.kind() != "table" { return fail("42809",format!("inherited relation \"{}\" is not a table or foreign table",p.name)); }
        if p.schema == temporary::TEMP && !temporary {
            return fail("42809",format!("cannot inherit from temporary relation \"{}\"",p.name));
        }
        self.require_owner(p.oid,"table",&p.name)
    }

    /// Put the columns of the tables that `s` inherits before its own ones.
    pub(super) fn inherit_slots<'a>(&mut self, s: &'a CreateTable, schema: u32, own: Vec<Slot<'a>>) -> Result<(Vec<Slot<'a>>,Lineage),SqlError> {
        if s.inherits.is_empty() { return Ok((own,Lineage::default())); }
        if s.partition.is_some() { return fail("42P17","cannot create partitioned table as inheritance child".to_string()); }
        for (i,slot) in own.iter().enumerate() {
            if own.iter().take(i).any(|other| other.name() == slot.name()) {
                return fail(codes::DUPLICATE_COLUMN,format!("column \"{}\" specified more than once",slot.name()));
            }
        }
        let mut parents: Vec<Table> = Vec::new();
        for name in &s.inherits {
            if let Some(schema) = name.schema.as_ref().filter(|s| self.space_id(s).is_none()) {
                return Err(namespace::missing(schema));
            }
            self.known_schema(name)?;
            let p = self.lookup(name).map_err(|mut e| { e.position = None; e })?.clone();
            if parents.iter().any(|q| q.oid == p.oid) {
                return fail("42P07",format!("relation \"{}\" would be inherited from more than once",p.name));
            }
            self.heritable(&p,schema == temporary::TEMP)?;
            parents.push(p);
        }
        // With the generation expression as text, and whether the parents
        // disagree about it or the default.
        let mut columns: Vec<(ColumnDef,Option<String>,bool)> = Vec::new();
        for p in &parents {
            for c in &p.columns {
                let mut c = c.clone();
                let text = c.generated.as_ref().and_then(|e| system::deparse::part(self,p,e));
                if c.identity.take().is_some() { c.default = None; }
                c.physical.options.clear();
                if let Some(e) = c.generated.take() { c.generated = Some(moved(&e,&p.name,&s.name.name)); }
                let Some((old,had,torn)) = columns.iter_mut().find(|(old,..)| old.name == c.name) else {
                    columns.push((c,text,false));
                    continue;
                };
                self.notice("NOTICE",SqlError::new("00000",format!("merging multiple inherited definitions of column \"{}\"",c.name)));
                if !same_type(old,&c) {
                    return Err(versus(SqlError::new("42804",format!("inherited column \"{}\" has a type conflict",c.name)),old,&c));
                }
                if old.collation != c.collation { return fail("42P21",format!("inherited column \"{}\" has a collation conflict",c.name)); }
                if old.generated.is_some() != c.generated.is_some() {
                    return fail("42804",format!("inherited column \"{}\" has a generation conflict",c.name));
                }
                old.not_null |= c.not_null;
                if old.generated.is_some() { *torn |= *had != text; }
                else if old.default.is_none() { old.default = c.default; }
                else if c.default.is_some() { *torn |= self.column_default(old)? != self.column_default(&c)?; }
            }
        }
        let mut handed: BTreeSet<String> = columns.iter().map(|(c,..)| c.name.clone()).collect();
        let mut slots: Vec<(Slot<'a>,bool)> = columns.into_iter().map(|(c,_,torn)| (Slot::Copied(c,None),torn)).collect();
        for (n,slot) in own.into_iter().enumerate() {
            let Some(at) = slots.iter().position(|(old,_)| old.name() == slot.name()).filter(|_| handed.remove(slot.name()))
                else { slots.push((slot,false)); continue; };
            let mut note = SqlError::new("00000",format!("{} column \"{}\" with inherited definition",
                if at == n { "merging" } else { "moving and merging" },slot.name()));
            if at != n { note = note.with_detail("User-specified column moved to the position of the inherited column.".to_string()); }
            self.notice("NOTICE",note);
            let Some(place) = slots.get_mut(at) else { return Err(no_transaction()); };
            let base = match &mut place.0 { Slot::Copied(c,_) => c.clone(), _ => return Err(no_transaction()) };
            match slot {
                Slot::Written(c) => *place = (Slot::Merged(base,c),place.1 && c.default.is_none() && c.generated.is_none()),
                Slot::Copied(c,sequence) => {
                    let settled = c.default.is_some() || c.generated.is_some();
                    *place = (Slot::Copied(overlay(base,c)?,sequence),place.1 && !settled);
                }
                Slot::Merged(..) => return Err(no_transaction()),
            }
        }
        for (slot,torn) in &slots {
            if *torn {
                let what = if matches!(slot,Slot::Copied(c,_) if c.generated.is_some()) { ("generation expressions","a generation expression") }
                    else { ("default values","a default") };
                return Err(SqlError::new("42611",format!("column \"{}\" inherits conflicting {}",slot.name(),what.0))
                    .with_hint(format!("To resolve the conflict, specify {} explicitly.",what.1)));
            }
        }
        Ok((slots.into_iter().map(|(s,_)| s).collect(),Lineage { parents,handed }))
    }

    /// Give a new table the checks of its parents, and make it their child.
    pub(super) fn descend_from(&mut self, t: &mut Table, from: Lineage) -> Result<(),SqlError> {
        t.part.handed = from.handed;
        for mut p in from.parents {
            for r in &p.rules {
                let Test::Check(e) = &r.test else { continue; };
                if r.alone { continue; }
                let e = moved(e,&p.name,&t.name);
                if let Some(old) = t.rules.iter().find(|old| old.name == r.name) {
                    let Test::Check(old) = &old.test else { return Err(no_transaction()); };
                    if constraints::check(t,old,None)? != constraints::check(t,&e,None)? {
                        return fail("42710",format!("check constraint name \"{}\" appears multiple times but with different expressions",r.name));
                    }
                    continue;
                }
                let oid = self.batch.get_mut().as_mut().ok_or_else(no_transaction)?.catalog_oid()?;
                t.rules.push(Rule { oid,name:r.name.clone(),valid:true,alone:false,test:Test::Check(e) });
                t.part.rules.insert(r.name.clone());
            }
            t.part.inherits.push(p.oid);
            if !p.part.heirs {
                p.part.heirs = true;
                self.keep_table(p)?;
            }
        }
        t.rules.sort_by(|a,b| a.name.cmp(&b.name));
        Ok(())
    }

    /// Whether `t` already has the check, so that a new one only joins it.
    /// `below`: the new one comes from a parent.
    pub(super) fn join_rule(&mut self, t: &mut Table, new: &Rule, below: bool) -> Result<bool,SqlError> {
        let Test::Check(e) = &new.test else { return Ok(false); };
        let Some(old) = t.rules.iter().find(|r| r.name == new.name) else { return Ok(false); };
        let Test::Check(have) = &old.test else { return Ok(false); };
        if !below && !t.part.rules.contains(&new.name) { return Ok(false); }
        if constraints::check(t,have,None)? != constraints::check(t,e,None)? { return Ok(false); }
        let clash = if old.alone { Some("non-inherited") }
            else if new.alone && self.rule_lineage(t,&new.name).0 > 0 { Some("inherited") }
            else if new.valid && !old.valid { Some("NOT VALID") } else { None };
        if let Some(what) = clash {
            return fail("42P17",format!("constraint \"{}\" conflicts with {} constraint on relation \"{}\"",new.name,what,t.name));
        }
        self.notice("NOTICE",SqlError::new("00000",format!("merging constraint \"{}\" with inherited definition",new.name)));
        if !below { t.part.rules.remove(&new.name); }
        Ok(true)
    }

    /// Whether a change is for `alter_heirs`.
    pub(super) fn has_kin(&self, t: &Table, action: &Alter) -> bool {
        t.part.heirs || !t.part.inherits.is_empty() || matches!(action,Alter::Inherit(_) | Alter::NoInherit(_))
    }

    /// ALTER TABLE of a table that inherits or is inherited from.
    pub(super) fn alter_heirs(&mut self, name: &QualifiedName, t: &Table, action: &Alter, owner: bool, only: bool) -> Result<QueryResult,SqlError> {
        if let Alter::Inherit(p) | Alter::NoInherit(p) = action {
            self.require_owner(t.oid,"table",&t.name)?;
            let p = self.ddl_table(p)?.clone();
            if matches!(action,Alter::Inherit(_)) { self.start_inheriting(t.clone(),p)?; } else { self.stop_inheriting(t.clone(),&p)?; }
            return Ok(QueryResult::command("ALTER TABLE".to_string()));
        }
        if owner { self.require_owner(t.oid,"table",&t.name)?; }
        self.guard_handed(t,action)?;
        let below: Vec<(u32,QualifiedName)> = if only { Vec::new() }
            else { self.descendants(t).into_iter().skip(1).map(|c| (c.oid,self.table_name(c))).collect() };
        if only && !self.heirs(t).is_empty() { self.guard_alone(t,action)?; }
        let old: Vec<String> = t.rules.iter().map(|r| r.name.clone()).collect();
        let mut result = QueryResult::command("ALTER TABLE".to_string());
        match action {
            Alter::Add(c) => {
                if c.identity.is_some() && !below.is_empty() {
                    return fail("42P16","cannot recursively add identity column to table that has child tables".to_string());
                }
                result = self.alter_one(name,action,owner)?;
                let now = self.trigger_table(t.oid)?;
                let column = now.columns.last().cloned().ok_or_else(no_transaction)?;
                let rules: Vec<Rule> = now.rules.iter().filter(|r| !old.contains(&r.name)).cloned().collect();
                self.column_below(t.oid,&column,c.not_null,64)?;
                for r in &rules { self.rule_below(t.oid,r,64)?; }
            }
            Alter::Drop(id,cascade) => {
                let losing = self.losing(t,&id.name,only,64);
                if !*cascade && losing.len() > 1 {
                    let lines: Vec<String> = losing.iter().filter_map(|c| {
                        let other = c.column_index(&id.name).and_then(|i| c.dependent(i))?;
                        Some(format!("column {} of table {} depends on column {} of table {}",other,c.name,id.name,c.name))
                    }).collect();
                    if !lines.is_empty() {
                        return Err(SqlError::new("2BP01","cannot drop desired object(s) because other objects depend on them".to_string())
                            .with_detail(lines.join("\n")).with_hint("Use DROP ... CASCADE to drop the dependent objects too.".to_string()));
                    }
                }
                self.drop_below(t.oid,action,&id.name,false,only,64,&mut result)?;
                self.drop_here(t.oid,name,action,owner,&mut result)?;
                gather(&mut result);
            }
            Alter::DropConstraint(id,..) => {
                if t.rules.iter().any(|r| r.name == id.name && hands_down(r)) {
                    self.drop_below(t.oid,action,&id.name,true,only,64,&mut result)?;
                }
                result.notices.extend(self.alter_one(name,action,owner)?.notices);
            }
            Alter::Rename(was,_) => {
                self.sole_line(t.oid,&below,&was.name,false,"rename")?;
                for (oid,n) in below.iter().map(|(oid,n)| (*oid,n)).chain(std::iter::once((t.oid,name))) {
                    self.rename_handed(oid,action);
                    result.notices.extend(self.alter_one(n,action,owner && oid == t.oid)?.notices);
                }
            }
            Alter::RenameConstraint(was,_) if t.rules.iter().any(|r| r.name == was.name && hands_down(r)) => {
                self.sole_line(t.oid,&below,&was.name,true,"rename")?;
                for (oid,n) in below.iter().map(|(oid,n)| (*oid,n)).chain(std::iter::once((t.oid,name))) {
                    self.rename_handed(oid,action);
                    result.notices.extend(self.alter_one(n,action,owner && oid == t.oid)?.notices);
                }
            }
            Alter::ColumnType(id,..) => {
                self.sole_line(t.oid,&below,&id.name,false,"alter")?;
                result = self.alter_one(name,action,owner)?;
                for (_,n) in &below { self.alter_one(n,action,false)?; }
            }
            Alter::Constraint(..) => {
                result = self.alter_one(name,action,owner)?;
                let rules: Vec<Rule> = self.trigger_table(t.oid)?.rules.iter().filter(|r| !old.contains(&r.name)).cloned().collect();
                for r in &rules { self.rule_below(t.oid,r,64)?; }
            }
            Alter::PrimaryKey { .. } | Alter::UsingIndex { primary: true, .. } => {
                result = self.alter_one(name,action,owner)?;
                let t = self.trigger_table(t.oid)?;
                let keys: Vec<String> = t.primary_key.iter().filter_map(|&i| t.columns.get(i)).map(|c| c.name.clone()).collect();
                for (_,n) in &below {
                    for k in &keys { self.alter_one(n,&Alter::NotNull(sql::Ident { name:k.clone(),position:0 },true),false)?; }
                }
            }
            Alter::Default(..) | Alter::NotNull(..) | Alter::Storage(..) | Alter::Statistics(..) => {
                result = self.alter_one(name,action,owner)?;
                for (_,n) in &below { self.alter_one(n,action,false)?; }
            }
            Alter::Validate(id) => {
                result = self.alter_one(name,action,owner)?;
                if t.rules.iter().any(|r| r.name == id.name && hands_down(r)) {
                    for (_,n) in &below { self.alter_one(n,action,false)?; }
                }
            }
            _ => result = self.alter_one(name,action,owner)?,
        }
        Ok(result)
    }

    /// What can't be changed in a child alone.
    fn guard_handed(&self, t: &Table, action: &Alter) -> Result<(),SqlError> {
        let column = |id: &sql::Ident, verb: &str| if self.column_lineage(t,&id.name).0 > 0 {
            fail("42P16",format!("cannot {} inherited column \"{}\"",verb,id.name))
        } else { Ok(()) };
        match action {
            Alter::Drop(id,_) => column(id,"drop"),
            Alter::ColumnType(id,..) => column(id,"alter"),
            Alter::Rename(id,_) => column(id,"rename"),
            Alter::DropConstraint(id,..) if self.rule_lineage(t,&id.name).0 > 0 =>
                fail("42P16",format!("cannot drop inherited constraint \"{}\" of relation \"{}\"",id.name,t.name)),
            Alter::RenameConstraint(id,_) if self.rule_lineage(t,&id.name).0 > 0 =>
                fail("42P16",format!("cannot rename inherited constraint \"{}\"",id.name)),
            _ => Ok(()),
        }
    }

    /// What `ONLY` can't change in a table with children.
    fn guard_alone(&self, t: &Table, action: &Alter) -> Result<(),SqlError> {
        match action {
            Alter::Add(_) => fail("42P16","column must be added to child tables too".to_string()),
            Alter::Rename(id,_) => fail("42P16",format!("inherited column \"{}\" must be renamed in child tables too",id.name)),
            Alter::ColumnType(id,..) => fail("42P16",format!("type of inherited column \"{}\" must be changed in child tables too",id.name)),
            Alter::RenameConstraint(id,_) if t.rules.iter().any(|r| r.name == id.name && hands_down(r)) =>
                fail("42P16",format!("inherited constraint \"{}\" must be renamed in child tables too",id.name)),
            Alter::Validate(id) if t.rules.iter().any(|r| r.name == id.name && !r.valid && hands_down(r)) =>
                fail("42P16","constraint must be validated on child tables too".to_string()),
            Alter::Constraint(sql::Constraint::Check(_,_,false),_) => fail("42P16","constraint must be added to child tables too".to_string()),
            _ => Ok(()),
        }
    }

    /// Refuse a change to the tables `below` the one with OID `root` that one
    /// of them would need from a parent outside as well.
    fn sole_line(&self, root: u32, below: &[(u32,QualifiedName)], name: &str, rule: bool, verb: &str) -> Result<(),SqlError> {
        for (oid,_) in below {
            let t = self.trigger_table(*oid)?;
            let outside = self.parents(t).into_iter().any(|p| p.oid != root && !below.iter().any(|(oid,_)| *oid == p.oid) &&
                if rule { p.rules.iter().any(|r| r.name == name && hands_down(r)) } else { p.column_index(name).is_some() });
            if outside {
                let of = if verb == "alter" { format!(" of relation \"{}\"",t.name) } else { String::new() };
                return fail("42P16",format!("cannot {} inherited {} \"{}\"{}",verb,if rule { "constraint" } else { "column" },name,of));
            }
        }
        Ok(())
    }

    /// Give the children of a table a column it has just got.
    fn column_below(&mut self, of: u32, column: &ColumnDef, required: bool, depth: usize) -> Result<(),SqlError> {
        let depth = depth.checked_sub(1).ok_or_else(too_deep)?;
        for mut c in self.heirs(self.trigger_table(of)?).into_iter().cloned().collect::<Vec<_>>() {
            if let Some(own) = c.columns.iter().find(|own| own.name == column.name) {
                if !same_type(own,column) {
                    return Err(versus(SqlError::new("42804",format!("child table \"{}\" has different type for column \"{}\"",c.name,column.name)),own,column));
                }
                if own.collation != column.collation {
                    return fail("42P21",format!("child table \"{}\" has different collation for column \"{}\"",c.name,column.name));
                }
                self.notice("NOTICE",SqlError::new("00000",format!("merging definition of column \"{}\" for child \"{}\"",column.name,c.name)));
                continue;
            }
            c.check_new_name(&column.name)?;
            self.keep_columns(&c,views::Change::Names)?;
            self.append_column(&mut c,column.clone(),required)?;
            c.part.handed.insert(column.name.clone());
            c.rebind()?;
            let oid = c.oid;
            self.keep_table(c)?;
            self.column_below(oid,column,required,depth)?;
        }
        Ok(())
    }

    /// Give the children of a table a check it has just got.
    fn rule_below(&mut self, of: u32, rule: &Rule, depth: usize) -> Result<(),SqlError> {
        let depth = depth.checked_sub(1).ok_or_else(too_deep)?;
        let Test::Check(e) = &rule.test else { return Ok(()); };
        if rule.alone { return Ok(()); }
        let parent = self.trigger_table(of)?;
        let above = parent.name.clone();
        for mut c in self.heirs(parent).into_iter().cloned().collect::<Vec<_>>() {
            let mut new = Rule { test:Test::Check(moved(e,&above,&c.name)),..rule.clone() };
            if self.join_rule(&mut c,&new,true)? {
                self.keep_table(c)?;
                continue;
            }
            if c.rules.iter().any(|r| r.name == new.name) || c.indexes.iter().any(|x| x.owner != index::Owner::None && x.spec.name == new.name) {
                return fail("42710",format!("constraint \"{}\" for relation \"{}\" already exists",new.name,c.name));
            }
            new.oid = self.batch.get_mut().as_mut().ok_or_else(no_transaction)?.catalog_oid()?;
            new.valid = false;
            let next = new.clone();
            c.part.rules.insert(new.name.clone());
            c.rules.push(new);
            c.rules.sort_by(|a,b| a.name.cmp(&b.name));
            if rule.valid { self.validate_rule(&mut c,&rule.name)?; }
            let oid = c.oid;
            self.keep_table(c)?;
            self.rule_below(oid,&Rule { valid:rule.valid,..next },depth)?;
        }
        Ok(())
    }

    /// Before a column or check goes from a table, take it from the children
    /// that have it from nowhere else. With `only` it becomes their own.
    fn drop_below(&mut self, of: u32, action: &Alter, name: &str, rule: bool, only: bool, depth: usize, result: &mut QueryResult) -> Result<(),SqlError> {
        let depth = depth.checked_sub(1).ok_or_else(too_deep)?;
        for mut c in self.heirs(self.trigger_table(of)?).into_iter().cloned().collect::<Vec<_>>() {
            let (count,own) = if rule { self.rule_lineage(&c,name) } else { self.column_lineage(&c,name) };
            if own || count == 0 { continue; }
            if only {
                if rule { c.part.rules.remove(name); } else { c.part.handed.remove(name); }
                self.keep_table(c)?;
            } else if count == 1 {
                self.drop_below(c.oid,action,name,rule,false,depth,result)?;
                let n = self.table_name(&c);
                self.drop_here(c.oid,&n,action,false,result)?;
            }
        }
        Ok(())
    }

    /// Drops from one table alone, after the generated columns of that table
    /// that read what goes.
    fn drop_here(&mut self, oid: u32, name: &QualifiedName, action: &Alter, owner: bool, result: &mut QueryResult) -> Result<(),SqlError> {
        if let Alter::Drop(id,true) = action {
            loop {
                let t = self.trigger_table(oid)?;
                let Some(other) = t.column_index(&id.name).and_then(|i| t.dependent(i)) else { break; };
                let label = format!("drop cascades to column {} of table {}",other,t.name);
                result.notices.push(Notice { severity:"NOTICE",error:SqlError::new("00000",label) });
                let inner = self.alter_one(name,&Alter::Drop(sql::Ident { name:other,position:0 },true),owner)?;
                result.notices.extend(inner.notices);
            }
        }
        result.notices.extend(self.alter_one(name,action,owner)?.notices);
        Ok(())
    }

    /// The tables that lose a column when `t` does.
    fn losing(&self, t: &Table, name: &str, only: bool, depth: usize) -> Vec<Table> {
        let mut out = vec![t.clone()];
        let Some(depth) = depth.checked_sub(1).filter(|_| !only) else { return out; };
        for c in self.heirs(t) {
            if self.column_lineage(c,name) == (1,false) { out.extend(self.losing(c,name,false,depth)); }
        }
        out
    }

    /// Let what a table was handed follow a new name.
    fn rename_handed(&mut self, oid: u32, action: &Alter) {
        let Some(t) = self.tables.values_mut().find(|t| t.oid == oid) else { return; };
        match action {
            Alter::Rename(old,new) if t.part.handed.remove(&old.name) => { t.part.handed.insert(new.name.clone()); }
            Alter::RenameConstraint(old,new) if t.part.rules.remove(&old.name) => { t.part.rules.insert(new.name.clone()); }
            _ => {}
        }
    }

    fn start_inheriting(&mut self, mut c: Table, mut p: Table) -> Result<(),SqlError> {
        if c.part.parent.is_some() { return fail("42809","cannot change inheritance of a partition".to_string()); }
        if c.part.key.is_some() { return fail("42809","cannot change inheritance of partitioned table".to_string()); }
        if p.part.parent.is_some() { return fail("42809","cannot inherit from a partition".to_string()); }
        self.heritable(&p,c.schema == temporary::TEMP)?;
        if self.descendants(&c).iter().any(|d| d.oid == p.oid) {
            return Err(SqlError::new("42P07","circular inheritance not allowed".to_string())
                .with_detail(format!("\"{}\" is already a child of \"{}\".",p.name,c.name)));
        }
        if let Some((tr,_)) = self.objects.triggers.values().find(|(tr,_)| tr.table_oid == c.oid && tr.row && !tr.referencing.is_empty()) {
            return Err(SqlError::new("0A000",format!("trigger \"{}\" prevents table \"{}\" from becoming an inheritance child",tr.name,c.name))
                .with_detail("ROW triggers with transition tables are not supported in inheritance hierarchies.".to_string()));
        }
        if c.part.inherits.contains(&p.oid) {
            return fail("42P07",format!("relation \"{}\" would be inherited from more than once",p.name));
        }
        for from in &p.columns {
            let Some(own) = c.columns.iter().find(|own| own.name == from.name) else {
                return fail("42804",format!("child table is missing column \"{}\"",from.name));
            };
            if !same_type(own,from) {
                return fail("42804",format!("child table \"{}\" has different type for column \"{}\"",c.name,from.name));
            }
            if own.collation != from.collation {
                return fail("42P21",format!("child table \"{}\" has different collation for column \"{}\"",c.name,from.name));
            }
            if from.not_null && !own.not_null {
                return fail("42804",format!("column \"{}\" in child table must be marked NOT NULL",from.name));
            }
            if from.generated.is_some() != own.generated.is_some() {
                return fail("42804",format!("column \"{}\" in child table must{} be a generated column",from.name,
                    if from.generated.is_some() { "" } else { " not" }));
            }
        }
        for from in p.rules.iter().filter(|r| hands_down(r)) {
            let (Test::Check(e),own) = (&from.test,c.rules.iter().find(|r| r.name == from.name)) else { continue; };
            let Some((own,Test::Check(have))) = own.map(|r| (r,&r.test)) else {
                return fail("42804",format!("child table is missing constraint \"{}\"",from.name));
            };
            if constraints::check(&c,have,None)? != constraints::check(&c,&moved(e,&p.name,&c.name),None)? {
                return fail("42804",format!("child table \"{}\" has different definition for check constraint \"{}\"",c.name,from.name));
            }
            let clash = if own.alone { "non-inherited" } else if from.valid && !own.valid { "NOT VALID" } else { continue; };
            return fail("42P17",format!("constraint \"{}\" conflicts with {} constraint on child table \"{}\"",from.name,clash,c.name));
        }
        c.part.inherits.push(p.oid);
        self.keep_table(c)?;
        if !p.part.heirs {
            p.part.heirs = true;
            self.keep_table(p)?;
        }
        Ok(())
    }

    fn stop_inheriting(&mut self, mut c: Table, p: &Table) -> Result<(),SqlError> {
        if c.part.parent.is_some() { return fail("42809","cannot change inheritance of a partition".to_string()); }
        if !c.part.inherits.contains(&p.oid) {
            return fail("42P01",format!("relation \"{}\" is not a parent of relation \"{}\"",p.name,c.name));
        }
        c.part.inherits.retain(|oid| *oid != p.oid);
        // What no other parent hands down is the table's own from now on.
        let handed: BTreeSet<String> = c.part.handed.iter().filter(|n| self.column_lineage(&c,n).0 > 0).cloned().collect();
        let rules: BTreeSet<String> = c.part.rules.iter().filter(|n| self.rule_lineage(&c,n).0 > 0).cloned().collect();
        c.part.handed = handed;
        c.part.rules = rules;
        self.keep_table(c)
    }

    /// The names of a DROP TABLE with the tables that inherit from them added
    /// when it cascades. `found` gets the ones it didn't name.
    pub(super) fn with_heirs(&self, names: &[QualifiedName], cascade: bool, found: &mut views::Cascade) -> Vec<QualifiedName> {
        let mut all = names.to_vec();
        let named: Vec<&Table> = names.iter().filter_map(|n| self.tables.get(&namespace::key(self.resolve_schema(n),&n.name))).collect();
        let mut gone: BTreeSet<u32> = named.iter().map(|t| t.oid).collect();
        let mut work = named;
        let mut at = 0usize;
        while let Some(t) = work.get(at).copied() {
            at = at.saturating_add(1);
            for c in self.heirs(t) {
                if !gone.insert(c.oid) { continue; }
                found.add_at(c.oid,format!("table {}",self.reg_name(2205,c.oid)),&format!("table {}",self.reg_name(2205,t.oid)));
                if cascade { all.push(self.table_name(c)); }
                work.push(c);
            }
        }
        all
    }
}

/// One notice for everything that a change of several tables took along.
fn gather(result: &mut QueryResult) {
    let mut lines = Vec::new();
    result.notices.retain(|n| {
        let n = &n.error;
        if !n.message.starts_with("drop cascades to ") { return true; }
        match &n.detail {
            Some(d) => lines.extend(d.lines().map(String::from)),
            None => lines.push(n.message.clone()),
        }
        false
    });
    let notice = match lines.as_slice() {
        [] => return,
        [one] => SqlError::new("00000",one.clone()),
        many => SqlError::new("00000",format!("drop cascades to {} other objects",many.len())).with_detail(many.join("\n")),
    };
    result.notices.push(Notice { severity:"NOTICE",error:notice });
}

fn too_deep() -> SqlError { SqlError::new("54001","tables inherit from each other too deeply".to_string()) }
