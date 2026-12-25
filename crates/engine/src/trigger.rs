//! A firing queue belongs to one statement, including a multi-frame COPY.
//! Nested SQL receives its own queue. WHEN sees the row at enqueue time.
use super::*;
use partitions::{Router,Spot};
use plpgsql::{Trigger, Var};
use std::sync::Arc;

/// What BEFORE ROW triggers and the row's checks decided.
#[derive(Clone,Copy,PartialEq)]
enum Fate {
    /// A trigger returned NULL.
    Skip,
    Keep,
    /// The updated row belongs in another partition.
    Move,
}

/// A change that foreign keys are checked for: the table, the new row's place
/// and the old row.
pub(super) type Edit = (u32,Option<Spot>,Option<Row>);

pub(super) struct Events {
    table: String,
    route: Option<views::Route>,
    instead: bool,
    op: &'static str,
    triggers: Vec<(Trigger,Option<Bound>)>,
    after: Vec<settle::Call>,
    /// Whether transition tables need the old and the new rows.
    keep: (bool,bool),
    captured: transition::Captured,
    foreign: bool,
    edits: Vec<Edit>,
    /// The table that the statement names, whose policies apply.
    named: u32,
    cols: Vec<String>,
    /// Set for a partitioned table and for a partition.
    router: Option<Arc<Router>>,
    /// Whether these are a partition's events in a statement that names a
    /// table above it.
    under: bool,
    /// How the rows of these become rows of the table that was named.
    lens: inherit::Lens,
    /// The triggers that a partition has from the tables above it.
    handed: BTreeSet<String>,
    /// For a partitioned table: what the statement does in its partitions.
    leaves: BTreeMap<(u32,&'static str),Events>,
    touched: BTreeSet<u32>,
    conflict: Option<conflict::Conflict>,
    /// Where the last row went.
    at: Option<store::Tid>,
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

/// What `WHEN` may read of the old and the new row.
pub(super) fn check_condition(table:&Table, t:&Trigger) -> Result<(),SqlError> {
    let prefix = "SELECT (";
    let mut stmts = sql::parse_stored(&format!("{}{})",prefix,t.condition))?;
    let Some(Statement::Select(s)) = stmts.first_mut() else { return Ok(()); };
    let Some(SelectItem::Expr { expr,.. }) = s.items.first_mut() else { return Ok(()); };
    let mut pending = vec![&mut *expr];
    let mut queries = Vec::new();
    let mut found: Option<SqlError> = None;
    while let Some(e) = pending.pop() {
        if let ExprKind::Column { table:row,name } = &e.kind {
            let (row,column) = match row { Some(r) => (r.as_str(),name.as_str()), None => (name.as_str(),sql::WHOLE_ROW) };
            let column = if column == sql::WHOLE_ROW { None } else { Some(column) };
            if let Some(mut wrong) = refused(table,t,row,column) {
                wrong.position = e.position.checked_sub(prefix.len()).and_then(|n| t.condition_at.checked_add(n));
                if found.as_ref().map_or(true,|f| wrong.position < f.position) { found = Some(wrong); }
            }
        }
        views::children(e,&mut pending,&mut queries);
    }
    found.map_or(Ok(()),Err)
}

/// Why the condition may not read `column` of `row`, or all of it.
fn refused(table:&Table, t:&Trigger, row:&str, column:Option<&str>) -> Option<SqlError> {
    let event = |name:&str| t.events.iter().any(|e| e == name);
    let new = match row { "new" => true, "old" => false, _ => return None };
    let system = column.map_or(false,|c| system_columns::is_name(c));
    let known = column.and_then(|c| table.columns.iter().find(|d| d.name == c));
    if column.is_some() && known.is_none() && !system { return None; }
    let reason = |code:&'static str,kind:&str,what:&str|
        Some(SqlError::new(code,format!("{} trigger's WHEN condition cannot reference {}",kind,what)));
    if !t.row { return reason("42P17","statement","column values"); }
    if !new { return if event("INSERT") { reason("42P17","INSERT","OLD values") } else { None }; }
    if event("DELETE") { return reason("42P17","DELETE","NEW values"); }
    if !t.before { return None; }
    if system { return reason("0A000","BEFORE","NEW system columns"); }
    let detail = match known {
        Some(c) if c.generated.is_some() => format!("Column \"{}\" is a generated column.",c.name),
        None if table.columns.iter().any(|c| c.generated.is_some()) =>
            "A whole-row reference is used and the table contains generated columns.".to_string(),
        _ => return None,
    };
    reason("42P17","BEFORE","NEW generated columns").map(|e| e.with_detail(detail))
}

impl Engine {
    fn unique_schema(&self, schema:u32, mut error:SqlError) -> SqlError {
        if let Some((s,_,_)) = &mut error.constraint { *s = self.space_name(schema).to_string(); }
        error
    }

    pub(super) fn trigger_table(&self, oid: u32) -> Result<&Table,SqlError> {
        self.tables.of(oid).ok_or_else(no_transaction)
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

    /// `plan` with the lists that take over the rows it returns.
    pub(super) fn hand_on(&self, target: &QualifiedName, plan: Option<query::Plan>, lists: &[sql::Handed]) -> Result<Option<query::Plan>,SqlError> {
        let Some(mut plan) = plan else { return Ok(None); };
        // Their subqueries, too, see the target as it was before the write.
        let target = self.writable(target)?;
        for h in lists {
            let mut s = Select { principal: Some(h.principal.clone()), items: h.items.clone(), ..Select::default() };
            s.from.push(sql::FromItem { first:h.table.clone(), joins:Vec::new() });
            s.from.extend(h.from.iter().cloned());
            let table = self.writable(&h.table.name)?;
            plan.handed.push(self.between_writes(target,|| self.between_writes(table,|| self.target_plan(&s,table,false)))?);
        }
        Ok(Some(plan))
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
        self.table_events(&table,op,cols,projection,self.relation_role(),selected)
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
        let (triggers,handed) = self.firing(table,op,cols)?;
        let foreign = self.checked_keys(table,op)?;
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
        // A view with INSTEAD OF triggers is written through them alone, even
        // when session_replication_role keeps them from firing.
        let instead = self.objects.triggers.values().any(|(t,_)| t.instead && t.table_oid == table.oid
            && t.enabled != b'D' && t.events.iter().any(|e| e == op));
        let key = table.key();
        let route = if !instead && table.view.is_some() {
            Some(self.route(table.clone(),op,cols,selected)?)
        } else { None };
        let router = self.router(table)?.map(Arc::new);
        let keep = transition::kept(&triggers);
        let e = Events { named:table.oid, cols:cols.to_vec(), router, under:false, lens:None, handed, leaves:BTreeMap::new(),
            touched:BTreeSet::new(), conflict:None, at:None, who, foreign, edits:Vec::new(), visible, reads, checks, table: key,route,instead, op, triggers, after: Vec::new(), keep, captured:Default::default(), projection, memo: query::SharedMemo::default(), result, count: 0 };
        self.take_images()?;
        if self.images.get_mut().command != 0 { self.journal.watch(self.reaches(table.oid)?); }
        // The statements of one WITH fire these triggers once.
        if self.changes.get_mut().begins(table.oid,op) { self.statement_triggers(op,&e.triggers,true,&e.captured)?; }
        Ok(e)
    }

    /// The triggers that writing `table` fires, by name, and the names of
    /// those that belong to a table it is a partition of.
    fn firing(&self, table:&Table, op:&str, cols:&[String])
        -> Result<(Vec<(Trigger,Option<Bound>)>,BTreeSet<String>),SqlError> {
        let above = self.above(table);
        let owner = |t:&Trigger| {
            if t.table_oid == table.oid { return Some(table); }
            above.iter().find(|p| t.row && p.oid == t.table_oid).copied()
        };
        self.tx()?.relation(table.oid,locks::ROW_EXCLUSIVE,locks::WAIT,&table.name)?;
        let mut triggers = Vec::new();
        let mut handed = BTreeSet::new();
        let replica = self.replica()?;
        for (t,_) in self.objects.triggers.values() {
            if !rules::fires(t.enabled,replica) || !t.events.iter().any(|e| e == op) ||
                op == "UPDATE" && !t.columns.is_empty() && !t.columns.iter().any(|c| cols.contains(c)) { continue; }
            let Some(from) = owner(t) else { continue; };
            let condition=if t.condition.is_empty() { None }
                else if t.bindings.is_empty() {
                    // Legacy records contain no creator path. Use the fixed
                    // bootstrap namespace, never the firing session's path.
                    let mut db=self.schema().0;
                    db.stack=self.stack;
                    Some(db.bind_when(from,t,None)?.0)
                } else { Some(self.bind_when(from,t,Some(&t.bindings))?.0) };
            let mut t = t.clone();
            if t.table_oid != table.oid { handed.insert(t.name.clone()); }
            t.table_oid = table.oid;
            triggers.push((t,condition));
        }
        triggers.sort_by(|(a,_),(b,_)| a.name.cmp(&b.name));
        Ok((triggers,handed))
    }

    /// Whether foreign keys have to be checked after writing `table`.
    /// PostgreSQL checks and acts on them with internal triggers, so a session
    /// that replays replicated changes does neither.
    fn checked_keys(&self, table:&Table, op:&str) -> Result<bool,SqlError> {
        if self.replica()? { return Ok(false); }
        Ok(table.rules.iter().any(|r| matches!(r.test,constraints::Test::Foreign(_)))
            || op != "INSERT" && std::iter::once(table).chain(self.above(table)).any(|t| !self.incoming(&t.key()).is_empty()))
    }

    /// What a statement that names a table above the partition `oid` does in it.
    fn leaf_events(&self, root:&Events, oid:u32, op:&'static str) -> Result<Events,SqlError> {
        let table = self.trigger_table(oid)?;
        let (triggers,handed) = self.firing(table,op,&root.cols)?;
        let moved = op == "DELETE" && root.op != op;
        let lens = inherit::lens(self.trigger_table(root.named)?,table);
        let mut visible = root.visible.clone();
        if lens.is_some() {
            for set in [&mut visible.readable,&mut visible.written] { *set = set.iter().map(|&i| inherit::place(&lens,i)).collect(); }
        }
        Ok(Events { table:table.key(),route:None,instead:false,op,triggers,after:Vec::new(),keep:root.keep,captured:Default::default(),
            // A row that moves is an update for the keys that refer to it.
            foreign:!moved && self.checked_keys(table,op)?,
            edits:Vec::new(),named:root.named,cols:root.cols.clone(),router:root.router.clone(),under:true,lens,handed,
            leaves:BTreeMap::new(),touched:BTreeSet::new(),conflict:None,at:None,who:root.who,reads:root.reads,visible,
            checks:if op == "DELETE" { Vec::new() } else { root.checks.clone() },
            projection:if moved { None } else { root.projection.clone() },memo:root.memo.clone(),
            result:QueryResult { columns:root.result.columns.clone(),..QueryResult::command(String::new()) },count:0 })
    }

    /// An update takes a row out of `leaf`. A key that refers to part of the
    /// partitioned table cannot follow it.
    fn guard_move(&self, leaf:&Table) -> Result<u32,SqlError> {
        let mut path = self.above(leaf);
        let top = path.pop().ok_or_else(no_transaction)?;
        for t in std::iter::once(leaf).chain(path) {
            if self.incoming(&t.key()).is_empty() { continue; }
            let mut e = SqlError::new("0A000","cannot move tuple across partitions when a non-root ancestor of the source partition is directly referenced in a foreign key".to_string())
                .with_detail(format!("A foreign key points to ancestor \"{}\" but not the root ancestor \"{}\".",t.name,top.name));
            e.hint = Some(format!("Consider defining the foreign key on table \"{}\".",top.name));
            return Err(e);
        }
        Ok(top.oid)
    }

    /// Resolve the condition at CREATE. Each statement reconstructs the
    /// same scalar plan from durable OIDs, without invoking the SPI parser
    /// or consulting the caller's procedural variables for each row.
    pub(super) fn bind_when(&self,table:&Table,t:&Trigger,expected:Option<&[u32]>) -> Result<(Bound,Vec<u32>),SqlError> {
        let mut scope=Scope::default();
        for alias in ["old","new"] {
            let name=QualifiedName { name:table.name.clone(),schema:None,position:0 };
            let r=sql::TableRef { sample: None, column_types:Vec::new(), item_columns: Vec::new(), lateral:false,rows_from:Vec::new(),name,alias:Some(alias.to_string()),
                function:None,derived:None,columns:Vec::new(),system_columns:0, known: Vec::new(), only: false, nested: None };
            scope.append(Scope::table(table,&r)?)?;
        }
        let prefix="SELECT (";
        self.stored(expected,|| {
            let stmts=sql::parse_stored(&format!("{}{})",prefix,t.condition))?;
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

    pub(super) fn trigger_vars(&mut self, t: &Trigger, condition:&Option<Bound>, op: &str, old: Option<&Row>, new: Option<&Row>)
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
    pub fn view_rows(&self, db: &Engine) -> Result<Vec<(Option<Spot>,Row)>,SqlError> {
        if let Some(route) = &self.route { return route.rows(db); }
        let table=db.tables.get(&self.table).ok_or_else(no_transaction)?;
        let v=table.view.as_ref().ok_or_else(no_transaction)?;
        Ok(db.expand(table.oid,v)?.execute(&Execution::new(db),&[])?.into_iter().map(|r| (None,r)).collect())
    }

    /// The tables that store a view's rows. None for a table, and for a view
    /// written by its INSTEAD OF triggers.
    pub fn stored<'a>(&self, db: &'a Engine) -> Result<Vec<inherit::Member<'a>>,SqlError> {
        self.route.as_ref().map_or(Ok(Vec::new()),|r| r.stored(db))
    }

    /// The column of the stored table behind column `i`, if it is one.
    pub fn beneath(&self, i: usize) -> Option<usize> {
        match &self.route { Some(r) => r.mapping.get(i).copied().flatten(), None => Some(i) }
    }

    /// What the view shows for a newer version of a stored row: nothing if
    /// it no longer selects the row. A table shows the row itself.
    /// `home` is the table that stores it.
    pub fn shown(&self, db: &Engine, home: u32, row: Row) -> Result<Option<Row>,SqlError> {
        match &self.route {
            Some(r) => r.shown(db,db.seen(r.oid,home,row)?),
            None => Ok(Some(db.seen(self.named,home,row)?)),
        }
    }

    /// Whether BEFORE ROW triggers see a row before it is written.
    fn precede(&self) -> bool {
        self.triggers.iter().any(|(t,_)| t.row && t.before) || self.route.as_ref().map_or(false,|r| r.base.precede())
    }

    /// Whether this statement may still change a row: not when another one of
    /// its WITH did. It fails for a row that a trigger or a function changed
    /// since the statement started. `early` is before the row's triggers.
    pub fn free(&self, db: &Engine, spot: Spot, early: bool) -> Result<bool,SqlError> {
        match db.written(spot.0,spot.1)? {
            commands::Written::No => Ok(true),
            commands::Written::Unseen => Ok(false),
            commands::Written::Same => if db.merging()? { Err(merge::second_time()) } else { Ok(false) },
            commands::Written::Later => Err(if early && self.precede() { commands::modified("updated") } else { db.overtaken(self.op)? }),
        }
    }

    /// BEFORE ROW runs before constraints and key projection. A NULL result
    /// skips the physical edit, the RETURNING row and the affected-row count.
    fn before(&self, db: &mut Engine, old: &Option<Row>, new: &mut Option<Row>) -> Result<Fate,SqlError> {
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
                let mut rows = db.invoke_trigger(t.function_oid,vars,Default::default())?;
                let row = match rows.pop() { Some(r) => r, None => return Ok(Fate::Skip) };
                if row.len() != db.tables.get(&self.table).ok_or_else(no_transaction)?.columns.len() {
                    return Err(SqlError::new("42804","returned row structure does not match the structure of the triggering table".to_string()));
                }
                if new.is_some() { *new = Some(row); }
                if self.under && self.op == "INSERT" && self.handed.contains(&t.name) && !self.fits(db,new)? {
                    let table = db.tables.get(&self.table).ok_or_else(no_transaction)?;
                    return Err(SqlError::new("0A000","moving row to another partition during a BEFORE FOR EACH ROW trigger is not supported".to_string())
                        .with_detail(format!("Before executing trigger \"{}\", the row was to be in partition \"{}.{}\".",t.name,db.space_name(table.schema),table.name)));
                }
            }
        }
        if let Some(row) = new.as_mut() {
            let table = db.tables.get(&self.table).ok_or_else(no_transaction)?;
            let named = if self.under { db.trigger_table(self.named)? } else { table };
            if !table.generated.is_empty() {
                // Stored expressions see the assigned inputs, including scale.
                for (column,value) in table.columns.iter().zip(row.iter_mut()) {
                    if column.generated.is_none() { apply_modifier(value,column.max_length)?; }
                }
                table.generate(db,row)?;
            }
            let seen = if self.checks.is_empty() || self.lens.is_none() { None } else { Some(inherit::through(&self.lens,row.clone())) };
            for f in &self.checks {
                if let Some(name) = f.refusal(db,seen.as_ref().unwrap_or(row))? {
                    return Err(roles::denied(format!("new row violates row-level security policy {}for table \"{}\"",name,named.name)));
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
        let outside = |db: &Engine, new: &Option<Row>| -> Result<SqlError,SqlError> {
            let table = db.tables.get(&self.table).ok_or_else(no_transaction)?;
            Ok(db.outside(table,new.as_deref().unwrap_or_default(),&self.visible))
        };
        if self.op == "UPDATE" && !self.fits(db,new)? {
            if self.under { return Ok(Fate::Move); }
            return Err(outside(db,new)?);
        }
        if self.route.is_none() && !self.instead {
            if let Some(row) = new.take() {
                let table = db.tables.get(&self.table).ok_or_else(no_transaction)?;
                let row = check_row(table,row,&self.visible)?;
                db.checks(table,&row,&self.visible)?;
                *new = Some(row);
            }
        }
        // A row that was sent here can only have left through a trigger.
        if self.op == "INSERT" && (!self.under || !self.triggers.is_empty()) && !self.fits(db,new)? { return Err(outside(db,new)?); }
        Ok(Fate::Keep)
    }

    /// Whether a row for this partition is within its bounds.
    fn fits(&self, db: &Engine, new: &Option<Row>) -> Result<bool,SqlError> {
        let (Some(router),Some(row)) = (&self.router,new) else { return Ok(true); };
        if !self.under { return router.admits(db,row); }
        router.keeps(db,db.tables.get(&self.table).ok_or_else(no_transaction)?.oid,row)
    }

    fn partitioned(&self) -> bool { !self.under && self.router.as_ref().map_or(false,|r| r.partitioned()) }

    /// The partition for a new row, once its values have their final precision.
    fn home(&self, db: &Engine, new: &mut Option<Row>) -> Result<u32,SqlError> {
        let (Some(router),Some(row)) = (&self.router,new.as_mut()) else { return Err(no_transaction()); };
        let table = db.tables.get(&self.table).ok_or_else(no_transaction)?;
        for (c,v) in table.columns.iter().zip(row.iter_mut()) {
            if c.generated.is_none() { apply_modifier(v,c.max_length)?; }
        }
        router.home(db,row,&self.visible)
    }

    fn leaf(&mut self, db: &Engine, oid: u32, op: &'static str) -> Result<Events,SqlError> {
        match self.leaves.remove(&(oid,op)) { Some(e) => Ok(e), None => db.leaf_events(self,oid,op) }
    }

    /// Take what a partition's row queued, so that the statement has one
    /// queue in the order of its rows.
    fn collect(&mut self, oid: u32, mut leaf: Events) {
        self.touched.insert(oid);
        let count = std::mem::take(&mut leaf.count);
        if leaf.op != "DELETE" || self.op == "DELETE" { self.count = self.count.saturating_add(count); }
        self.after.append(&mut leaf.after);
        if self.op == "UPDATE" { leaf.captured.moved(); }
        self.captured.append(&mut leaf.captured);
        self.edits.append(&mut leaf.edits);
        self.result.rows.append(&mut leaf.result.rows);
        self.result.typed_rows.append(&mut leaf.result.typed_rows);
        self.leaves.insert((oid,leaf.op),leaf);
    }

    /// Write a row through a partitioned table.
    fn scatter(&mut self, db: &mut Engine, spot: Option<Spot>, mut old: Option<Row>, mut new: Option<Row>,
        source: &[Value], mut view: Option<(&views::Projection,&mut Row)>) -> Result<bool,SqlError> {
        let oid = match spot { Some((oid,_)) => oid, None => self.home(db,&mut new)? };
        let tid = spot.map(|s| s.1);
        let mut leaf = self.leaf(db,oid,self.op)?;
        let fate = leaf.store(db,tid,&mut old,&mut new,source,&mut view)?;
        self.collect(oid,leaf);
        if fate != Fate::Move { return Ok(fate == Fate::Keep); }
        // The row goes to another partition: a DELETE here, an INSERT there.
        let mut leaf = self.leaf(db,oid,"DELETE")?;
        let top = db.guard_move(db.trigger_table(oid)?)?;
        let prior = old.clone();
        let fate = leaf.store(db,tid,&mut old,&mut None,&[],&mut None)?;
        self.collect(oid,leaf);
        if fate != Fate::Keep { return Ok(false); }
        let oid = self.home(db,&mut new)?;
        let mut leaf = self.leaf(db,oid,"INSERT")?;
        let fate = leaf.store(db,None,&mut None,&mut new,source,&mut view)?;
        let at = leaf.at.map(|tid| (oid,tid));
        self.collect(oid,leaf);
        if fate == Fate::Keep && self.foreign { self.edits.push((top,at,prior)); }
        Ok(fate == Fate::Keep)
    }

    pub fn write(&mut self, db: &mut Engine, tid: Option<Spot>, old: Option<Row>, new: Option<Row>)
        -> Result<bool,SqlError> {
        self.joined(db,tid,old,new,&[])
    }

    pub fn joined(&mut self, db: &mut Engine, tid: Option<Spot>, old: Option<Row>, new: Option<Row>,
        source: &[Value]) -> Result<bool,SqlError> {
        self.write_checked(db,tid,old,new,source,None)
    }

    pub fn write_checked(&mut self, db:&mut Engine, spot:Option<Spot>, mut old:Option<Row>, mut new:Option<Row>,
        source:&[Value], mut view:Option<(&views::Projection,&mut Row)>) -> Result<bool,SqlError> {
        if self.partitioned() { return self.scatter(db,spot,old,new,source,view); }
        if self.route.is_some() {
            if self.before(db,&old,&mut new)? != Fate::Keep { return Ok(false); }
            if let Some(route) = &mut self.route {
                if !route.apply(db,spot,new.as_mut())? { return Ok(false); }
            }
            self.apply(db,None,old,new,source,None)?;
            return Ok(true);
        }
        if let Some((oid,tid)) = spot.filter(|s| s.0 != self.named) { return self.descend(db,oid,tid,new,source,view); }
        Ok(self.store(db,spot.map(|s| s.1),&mut old,&mut new,source,&mut view)? == Fate::Keep)
    }

    /// Write a row of a table that inherits from the named one. `new` has
    /// the named table's columns; the others stay.
    fn descend(&mut self, db:&mut Engine, oid:u32, tid:store::Tid, new:Option<Row>, source:&[Value],
        mut view:Option<(&views::Projection,&mut Row)>) -> Result<bool,SqlError> {
        let mut leaf = self.leaf(db,oid,self.op)?;
        if !leaf.free(db,(oid,tid),true)? { self.collect(oid,leaf); return Ok(false); }
        let full = db.tx()?.get(oid,tid)?.ok_or_else(no_transaction)?;
        let mut new = new.map(|row| inherit::laid(&leaf.lens,&full,row));
        let fate = leaf.store(db,Some(tid),&mut Some(full),&mut new,source,&mut view)?;
        self.collect(oid,leaf);
        Ok(fate == Fate::Keep)
    }

    /// Write a row of a table that is not partitioned. A row that has to
    /// move is left in `old` and `new`.
    fn store(&mut self, db:&mut Engine, tid:Option<store::Tid>, old:&mut Option<Row>, new:&mut Option<Row>,
        source:&[Value], view:&mut Option<(&views::Projection,&mut Row)>) -> Result<Fate,SqlError> {
        let spot = match tid { Some(tid) => Some((db.tables.get(&self.table).ok_or_else(no_transaction)?.oid,tid)), None => None };
        if let Some(spot) = spot { if !self.free(db,spot,true)? { return Ok(Fate::Skip); } }
        let fate = self.before(db,old,new)?;
        if let Some(spot) = spot.filter(|_| fate != Fate::Skip) { if !self.free(db,spot,false)? { return Ok(Fate::Skip); } }
        if fate != Fate::Keep { return Ok(fate); }
        // The view's row is read before the write, but its CHECK OPTION
        // fails after the table's own rules and keys.
        let shown = match (&*view,&*new) {
            (Some((projection,_)),Some(row)) => Some(projection.project(db,inherit::through(&self.lens,row.clone()),true)),
            _ => None,
        };
        self.at = self.apply(db,tid,old.take(),new.take(),source,None)?;
        if let (Some((_,out)),Some(row)) = (view,shown) { **out = row?.ok_or_else(no_transaction)?; }
        Ok(Fate::Keep)
    }

    pub fn insert(&mut self, db: &mut Engine, row: Row, conflict: Option<&conflict::Conflict>,
        update: Option<&mut Events>, affected: &mut BTreeSet<Spot>) -> Result<(),SqlError> {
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
        update:Option<&mut Events>,affected:&mut BTreeSet<Spot>,
        view:Option<(&views::Projection,&[Option<usize>])>) -> Result<Option<Row>,SqlError> {
        let mut candidate = Some(row);
        let mut update = update;
        if self.partitioned() {
            let oid = self.home(db,&mut candidate)?;
            let mut leaf = self.leaf(db,oid,"INSERT")?;
            if let (None,Some(c)) = (&leaf.conflict,conflict) {
                leaf.conflict = Some(c.within(db,db.tables.get(&self.table).ok_or_else(no_transaction)?,db.trigger_table(oid)?));
            }
            let own = leaf.conflict.take();
            let mut change = match update.as_deref_mut() { Some(u) => Some(u.leaf(db,oid,"UPDATE")?), None => None };
            let row = candidate.ok_or_else(no_transaction)?;
            let result = leaf.insert_row(db,row,own.as_ref(),change.as_mut(),affected,view)?;
            leaf.conflict = own;
            self.collect(oid,leaf);
            if let (Some(u),Some(c)) = (update,change) { u.collect(oid,c); }
            return Ok(result);
        }
        if self.before(db,&None,&mut candidate)? != Fate::Keep { return Ok(None); }
        // PostgreSQL's speculative insertion: wait for any in-progress
        // inserter of a conflicting key (our key reservation queues behind
        // it), then probe the latest committed state. A conflicting row is
        // locked and re-checked; if it changed or vanished meanwhile, READ
        // COMMITTED starts over and REPEATABLE READ fails with 40001.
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
            if affected.contains(&(oid,id)) || db.written(oid,id)? != commands::Written::No {
                let mut e = SqlError::new("21000","ON CONFLICT DO UPDATE command cannot affect row a second time".to_string());
                e.hint = Some("Ensure that no rows proposed for insertion within the same command have duplicate constrained values.".to_string());
                return Err(e);
            }
            // Found in a root newer than our refreshed snapshot (a
            // serialized writer moved it meanwhile): refresh and probe again.
            if !db.tx()?.knows_row(oid,id)? { continue; }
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
                let table = db.trigger_table(self.named)?;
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
                match u.before(db,&old,&mut new)? {
                    Fate::Keep => {}
                    Fate::Skip => return Ok(None),
                    Fate::Move => return Err(SqlError::new("0A000","invalid ON UPDATE specification".to_string())
                        .with_detail("The result tuple would appear in a different partition than the original tuple.".to_string())),
                }
                if !u.free(db,(oid,id),false)? { return Ok(None); }
                let result = Self::project_change(db,view,&new);
                if let Some(tid) = self.apply(db,Some(id),old,new,&[],Some(u))? { affected.insert((oid,tid)); }
                let result = result?;
                return Ok(result);
            }
        }
        let result = Self::project_change(db,view,&candidate);
        let tid = self.apply(db,None,None,candidate,&[],None)?;
        let result = result?;
        if let Some(id) = tid.filter(|_| update.is_some()) {
            affected.insert((db.tables.get(&self.table).ok_or_else(no_transaction)?.oid,id));
        }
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
            let oid = table.oid;
            drop(slot);
            db.note_write(oid,tid,live)?;
            (new.as_ref().or(old.as_ref()).ok_or_else(no_transaction)?,live)
        };
        self.count = self.count.saturating_add(1);
        let (triggers,op,foreign,keep) = match update {
            Some(u) => (&u.triggers,u.op,u.foreign,u.keep),
            None => (&self.triggers,self.op,self.foreign,self.keep),
        };
        // What the statement keeps of the row until it ends.
        let waits = triggers.iter().any(|(t,_)| t.row && !t.before);
        if keep.0 || keep.1 || waits {
            db.memory.add(old.as_ref().map_or(0,|r| crate::memory::row_bytes(r))
                .saturating_add(new.as_ref().map_or(0,|r| crate::memory::row_bytes(r))))?;
        }
        if keep.0 || keep.1 {
            let width = db.tables.get(&self.table).ok_or_else(no_transaction)?.columns.len();
            let cut = |row: &Option<Row>, wanted: bool| row.as_ref().filter(|_| wanted)
                .map(|r| inherit::through(&self.lens,r.iter().take(width).cloned().collect::<Row>()));
            self.captured.push(op,cut(&old,keep.0),cut(&new,keep.1));
        }
        for (t,condition) in triggers {
            if !t.row || t.before { continue; }
            if let Some(vars) = db.trigger_vars(t,condition,op,old.as_ref(),new.as_ref())? {
                self.after.push((t.function_oid,vars,transition::Wants::of(t,op),constraint_triggers::deferral(t)));
            }
        }
        if let Some(p) = &self.projection {
            let mut input = inherit::through(&self.lens,changed.clone());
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
            for list in &p.handed {
                let given = std::mem::take(&mut row);
                for target in &list.targets { row.push(eval(&Execution::sharing(db,self.memo.clone()),&target.bound,&given,&[])?); }
            }
            let text = db.text_rows(self.result.columns.as_deref().unwrap_or_default(),std::slice::from_ref(&row));
            db.memory.add(crate::memory::row_bytes(&row).saturating_add(crate::memory::text_bytes(&text)))?;
            self.result.rows.extend(text);
            self.result.typed_rows.push(row);
        }
        if foreign {
            let oid = db.tables.get(&self.table).ok_or_else(no_transaction)?.oid;
            self.edits.push((oid,live.map(|tid| (oid,tid)),old));
        }
        Ok(live)
    }

    /// Hand over what the rows written so far leave to do.
    fn rows_left(&mut self, db: &Engine, rest: &mut settle::Rest) -> Result<(),SqlError> {
        if let Some(route) = &mut self.route { route.base.rows_left(db,rest)?; }
        let mut tables = std::mem::take(&mut self.touched);
        tables.insert(db.tables.get(&self.table).ok_or_else(no_transaction)?.oid);
        rest.rows.push(settle::Rows { named:self.named,tables,edits:std::mem::take(&mut self.edits),
            calls:std::mem::take(&mut self.after),captured:std::mem::take(&mut self.captured) });
        Ok(())
    }

    /// Hand over the AFTER STATEMENT triggers of `events`: those of the
    /// tables below views first.
    fn closing(events: &[&Events], rest: &mut settle::Rest) {
        let below: Vec<&Events> = events.iter().filter_map(|e| e.route.as_ref()).map(|r| &*r.base).collect();
        if !below.is_empty() { Self::closing(&below,rest); }
        for e in events {
            rest.closing.push(settle::Closing { named:e.named,op:e.op,triggers:e.triggers.clone(),after:usize::MAX });
        }
    }

    pub fn fire(&mut self, db: &mut Engine) -> Result<(),SqlError> {
        let mut rest = settle::Rest::default();
        self.rows_left(db,&mut rest)?;
        Self::closing(&[self],&mut rest);
        db.conclude(rest)
    }

    pub fn finish_insert(mut self, db: &mut Engine, update: Option<Events>) -> Result<QueryResult,SqlError> {
        let mut rest = settle::Rest::default();
        self.rows_left(db,&mut rest)?;
        let all: Vec<&Events> = update.iter().chain(std::iter::once(&self)).collect();
        Self::closing(&all,&mut rest);
        db.conclude(rest)?;
        self.result.tag = format!("INSERT 0 {}",self.count);
        Ok(self.result)
    }

    /// Move what another action of the same MERGE queued for its last row
    /// here, so one statement has one ordered AFTER ROW and RI queue.
    pub fn absorb(&mut self, other: &mut Events) {
        self.after.append(&mut other.after);
        self.captured.append(&mut other.captured);
        self.edits.append(&mut other.edits);
        self.touched.append(&mut other.touched);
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
        let mut rest = settle::Rest::default();
        first.rows_left(db,&mut rest)?;
        let all: Vec<&Events> = actions.iter().enumerate().rev()
            .filter_map(|(i,action)| if i == main { Some(&first) } else { action.as_ref() }).collect();
        Self::closing(&all,&mut rest);
        db.conclude(rest)?;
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
