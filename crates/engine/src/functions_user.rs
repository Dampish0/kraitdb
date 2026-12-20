//! Durable routines and the SQL execution interface for procedural code.
//! Metadata records are versioned independently of table definitions.
use super::*;
use plpgsql::{parse_utility, Routine, Rows, Spi, Trigger, Utility, Var};
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicUsize, Ordering as Order};

const ROUTINE: u8 = 0xf1;
const ENABLED: u8 = 0xf2;
const DISABLED: u8 = 0xf3;

/// Thread reservation includes headroom for the outer query, one full
/// parser/evaluator descent between checks and reporting an error.
pub const SESSION_STACK: usize = 48 * 1024 * 1024;

#[derive(Clone, Copy)]
pub(super) struct CallStack {
    base: Option<usize>,
    budget: usize,
}

impl Default for CallStack {
    fn default() -> Self {
        Self { base: None, budget: 1024 * 1024 }
    }
}

impl CallStack {
    /// Compare addresses only. The caller owns a local for the duration
    /// of the invocation. No pointer is stored or dereferenced.
    pub(super) fn enter(self, marker: &u8) -> Result<Self,SqlError> {
        let here = std::ptr::from_ref(marker).addr();
        let base = self.base.unwrap_or(here);
        let used = base.abs_diff(here);
        if used >= self.budget {
            let mut e = SqlError::new("54001","stack depth limit exceeded".to_string());
            e.hint = Some(format!("Increase the configuration parameter \"max_stack_depth\" (currently {}kB), after ensuring the platform's stack depth limit is adequate.",self.budget / 1024));
            return Err(e);
        }
        Ok(Self { base: Some(base), budget: self.budget })
    }
}

impl Engine {
    /// Only sessions running on an explicitly sized thread opt in.
    pub fn session_stack(&mut self) { self.stack.budget = SESSION_STACK - 16 * 1024 * 1024; }
}

#[derive(Clone, Default)]
pub(super) struct Catalog {
    pub sequences: BTreeMap<String, sequence::Sequence>,
    pub functions: BTreeMap<u32, Arc<Routine>>,
    programs: BTreeMap<u32, Arc<plpgsql::Program>>,
    pub triggers: BTreeMap<u32, (Trigger, String)>,
}

fn invalid() -> SqlError { SqlError::new("XX001", "invalid routine catalog entry".to_string()) }

impl Catalog {
    pub fn load(&mut self, oid: u32, bytes: &[u8]) -> Result<bool, SqlError> {
        let (tag, src) = match bytes {
            [tag @ (ROUTINE | ENABLED | DISABLED), 1, src @ ..] => (*tag, src),
            _ => return Ok(false),
        };
        let text = std::str::from_utf8(src).map_err(|_| invalid())?;
        match parse_utility(text).map_err(|_| invalid())? {
            Utility::Create(f) if tag == ROUTINE => self.install(oid, f)?,
            Utility::Trigger(mut t) if tag != ROUTINE => {
                t.enabled = tag == ENABLED;
                self.triggers.insert(oid, (t, text.to_string()));
            }
            _ => return Err(invalid()),
        }
        Ok(true)
    }

    fn install(&mut self, oid: u32, f: Routine) -> Result<(), SqlError> {
        if f.language == "plpgsql" {
            self.programs.insert(oid, Arc::new(plpgsql::parse(&f.body)?));
        } else {
            sql::parse(&f.body)?;
            self.programs.remove(&oid);
        }
        self.functions.insert(oid, Arc::new(f));
        Ok(())
    }
}

fn signature(name: &str, args: &[Type]) -> String {
    let labels: Vec<_> = args.iter().map(|t| t.name()).collect();
    format!("{}({})", name, labels.join(","))
}

fn inputs(args: &[plpgsql::Argument]) -> Vec<Type> {
    args.iter().filter(|a| a.mode != "out").map(|a| {
        // VARIADIC binds each element but its signature uses the array.
        if a.mode == "variadic" && a.ty == Type::Text { Type::TextArray } else { a.ty }
    }).collect()
}

