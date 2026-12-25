//! Parse analysis shares a parameter type vector between all binders in a
//! statement (including subqueries). Execute supplies values separately.
use super::*;
use std::sync::{Arc, Mutex};
use std::sync::atomic::AtomicBool;

pub(super) struct Parameters {
    oids: Mutex<Vec<u32>>,
    values: Vec<Value>,
}

#[derive(Clone)]
pub struct Description {
    pub parameters: Vec<u32>,
    pub columns: Option<Vec<Column>>,
}

/// The two extra wire types use wider engine values until the corresponding
/// column types land. Their wire widths must survive a direct projection.
pub(super) fn wire_alias(name: &str) -> Option<u32> {
    match name {
        "oid" => Some(26),
        "name" => Some(19),
        _ => None,
    }
}

fn parameter_oid(t: &sql::TypeName) -> Result<u32, SqlError> {
    if let Some(oid) = wire_alias(&t.name) { return Ok(oid); }
    Ok(resolve_type(t)?.0.oid())
}

pub fn parameter_type(oid: u32) -> Result<Type, SqlError> {
    Ok(match oid {
        0 | 705 => Type::Unknown,
        16 => Type::Bool,
        // The vectors are read from their text.
        22 | 30 => Type::Text,
        oid if crate::builtin_domains::is_wire(oid) => match crate::builtin_domains::of_wire(oid) {
            Some((id,array)) => crate::builtin_domains::base(id,array),
            None => Type::Int8,
        },
        20 => Type::Int8,
        23 => Type::Int4,
        25 => Type::Text,
        701 => Type::Float8,
        1042 => Type::Bpchar,
        1043 => Type::Varchar,
        _ => Type::extended(oid).ok_or_else(|| SqlError::new("42704", format!("type with OID {} does not exist", oid)))?,
    })
}

pub(super) fn missing(n: usize, pos: usize) -> SqlError {
    SqlError::at("42P02", format!("there is no parameter ${}", n), pos)
}

pub(super) fn check_cancel(flag: Option<&AtomicBool>) -> Result<(), SqlError> {
    if flag.map_or(false, |f| f.load(std::sync::atomic::Ordering::Relaxed)) {
        return Err(SqlError::new("57014", String::from("canceling statement due to user request")));
    }
    Ok(())
}

impl Parameters {
    pub(super) fn new(oids: Vec<u32>, values: Vec<Value>) -> Parameters {
        Parameters { oids: Mutex::new(oids), values }
    }

    /// The type of `$i+1`.
    pub(super) fn oid(&self, i: usize) -> Option<u32> {
        self.oids.lock().unwrap_or_else(|e| e.into_inner()).get(i).copied()
    }
}

/// Only relation definitions are needed for Parse. A client can prepare
/// synchronously while another connection has an open write transaction.
pub struct Schema(pub(super) Engine);

impl Schema {
    /// Check the configuration that a login's settings name, against this database.
    pub fn login_configuration(&self, settings: &mut Settings) -> Result<(), SqlError> {
        self.0.login_configuration(settings)
    }

    /// A connection owns all mutable execution state. Only committed
    /// definitions and the handles to shared services cross this boundary.
    pub fn session(&self, store: Store, node: Arc<repl::Node>) -> Engine {
        let mut db = self.0.schema().0;
        db.counters.set_database(store.space());
        db.store = Some(store);
        db.replication = Some(node);
        db.session_stack();
        db
    }

    /// Resolve zone-sensitive literals under the caller's settings even
    /// when Parse uses a catalog snapshot shared across connections.
    pub fn describe_in(&mut self, stmt: &Statement, declared: &[u32], settings: &Settings) -> Result<Description,SqlError> {
        self.0.settings = settings.clone();
        self.0.refresh_identity()?;
        self.describe(stmt,declared)
    }

    pub fn describe(&mut self, stmt: &Statement, declared: &[u32]) -> Result<Description, SqlError> {
        self.0.describe(stmt, declared)
    }
}

