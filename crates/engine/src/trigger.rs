//! A firing queue belongs to one statement, including a multi-frame COPY.
//! Nested SQL receives its own queue. WHEN sees the row at enqueue time.
use super::*;
use plpgsql::{Trigger, Var};

pub(super) struct Events {
    table: String,
    route: Option<views::Route>,
    instead: bool,
    op: &'static str,
    triggers: Vec<(Trigger,Option<Bound>)>,
    after: Vec<(u32,Vec<Var>)>,
    foreign: bool,
    edits: Vec<(Option<store::Tid>,Option<Row>)>,
    who: u32,
    pub reads: bool,
    visible: Visibility,
    checks: Vec<policies::Filter>,
    projection: Option<query::Plan>,
    /// What RETURNING's subqueries found, which no write of this statement changes.
    memo: query::SharedMemo,
    result: QueryResult,
    count: usize,
}

impl Engine {
    fn unique_schema(&self, schema:u32, mut error:SqlError) -> SqlError {
        if let Some((s,_,_)) = &mut error.constraint { *s = self.space_name(schema).to_string(); }
        error
    }

    pub(super) fn trigger_table(&self, oid: u32) -> Result<&Table,SqlError> {
        self.tables.values().find(|t| t.oid == oid).ok_or_else(no_transaction)
    }

    pub(super) fn returning(&self, target: &sql::TableRef, from: &[sql::FromItem], items: &[SelectItem]) -> Result<Option<query::Plan>,SqlError> {
        if items.is_empty() { return Ok(None); }
        let mut s = Select::default();
        s.items = items.to_vec();
        s.from.push(sql::FromItem { first:target.clone(), joins:Vec::new() });
        s.from.extend(from.iter().cloned());
        let table = self.writable(&target.name)?;
        self.between_writes(table,|| self.target_plan(&s,table,false)).map(Some)
    }