impl Engine {
    fn save_object(&mut self, oid: Option<u32>, kind: u8, src: &str) -> Result<u32, SqlError> {
        let tx = self.batch.get_mut().as_mut().ok_or_else(no_transaction)?;
        let oid = match oid { Some(n) => n, None => tx.catalog_oid()? };
        let mut bytes = vec![kind, 1];
        bytes.extend_from_slice(src.as_bytes());
        tx.catalog_put(oid, &bytes)?;
        Ok(oid)
    }

    fn create_routine(&mut self, f: Routine, src: &str) -> Result<QueryResult, SqlError> {
        let args = inputs(&f.args);
        let mut id = None;
        for (&oid, other) in &self.objects.functions {
            if other.name != f.name || inputs(&other.args) != args { continue; }
            if !f.replace {
                return Err(SqlError::new("42723", format!("function \"{}\" already exists with same argument types", f.name)));
            }
            if other.procedure != f.procedure || other.outputs != f.outputs || other.set != f.set || other.trigger != f.trigger {
                return Err(SqlError::new("42P13", "cannot change return type of existing function".to_string()));
            }
            for (a,b) in other.args.iter().zip(&f.args) {
                if !a.name.is_empty() && a.name != b.name {
                    return Err(SqlError::new("42P13", format!("cannot change name of input parameter \"{}\"", a.name)));
                }
            }
            id = Some(oid);
        }
        if f.trigger && !args.is_empty() { return Err(SqlError::new("42P13", "trigger functions cannot have declared arguments".to_string())); }
        let oid = self.save_object(id, ROUTINE, src)?;
        let tag = if f.procedure { "CREATE PROCEDURE" } else { "CREATE FUNCTION" };
        self.objects.install(oid, f)?;
        Ok(QueryResult::command(tag.to_string()))
    }

    pub(super) fn remove_triggers(&mut self, table: &str, name: Option<&str>) -> Result<(), SqlError> {
        let ids: Vec<_> = self.objects.triggers.iter().filter(|(_, (t,_))| t.table == table && name.map_or(true, |s| s == t.name))
            .map(|(&id,_)| id).collect();
        for id in ids {
            self.batch.get_mut().as_mut().ok_or_else(no_transaction)?.catalog_delete(id)?;
            self.objects.triggers.remove(&id);
        }
        Ok(())
    }

    fn drop_routine(&mut self, proc_: bool, missing: bool, name: &str, args: Option<Vec<plpgsql::Argument>>,
                    cascade: bool) -> Result<QueryResult, SqlError> {
        let kind = if proc_ { "procedure" } else { "function" };
        let mut result = QueryResult::command(format!("DROP {}", kind.to_ascii_uppercase()));
        let mut found = self.objects.functions.iter().filter(|(_, f)| f.name == name && f.procedure == proc_
            && args.as_ref().map_or(true, |a| inputs(a) == inputs(&f.args)));
        let (id, trigger) = match found.next() {
            Some((&id, f)) => (id, f.trigger),
            None => {
                let sig = args.as_ref().map_or_else(|| name.to_string(), |a| signature(name, &inputs(a)));
                if missing { return Ok(result.with_notice("NOTICE", SqlError::new("00000",
                    format!("{} {} does not exist, skipping", kind, sig)))); }
                return Err(SqlError::new("42883", format!("{} {} does not exist", kind, sig)));
            }
        };
        if found.next().is_some() { return Err(SqlError::new("42725", format!("{} name \"{}\" is not unique", kind, name))); }
        if trigger {
            let deps: Vec<_> = self.objects.triggers.values().filter(|(t,_)| t.function == name)
                .map(|(t,_)| (t.table.clone(), t.name.clone())).collect();
            for (table, trig) in deps {
                if !cascade {
                    return Err(SqlError::new("2BP01", format!("cannot drop function {}() because other objects depend on it", name))
                        .with_detail(format!("trigger {} on table {} depends on function {}()", trig, table, name)));
                }
                self.remove_triggers(&table, Some(&trig))?;
                result = result.with_notice("NOTICE", SqlError::new("00000", format!("drop cascades to trigger {} on table {}", trig, table)));
            }
        }
        self.batch.get_mut().as_mut().ok_or_else(no_transaction)?.catalog_delete(id)?;
        self.objects.functions.remove(&id);
        self.objects.programs.remove(&id);
        Ok(result)
    }