impl Engine {
    /// Publish at DDL commit. No row or index contents enter this snapshot.
    pub fn schema(&self) -> Schema {
        Schema(Engine { temporary: Temporary::default(),returned: RefCell::default(),engine_checks: RefCell::default(),edits: 0,reading: Default::default(),view_depth: std::cell::Cell::new(0),tallies: Default::default(),view_role: std::cell::Cell::new(None),cleared: std::cell::Cell::new(false),path: RefCell::default(),
            defining_view: std::cell::Cell::new(false),failed_build: None,bindings: RefCell::new(None),literals:RefCell::new(None),reach: RefCell::default(),subplans: std::cell::Cell::new(0),
            settings: Settings::new(""), tx_start: 0, stmt_start: 0,
            patterns: Mutex::new(regex::Cache::new(32)), zone_memo: Mutex::new(None),
            spaces: self.spaces.clone(), virtuals: self.virtuals.clone(), started: self.started,
            tables: self.tables.clone(), objects: self.objects.clone(), store: None, replication: None, reserved:self.reserved.clone(), admin: false, changed_catalog:false, counters: self.counters.share(), batch: RefCell::new(None), changes:RefCell::new(changes::Changes::default()),images:RefCell::default(),journal:Default::default(),transitions:Default::default(),event: None,timing:constraints::Timing::default(),savepoints: Vec::new(), explicit: false, implicit_block: false,
            runtime: functions_user::Runtime::default(), stack: functions_user::CallStack::default(), locals: Vec::new(), sql_arguments: false, plans: Plans::default(),
            stale: false, dirty: false, params: None, cancel: None, memory: Default::default(),
        })
    }

    pub fn set_cancel(&mut self, flag: Option<Arc<AtomicBool>>) { self.cancel = flag; }

    pub fn check_cancel(&self) -> Result<(), SqlError> {
        if self.settings.expired()? {
            if let Some(flag) = &self.cancel { flag.store(true, std::sync::atomic::Ordering::Relaxed); }
            return Err(SqlError::new("57014", "canceling statement due to statement timeout".to_string()));
        }
        check_cancel(self.cancel.as_deref())
    }

    pub(super) fn result_type(&self, b: &Bound) -> (u32, i16) {
        if let Some(t) = self.objects.types.get(&b.ty.oid()) {
            if matches!(t.kind,named::Data::Enum(_)) { return (b.ty.oid(),4); }
        }
        if matches!(&b.kind, Kind::Call(name,_) if matches!(name.as_str(),"setseed"|"pg_sleep"|"pg_stat_reset"|"pg_stat_clear_snapshot"|"pg_stat_force_next_flush"|"pg_stat_reset_single_table_counters"|"pg_stat_reset_shared"|"brin_desummarize_range")) { return (2278,4); }
        if matches!(&b.kind, Kind::Call(name,_) if crate::signals::void(name) || name == "lo_put") { return (2278,4); }
        if let Kind::User(oid, _) = b.kind {
            if self.objects.functions.get(&oid).map_or(false, |f| f.outputs.is_empty()) { return (2278, 4); }
        }
        if let Some(oid) = b.wire() {
            return (oid,if crate::builtin_domains::is_wire(oid) { crate::builtin_domains::size(oid) } else { -1 });
        }
        if let Kind::Param(n) = b.kind {
            if let Some(p) = &self.params {
                let oids = p.oids.lock().unwrap_or_else(|e| e.into_inner());
                match oids.get(n.saturating_sub(1)).copied() {
                    Some(oid) if crate::builtin_domains::is_wire(oid) => return (oid,crate::builtin_domains::size(oid)),
                    _ => {}
                }
            }
        }
        (b.ty.oid(), b.ty.size())
    }