    pub(super) fn events(&mut self, name: &QualifiedName, op: &'static str, cols: &[String])
        -> Result<Events,SqlError> {
        self.projected_events(name,op,cols,None,Vec::new(),None)
    }

    pub(super) fn projected_events(&mut self, name: &QualifiedName, op: &'static str, cols: &[String], projection: Option<query::Plan>,
        reads: Vec<&Bound>, conflict: Option<&conflict::Conflict>)
        -> Result<Events,SqlError> {
        let table = self.writable(name)?.clone();
        let mut selected=BTreeSet::new();
        for b in reads { b.read_columns(table.columns.len(),&mut selected); }
        if let Some(p)=&projection {
            for t in &p.targets { t.bound.read_columns(table.columns.len(),&mut selected); }
        }
        if let Some(c) = conflict { selected.extend(c.selected.iter().copied()); }
        self.table_events(&table,op,cols,projection,self.uid(),selected)
    }

    /// The relation principal selects policies. Triggers and error detail
    /// checks continue to use the session's effective identity.
    pub(super) fn table_events(&mut self, table:&Table, op:&'static str, cols:&[String],
        projection:Option<query::Plan>, who:u32, selected:BTreeSet<usize>) -> Result<Events,SqlError> {
        self.queue(table,op,cols,projection,who,selected,false)
    }

    /// The RI action alone bypasses FORCE RLS. Statements issued by trigger
    /// code start their own queues with ordinary policy checks.
    pub(super) fn referential_events(&mut self, table:&Table, op:&'static str, cols:&[String]) -> Result<Events,SqlError> {
        self.queue(table,op,cols,None,self.uid(),BTreeSet::new(),true)
    }

    fn queue(&mut self, table:&Table, op:&'static str, cols:&[String],
        projection:Option<query::Plan>, who:u32, selected:BTreeSet<usize>, ri:bool) -> Result<Events,SqlError> {
        let reads=!selected.is_empty();
        {
            let tx = self.tx()?;
            if tx.private_writer() && (table.view.is_some() || self.objects.triggers.values().any(|(t,_)|
                t.enabled && t.table_oid == table.oid) || ri) {
                tx.deny();
                return Err(no_transaction());
            }
            tx.relation(table.oid,locks::ROW_EXCLUSIVE,locks::WAIT,&table.name)?;
        }
        let mut triggers: Vec<_> = self.objects.triggers.values().filter(|(t,_)|
            t.enabled && t.table_oid == table.oid && t.events.iter().any(|e| e == op) &&
            (op != "UPDATE" || t.columns.is_empty() || t.columns.iter().any(|c| cols.contains(c))))
            .map(|(t,_)| {
                let condition=if t.condition.is_empty() { None }
                else if t.bindings.is_empty() {
                    // Legacy records contain no creator path. Use the fixed
                    // bootstrap namespace, never the firing session's path.
                    let db=self.schema().0;
                    Some(db.bind_when(table,t,None)?.0)
                } else { Some(self.bind_when(table,t,Some(&t.bindings))?.0) };
                Ok((t.clone(),condition))
            }).collect::<Result<_,SqlError>>()?;
        triggers.sort_by(|(a,_),(b,_)| a.name.cmp(&b.name));
        let foreign = table.rules.iter().any(|r| matches!(r.test,constraints::Test::Foreign(_)))
            || op != "INSERT" && !self.incoming(&table.key()).is_empty();
        let mut result = QueryResult::command(String::new());
        result.columns = projection.as_ref().map(|p| self.result_columns(p));
        let mut checks=Vec::new();
        if !ri && matches!(op,"INSERT"|"UPDATE") {
            let bind=||->Result<Vec<policies::Filter>,SqlError> {
                let mut list=Vec::new();
                list.extend(self.row_filter_as(table,op,true,who)?);
                if reads { list.extend(self.row_filter_as(table,"select",false,who)?); }
                Ok(list)
            };
            let single=self.images.try_borrow().map_err(|_|no_transaction())?.single;
            checks=if single { bind()? } else { self.between_writes(table,bind)? };
        }
        let visible = if self.protected_as(table,who) { Visibility::default() } else { self.visibility(table,cols) };
        let instead = triggers.iter().any(|(t,_)| t.instead);
        let key = table.key();
        let route = if !instead && table.view.is_some() {
            Some(self.route(table.clone(),op,cols,selected)?)
        } else { None };
        let e = Events { who, foreign, edits:Vec::new(), visible, reads, checks, table: key,route,instead, op, triggers, after: Vec::new(), projection, memo: query::SharedMemo::default(), result, count: 0 };
        self.take_images()?;
        e.statement(self,true)?;
        Ok(e)
    }

    /// Resolve the condition at CREATE. Each statement reconstructs the
    /// same scalar plan from durable OIDs, without invoking the SPI parser
    /// or consulting the caller's procedural variables for each row.
    pub(super) fn bind_when(&self,table:&Table,t:&Trigger,expected:Option<&[u32]>) -> Result<(Bound,Vec<u32>),SqlError> {
        let mut scope=Scope::default();
        for alias in ["old","new"] {
            let name=QualifiedName { name:table.name.clone(),schema:None,position:0 };
            let r=sql::TableRef { column_types:Vec::new(), lateral:false,rows_from:Vec::new(),name,alias:Some(alias.to_string()),
                function:None,derived:None,columns:Vec::new(),system_columns:0, known: Vec::new(), only: false };
            scope.append(Scope::table(table,&r)?)?;
        }
        let prefix="SELECT (";
        self.stored(expected,|| {
            let stmts=sql::parse(&format!("{}{})",prefix,t.condition))?;
            let [Statement::Select(s)]=stmts.as_slice() else { return Err(no_transaction()); };
            let [SelectItem::Expr { expr,.. }]=s.items.as_slice() else { return Err(no_transaction()); };
            let mut binder=Binder::query(self,Some(&scope),"trigger WHEN condition");
            let b=binder.bind(expr)?;
            binder.require_bool(b,"WHEN")
        }).map_err(|mut e| {
            e.position=e.position.and_then(|n|n.checked_sub(prefix.len())).and_then(|n|t.condition_at.checked_add(n));
            e
        })
    }

    fn trigger_vars(&mut self, t: &Trigger, condition:&Option<Bound>, op: &str, old: Option<&Row>, new: Option<&Row>)
        -> Result<Option<Vec<Var>>,SqlError> {
        let table = self.trigger_table(t.table_oid)?;
        if let Some(b)=condition {
            let mut row=Vec::new();
            for source in [old,new] {
                if let Some(values)=source { row.extend(values.iter().cloned()); }
                else { row.extend(table.columns.iter().map(|_|Value::Null)); }
            }
            if !is_true(&eval(&Execution::new(self),b,&row,&[])?) { return Ok(None); }
        }
        let ty = Type::Named(system::relations::row_type(table.oid));
        let record = |name: &str, row: Option<&Row>| {
            let mut v = Var::record(name, ty, table.columns.iter().enumerate().map(|(i,c)| {
                let mut field = Var::new(&c.name,c.ty,row.and_then(|r| r.get(i)).cloned().unwrap_or(Value::Null)).modified(c.max_length);
                field.domain = c.domain;
                field
            }).collect());
            v.present(row.is_some());
            v
        };
        let mut vars = vec![record("old",old),record("new",new),
            Var::text("tg_op",op), Var::text("tg_name",&t.name),
            Var::text("tg_when",if t.instead { "INSTEAD OF" } else if t.before { "BEFORE" } else { "AFTER" }),
            Var::text("tg_level",if t.row { "ROW" } else { "STATEMENT" }),
            Var::text("tg_table_name",&table.name), Var::text("tg_table_schema",self.space_name(table.schema)),
            Var::new("tg_nargs",Type::Int4,Value::Int4(i32::try_from(t.args.len()).unwrap_or(i32::MAX)))];
        // Unlike ordinary variadic arguments TG_ARGV starts at zero.
        let argv = if t.args.is_empty() { Value::Null } else {
            let items = t.args.iter().map(|s| Some(Value::Text(s.clone()))).collect();
            let n = i32::try_from(t.args.len()).map_err(|_| SqlError::new("54000","too many trigger arguments".to_string()))?;
            Value::Array(Type::Text,Box::new(types::Array::new(vec![(n,0)],items)?))
        };
        vars.push(Var::new("tg_argv",Type::Text.array(),argv));
        Ok(Some(vars))
    }
}

impl Events {
    pub fn view_rows(&self, db: &Engine) -> Result<Vec<(Option<store::Tid>,Row)>,SqlError> {
        if let Some(route) = &self.route { return route.rows(db); }
        let table=db.tables.get(&self.table).ok_or_else(no_transaction)?;
        let v=table.view.as_ref().ok_or_else(no_transaction)?;
        Ok(db.expand(table.oid,v)?.execute(&Execution::new(db),&[])?.into_iter().map(|r| (None,r)).collect())
    }

