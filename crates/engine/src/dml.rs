//! INSERT, UPDATE and DELETE: binding targets and assignments, then changing rows, indexes and constraints.

use super::*;

/// SELECT produces typed rows before assignments, defaults and index edits.
pub(crate) enum InsertPlan {
    Values(Vec<Vec<Bound>>),
    Select(query::Plan, Vec<Bound>),
}

impl Engine {
    pub(crate) fn input_table(&self,id:u32) -> Result<&Table,SqlError> {
        self.tables.values().chain(self.virtuals.values()).find(|t|t.oid==id).ok_or_else(no_transaction)
    }

    pub(crate) fn lookup(&self, name: &QualifiedName) -> Result<&Table, SqlError> {
        if let Some(s)=&name.schema {
            // Stored view inputs were resolved to OIDs at definition time.
            if let Some(id)=self.space_id(s).filter(|_|self.view_role.get().is_none()) { self.require(id,"schema",s,"usage").map_err(|e|e.or_at(name.position))?; }
        }
        let key = namespace::key(self.resolve_schema(name),&name.name);
        match self.tables.get(&key).or_else(|| self.virtuals.get(&key).filter(|t| !self.extension_hidden(&t.name))) {
            Some(t) => Ok(t),
            None => Err(SqlError::at(
                codes::UNDEFINED_TABLE,
                format!("relation \"{}\" does not exist", namespace::display_name(name)),
                name.position,
            )),
        }
    }

    pub(crate) fn bind_insert(&self, s: &Insert) -> Result<InsertPlan, SqlError> {
        let table = self.writable(&s.table)?;
        let targets = self.output_columns(table, s)?;
        let spread;
        let source = match &s.source {
            InsertSource::Values(rows) => {
                spread = InsertSource::Values(rows.iter().map(|r| self.spread_record(r)).collect::<Result<_,_>>()?);
                &spread
            }
            other => other,
        };

        let n=match source {
            InsertSource::Values(rows)=>rows.first().map_or(0,|r|r.len()),
            InsertSource::DefaultValues=>0,
            _=>targets.len(),
        };
        if !matches!(source,InsertSource::Select(_)) {
            self.table_right(table,"insert",targets.get(..n).unwrap_or(&targets))?;
        }
        // Bind every row before inserting any, as PostgreSQL analyzes the whole statement first.
        let mut bound_rows: Vec<Vec<Bound>> = Vec::new();
        match source {
            InsertSource::Select(select) => {
                let mut plan = self.plan_branch(select, None, None, false)?;
                self.table_right(table,"insert",targets.get(..plan.targets.len()).unwrap_or(&targets))?;
                if let Some(extra) = plan.targets.get(targets.len()) {
                    let e = SqlError::new(codes::SYNTAX_ERROR,String::from("INSERT has more expressions than target columns"));
                    return Err(if extra.bound.pos == usize::MAX { e } else { e.or_at(extra.bound.pos) });
                }
                if let Some(id) = s.columns.as_ref().and_then(|cols| cols.get(plan.targets.len())) {
                    return Err(SqlError::at(codes::SYNTAX_ERROR,
                        String::from("INSERT has more target columns than expressions"), id.position));
                }
                let mut binder = Binder::query(self, None, "INSERT");
                let mut projection = Vec::new();
                for (i, column) in table.columns.iter().enumerate() {
                    let parts: Vec<usize> = targets.iter().enumerate().filter(|&(n, &slot)| slot == i && s.places.get(n).is_some_and(|p| p.is_some()))
                        .map(|(n, _)| n).collect();
                    if !parts.is_empty() && !self.override_identity(column, s.overriding)? {
                        let whole = binder.gathered(column, &s.places, &parts, &mut plan.targets)?;
                        projection.push(binder.assign(whole, column)?);
                        continue;
                    }
                    let source = targets.iter().position(|&slot| slot == i)
                        .and_then(|n| plan.targets.get_mut(n).map(|t| (n, t)));
                    if source.is_some() && self.override_identity(column, s.overriding)? {
                        projection.push(bind_default(column,None)?);
                    } else if let Some((n, target)) = source {
                        // Only unknown literals and parameters borrow the destination
                        // type. Other coercions must happen after DISTINCT and LIMIT.
                        let b = &mut target.bound;
                        if b.ty == Type::Unknown { *b = binder.assign(b.clone(), column)?; }
                        projection.push(binder.assign(Bound::new(Kind::Column(n), b.ty, b.pos), column)?);
                    } else {
                        projection.push(self.column_default(column)?);
                    }
                }
                return Ok(InsertPlan::Select(plan, projection));
            }
            InsertSource::DefaultValues => {
                let mut row = Vec::new();
                for column in &table.columns {
                    row.push(self.column_default(column)?);
                }
                bound_rows.push(row);
            }
            InsertSource::Values(rows) => {
                let first_len = rows.first().map_or(0, |r| r.len());
                for values in rows {
                    if values.len() != first_len {
                        let position = values.first().map_or(0, leftmost);
                        return Err(SqlError::at(
                            codes::SYNTAX_ERROR,
                            String::from("VALUES lists must all be the same length"),
                            position,
                        ));
                    }
                    let row = self.insert_row_bounds(table, None, "VALUES", values, &targets,
                        s.columns.as_deref(), s.overriding)?;
                    bound_rows.push(row);
                }
            }
        }

        Ok(InsertPlan::Values(bound_rows))
    }