    pub(super) fn utility(&mut self, src: &str) -> Result<QueryResult, SqlError> {
        let utility = parse_utility(src)?;
        self.check_write(match &utility {
            Utility::Do(_) => "",
            Utility::Create(f) => if f.procedure { "CREATE PROCEDURE" } else { "CREATE FUNCTION" },
            Utility::Drop(proc_, ..) => if *proc_ { "DROP PROCEDURE" } else { "DROP FUNCTION" },
            Utility::Trigger(_) => "CREATE TRIGGER",
            Utility::DropTrigger(..) => "DROP TRIGGER",
            Utility::Enable(..) => "ALTER TABLE",
        })?;
        match utility {
            Utility::Create(f) => self.create_routine(f, src),
            Utility::Drop(proc_, missing, name, args, cascade) => self.drop_routine(proc_, missing, &name, args, cascade),
            Utility::Do(body) => {
                let program = plpgsql::parse(&body)?;
                let marker = 0u8;
                let saved = self.stack;
                self.stack = saved.enter(&marker)?;
                let result = plpgsql::execute(self, &program, Vec::new(), &Routine::default(), "inline_code_block");
                self.stack = saved;
                result?;
                Ok(QueryResult::command("DO".to_string()))
            }
            Utility::Trigger(t) => {
                let table = self.trigger_table(&t.table)?;
                for col in &t.columns {
                    if table.column_index(col).is_none() {
                        return Err(SqlError::new("42703", format!("column \"{}\" of relation \"{}\" does not exist", col, table.name)));
                    }
                }
                self.trigger_id(&t.function)?;
                let id = self.objects.triggers.iter().find(|(_, (other,_))| t.name == other.name && t.table == other.table)
                    .map(|(&id,_)| id);
                if id.is_some() && !t.replace {
                    return Err(SqlError::new("42710", format!("trigger \"{}\" for relation \"{}\" already exists", t.name, t.table)));
                }
                let id = self.save_object(id, ENABLED, src)?;
                self.objects.triggers.insert(id, (t, src.to_string()));
                Ok(QueryResult::command("CREATE TRIGGER".to_string()))
            }
            Utility::DropTrigger(missing, name, table) => {
                let result = QueryResult::command("DROP TRIGGER".to_string());
                if !self.objects.triggers.values().any(|(t,_)| t.name == name && t.table == table) {
                    let msg = format!("trigger \"{}\" for table \"{}\" does not exist", name, table);
                    if missing { return Ok(result.with_notice("NOTICE", SqlError::new("00000", format!("{}, skipping", msg)))); }
                    self.trigger_table(&table)?;
                    return Err(SqlError::new("42704", msg));
                }
                self.remove_triggers(&table, Some(&name))?;
                Ok(result)
            }
            Utility::Enable(table, name, enabled) => {
                self.trigger_table(&table)?;
                let all = matches!(name.as_str(), "all" | "user");
                let mut changed = Vec::new();
                for (&id,(t,source)) in &mut self.objects.triggers {
                    if t.table == table && (all || t.name == name) {
                        t.enabled = enabled;
                        changed.push((id,source.clone()));
                    }
                }
                if !all && changed.is_empty() {
                    return Err(SqlError::new("42704", format!("trigger \"{}\" for table \"{}\" does not exist", name, table)));
                }
                for (id,source) in changed { self.save_object(Some(id), if enabled { ENABLED } else { DISABLED }, &source)?; }
                Ok(QueryResult::command("ALTER TABLE".to_string()))
            }
        }
    }
}