    fn statement(&self, db: &mut Engine, before: bool) -> Result<(),SqlError> {
        for (t,condition) in &self.triggers {
            if t.row || t.before != before { continue; }
            if let Some(vars) = db.trigger_vars(t,condition,self.op,None,None)? {
                db.invoke(t.function_oid,Vec::new(),Vec::new(),vars)?;
            }
        }
        Ok(())
    }

    /// BEFORE ROW runs before constraints and key projection. A NULL result
    /// skips the physical edit, the RETURNING row and the affected-row count.
    fn before(&self, db: &mut Engine, old: &Option<Row>, new: &mut Option<Row>) -> Result<bool,SqlError> {
        db.check_cancel()?;
        // BEFORE sees the assigned column values, including numeric scale.
        // Leave NOT NULL until the trigger has had a chance to fill fields.
        if self.triggers.iter().any(|(t,_)| t.row && t.before) {
            if let Some(row) = new.as_mut() {
                for (column,value) in db.tables.get(&self.table).ok_or_else(no_transaction)?.columns.iter().zip(row) {
                    if column.generated.is_some() { *value = Value::Null; }
                    apply_modifier(value,column.max_length)?;
                }
            }
        }
        for (t,condition) in &self.triggers {
            if !t.row || !t.before { continue; }
            if let Some(vars) = db.trigger_vars(t,condition,self.op,old.as_ref(),new.as_ref())? {
                let mut rows = db.invoke(t.function_oid,Vec::new(),Vec::new(),vars)?;
                let row = match rows.pop() { Some(r) => r, None => return Ok(false) };
                if row.len() != db.tables.get(&self.table).ok_or_else(no_transaction)?.columns.len() {
                    return Err(SqlError::new("42804","returned row structure does not match the structure of the triggering table".to_string()));
                }
                if new.is_some() { *new = Some(row); }
            }
        }
        if let Some(row) = new.as_mut() {
            let table = db.tables.get(&self.table).ok_or_else(no_transaction)?;
            if !table.generated.is_empty() {
                // Stored expressions see the assigned inputs, including scale.
                for (column,value) in table.columns.iter().zip(row.iter_mut()) {
                    if column.generated.is_none() { apply_modifier(value,column.max_length)?; }
                }
                table.generate(db,row)?;
            }
            for f in &self.checks {
                if let Some(name) = f.refusal(db,row)? {
                    return Err(roles::denied(format!("new row violates row-level security policy {}for table \"{}\"",name,table.name)));
                }
            }
            for (c,v) in table.columns.iter().zip(row) {
                if c.domain != 0 {
                    apply_modifier(v,c.max_length)?;
                    db.check_typed(c.domain,c.ty,v)?;
                }
                if matches!(c.ty.element().unwrap_or(c.ty),Type::Named(_)) { *v = db.named_value(c.ty,v)?; }
            }
        }
        if self.route.is_none() && !self.instead {
            if let Some(row) = new.take() {
                let table = db.tables.get(&self.table).ok_or_else(no_transaction)?;
                let row = check_row(table,row,&self.visible)?;
                db.checks(table,&row,&self.visible)?;
                *new = Some(row);
            }
        }
        Ok(true)
    }

