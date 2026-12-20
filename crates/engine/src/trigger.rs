//! A firing queue belongs to one statement, including a multi-frame COPY.
//! Nested SQL receives its own queue. WHEN sees the row at enqueue time.
use super::*;
use plpgsql::{Spi, Trigger, Var};

pub(super) struct Events {
    table: String,
    route: Option<views::Route>,
    instead: bool,
    op: &'static str,
    triggers: Vec<Trigger>,
    after: Vec<(usize,Vec<Var>)>,
    pub reads: bool,
    visible: Visibility,
    checks: Vec<policies::Filter>,
    projection: Option<query::Plan>,
    result: QueryResult,
    count: usize,
}

impl Engine {
    pub(super) fn trigger_table(&self, oid: u32) -> Result<&Table,SqlError> {
        self.tables.values().find(|t| t.oid == oid).ok_or_else(no_transaction)
    }

    pub(super) fn returning(&self, name: &QualifiedName, items: &[SelectItem]) -> Result<Option<query::Plan>,SqlError> {
        if items.is_empty() { return Ok(None); }
        let mut s = Select::default();
        s.items = items.to_vec();
        let table=self.writable(name)?;
        let name = name.clone();
        let first = sql::TableRef { name, derived: None, function: None, alias: None, columns: Vec::new() };
        s.from.push(sql::FromItem { first, joins: Vec::new() });
        Ok(Some(self.target_plan(&s,table,false)?))
    }