/// Prefer exact matches, then preferred types, then text for unknown strings.
/// Keep ties ambiguous. OUT-only positions are present in CALL, absent in SELECT.
fn score(f: &Routine, args: &[Bound], procedure: bool) -> Option<((usize,usize,usize,bool),Vec<Type>)> {
    let params: Vec<_> = f.args.iter().filter(|a| procedure || a.mode != "out").collect();
    let variadic = params.last().map_or(false, |a| a.mode == "variadic");
    if !variadic && args.len() > params.len() || params.iter().skip(args.len()).any(|a| a.default.is_empty()) {
        return None;
    }
    let mut exact = 0usize;
    let mut preferred = 0usize;
    let mut strings = 0usize;
    let mut types = Vec::new();
    for (i,b) in args.iter().enumerate() {
        let t = params.get(i).or_else(|| params.last())?.ty;
        if b.ty == t { exact = exact.saturating_add(1); }
        else if b.ty != Type::Unknown && !bind::implicit_cast(b.ty, t) { return None; }
        else if b.ty == Type::Unknown {
            if t.is_text() { strings = strings.saturating_add(if t == Type::Text { 2 } else { 1 }); }
        } else if matches!(t, Type::Float8 | Type::Text) { preferred = preferred.saturating_add(1); }
        types.push(t);
    }
    Some(((exact,preferred,strings,!variadic),types))
}

impl Engine {
    pub(super) fn bind_user(&self, binder: &mut Binder, name: &str, args: Vec<Bound>, at: usize, procedure: bool)
        -> Result<Bound, SqlError> {
        let mut choices = Vec::new();
        for (&oid,f) in &self.objects.functions {
            if f.name != name || f.procedure != procedure { continue; }
            if let Some((rank,types)) = score(f,&args,procedure) { choices.push((rank,oid,types)); }
        }
        choices.sort_by(|x,y| x.0.cmp(&y.0));
        let (rank,oid,types) = choices.pop().ok_or_else(|| {
            let mut e = bind::not_exist_function(name,&args,at);
            if procedure { e.message = e.message.replacen("function", "procedure", 1); }
            e
        })?;
        if choices.last().map_or(false, |c| c.0 == rank) {
            let names: Vec<_> = args.iter().map(|b| b.ty.name()).collect();
            return Err(SqlError::at("42725", format!("function {}({}) is not unique", name, names.join(", ")), at));
        }
        let f = self.objects.functions.get(&oid).ok_or_else(invalid)?;
        let mut bound = Vec::new();
        for (arg,t) in args.into_iter().zip(types) { bound.push(binder.coerce_implicit(arg,t)?); }
        Ok(Bound::new(Kind::User(oid,bound), f.outputs.first().map_or(Type::Text, |o| o.1), at))
    }

    pub(super) fn local(&self, scope: Option<&Scope>, table: Option<&str>, name: &str, pos: usize)
        -> Result<Option<Bound>, SqlError> {
        if self.locals.is_empty() { return Ok(None); }
        let key = table.map_or_else(|| name.to_string(), |t| format!("{}.{}",t,name));
        let index = self.locals.iter().rposition(|s| *s == key);
        if let Some(i) = index {
            if table.is_none() {
                if let Some(s) = scope {
                    if s.find(None,name,pos)?.is_some() {
                        if self.sql_arguments { return Ok(None); }
                        return Err(SqlError::at("42702", format!("column reference \"{}\" is ambiguous", name), pos));
                    }
                }
            }
            return self.parameter(i.saturating_add(1),pos).map(Some);
        }
        Ok(None)
    }

    pub(super) fn local_element(&self, base: &sql::Expr, index: Bound, at: usize) -> Result<Bound, SqlError> {
        let unsupported = || SqlError::new("0A000", "array subscripts is not supported yet".to_string());
        let name = match &base.kind {
            ExprKind::Column { table: None, name } => name.as_str(),
            ExprKind::Param(n) => self.locals.get(n.checked_sub(1).ok_or_else(unsupported)?)
                .and_then(|s| s.strip_suffix("[1]")).ok_or_else(unsupported)?,
            _ => return Err(unsupported()),
        };
        let trigger = name == "tg_argv" && self.locals.iter().any(|s| s == "tg_nargs");
        let low = if trigger { 0 } else { 1 };
        let first = format!("{}[{}]",name,low);
        let start = match self.locals.iter().position(|s| *s == first) {
            Some(i) => i,
            None if trigger => return Ok(Bound::new(Kind::Const(Value::Null),Type::Text,at)),
            None => return Err(unsupported()),
        };
        let prefix = format!("{}[",name);
        let count = self.locals.iter().skip(start).take_while(|s| s.starts_with(&prefix)).count();
        let slot = start.saturating_add(1);
        let ty = self.parameter(slot,at)?.ty;
        Ok(Bound::new(Kind::Func(bind::Func::LocalElement(slot,count,low),vec![index]),ty,at))
    }