    /// A VALUES row with each `record.*` of PL/pgSQL, such as `NEW.*`,
    /// written out field by field.
    fn spread_record(&self, values: &[sql::Expr]) -> Result<Vec<sql::Expr>,SqlError> {
        let mut out = Vec::new();
        for e in values {
            let fields = match &e.kind {
                ExprKind::Column { table: Some(table), name } if name == sql::WHOLE_ROW =>
                    self.local_star(table)?.into_iter().map(|(name, _)| (table.clone(), name)).collect(),
                _ => Vec::new(),
            };
            if fields.is_empty() { out.push(e.clone()); }
            for (table, name) in fields {
                out.push(sql::Expr { kind: ExprKind::Column { table: Some(table), name }, ..e.clone() });
            }
        }
        Ok(out)
    }

    /// The columns given values, in the order the values come.
    pub(crate) fn insert_targets(&self, table: &Table, columns: Option<&[sql::Ident]>) -> Result<Vec<usize>,SqlError> {
        let Some(columns) = columns else { return Ok((0..table.columns.len()).collect()); };
        let mut targets: Vec<usize> = Vec::new();
        for ident in columns {
            let index = match table.column_index(&ident.name) {
                Some(i) => i,
                None => {
                    return Err(SqlError::at(
                        codes::UNDEFINED_COLUMN,
                        format!("column \"{}\" of relation \"{}\" does not exist", ident.name, table.name),
                        ident.position,
                    ))
                }
            };
            if targets.contains(&index) {
                return Err(SqlError::at(
                    codes::DUPLICATE_COLUMN,
                    format!("column \"{}\" specified more than once", ident.name),
                    ident.position,
                ));
            }
            targets.push(index);
        }
        Ok(targets)
    }

    /// Bind one VALUES row to the whole tuple, filling defaults. `scope` is
    /// the source that MERGE's INSERT action may refer to.
    pub(crate) fn insert_row_bounds(&self, table: &Table, scope: Option<&Scope>, clause: &'static str,
        values: &[sql::Expr], targets: &[usize], columns: Option<&[sql::Ident]>, overriding: Option<bool>)
        -> Result<Vec<Bound>,SqlError> {
        let mut binder = Binder::query(self, scope, clause);
        let mut exprs: Vec<Option<Bound>> = Vec::new();
        for (i, e) in values.iter().enumerate() {
            if matches!(e.kind, ExprKind::Default) {
                exprs.push(None);
            } else {
                binder.target = targets.get(i).and_then(|&n| table.columns.get(n)).map(|c| c.ty);
                exprs.push(Some(binder.bind(e)?));
            }
        }
        if let Some(extra) = values.get(targets.len()) {
            return Err(SqlError::at(
                codes::SYNTAX_ERROR,
                String::from("INSERT has more expressions than target columns"),
                leftmost(extra),
            ));
        }
        if let Some(columns) = columns {
            if let Some(ident) = columns.get(values.len()) {
                return Err(SqlError::at(
                    codes::SYNTAX_ERROR,
                    String::from("INSERT has more target columns than expressions"),
                    ident.position,
                ));
            }
        }
        let mut given: Vec<Option<Bound>> = vec![None; table.columns.len()];
        for (expr, &index) in exprs.into_iter().zip(targets.iter()) {
            let column = match table.columns.get(index) {
                Some(c) => c,
                None => continue,
            };
            let b = match expr {
                Some(_) if self.override_identity(column, overriding)? => bind_default(column,None)?,
                Some(b) => binder.assign(b, column)?,
                None => self.column_default(column)?,
            };
            if let Some(slot) = given.get_mut(index) {
                *slot = Some(b);
            }
        }
        let mut row = Vec::new();
        for (index, slot) in given.into_iter().enumerate() {
            match slot {
                Some(b) => row.push(b),
                None => match table.columns.get(index) {
                    Some(column) => row.push(self.column_default(column)?),
                    None => {}
                },
            }
        }
        Ok(row)
    }