    pub(super) fn parameter(&self, n: usize, pos: usize) -> Result<Bound, SqlError> {
        let p = self.params.as_ref().ok_or_else(|| missing(n,pos))?;
        let i = n.checked_sub(1).filter(|_| n <= 65535).ok_or_else(|| missing(n,pos))?;
        let mut oids = p.oids.lock().unwrap_or_else(|e| e.into_inner());
        if n > oids.len() { oids.resize(n, 0); }
        let oid = *oids.get(i).ok_or_else(|| missing(n,pos))?;
        let ty = match self.user_parameter(oid) { Some((ty,_)) => ty, None => parameter_type(oid)? };
        Ok(Bound::new(Kind::Param(n),ty,pos))
    }

    pub(super) fn infer(&self, n: usize, oid: u32, pos: usize) -> Result<(), SqlError> {
        let p = self.params.as_ref().ok_or_else(|| missing(n,pos))?;
        let mut oids = p.oids.lock().unwrap_or_else(|e| e.into_inner());
        let slot = oids.get_mut(n.saturating_sub(1)).ok_or_else(|| missing(n,pos))?;
        if *slot != 0 && *slot != 705 && *slot != oid {
            return Err(SqlError::at("42P08", format!("inconsistent types deduced for parameter ${}", n), pos));
        }
        *slot = oid;
        Ok(())
    }

    /// Give parameters of unknown type in a call of a built-in function the
    /// types that it declares there. Of several, `text` goes first, as for
    /// PostgreSQL; others stay unknown.
    pub(super) fn type_arguments(&self, name: &str, args: &mut [Bound]) -> Result<(), SqlError> {
        let open = |b: &Bound| if b.ty == Type::Unknown { match b.kind { Kind::Param(n) => Some(n), _ => None } } else { None };
        if !args.iter().any(|b| open(b).is_some()) { return Ok(()); }
        let Some(forms) = syscat::signatures::FUNCTIONS.lines().find_map(|l| l.strip_prefix(name)?.strip_prefix(' ')) else { return Ok(()); };
        let forms: Vec<Vec<u32>> = forms.split(' ').filter_map(|f| f.split(':').next())
            .map(|f| f.split(',').filter_map(|t| t.parse().ok()).collect::<Vec<u32>>()).filter(|f| f.len() == args.len()).collect();
        for (i,b) in args.iter_mut().enumerate() {
            let Some(n) = open(b) else { continue; };
            let types: BTreeSet<u32> = forms.iter().filter_map(|f| f.get(i).copied()).collect();
            let only = if types.len() == 1 { types.first().copied() } else { None };
            let Some(oid) = types.get(&25).copied().or(only) else { continue; };
            let Ok(ty) = parameter_type(oid) else { continue; };
            self.infer(n,oid,b.pos)?;
            b.ty = ty;
        }
        Ok(())
    }

    /// Whether parameter `n` has no value: EXPLAIN (GENERIC_PLAN) plans without.
    pub(super) fn valueless(&self, n: usize) -> bool {
        self.params.as_ref().map_or(false, |p| p.values.get(n.saturating_sub(1)).is_none())
    }

    /// The type that the client or the context has given `$n`, or 0.
    pub(super) fn declared_oid(&self, n: usize) -> u32 {
        self.params.as_ref().and_then(|p| p.oids.lock().unwrap_or_else(|e| e.into_inner()).get(n.saturating_sub(1)).copied()).unwrap_or(0)
    }

    pub(super) fn parameter_value(&self, n: usize, pos: usize) -> Result<Value, SqlError> {
        let p = self.params.as_ref().ok_or_else(|| missing(n,pos))?;
        let i = n.saturating_sub(1);
        let value = p.values.get(i).ok_or_else(|| missing(n,pos))?;
        let oid = p.oids.lock().unwrap_or_else(|e| e.into_inner()).get(i).copied().unwrap_or(0);
        self.client_value(oid,value)
    }