    fn procedure(&self, e: &sql::Expr) -> Result<Bound, SqlError> {
        if let ExprKind::Function { name, args, .. } = &e.kind {
            let mut binder = Binder::query(self,None,"CALL");
            let mut values = Vec::new();
            for a in args { values.push(binder.bind(a)?); }
            return self.bind_user(&mut binder,name,values,e.position,true);
        }
        Err(SqlError::new("42601", "expected procedure call".to_string()))
    }

    fn outputs(&self, b: &Bound) -> Result<&[(String,Type)], SqlError> {
        match b.kind {
            Kind::User(id,_) => self.objects.functions.get(&id).map(|f| f.outputs.as_slice()).ok_or_else(invalid),
            _ => Err(SqlError::new("0A000", "functions in FROM is not supported yet".to_string())),
        }
    }

    pub(super) fn function_columns(&self, b: &Bound, alias: &str) -> Result<Vec<join::Slot>,SqlError> {
        Ok(self.outputs(b)?.iter().map(|(n,ty)| join::Slot {
            name: if n.is_empty() { alias.to_string() } else { n.clone() },
            table: alias.to_string(), ty: *ty, typmod: -1, origin: None,
        }).collect())
    }

    pub(super) fn call_columns(&self, e: &sql::Expr) -> Result<Option<Vec<Column>>,SqlError> {
        let b = self.procedure(e)?;
        let outputs = self.outputs(&b)?;
        if outputs.is_empty() { return Ok(None); }
        Ok(Some(outputs.iter().map(|(name,ty)| Column {
            name: name.clone(), type_oid: ty.oid(), type_size: ty.size(), type_modifier: -1, table_oid: 0, column_number: 0,
        }).collect()))
    }

    pub(super) fn call(&mut self, e: &sql::Expr) -> Result<QueryResult, SqlError> {
        let b = self.procedure(e)?;
        let mut result = QueryResult::command("CALL".to_string());
        result.columns = self.call_columns(e)?;
        let rows = self.function_rows(&Execution::new(self), &b, &[], &[])?;
        if result.columns.is_some() {
            result.rows = rows.iter().map(|r| format_row(r, &self.settings)).collect();
            result.typed_rows = rows;
        }
        Ok(result)
    }

    pub(super) fn returns_set(&self, b: &Bound) -> bool {
        if let Kind::User(id,_) = b.kind {
            return self.objects.functions.get(&id).map_or(false, |f| f.set && f.outputs.len() == 1);
        }
        false
    }

    pub(super) fn scalar_function(&self, exec: &Execution, b: &Bound, row: &[Value], aggs: &[Value]) -> Result<Value, SqlError> {
        let rows = self.function_rows(exec,b,row,aggs)?;
        if self.outputs(b)?.is_empty() {
            return Ok(if rows.is_empty() { Value::Null } else { Value::Text(String::new()) });
        }
        Ok(rows.first().and_then(|r| r.first()).cloned().unwrap_or(Value::Null))
    }

    pub(super) fn function_rows(&self, exec: &Execution, b: &Bound, row: &[Value], aggs: &[Value]) -> Result<Vec<Row>, SqlError> {
        let (id, args) = match &b.kind { Kind::User(id,args) => (*id,args), _ => return Err(invalid()) };
        let f = self.objects.functions.get(&id).ok_or_else(invalid)?;
        if f.trigger { return Err(SqlError::new("0A000","trigger functions can only be called as triggers".to_string())); }
        let mut vals = Vec::new();
        for arg in args { vals.push(eval(exec,arg,row,aggs)?); }
        self.invoke(id, vals, Vec::new())
    }