    pub(super) fn events(&mut self, name: &QualifiedName, op: &'static str, cols: &[String], items: &[SelectItem], reads: Vec<&Bound>)
        -> Result<Events,SqlError> {
        let table = self.writable(name)?.clone();
        let projection = self.returning(name,items)?;
        let mut selected=BTreeSet::new();
        for b in reads { b.read_columns(table.columns.len(),&mut selected); }
        if let Some(p)=&projection {
            for t in &p.targets { t.bound.read_columns(table.columns.len(),&mut selected); }
        }
        self.table_events(&table,op,cols,projection,self.uid(),selected)
    }

    /// The relation principal selects policies. Triggers and error detail
    /// checks continue to use the session's effective identity.
    pub(super) fn table_events(&mut self, table:&Table, op:&'static str, cols:&[String],
        projection:Option<query::Plan>, who:u32, selected:BTreeSet<usize>) -> Result<Events,SqlError> {
        let reads=!selected.is_empty();
        let mut triggers: Vec<_> = self.objects.triggers.values().filter(|(t,_)|
            t.enabled && t.table_oid == table.oid && t.events.iter().any(|e| e == op) &&
            (op != "UPDATE" || t.columns.is_empty() || t.columns.iter().any(|c| cols.contains(c))))
            .map(|(t,_)| t.clone()).collect();
        triggers.sort_by(|a,b| a.name.cmp(&b.name));
        let mut result = QueryResult::command(String::new());
        result.columns = projection.as_ref().map(|p| self.result_columns(p));
        let mut checks=Vec::new();
        if matches!(op,"INSERT"|"UPDATE") {
            if let Some(f)=self.row_filter_as(table,op,true,who)? { checks.push(f); }
            if reads {
                if let Some(f)=self.row_filter_as(table,"select",false,who)? { checks.push(f); }
            }
        }
        let visible = if self.protected_as(table,who) { Visibility::default() } else { self.visibility(table,cols) };
        let instead = triggers.iter().any(|t| t.instead);
        let key = table.key();
        let route = if !instead && table.view.is_some() {
            Some(self.route(table.clone(),op,cols,selected)?)
        } else { None };
        let e = Events { visible, reads, checks, table: key,route,instead, op, triggers, after: Vec::new(), projection, result, count: 0 };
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
        if !t.condition.is_empty() {
            let r = self.query(&format!("SELECT {}",t.condition),&vars,false)?;
            if !r.rows.first().and_then(|r| r.first()).map_or(false,is_true) { return Ok(None); }
        }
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
    pub fn write(&mut self, db: &mut Engine, tid: Option<store::Tid>, old: Option<Row>, new: Option<Row>)
        -> Result<bool,SqlError> {
        self.write_checked(db,tid,old,new,None)
    }

    pub fn write_checked(&mut self, db:&mut Engine, tid:Option<store::Tid>, old:Option<Row>, mut new:Option<Row>,
        view:Option<(&views::Projection,&mut Row)>) -> Result<bool,SqlError> {
        db.check_cancel()?;
        // BEFORE sees the assigned column values, including numeric scale.
        // Leave NOT NULL until the trigger has had a chance to fill fields.
        if self.triggers.iter().any(|t| t.row && t.before) {
            if let Some(row) = &mut new {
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
                if new.is_some() { new = Some(row); }
            }
        }
        if let Some(row)=&new {
            for f in &self.checks {
                if !f.passes(db,row)? {
                    let t=db.tables.get(&self.table).ok_or_else(no_transaction)?;
                    return Err(roles::denied(format!("new row violates row-level security policy for table \"{}\"",t.name)));
                }
            }
        }
        if let Some(row) = &mut new {
            let table = db.tables.get(&self.table).ok_or_else(no_transaction)?;
            for (c,v) in table.columns.iter().zip(row) {
                if c.domain != 0 {
                    apply_modifier(v,c.max_length)?;
                    db.check_domain(c.domain,v)?;
                }
                if matches!(c.ty.element().unwrap_or(c.ty),Type::Named(_)) { *v = db.named_value(c.ty,v)?; }
            }
        }
        let changed = if self.instead {
            new.as_ref().or(old.as_ref()).ok_or_else(no_transaction)?
        } else if let Some(route) = &mut self.route {
            if !route.apply(db,tid,new.as_mut())? { return Ok(false); }
            new.as_ref().or(old.as_ref()).ok_or_else(no_transaction)?
        } else {
            if let (Some((projection,out)),Some(row))=(view,&new) {
                *out=projection.project(db,row.clone(),true)?.ok_or_else(no_transaction)?;
            }
            let (table,tx,settings) = db.writer(&self.table)?;
            if let Some(row) = new.take() { new = Some(check_row(table,row,&self.visible)?); }
            match (tid,&old,&new) {
                (None,None,Some(row)) => { table.insert(tx,settings,row.clone(),&self.visible)?; row }
                (Some(id),Some(prev),Some(row)) => { table.update(tx,settings,id,prev,row,&self.visible)?; row }
                (Some(id),Some(prev),None) => { table.delete(tx,settings,id,prev)?; prev }
                _ => return Err(no_transaction()),
            }
        };
        self.count = self.count.saturating_add(1);
        for (i,t) in self.triggers.iter().enumerate() {
            if !t.row || t.before { continue; }
            if let Some(vars) = db.trigger_vars(t,self.op,old.as_ref(),new.as_ref())? {
                self.after.push((i,vars));
            }
        }
        if let Some(p) = &self.projection {
            let mut row = Vec::new();
            for target in &p.targets { row.push(eval(&Execution::new(db),&target.bound,changed,&[])?); }
            self.result.rows.push(format_row(&row, &db.settings));
            self.result.typed_rows.push(row);
        }
        Ok(true)
    }

    pub fn fire(&mut self, db: &mut Engine) -> Result<(),SqlError> {
        if let Some(route) = &mut self.route { route.base.fire(db)?; }
        for (i,vars) in std::mem::take(&mut self.after) {
            let t = self.triggers.get(i).ok_or_else(no_transaction)?;
            db.invoke(t.function_oid,Vec::new(),vars)?;
        }
        self.statement(db,false)
    }

    pub fn finish(mut self, db: &mut Engine) -> Result<QueryResult,SqlError> {
        self.fire(db)?;
        let prefix = if self.op == "INSERT" { "INSERT 0" } else { self.op };
        self.result.tag = format!("{} {}", prefix,self.count);
        Ok(self.result)
    }
}