    /// Materialize the source first, including when reading the target itself.
    pub(crate) fn insert(&mut self, s: &Insert) -> Result<QueryResult, SqlError> {
        if let Some(rel) = self.ruled(&s.table,rules::INSERT)? { return self.rewrite(rel,rules::Original::Insert(s)); }
        self.insert_bound(s, &self.bind_insert(s)?)
    }

    pub(crate) fn insert_bound(&mut self, s: &Insert, plan: &InsertPlan) -> Result<QueryResult, SqlError> {
        let single = matches!(plan,InsertPlan::Values(rows) if rows.len() <= 1);
        self.writing(single,|db| db.insert_rows(s,plan))
    }

    fn insert_rows(&mut self, s: &Insert, plan: &InsertPlan) -> Result<QueryResult, SqlError> {
        let written:Vec<_>=match &s.columns {
            Some(cols)=>cols.iter().map(|c|c.name.clone()).collect(),
            None=>{
                let n=match (&s.source,plan) {
                    (InsertSource::Values(rows),_)=>rows.first().map_or(0,|r|r.len()),
                    (_,InsertPlan::Select(p,_))=>p.targets.len(),
                    _=>0,
                };
                self.writable(&s.table)?.columns.iter().take(n).map(|c|c.name.clone()).collect()
            }
        };
        let conflict = self.bind_conflict(s)?;
        let projection = self.returning(&conflict::target(s),&[],&s.returning)?;
        let projection = self.hand_on(&s.table,projection,&s.handed)?;
        let mut events = self.projected_events(&s.table,"INSERT",&written,projection,Vec::new(),conflict.as_ref())?;
        let mut update = if let Some(c) = s.conflict.as_ref().filter(|c| !c.assignments.is_empty()) {
            let cols: Vec<_> = c.assignments.iter().map(|a| a.column.name.clone()).collect();
            Some(self.projected_events(&s.table,"UPDATE",&cols,None,Vec::new(),conflict.as_ref()).map_err(|mut e| {
                if let Some(rest) = e.message.strip_prefix("cannot update column ") { e.message = format!("cannot insert into column {}",rest); }
                e
            })?)
        } else { None };
        let mut affected = BTreeSet::new();
        // SELECT freezes its input before the first write. Evaluate defaults
        // per candidate, so a failed insert consumes only values it reached.
        let mut insert = |db: &mut Engine, bound: &[Bound], input: &[Value]| -> Result<(),SqlError> {
            db.check_cancel()?;
            let execution = Execution::new(db);
            let row = bound.iter().map(|b| eval(&execution,b,input,&[])).collect::<Result<Row,_>>()?;
            events.insert(db,row,conflict.as_ref(),update.as_mut(),&mut affected)
        };
        match plan {
            InsertPlan::Values(rows) => for row in rows { insert(self,row,&[])?; },
            InsertPlan::Select(plan,bound) => {
                for input in plan.execute(&Execution::new(self),&[])? { insert(self,bound,&input)?; }
            }
        }
        events.finish_insert(self,update)
    }

    pub(crate) fn bind_update(&self, s: &Update) -> Result<(Option<Bound>, Vec<(usize, Bound)>), SqlError> {
        let table = self.lookup(&s.table.name)?;
        let scope = self.dml_scope(&s.table,&s.from)?;
        self.assignments(table,&scope,&s.assignments,&s.filter)
    }

    pub(crate) fn dml_scope(&self, target: &sql::TableRef, from: &[sql::FromItem]) -> Result<Scope,SqlError> {
        let mut scope = Scope::table(self.writable(&target.name)?,target)?;
        let (source,_) = join::bind_from(self,&Scope::default(),from,None)?;
        scope.append(source)?;
        Ok(scope)
    }