    /// A value of the type `oid` as the engine keeps it. One from a client is
    /// still text or bytes; one that a routine passed down has its type
    /// already.
    pub fn client_value(&self, oid: u32, value: &Value) -> Result<Value, SqlError> {
        let Some((ty,domain)) = self.user_parameter(oid) else {
            return match (crate::builtin_domains::of_wire(oid),value) {
                (Some((id,array)),Value::Text(_)) => self.builtin_value(id,array,value),
                _ => Ok(value.clone()),
            };
        };
        let value = match value {
            Value::Bytea(bytes) if matches!(self.objects.types.get(&oid).map(|t| &t.kind),Some(named::Data::Composite(_))) =>
                self.named_value(ty,&types::record(oid,bytes)?)?,
            Value::Bytea(bytes) if matches!(ty,Type::Named(_)) && self.range_family(ty).is_some() => self.range_receive(ty,bytes)?,
            Value::Bytea(bytes) if matches!(ty,Type::Named(_)) => {
                let s = std::str::from_utf8(bytes).map_err(|_| SqlError::new("22021","invalid enum encoding".to_string()))?;
                self.named_value(ty,&Value::Text(s.to_string()))?
            }
            Value::Text(_) if matches!(ty.element().unwrap_or(ty),Type::Named(_)) => self.named_value(ty,value)?,
            Value::Text(s) if ty != Type::Text => types::parse_in(ty,s,self.clock()?)?,
            // A client's binary value of a domain is one of its base type.
            Value::Bytea(bytes) if domain != 0 && ty != Type::Bytea => types::receive(ty,bytes)?,
            _ => value.clone(),
        };
        self.check_typed(domain,ty,&value)?;
        Ok(value)
    }

    /// The value type and domain of a parameter of a user type: `None` for a
    /// built-in one.
    pub(super) fn user_parameter(&self, oid: u32) -> Option<(Type,u32)> {
        if oid == 2249 { return Some((Type::Named(oid),0)); }
        if oid < 16384 { return None; }
        let of = |id: u32| match self.objects.types.get(&id).map(|t| &t.kind) {
            Some(named::Data::Domain(d)) => Some((d.ty,id)),
            Some(_) => Some((Type::Named(id),0)),
            None => None,
        };
        if let Some(found) = of(oid) { return Some(found); }
        if self.row_columns(oid).is_some() { return Some((Type::Named(oid),0)); }
        let element = oid.checked_sub(1)?;
        if let Some((ty,domain)) = of(element) { return Some((ty.array(),domain)); }
        self.row_columns(element).map(|_| (Type::Array(element),0))
    }

    /// The OID by which a `PREPARE` declares a parameter of the type `t`.
    pub fn prepare_oid(&self, t: &sql::TypeName) -> Result<u32, SqlError> {
        if let Ok(oid) = parameter_oid(t) { return Ok(oid); }
        let (ty,_,domain) = match self.resolve_column(t) {
            Ok(found) => found,
            Err(e) => (Type::Named(self.relation_type(&t.name).ok_or(e)?),None,0),
        };
        let ty = if t.dimensions > 0 { ty.array() } else { ty };
        Ok(if domain == 0 { ty.oid() } else { crate::builtin_domains::wire_oid_or_next(domain,t.dimensions > 0 || ty.element().is_some() && crate::builtin_domains::is(domain)) })
    }

    /// Bind without evaluating even a constant or opening a scan.
    pub fn describe(&mut self, statement: &Statement, declared: &[u32]) -> Result<Description, SqlError> {
        for &oid in declared { if self.user_parameter(oid).is_none() { parameter_type(oid)?; } }
        self.params = Some(Parameters::new(declared.to_vec(), Vec::new()));
        let columns = self.analyze(statement);
        let params = self.params.take().ok_or_else(|| missing(0,0))?;
        let columns = columns?;
        let parameters = params.oids.lock().unwrap_or_else(|e| e.into_inner()).clone();
        for (i, &oid) in parameters.iter().enumerate() {
            if oid == 0 || oid == 705 {
                return Err(SqlError::new("42P18", format!("could not determine data type of parameter ${}", i.saturating_add(1))));
            }
        }
        Ok(Description { parameters, columns })
    }