    /// Relinquish the writer during the call, including on errors. The frame
    /// gets an independent parameter vector and shares the same undo chain.
    pub(super) fn invoke(&self, id: u32, values: Row, extra: Vec<Var>) -> Result<Vec<Row>, SqlError> {
        let marker = 0u8;
        let stack = self.stack.enter(&marker)?;
        self.check_cancel()?;
        let mut child = self.schema().0;
        child.settings = self.settings.clone();
        child.tx_start = self.tx_start;
        child.stmt_start = self.stmt_start;
        child.store = self.store.clone();
        child.replication = self.replication.clone();
        child.admin = self.admin;
        child.cancel = self.cancel.clone();
        child.stack = stack;
        child.runtime = self.runtime.clone();
        child.plans = self.plans.clone();
        let mut slot = self.batch.try_borrow_mut().map_err(|_| no_transaction())?;
        *child.batch.get_mut() = slot.take();
        let result = child.invoke_inner(id,values,extra);
        *slot = child.batch.get_mut().take();
        result
    }

    fn invoke_inner(&mut self, id: u32, values: Row, mut extra: Vec<Var>) -> Result<Vec<Row>, SqlError> {
        let f = self.objects.functions.get(&id).cloned().ok_or_else(invalid)?;
        let mut args = Vec::new();
        let mut vals = values.into_iter();
        for a in &f.args {
            if a.mode == "out" {
                if f.procedure { vals.next(); }
                continue;
            }
            let value = match vals.next() {
                Some(x) => x,
                None => {
                    let result = self.query(&format!("SELECT {}", a.default), &[], false)?;
                    let from = result.columns.first().map_or(Type::Unknown, |o| o.1);
                    types::cast_in(result.rows.first().and_then(|r| r.first()).unwrap_or(&Value::Null), from, a.ty,self.clock()?)?
                }
            };
            if f.strict && value.is_null() {
                return Ok(if f.set { Vec::new() } else { vec![vec![Value::Null; f.outputs.len()]] });
            }
            if a.mode == "variadic" {
                let mut all = vec![value];
                all.extend(vals.by_ref());
                for (i,v) in all.into_iter().enumerate() {
                    args.push(Var::new(&format!("{}[{}]", a.name, i.saturating_add(1)), a.ty, v));
                }
            } else { args.push(Var::new(&a.name, a.ty, value)); }
        }
        if f.language == "sql" {
            self.sql_arguments = true;
            let mut last = Rows::default();
            for stmt in sql::parse(&f.body)? {
                self.parameters(&args);
                last = self.spi_statement(&stmt)?;
            }
            if f.outputs.is_empty() { return Ok(Vec::new()); }
            if !f.set { last.rows.truncate(1); }
            for row in &mut last.rows {
                if row.len() != f.outputs.len() { return Err(SqlError::new("42P13","return type mismatch in function declared result".to_string())); }
                for ((v,(_,from)),(_,to)) in row.iter_mut().zip(&last.columns).zip(&f.outputs) {
                    *v = types::cast_in(v,*from,*to,self.clock()?)?;
                }
            }
            return Ok(last.rows);
        }
        for (n,t) in &f.outputs {
            if !n.is_empty() && !args.iter().any(|a| a.name == *n) { args.push(Var::new(n,*t,Value::Null)); }
        }
        args.append(&mut extra);
        let program = self.objects.programs.get(&id).cloned().ok_or_else(invalid)?;
        plpgsql::execute(self,&program,args,&f,&signature(&f.name,&inputs(&f.args)))
    }
}

/// A session retains plans across batches. Invalidate on any catalog change,
/// including rollback. Variable names and OIDs distinguish RECORD shapes.
#[derive(Clone, Default)]
pub struct Plans(Arc<Mutex<BTreeMap<(usize,String,Vec<(String,u32)>),Arc<Prepared>>>>);

enum Prepared {
    Select(query::Plan),
    Insert(Insert, InsertPlan),
    Update(Update, Option<Bound>, Vec<(usize,Bound)>),
    Delete(Delete, Option<Bound>),
    Command(Statement),
}

#[derive(Clone, Default)]
pub(super) struct Runtime {
    generation: Arc<AtomicUsize>,
    changed: Arc<std::sync::atomic::AtomicBool>,
    notices: Arc<Mutex<Vec<Notice>>>,
}