    pub(crate) fn assignments(&self, table: &Table, scope: &Scope, list: &[sql::Assignment], condition: &Option<sql::Expr>)
        -> Result<(Option<Bound>, Vec<(usize,Bound)>),SqlError> {
        let filter = match condition {
            Some(e) => {
                let mut binder = Binder::query(self, Some(&scope), "WHERE");
                let b = binder.bind(e)?;
                let mut filter = binder.require_bool(b, "WHERE")?;
                access::fold(self,&mut filter);
                Some(filter)
            }
            None => None,
        };
        let mut binder = Binder::query(self, Some(&scope), "UPDATE");
        let mut values: Vec<Option<Bound>> = Vec::new();
        for assignment in list {
            if matches!(&assignment.value.kind, ExprKind::Function { name, .. } if name.starts_with("#put\0"))
                && table.column_index(&assignment.column.name).is_none() {
                return Err(unknown_part(table,&assignment.column));
            }
            if matches!(assignment.value.kind, ExprKind::Default) {
                values.push(None);
            } else {
                values.push(Some(binder.bind(&assignment.value)?));
            }
        }
        let mut assignments: Vec<(usize, Bound)> = Vec::new();
        for (assignment, value) in list.iter().zip(values) {
            let column = &assignment.column;
            let (index, def) = match table.column_index(&column.name).and_then(|i| table.columns.get(i).map(|c| (i, c))) {
                Some(found) => found,
                None if system_columns::is_name(&column.name) => {
                    return Err(SqlError::at("0A000",
                        format!("cannot assign to system column \"{}\"", column.name), column.position))
                }
                None => return Err(SqlError::at(
                    codes::UNDEFINED_COLUMN,
                    format!("column \"{}\" of relation \"{}\" does not exist", column.name, table.name),
                    column.position,
                )),
            };
            let b = match value {
                Some(_) if def.generated.is_some() => return Err(stored::write_error(def,false)),
                Some(_) if def.identity == Some(true) => return Err(sequence::identity_error(def,false)),
                Some(b) => binder.assign(b, def)?,
                None => self.column_default(def)?,
            };
            assignments.push((index, b));
        }
        let mut assigned = BTreeMap::new();
        for (index, b) in &assignments {
            let partial = matches!(&b.kind,Kind::Call(name,_) if name.starts_with("#ext#set"));
            if assigned.insert(*index,partial).map_or(false, |prev| !prev || !partial) {
                let name = table.columns.get(*index).map_or("", |c| c.name.as_str());
                return Err(SqlError::new(
                    codes::SYNTAX_ERROR,
                    format!("multiple assignments to same column \"{}\"", name),
                ));
            }
        }

        if !assignments.is_empty() {
            self.table_right(table,"update",&assignments.iter().map(|(i,_)|*i).collect::<Vec<_>>())?;
        }
        Ok((filter, assignments))
    }

    pub(crate) fn update(&mut self, s: &Update) -> Result<QueryResult, SqlError> {
        if let Some(rel) = self.ruled(&s.table.name,rules::UPDATE)? { return self.rewrite(rel,rules::Original::Update(s)); }
        let (filter, assignments) = self.bind_update(s)?;
        self.update_bound(s, &filter, &assignments)
    }

    pub(crate) fn update_bound(&mut self, s: &Update, filter: &Option<Bound>, assignments: &[(usize, Bound)]) -> Result<QueryResult, SqlError> {
        let columns: Vec<_> = s.assignments.iter().map(|a| a.column.name.clone()).collect();
        self.modify(&s.table,&s.from,filter,Some(assignments),&columns,&s.returning,&s.handed)
    }

    /// The new tuple of an UPDATE: `old` with each SET value, read from `input`.
    pub(crate) fn assigned(&self, execution: &Execution, values: &[(usize,Bound)], old: &Row, input: &[Value]) -> Result<Row,SqlError> {
        let mut row = old.clone();
        for (i,b) in values {
            // Only the array base sees earlier assignments. Subscripts
            // and values still read the old tuple and joined source.
            let slot = row.get_mut(*i).ok_or_else(no_transaction)?;
            if let Kind::Call(name,args) = &b.kind {
                if name.starts_with("#ext#set") {
                    let mut parts = vec![slot.clone()];
                    for a in args.iter().skip(1) { parts.push(eval(&execution,a,input,&[])?); }
                    *slot = scalar::apply(self,name,&parts,b.ty)?;
                    continue;
                }
            }
            *slot = eval(&execution,b,input,&[])?;
        }
        Ok(row)
    }