    pub fn write(&mut self, db: &mut Engine, tid: Option<store::Tid>, old: Option<Row>, new: Option<Row>)
        -> Result<bool,SqlError> {
        self.joined(db,tid,old,new,&[])
    }

    pub fn joined(&mut self, db: &mut Engine, tid: Option<store::Tid>, old: Option<Row>, new: Option<Row>,
        source: &[Value]) -> Result<bool,SqlError> {
        self.write_checked(db,tid,old,new,source,None)
    }

    pub fn write_checked(&mut self, db:&mut Engine, tid:Option<store::Tid>, old:Option<Row>, mut new:Option<Row>,
        source:&[Value], view:Option<(&views::Projection,&mut Row)>) -> Result<bool,SqlError> {
        if !self.before(db,&old,&mut new)? { return Ok(false); }
        if let Some(route) = &mut self.route {
            if !route.apply(db,tid,new.as_mut())? { return Ok(false); }
        }
        if let (Some((projection,out)),Some(row))=(view,&new) {
            *out=projection.project(db,row.clone(),true)?.ok_or_else(no_transaction)?;
        }
        self.apply(db,tid,old,new,source,None)?;
        Ok(true)
    }

    pub fn insert(&mut self, db: &mut Engine, row: Row, conflict: Option<&conflict::Conflict>,
        update: Option<&mut Events>, affected: &mut BTreeSet<store::Tid>) -> Result<(),SqlError> {
        if self.instead {
            self.write(db,None,None,Some(row))?;
        } else if let Some(route)=&mut self.route {
            let candidate=route.candidate(db,&row)?;
            let change=update.and_then(|u|u.route.as_mut()).map(|r|&mut *r.base);
            let result=route.base.insert_row(db,candidate,conflict,change,affected,Some((&route.projection,&route.mapping)))?;
            if let Some(projected)=result { self.apply(db,None,None,Some(projected),&[],None)?; }
        } else {
            self.insert_row(db,row,conflict,update,affected,None)?;
        }
        Ok(())
    }