impl Runtime {
    pub fn changed(&self) -> bool { self.changed.swap(false, Order::Relaxed) }
    pub fn take_notices(&self) -> Vec<Notice> {
        std::mem::take(&mut *self.notices.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

impl Engine {
    pub fn set_plans(&mut self, plans: Plans) { self.plans = plans; }

    pub(super) fn invalidate(&mut self) {
        self.runtime.generation.fetch_add(1,Order::Relaxed);
        if self.stack.base.is_some() { self.runtime.changed.store(true, Order::Relaxed); }
        self.plans.0.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }

    fn parameters(&mut self, vars: &[Var]) -> Vec<(String,u32)> {
        let mut shape = Vec::new();
        let mut values = Vec::new();
        for v in vars {
            if let Some(fields) = &v.fields {
                for f in fields {
                    shape.push((format!("{}.{}", v.name, f.name), f.ty.oid()));
                    values.push(f.value.clone());
                }
            } else {
                shape.push((v.name.clone(),v.ty.oid()));
                values.push(v.value.clone());
            }
        }
        self.locals = shape.iter().map(|(n,_)| n.clone()).collect();
        self.params = Some(params::Parameters::new(shape.iter().map(|(_,t)| *t).collect(),values));
        shape
    }

    fn spi_select(&self, plan: &query::Plan) -> Result<Rows, SqlError> {
        let columns = plan.targets.iter().map(|t| (t.name.clone(),t.bound.ty)).collect();
        let rows = plan.execute(&Execution::new(self), &[])?;
        Ok(Rows { columns, count: rows.len(), rows })
    }

    fn spi_statement(&mut self, stmt: &Statement) -> Result<Rows, SqlError> {
        match stmt {
            Statement::Select(s) => return self.spi_select(&self.plan(s,None,None)?),
            Statement::Savepoint(_) | Statement::RollbackTo(_) | Statement::Release(_) |
            Statement::Commit | Statement::Rollback | Statement::Begin | Statement::BeginReadOnly | Statement::BeginReadWrite =>
                return Err(SqlError::new("0A000", "transaction control in procedures is not supported".to_string())),
            _ => {}
        }
        let result = self.run(stmt)?;
        self.spi_result(result)
    }

    fn spi_result(&mut self, result: QueryResult) -> Result<Rows, SqlError> {
        let mut r = Rows::default();
        for c in result.columns.unwrap_or_default() { r.columns.push((c.name,parameter_type(c.type_oid)?)); }
        r.rows = result.typed_rows;
        // Utility commands such as SHOW only populate text rows.
        if r.rows.is_empty() {
            for row in result.rows {
                let mut values = Vec::new();
                for (s,(_,ty)) in row.iter().zip(&r.columns) {
                    values.push(match s { Some(text) => types::parse_in(*ty,text,self.clock()?)?, None => Value::Null });
                }
                r.rows.push(values);
            }
        }
        r.count = result.tag.split_whitespace().last().and_then(|s| s.parse().ok()).unwrap_or(r.rows.len());
        for n in result.notices { self.notice(n.severity, n.error); }
        Ok(r)
    }

    fn spi_query(&mut self, text: &str, vars: &[Var], dynamic: bool) -> Result<Rows, SqlError> {
        let shape = self.parameters(vars);
        let key = (self.runtime.generation.load(Order::Relaxed),text.to_string(),shape);
        let cached = if dynamic { None } else {
            self.plans.0.lock().unwrap_or_else(|e| e.into_inner()).get(&key).cloned()
        };
        let plan = if let Some(p) = cached { p } else {
            let mut last = Rows::default();
            let mut statements = sql::parse(text)?.into_iter().peekable();
            while let Some(stmt) = statements.next() {
                if statements.peek().is_some() || dynamic {
                    last = self.spi_statement(&stmt)?;
                    continue;
                }
                let p = Arc::new(match stmt {
                    Statement::Select(s) => Prepared::Select(self.plan(&s,None,None)?),
                    Statement::Insert(s) => {
                        let plan = self.bind_insert(&s)?;
                        Prepared::Insert(s,plan)
                    }
                    Statement::Update(s) => {
                        let (filter,values) = self.bind_update(&s)?;
                        Prepared::Update(s,filter,values)
                    }
                    Statement::Delete(s) => {
                        let filter = self.bind_delete(&s)?;
                        Prepared::Delete(s,filter)
                    }
                    other => Prepared::Command(other),
                });
                let mut plans = self.plans.0.lock().unwrap_or_else(|e| e.into_inner());
                if plans.len() >= 512 { plans.clear(); }
                plans.insert(key, p.clone());
                drop(plans);
                return self.prepared(&p);
            }
            return Ok(last);
        };
        self.prepared(&plan)
    }

    fn prepared(&mut self, p: &Prepared) -> Result<Rows, SqlError> {
        self.check_write(match p {
            Prepared::Insert(..) => "INSERT",
            Prepared::Update(..) => "UPDATE",
            Prepared::Delete(..) => "DELETE",
            _ => "",
        })?;
        let result = match p {
            Prepared::Select(plan) => return self.spi_select(plan),
            Prepared::Command(stmt) => return self.spi_statement(stmt),
            Prepared::Insert(s,plan) => self.insert_bound(s,plan)?,
            Prepared::Update(s,filter,values) => self.update_bound(s,filter,values)?,
            Prepared::Delete(s,filter) => self.delete_bound(s,filter)?,
        };
        self.spi_result(result)
    }
}

impl Spi for Engine {
    type Mark = (store::Mark, Settings);
    fn query(&mut self, text: &str, vars: &[Var], dynamic: bool) -> Result<Rows, SqlError> {
        let saved = self.params.take();
        let names = std::mem::take(&mut self.locals);
        let result = self.spi_query(text,vars,dynamic);
        self.params = saved;
        self.locals = names;
        result
    }

    fn declare(&self, name: &str, spec: &str) -> Result<Var, SqlError> {
        let s = spec.to_ascii_lowercase();
        if s == "record" { return Ok(Var::record(name,Vec::new())); }
        if let Some(t) = s.strip_suffix("%rowtype") {
            return Ok(Var::record(name, self.trigger_table(t)?.columns.iter()
                .map(|c| Var::new(&c.name,c.ty,Value::Null).modified(c.max_length)).collect()));
        }
        let (ty, modifier) = if let Some(path) = s.strip_suffix("%type") {
            let (table,col) = path.rsplit_once('.').ok_or_else(|| SqlError::new("42703", "missing column name".to_string()))?;
            let c = self.trigger_table(table)?.columns.iter().find(|c| c.name == col)
                .ok_or_else(|| SqlError::new("42703", format!("column \"{}\" does not exist",col)))?;
            (c.ty,c.max_length)
        } else {
            resolve_type(&sql::parse_type(spec)?)?
        };
        Ok(Var::new(name,ty,Value::Null).modified(modifier))
    }

    fn coerce(&self, value: &Value, from: Type, to: Type, modifier: Option<usize>) -> Result<Value, SqlError> {
        let clock = self.clock()?;
        let mut v = match types::cast_in(value,from,to,clock) {
            // PL falls back to the source output and target input functions.
            Err(e) if e.code == "42846" => match self.settings.format(value) {
                Some(s) => types::parse_in(to,&s,clock)?,
                None => Value::Null,
            },
            other => other?,
        };
        apply_modifier(&mut v,modifier)?;
        Ok(v)
    }

    fn format(&self, value: &Value) -> Option<String> { self.settings.format(value) }

    fn mark(&self) -> Result<Self::Mark, SqlError> { Ok((self.tx()?.mark(),self.settings.clone())) }
    fn rollback(&mut self, mark: Self::Mark) -> Result<(), SqlError> {
        self.batch.get_mut().as_mut().ok_or_else(no_transaction)?.rollback_to(mark.0)?;
        self.settings = mark.1;
        self.reload_transaction()
    }
    fn check(&self) -> Result<(), SqlError> { self.check_cancel() }
    fn notice(&mut self, severity: &'static str, error: SqlError) {
        self.runtime.notices.lock().unwrap_or_else(|e| e.into_inner()).push(Notice { severity,error });
    }
}