    /// Materialize both inputs before edits. The first matching source row
    /// supplies SET and RETURNING, and each target TID is visited once.
    pub(crate) fn modify(&mut self, target: &sql::TableRef, from: &[sql::FromItem], filter: &Option<Bound>,
        assignments: Option<&[(usize,Bound)]>, columns: &[String], returning: &[SelectItem], handed: &[sql::Handed]) -> Result<QueryResult,SqlError> {
        self.writing(false,|db| db.modify_rows(target,from,filter,assignments,columns,returning,handed))
    }

    fn modify_rows(&mut self, target: &sql::TableRef, from: &[sql::FromItem], filter: &Option<Bound>,
        assignments: Option<&[(usize,Bound)]>, columns: &[String], returning: &[SelectItem], handed: &[sql::Handed]) -> Result<QueryResult,SqlError> {
        let op = if assignments.is_some() { "UPDATE" } else { "DELETE" };
        let projection = self.returning(target,from,returning)?;
        let projection = self.hand_on(&target.name,projection,handed)?;
        let reads = filter.iter().chain(assignments.into_iter().flatten().map(|(_,b)| b)).collect();
        let mut events = self.projected_events(&target.name,op,columns,projection,reads,None)?;
        let table = self.lookup(&target.name)?;
        let execution = Execution::new(self);
        let (_,inputs) = join::bind_from(self,&Scope::default(),from,None)?;
        let mut pending = Vec::new();
        let plan = access::Path::over(&execution,table,filter.as_ref(),&[],target.only)?;
        let calls = filter.as_ref().map_or(false, Bound::can_call) ||
            assignments.map_or(false, |a| a.iter().any(|(_,b)| b.can_call()));
        let policy = self.row_filter_as(table,op,false,self.relation_role())?;
        let read = if events.reads { self.row_filter_as(table,"select",false,self.relation_role())? } else { None };
        let calls = calls || policy.iter().chain(&read).any(|f| f.can_call());
        // Only a call can write through the transaction that a scan reads.
        let calls = calls && (!self.objects.functions.is_empty() || filter.as_ref().map_or(false, Bound::writes_large)
            || assignments.map_or(false, |a| a.iter().any(|(_,b)| b.writes_large())));
        let system = if system_columns::carried(table,target.system_columns) { target.system_columns } else { 0 };
        // The target's row as the statement's expressions read it.
        let read_row = |old: &Row, part: &Table, tid: Option<store::Tid>| -> Result<Row,SqlError> {
            let mut input = old.clone();
            if system != 0 {
                match tid {
                    Some(id) => system_columns::extend(&self.tx()?,part,system,id,&mut input)?,
                    None => system_columns::absent(&mut input),
                }
            }
            Ok(input)
        };
        let mut blank = vec![Value::Null; table.columns.len()];
        if system != 0 { system_columns::absent(&mut blank); }
        let ahead = blank.len();
        let mut sources = join::scan(&execution,&inputs,&[],filter.as_ref(),ahead)?;
        for source in &mut sources { source.drain(..ahead.min(source.len())); }
        let width = sources.first().map_or(0,Vec::len);
        let lookup = join::Lookup::new(&execution,filter.as_ref(),&[],ahead,width,&sources)?;
        let tables = self.members(table,target.only);
        // A row of a view is locked as the row of the table below it.
        let below: BTreeMap<u32,inherit::Member> = events.stored(self)?.into_iter().map(|t| (t.table.oid,t)).collect();
        let key_change = assignments.map_or(true,|values|tables.iter().chain(below.values()).any(|m| m.table.indexes.iter().any(|ix|
            ix.unique() && ix.eligible() && values.iter().any(|(i,_)|events.beneath(*i).map_or(false,|i| ix.keys.contains(&m.slot(i)))))));
        let mode = if key_change { locks::UPDATE } else { locks::NO_KEY };
        let mut collect = |part:&Table,home:u32,tid:Option<store::Tid>,old:Row| -> Result<bool,SqlError> {
            // A row that a statement of the same WITH wrote is out of reach.
            if let Some(t) = tid {
                if matches!(self.written(home,t)?,commands::Written::Same | commands::Written::Unseen) { return Ok(true); }
            }
            for f in policy.iter().chain(read.iter()) { if !f.passes(self,&old)? { return Ok(true); } }
            self.check_cancel()?;
            let target = read_row(&old,part,tid)?;
            for source in lookup.of(&execution,&target)?.iter().filter_map(|&n| sources.get(n)) {
                self.check_cancel()?;
                let mut input = target.clone();
                input.extend(source.iter().cloned());
                if let Some(f) = filter {
                    if !is_true(&eval(&execution,f,&input,&[])?) { continue; }
                }
                // Keep joined sources and subqueries at the statement cut.
                // Only the target follows the row ID across a blocking wait.
                let mut old = old.clone();
                let mut tid = tid;
                if let Some(t) = tid {
                    if !events.free(self,(home,t),true)? { return Ok(true); }
                    let held = below.get(&home).map_or(part,|m| m.table);
                    let Some((id,replacement)) = self.tx()?.lock_row(held.oid,t,mode,locks::WAIT,&held.name)?
                        else { return Ok(true); };
                    tid = Some(id);
                    if let Some(row) = replacement {
                        let Some(row) = events.shown(self,home,row)? else { return Ok(true); };
                        old = row;
                        for f in policy.iter().chain(read.iter()) { if !f.passes(self,&old)? { return Ok(true); } }
                        input = read_row(&old,part,tid)?;
                        input.extend(source.iter().cloned());
                        if let Some(f) = filter {
                            if !is_true(&eval(&execution,f,&input,&[])?) { continue; }
                        }
                    }
                }
                let new = match assignments {
                    Some(values) => Some(self.assigned(&execution,values,&old,&input)?),
                    None => None,
                };
                self.memory.add(crate::memory::row_bytes(&old).saturating_add(crate::memory::row_bytes(source))
                    .saturating_add(new.as_ref().map_or(0,|r| crate::memory::row_bytes(r))))?;
                pending.push((tid.map(|id| (home,id)),old,new,source.clone()));
                break;
            }
            Ok(true)
        };
        if table.view.is_some() {
            for (spot,row) in events.view_rows(self)? {
                let Some((home,tid)) = spot else { collect(table,0,None,row)?; continue; };
                collect(table,home,Some(tid),row)?;
            }
        } else {
            plan.scan(self,table,calls,|part,tid,row| collect(part,part.oid,Some(tid),row))?;
        }
        self.batch.get_mut().as_mut().ok_or_else(no_transaction)?.refresh_write()?;
        for (tid,old,new,source) in pending {
            events.joined(self,tid,Some(old),new,&source)?;
        }
        events.finish(self)
    }