    pub(super) fn analyze(&self, statement: &Statement) -> Result<Option<Vec<Column>>, SqlError> {
        match statement {
            Statement::Setting { command, name, .. } if command == "show" =>
                return Ok(self.settings.clone().run(command,name,None)?.columns),
            Statement::With(ctes,body) => return self.describe_changes(ctes,body),
            Statement::Call(expr) => return self.call_columns(expr),
            // Plan the query so Parse infers its parameters.
            Statement::DeclareCursor(d) => { self.analyze(&d.query)?; return Ok(None); }
            Statement::Fetch { name, is_move: false, .. } => return Ok(self.temporary.cursors.columns(name)),
            Statement::Select(s) => return Ok(Some(self.result_columns(&self.plan(s, None, None)?))),
            Statement::Explain(e) => {
                self.analyze(&e.statement)?;
                return Ok(Some(explained::columns(e.format)));
            }
            Statement::Insert(s) => {
                if let Some(rel) = self.ruled(&s.table,crate::rules::INSERT)? {
                    if let Some(shown) = self.describe_ruled(crate::rules::Original::Insert(s),rel)? { return Ok(shown); }
                }
                self.bind_insert(s)?;
                self.bind_conflict(s)?;
                return Ok(self.returning(&conflict::target(s), &[], &s.returning)?.map(|p| self.result_columns(&p)));
            }
            Statement::Merge(s) => return self.merge_columns(s),
            Statement::Delete(s) => {
                if let Some(rel) = self.ruled(&s.table.name,crate::rules::DELETE)? {
                    if let Some(shown) = self.describe_ruled(crate::rules::Original::Delete(s),rel)? { return Ok(shown); }
                }
                if current_of::named(&s.filter).is_some() { self.bind_delete(&sql::Delete { filter:None,..s.clone() })?; }
                else { self.bind_delete(s)?; }
                return Ok(self.returning(&s.table, &s.from, &s.returning)?.map(|p| self.result_columns(&p)));
            }
            Statement::Update(s) if crate::sets_convalidated(s) => {
                self.bind_convalidated(self.lookup(&s.table.name)?,s)?;
                return Ok(None);
            }
            Statement::Update(s) => {
                if let Some(rel) = self.ruled(&s.table.name,crate::rules::UPDATE)? {
                    if let Some(shown) = self.describe_ruled(crate::rules::Original::Update(s),rel)? { return Ok(shown); }
                }
                if current_of::named(&s.filter).is_some() { self.bind_update(&sql::Update { filter:None,..s.clone() })?; }
                else { self.bind_update(s)?; }
                return Ok(self.returning(&s.table, &s.from, &s.returning)?.map(|p| self.result_columns(&p)));
            }
            _ => {}
        }
        Ok(None)
    }

    pub fn execute_params(&mut self, s: &Statement, oids: &[u32], values: Vec<Value>) -> Result<QueryResult, SqlError> {
        self.params = Some(Parameters::new(oids.to_vec(), values));
        let result = self.execute(s);
        self.params = None;
        result
    }

    /// SQL EXECUTE permits expressions and uses assignment coercion.
    pub fn arguments(&self, args: &[sql::Expr], oids: &[u32]) -> Result<Vec<Value>, SqlError> {
        let mut binder = Binder::query(self, None, "EXECUTE");
        let mut values = Vec::new();
        for (i, (expr, &oid)) in args.iter().zip(oids).enumerate() {
            let b = binder.bind(expr)?;
            let (ty,domain) = match self.user_parameter(oid) { Some(found) => found, None => (parameter_type(oid)?,0) };
            let from = b.ty;
            let cast = match crate::builtin_domains::of_wire(oid) {
                Some((id,array)) => binder.builtin_coerce(b,id,array,false)?,
                None => binder.try_coerce(b, ty, None, Coercion::Assignment, expr.position)?,
            };
            let cast = cast
                .ok_or_else(|| SqlError::at("42804", format!("parameter ${} of type {} cannot be coerced to the expected type {}",
                    i.saturating_add(1), from.name(), ty.name()), expr.position))?;
            let value = eval(&Execution::new(self), &cast, &[], &[])?;
            self.check_typed(domain, ty, &value)?;
            values.push(value);
        }
        Ok(values)
    }
}
