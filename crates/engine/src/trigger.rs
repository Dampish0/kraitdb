//! A firing queue belongs to one statement, including a multi-frame COPY.
//! Nested SQL receives its own queue. WHEN sees the row at enqueue time.
use super::*;
use plpgsql::{Spi, Trigger, Var};

pub(super) struct Events {
    table: String,
    op: &'static str,
    triggers: Vec<Trigger>,
    after: Vec<(u32,Vec<Var>)>,
    foreign: bool,
    edits: Vec<(Option<store::Tid>,Option<Row>)>,
    projection: Option<query::Plan>,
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
        Ok(Some(self.plan(&s,None,None)?))
    }

    pub(super) fn events(&mut self, name: &QualifiedName, op: &'static str, cols: &[String])
        -> Result<Events,SqlError> {
        self.projected_events(name,op,cols,None)
    }

    pub(super) fn projected_events(&mut self, name: &QualifiedName, op: &'static str, cols: &[String], projection: Option<query::Plan>)
        -> Result<Events,SqlError> {
        let table = self.writable(name)?;
        let mut triggers: Vec<_> = self.objects.triggers.values().filter(|(t,_)|
            t.enabled && t.table_oid == table.oid && t.events.iter().any(|e| e == op) &&
            (op != "UPDATE" || t.columns.is_empty() || t.columns.iter().any(|c| cols.contains(c))))
            .map(|(t,_)| t.clone()).collect();
        triggers.sort_by(|a,b| a.name.cmp(&b.name));
        let foreign = table.rules.iter().any(|r| matches!(r.test,constraints::Test::Foreign(_)))
            || op != "INSERT" && !self.incoming(&table.key()).is_empty();
        let mut result = QueryResult::command(String::new());
        result.columns = projection.as_ref().map(|p| self.result_columns(p));
        let e = Events { foreign, edits:Vec::new(), table: table.key(), op, triggers, after: Vec::new(), projection, result, count: 0 };
        e.statement(self,true)?;
        Ok(e)
    }

    fn trigger_vars(&mut self, t: &Trigger, op: &str, old: Option<&Row>, new: Option<&Row>)
        -> Result<Option<Vec<Var>>,SqlError> {
        let table = self.trigger_table(t.table_oid)?;
        let record = |name: &str, row: Option<&Row>| {
            Var::record(name, table.columns.iter().enumerate().map(|(i,c)|
                Var::new(&c.name,c.ty,row.and_then(|r| r.get(i)).cloned().unwrap_or(Value::Null)).modified(c.max_length)).collect())
        };
        let mut vars = vec![record("old",old),record("new",new),
            Var::text("tg_op",op), Var::text("tg_name",&t.name),
            Var::text("tg_when",if t.before { "BEFORE" } else { "AFTER" }),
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
        if !t.condition.is_empty() {
            let r = self.query(&format!("SELECT {}",t.condition),&vars,false)?;
            if !r.rows.first().and_then(|r| r.first()).map_or(false,is_true) { return Ok(None); }
        }
        Ok(Some(vars))
    }
}

impl Events {
    fn statement(&self, db: &mut Engine, before: bool) -> Result<(),SqlError> {
        for t in &self.triggers {
            if t.row || t.before != before { continue; }
            if let Some(vars) = db.trigger_vars(t,self.op,None,None)? {
                db.invoke(t.function_oid,Vec::new(),vars)?;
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
        if self.triggers.iter().any(|t| t.row && t.before) {
            if let Some(row) = new.as_mut() {
                for (column,value) in db.tables.get(&self.table).ok_or_else(no_transaction)?.columns.iter().zip(row) {
                    apply_modifier(value,column.max_length)?;
                }
            }
        }
        for t in &self.triggers {
            if !t.row || !t.before { continue; }
            if let Some(vars) = db.trigger_vars(t,self.op,old.as_ref(),new.as_ref())? {
                let mut rows = db.invoke(t.function_oid,Vec::new(),vars)?;
                let row = match rows.pop() { Some(r) => r, None => return Ok(false) };
                if row.len() != db.tables.get(&self.table).ok_or_else(no_transaction)?.columns.len() {
                    return Err(SqlError::new("42804","returned row structure does not match the structure of the triggering table".to_string()));
                }
                if new.is_some() { *new = Some(row); }
            }
        }
        if let Some(row) = new.take() {
            let table = db.tables.get(&self.table).ok_or_else(no_transaction)?;
            let row = check_row(table,row)?;
            db.checks(table,&row)?;
            *new = Some(row);
        }
        Ok(true)
    }

    pub fn write(&mut self, db: &mut Engine, tid: Option<store::Tid>, old: Option<Row>, new: Option<Row>)
        -> Result<bool,SqlError> {
        self.joined(db,tid,old,new,&[])
    }

    pub fn joined(&mut self, db: &mut Engine, tid: Option<store::Tid>, old: Option<Row>, mut new: Option<Row>,
        source: &[Value]) -> Result<bool,SqlError> {
        if !self.before(db,&old,&mut new)? { return Ok(false); }
        self.apply(db,tid,old,new,source,None)?;
        Ok(true)
    }

    pub fn insert(&mut self, db: &mut Engine, row: Row, conflict: Option<&conflict::Conflict>,
        update: Option<&mut Events>, affected: &mut BTreeSet<store::Tid>) -> Result<(),SqlError> {
        let mut candidate = Some(row);
        if !self.before(db,&None,&mut candidate)? { return Ok(()); }
        if let Some(c) = conflict {
            let excluded = candidate.as_ref().ok_or_else(no_transaction)?;
            let found = c.find(&db.tx()?,excluded)?;
            if let Some(id) = found {
                let Some(u) = update else { return Ok(()); };
                if affected.contains(&id) {
                    let mut e = SqlError::new("21000","ON CONFLICT DO UPDATE command cannot affect row a second time".to_string());
                    e.hint = Some("Ensure that no rows proposed for insertion within the same command have duplicate constrained values.".to_string());
                    return Err(e);
                }
                let oid = db.tables.get(&self.table).ok_or_else(no_transaction)?.oid;
                let old = db.tx()?.get(oid,id)?.ok_or_else(no_transaction)?;
                let mut input = old.clone();
                input.extend(excluded.iter().cloned());
                let execution = Execution::new(db);
                if let Some(f) = &c.filter {
                    if !is_true(&eval(&execution,f,&input,&[])?) { return Ok(()); }
                }
                let mut next = old.clone();
                for (i,b) in &c.assignments {
                    *next.get_mut(*i).ok_or_else(no_transaction)? = eval(&execution,b,&input,&[])?;
                }
                let mut new = Some(next);
                let old = Some(old);
                if !u.before(db,&old,&mut new)? { return Ok(()); }
                if let Some(tid) = self.apply(db,Some(id),old,new,&[],Some(u))? { affected.insert(tid); }
                return Ok(());
            }
        }
        let tid = self.apply(db,None,None,candidate,&[],None)?;
        if let Some(id) = tid.filter(|_| update.is_some()) { affected.insert(id); }
        Ok(())
    }

    /// Keep a single ordered AFTER ROW queue for both actions of an upsert.
    fn apply(&mut self, db: &mut Engine, tid: Option<store::Tid>, old: Option<Row>, new: Option<Row>,
        source: &[Value], update: Option<&Events>) -> Result<Option<store::Tid>,SqlError> {
        let schema = db.tables.get(&self.table).ok_or_else(no_transaction)?.schema;
        let (table,tx,settings) = db.writer(&self.table)?;
        let (changed,live) = match (tid,&old,&new) {
            (None,None,Some(row)) => (row,Some(table.insert(tx,settings,row.clone()).map_err(|e| db.unique_schema(schema,e))?)),
            (Some(id),Some(prev),Some(row)) => (row,Some(table.update(tx,settings,id,prev,row).map_err(|e| db.unique_schema(schema,e))?)),
            (Some(id),Some(prev),None) => { table.delete(tx,settings,id,prev)?; (prev,None) }
            _ => return Err(no_transaction()),
        };
        self.count = self.count.saturating_add(1);
        let (triggers,op,foreign) = match update {
            Some(u) => (&u.triggers,u.op,u.foreign),
            None => (&self.triggers,self.op,self.foreign),
        };
        for t in triggers {
            if !t.row || t.before { continue; }
            if let Some(vars) = db.trigger_vars(t,op,old.as_ref(),new.as_ref())? {
                self.after.push((t.function_oid,vars));
            }
        }
        if let Some(p) = &self.projection {
            let mut input = changed.clone();
            input.extend(source.iter().cloned());
            let mut row = Vec::new();
            for target in &p.targets { row.push(eval(&Execution::new(db),&target.bound,&input,&[])?); }
            self.result.rows.push(format_row(&row,&db.settings));
            self.result.typed_rows.push(row);
        }
        if foreign { self.edits.push((live,old)); }
        Ok(live)
    }

    fn fire_rows(&mut self, db: &mut Engine) -> Result<(),SqlError> {
        db.foreign_changes(&self.table,&std::mem::take(&mut self.edits))?;
        for (function,vars) in std::mem::take(&mut self.after) {
            db.invoke(function,Vec::new(),vars)?;
        }
        Ok(())
    }

    pub fn fire(&mut self, db: &mut Engine) -> Result<(),SqlError> {
        self.fire_rows(db)?;
        self.statement(db,false)
    }

    pub fn finish_insert(mut self, db: &mut Engine, update: Option<Events>) -> Result<QueryResult,SqlError> {
        self.fire_rows(db)?;
        if let Some(u) = update { u.statement(db,false)?; }
        self.statement(db,false)?;
        self.result.tag = format!("INSERT 0 {}",self.count);
        Ok(self.result)
    }

    pub fn finish(mut self, db: &mut Engine) -> Result<QueryResult,SqlError> {
        self.fire(db)?;
        let prefix = if self.op == "INSERT" { "INSERT 0" } else { self.op };
        self.result.tag = format!("{} {}", prefix,self.count);
        Ok(self.result)
    }
}