    pub(crate) fn bind_delete(&self, s: &Delete) -> Result<Option<Bound>, SqlError> {
        let scope = self.dml_scope(&s.table,&s.from)?;
        let filter = match &s.filter {
            Some(e) => {
                let mut binder = Binder::query(self, Some(&scope), "WHERE");
                let b = binder.bind(e)?;
                let mut filter = binder.require_bool(b, "WHERE")?;
                access::fold(self,&mut filter);
                Some(filter)
            }
            None => None,
        };
        self.table_right(self.writable(&s.table.name)?,"delete",&[])?;
        Ok(filter)
    }

    pub(crate) fn delete(&mut self, s: &Delete) -> Result<QueryResult, SqlError> {
        if let Some(rel) = self.ruled(&s.table.name,rules::DELETE)? { return self.rewrite(rel,rules::Original::Delete(s)); }
        self.delete_bound(s, &self.bind_delete(s)?)
    }

    pub(crate) fn delete_bound(&mut self, s: &Delete, filter: &Option<Bound>) -> Result<QueryResult, SqlError> {
        self.modify(&s.table,&s.from,filter,None,&[],&s.returning,&s.handed)
    }
}

/// The error for `SET column.part = ...` when there is no such column.
fn unknown_part(table: &Table, column: &sql::Ident) -> SqlError {
    let e = SqlError::at(codes::UNDEFINED_COLUMN,
        format!("column \"{}\" of relation \"{}\" does not exist", column.name, table.name), column.position);
    if column.name != table.name { return e; }
    e.with_hint("SET target columns cannot be qualified with the relation name.".to_string())
}