    fn project_change(db:&Engine, view:Option<(&views::Projection,&[Option<usize>])>, new:&Option<Row>)
        -> Result<Option<Row>,SqlError> {
        match (view,new) {
            (Some((projection,_)),Some(row))=>projection.project(db,row.clone(),true),
            _=>Ok(None),
        }
    }

    /// Probe the physical index after BEFORE INSERT, but evaluate SET
    /// and WHERE in the original (possibly projected) target namespace.
    fn insert_row(&mut self, db:&mut Engine,row:Row,conflict:Option<&conflict::Conflict>,
        update:Option<&mut Events>,affected:&mut BTreeSet<store::Tid>,
        view:Option<(&views::Projection,&[Option<usize>])>) -> Result<Option<Row>,SqlError> {
        let mut candidate = Some(row);
        if !self.before(db,&None,&mut candidate)? { return Ok(None); }
        // PostgreSQL's speculative insertion: wait for any in-progress
        // inserter of a conflicting key (our key reservation queues behind
        // it), then probe the latest committed state. A conflicting row is
        // locked and re-checked; if it changed or vanished meanwhile, READ
        // COMMITTED starts over and REPEATABLE READ fails with 40001.
        let mut update = update;
        while let Some(c) = conflict {
            let excluded = candidate.as_ref().ok_or_else(no_transaction)?;
            let table = db.tables.get(&self.table).ok_or_else(no_transaction)?;
            let oid = table.oid;
            let mark = db.tx()?.lock_mark();
            let keyed = table.keyed(db,excluded)?;
            let keys = c.keys(db,excluded)?;
            {
                let tx = db.tx()?;
                table.reserve_keys(&tx,db,None,Some(&keyed))?;
            }
            db.batch.get_mut().as_mut().ok_or_else(no_transaction)?.refresh_write()?;
            let found = {
                let tx = db.tx()?;
                match tx.constraint_view(oid)? {
                    Some(latest) => c.find(&latest,&keys)?,
                    None => c.find(&tx,&keys)?,
                }
            };
            let Some(id) = found else { break; };
            // Lock the row rather than its keys: a FOR UPDATE holder may
            // still delete it, and must not then wait for our reservation.
            db.tx()?.release_locks(mark);
            // Repeatable read must not act on a row its snapshot cannot see
            // (PostgreSQL's ExecCheckTIDVisible / ExecCheckTupleVisible).
            let repeatable = db.settings.isolation() != "read committed";
            if repeatable && !db.tx()?.sees_latest(oid,id)? { return Err(locks::stale()); }
            let Some(u) = update.as_deref_mut() else { return Ok(None); };
            if affected.contains(&id) {
                let mut e = SqlError::new("21000","ON CONFLICT DO UPDATE command cannot affect row a second time".to_string());
                e.hint = Some("Ensure that no rows proposed for insertion within the same command have duplicate constrained values.".to_string());
                return Err(e);
            }
            // Found in a root newer than our refreshed snapshot (a
            // serialized writer moved it meanwhile): refresh and probe again.
            if !db.tx()?.knows_row(oid,id) { continue; }
            // Changed or deleted while we waited: probe again, as
            // PostgreSQL rechecks the arbiter after waiting on the holder.
            let id = match db.tx()?.lock_row(oid,id,locks::UPDATE,locks::WAIT,&self.table)? {
                Some((id,None)) => id,
                _ => continue,
            };
            {
                let old = db.tx()?.get(oid,id)?.ok_or_else(no_transaction)?;
                let mut input = Vec::new();
                for row in [&old,excluded] {
                    if let Some((projection,_))=view { input.extend(projection.image(db,row)?); } else { input.extend(row.iter().cloned()); }
                }
                let execution = Execution::new(db);
                if let Some(f) = &c.filter {
                    if !is_true(&eval(&execution,f,&input,&[])?) { return Ok(None); }
                }
                let table = db.trigger_table(oid)?;
                let using = db.row_filter_as(table,"update",false,u.who)?;
                let select = if u.reads { db.row_filter_as(table,"select",false,u.who)? } else { None };
                for f in using.iter().chain(select.iter()) {
                    if let Some(name) = f.refusal(db,&old)? {
                        return Err(roles::denied(format!("new row violates row-level security policy {}(USING expression) for table \"{}\"",name,table.name)));
                    }
                }
                let mut next = old.clone();
                for (i,b) in &c.assignments {
                    let slot=match view { Some((_,map))=>map.get(*i).copied().flatten().ok_or_else(no_transaction)?,None=>*i };
                    *next.get_mut(slot).ok_or_else(no_transaction)? = eval(&execution,b,&input,&[])?;
                }
                let mut new = Some(next);
                let old = Some(old);
                if !u.before(db,&old,&mut new)? { return Ok(None); }
                let result = Self::project_change(db,view,&new)?;
                if let Some(tid) = self.apply(db,Some(id),old,new,&[],Some(u))? { affected.insert(tid); }
                return Ok(result);
            }
        }
        let result = Self::project_change(db,view,&candidate)?;
        let tid = self.apply(db,None,None,candidate,&[],None)?;
        if let Some(id) = tid.filter(|_| update.is_some()) { affected.insert(id); }
        Ok(result)
    }

    /// Keep a single ordered AFTER ROW queue for both actions of an upsert.
    fn apply(&mut self, db: &mut Engine, tid: Option<store::Tid>, old: Option<Row>, new: Option<Row>,
        source: &[Value], update: Option<&Events>) -> Result<Option<store::Tid>,SqlError> {
        let schema = db.tables.get(&self.table).ok_or_else(no_transaction)?.schema;
        let visible = update.map_or(&self.visible,|u| &u.visible);
        // RETURNING may name system columns; a removed row's `xmin` is read first.
        let system = self.projection.as_ref().map_or(0,|p| p.system_columns());
        let mut removed = None;
        let (changed,live) = if self.route.is_some() || self.instead {
            (new.as_ref().or(old.as_ref()).ok_or_else(no_transaction)?,None)
        } else {
            let table = db.tables.get(&self.table).ok_or_else(no_transaction)?;
            let before = old.as_ref().map(|row|table.keyed(db,row)).transpose()?;
            let after = new.as_ref().map(|row|table.keyed(db,row)).transpose()?;
            let (table,mut slot) = db.writer(&self.table)?;
            let tx = slot.as_mut().ok_or_else(no_transaction)?;
            table.reserve_keys(tx,db,before.as_ref(),after.as_ref())?;
            let live = match (tid,&before,&after) {
                (None,None,Some(row)) => Some(table.insert(tx,db,row,visible).map_err(|e| db.unique_schema(schema,e))?),
                (Some(id),Some(prev),Some(row)) => Some(table.update(tx,db,id,prev,row,visible).map_err(|e| db.unique_schema(schema,e))?),
                (Some(id),Some(prev),None) => {
                    if system != 0 { removed = Some(tx.stamp(table.oid,id)?); }
                    table.delete(tx,db,id,prev)?;
                    None
                }
                _ => return Err(no_transaction()),
            };
            (new.as_ref().or(old.as_ref()).ok_or_else(no_transaction)?,live)
        };
        self.count = self.count.saturating_add(1);
        let (triggers,op,foreign) = match update {
            Some(u) => (&u.triggers,u.op,u.foreign),
            None => (&self.triggers,self.op,self.foreign),
        };
        for (t,condition) in triggers {
            if !t.row || t.before { continue; }
            if let Some(vars) = db.trigger_vars(t,condition,op,old.as_ref(),new.as_ref())? {
                self.after.push((t.function_oid,vars));
            }
        }
        if let Some(p) = &self.projection {
            let mut input = changed.clone();
            if system != 0 {
                let table = db.tables.get(&self.table).ok_or_else(no_transaction)?;
                match live.or(tid) {
                    Some(id) => system_columns::written(&db.tx()?,table,system,id,removed,update.is_some(),&mut input)?,
                    None => system_columns::absent(&mut input),
                }
            }
            input.extend(source.iter().cloned());
            let mut row = Vec::new();
            for target in &p.targets { row.push(eval(&Execution::sharing(db,self.memo.clone()),&target.bound,&input,&[])?); }
            self.result.rows.push(format_row(&row,&db.settings));
            self.result.typed_rows.push(row);
        }
        if foreign { self.edits.push((live,old)); }
        Ok(live)
    }

    fn fire_rows(&mut self, db: &mut Engine) -> Result<(),SqlError> {
        if let Some(route) = &mut self.route { route.base.fire(db)?; }
        if let Some(t) = db.tables.get(&self.table) {
            for x in &t.indexes {
                if let Some(mode) = x.extra.options.mode { db.timing.mark(x.oid,mode); }
            }
        }
        db.foreign_changes(&self.table,&std::mem::take(&mut self.edits))?;
        db.recheck(false)?;
        for (function,vars) in std::mem::take(&mut self.after) {
            db.invoke(function,Vec::new(),Vec::new(),vars)?;
        }
        Ok(())
    }

    pub fn fire(&mut self, db: &mut Engine) -> Result<(),SqlError> {
        self.fire_rows(db)?;
        self.statement(db,false)
    }

    pub fn finish_insert(mut self, db: &mut Engine, update: Option<Events>) -> Result<QueryResult,SqlError> {
        if let Some(route)=&mut self.route {
            route.base.fire_rows(db)?;
            if let Some(change)=update.as_ref().and_then(|u|u.route.as_ref()) { change.base.statement(db,false)?; }
            route.base.statement(db,false)?;
            self.route=None;
        }
        self.fire_rows(db)?;
        if let Some(u) = update { u.statement(db,false)?; }
        self.statement(db,false)?;
        self.result.tag = format!("INSERT 0 {}",self.count);
        Ok(self.result)
    }

    /// Move what another action of the same MERGE queued for its last row
    /// here, so one statement has one ordered AFTER ROW and RI queue.
    pub fn absorb(&mut self, other: &mut Events) {
        self.after.append(&mut other.after);
        self.edits.append(&mut other.edits);
        self.result.rows.append(&mut other.result.rows);
        self.result.typed_rows.append(&mut other.result.typed_rows);
        self.count = self.count.saturating_add(std::mem::take(&mut other.count));
        if let (Some(mine),Some(theirs)) = (&mut self.route,&mut other.route) { mine.base.absorb(&mut theirs.base); }
    }

    /// Fire what MERGE queued. `actions` is in BEFORE STATEMENT order
    /// (insert, update, delete), `main` indexes the one that absorbed the
    /// others, and AFTER STATEMENT runs in the reverse order.
    pub fn finish_merge(db: &mut Engine, mut actions: [Option<Events>;3], main: usize) -> Result<QueryResult,SqlError> {
        let Some(mut first) = actions.get_mut(main).and_then(Option::take) else { return Err(no_transaction()); };
        if let Some(route) = &mut first.route { route.base.fire_rows(db)?; }
        for (i,action) in actions.iter().enumerate().rev() {
            let action = if i == main { Some(&first) } else { action.as_ref() };
            if let Some(route) = action.and_then(|a|a.route.as_ref()) { route.base.statement(db,false)?; }
        }
        first.route = None;
        first.fire_rows(db)?;
        for (i,action) in actions.iter().enumerate().rev() {
            if let Some(a) = if i == main { Some(&first) } else { action.as_ref() } { a.statement(db,false)?; }
        }
        first.result.tag = format!("MERGE {}",first.count);
        Ok(first.result)
    }

    pub fn finish(mut self, db: &mut Engine) -> Result<QueryResult,SqlError> {
        self.fire(db)?;
        let prefix = if self.op == "INSERT" { "INSERT 0" } else { self.op };
        self.result.tag = format!("{} {}", prefix,self.count);
        Ok(self.result)
    }
}
