//! Durable routines and the SQL execution interface for procedural code.
//! Metadata records are versioned independently of table definitions.
use super::*;
use objects::command_name;
use plpgsql::{parse_utility, Routine, Rows, Spi, Trigger, Utility, Var};
pub(super) use signature::inputs;
use signature::quoted_type;
use routine_alter::Found;
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicUsize, Ordering as Order};

const ROUTINE: u8 = 0xf1;
const ENABLED: u8 = 0xf2;
const DISABLED: u8 = 0xf3;

/// Thread reservation includes headroom for the outer query, one full
/// parser/evaluator descent between checks and reporting an error. The
/// budget keeps PostgreSQL's 900-deep PL/pgSQL and SQL recursion working as
/// executor frames grow (statistics counters, access-method probes); only
/// touched pages of the reservation are committed.
pub const SESSION_STACK: usize = 64 * 1024 * 1024;

#[derive(Clone, Copy)]
pub(super) struct CallStack {
    /// Where the outermost routine was entered.
    base: Option<usize>,
    /// Where the session's thread began to use the engine.
    floor: Option<usize>,
    budget: usize,
}

impl Default for CallStack {
    fn default() -> Self {
        Self { base: None, floor: None, budget: 1024 * 1024 }
    }
}

impl CallStack {
    /// Inside a routine or DO block.
    pub(super) fn nested(&self) -> bool { self.base.is_some() }

    /// Compare addresses only. The caller owns a local for the duration
    /// of the invocation. No pointer is stored or dereferenced.
    pub(super) fn enter(self, marker: &u8) -> Result<Self,SqlError> {
        let here = std::ptr::from_ref(marker).addr();
        let base = self.base.unwrap_or(here);
        self.within(self.floor.unwrap_or(base), here)?;
        Ok(Self { base: Some(base), ..self })
    }

    /// Fail before the thread's stack ends. Queries, views and expressions
    /// recurse natively, and an overflow would end every session. Without a
    /// floor, as in an embedded engine, nothing is known about the thread.
    pub(super) fn check(&self) -> Result<(),SqlError> {
        let marker = 0u8;
        match self.floor {
            Some(floor) => self.within(floor, std::ptr::from_ref(&marker).addr()),
            None => Ok(()),
        }
    }

    fn within(&self, from: usize, here: usize) -> Result<(),SqlError> {
        if from.abs_diff(here) >= self.budget {
            let mut e = SqlError::new("54001","stack depth limit exceeded".to_string());
            e.hint = Some(format!("Increase the configuration parameter \"max_stack_depth\" (currently {}kB), after ensuring the platform's stack depth limit is adequate.",self.budget / 1024));
            return Err(e);
        }
        Ok(())
    }
}

impl Engine {
    /// Only sessions running on an explicitly sized thread opt in.
    pub fn session_stack(&mut self) { self.stack.budget = SESSION_STACK - 16 * 1024 * 1024; }

    /// Measure the stack from here on. Only the thread that runs the
    /// session may call this, near the start of its stack.
    pub fn ground(&mut self) {
        let marker = 0u8;
        self.stack.floor = Some(std::ptr::from_ref(&marker).addr());
    }
}

#[derive(Clone, Default)]
pub(super) struct Catalog {
    pub sequences: BTreeMap<String, sequence::Sequence>,
    pub types: BTreeMap<u32,named::Named>,
    pub security: roles::Security,
    pub functions: BTreeMap<u32, Arc<Routine>>,
    programs: BTreeMap<u32, Arc<plpgsql::Program>>,
    legacy: Vec<u32>,
    pub triggers: BTreeMap<u32, (Trigger, String)>,
    pub statistics: statistics::Statistics,
    /// The comment records, by class, object and sub-object.
    pub comments: comments::Comments,
    pub(super) aggregates: BTreeMap<u32, Arc<aggregates::Aggregate>>,
    pub(super) operators: BTreeMap<u32, Arc<operators::Operator>>,
    pub(super) casts: BTreeMap<u32, Arc<casts::Cast>>,
    pub(super) access_methods: access_methods::AccessMethods,
    pub(super) collations: BTreeMap<u32, collations::Collation>,
    pub(super) configurations: BTreeMap<u32, search_configs::TsConfig>,
    /// Each typed table's record and type.
    pub(super) typed: BTreeMap<u32, (u32, u32)>,
    pub(super) events: event_triggers::EventTriggers,
    pub(super) rules: crate::rules::Rules,
    pub(super) extended: statistics_objects::StatisticsObjects,
}

pub(super) fn invalid() -> SqlError { SqlError::new("XX001", "invalid routine catalog entry".to_string()) }

/// What `RETURNS event_trigger` asks of a function. `body_at` is where its
/// body is in the statement, to point at what is wrong.
fn check_event_function(f: &Routine, body_at: Option<usize>) -> Result<(), SqlError> {
    use sql::lexer::TokenKind;
    let definition = |message: &str| Err(SqlError::new("42P13", message.to_string()));
    if f.language == "sql" { return definition("SQL functions cannot return type event_trigger"); }
    if !inputs(&f.args).is_empty() { return definition("event trigger functions cannot have declared arguments"); }
    // It returns nothing, so no `RETURN` in it may name a value.
    let tokens = sql::lexer::tokenize(&f.body).unwrap_or_default();
    let mut rest = tokens.iter();
    while let Some(token) = rest.next() {
        if !matches!(&token.kind, TokenKind::Word { text, quoted: false } if text == "return") { continue; }
        let Some(value) = rest.clone().next() else { continue; };
        if matches!(&value.kind, TokenKind::Semicolon | TokenKind::Eof)
            || matches!(&value.kind, TokenKind::Word { text, .. } if matches!(text.as_str(), "next" | "query")) { continue; }
        let mut error = SqlError::new("42804", "RETURN cannot have a parameter in function returning void".to_string());
        error.position = body_at.and_then(|at| at.checked_add(value.start));
        return Err(error);
    }
    Ok(())
}

fn read_bindings<'a>(parts:&mut impl Iterator<Item=&'a u32>) -> Result<Vec<u32>,SqlError> {
    let count=*parts.next().ok_or_else(invalid)?;
    let mut ids=Vec::new();
    for _ in 0..count { ids.push(*parts.next().ok_or_else(invalid)?); }
    if ids.first()!=Some(&0) { return Err(invalid()); }
    Ok(ids)
}

fn append_bindings(all:&mut Vec<u32>,ids:&[u32]) -> Result<(),SqlError> {
    if all.is_empty() { all.push(0); }
    all.push(u32::try_from(ids.len()).map_err(|_|invalid())?);
    all.extend_from_slice(ids);
    Ok(())
}

impl Catalog {
    pub fn load(&mut self, oid: u32, bytes: &[u8]) -> Result<bool, SqlError> {
        if self.security.load(oid,bytes)? { return Ok(true); }
        if self.statistics.load(oid,bytes)? { return Ok(true); }
        if comments::load(&mut self.comments,oid,bytes)? { return Ok(true); }
        if crate::rules::load(&mut self.rules,oid,bytes)? { return Ok(true); }
        if aggregates::load(self,oid,bytes)? { return Ok(true); }
        if operators::load(self,oid,bytes)? { return Ok(true); }
        if casts::load(self,oid,bytes)? { return Ok(true); }
        if access_methods::load(&mut self.access_methods,oid,bytes)? { return Ok(true); }
        if collations::load(self,oid,bytes)? { return Ok(true); }
        if search_configs::load(self,oid,bytes)? { return Ok(true); }
        if typed_tables::load(self,oid,bytes)? { return Ok(true); }
        if event_triggers::load(&mut self.events,oid,bytes)? { return Ok(true); }
        if statistics_objects::load(&mut self.extended,oid,bytes)? { return Ok(true); }
        let mut bindings=Vec::new();
        let (mut from,mut renamed)=(0,String::new());
        let mut fires = b'O';
        let (tag, parent, function, src) = match bytes {
            [tag @ (ROUTINE | ENABLED | DISABLED), 3, a,b,c,d, e,f,g,h, i,j, rest @ ..] => {
                let mut tail=rest;
                for _ in 0..u16::from_le_bytes([*i,*j]) {
                    let [k,l,m,n, more @ ..]=tail else { return Err(invalid()); };
                    bindings.push(u32::from_le_bytes([*k,*l,*m,*n]));
                    tail=more;
                }
                if bindings.first()!=Some(&0) { return Err(invalid()); }
                (*tag,u32::from_le_bytes([*a,*b,*c,*d]),u32::from_le_bytes([*e,*f,*g,*h]),tail)
            }
            [tag @ (ENABLED | DISABLED), 4, a,b,c,d, e,f,g,h, k,l,m,n, length, rest @ ..]
            | [tag @ ENABLED, 5, a,b,c,d, e,f,g,h, k,l,m,n, _, length, rest @ ..] => {
                // Version 5 says when an enabled trigger fires.
                if bytes.get(1) == Some(&5) {
                    fires = bytes.get(14).copied().filter(|f| matches!(f, b'R' | b'A')).ok_or_else(invalid)?;
                }
                let length=usize::from(*length);
                renamed=rest.get(..length).and_then(|s| std::str::from_utf8(s).ok()).ok_or_else(invalid)?.to_string();
                let Some([i,j, tail @ ..])=rest.get(length..) else { return Err(invalid()); };
                let mut tail=tail;
                for _ in 0..u16::from_le_bytes([*i,*j]) {
                    let [k,l,m,n, more @ ..]=tail else { return Err(invalid()); };
                    bindings.push(u32::from_le_bytes([*k,*l,*m,*n]));
                    tail=more;
                }
                if bindings.first().map_or(false,|&b| b!=0) { return Err(invalid()); }
                from=u32::from_le_bytes([*k,*l,*m,*n]);
                (*tag,u32::from_le_bytes([*a,*b,*c,*d]),u32::from_le_bytes([*e,*f,*g,*h]),tail)
            }
            [tag @ (ROUTINE | ENABLED | DISABLED), 1, src @ ..] => (*tag, 2200, 0, src),
            [tag @ (ROUTINE | ENABLED | DISABLED), 2, a,b,c,d, e,f,g,h, src @ ..] =>
                (*tag,u32::from_le_bytes([*a,*b,*c,*d]),u32::from_le_bytes([*e,*f,*g,*h]),src),
            _ => return Ok(false),
        };
        let text = std::str::from_utf8(src).map_err(|_| invalid())?;
        match parse_utility(text).map_err(|_| invalid())? {
            Utility::Create(mut f) if tag == ROUTINE => {
                // Older entries name a user result and keep its OID apart.
                if function != 0 {
                    let ([(_,ty)],[d]) = (f.outputs.as_mut_slice(),f.results.as_mut_slice()) else { return Err(invalid()); };
                    if function < 16384 || d.name.is_empty() { return Err(invalid()); }
                    *ty = Type::Named(function);
                    d.name.clear();
                }
                signature::restore_all(f.args.iter_mut())?;
                for ((_, ty), d) in f.outputs.iter_mut().zip(&mut f.results) { signature::restore(ty, d)?; }
                if !bindings.is_empty() {
                    let mut parts=bindings.iter().skip(1);
                    for arg in &mut f.args {
                        if !arg.default.is_empty() {
                            arg.bindings=read_bindings(&mut parts)?;
                        }
                    }
                    if f.sql_body {
                        for _ in sql::parse_stored(&f.body)? { f.body_bindings.push(read_bindings(&mut parts)?); }
                    }
                    if parts.next().is_some() { return Err(invalid()); }
                }
                f.name = qualified(&f.name).name;
                f.schema = parent;
                f.source = text.to_string();
                self.install(oid, f)?;
            }
            Utility::Trigger(mut t) if tag != ROUTINE => {
                t.enabled = if tag == ENABLED { fires } else { b'D' };
                t.bindings=bindings;
                t.oid = oid;
                t.from_oid = from;
                t.renamed = renamed;
                if t.from.is_empty() != (from == 0) { return Err(invalid()); }
                if function != 0 { t.table_oid = parent; t.function_oid = function; }
                else if bytes.get(1) != Some(&1) { return Err(invalid()); }
                else { self.legacy.push(oid); }
                self.triggers.insert(oid, (t, text.to_string()));
            }
            _ => return Err(invalid()),
        }
        Ok(true)
    }

    /// Old triggers stored only SQL and implicitly referenced public.
    /// Resolve after scanning, independent of catalog heap order.
    pub fn link(&mut self, tables: &BTreeMap<String,Table>, spaces: &namespace::Spaces) -> Result<(),SqlError> {
        for f in self.functions.values() {
            if !spaces.contains_key(&f.schema) { return Err(invalid()); }
        }
        aggregates::link(self)?;
        operators::link(self)?;
        for (t,_) in self.triggers.values_mut() {
            if t.function_oid == 0 {
                t.table_oid = tables.get(&qualified(&t.table).name).ok_or_else(invalid)?.oid;
                t.function_oid = self.functions.iter().find(|(_,f)| f.schema == 2200 &&
                    f.name == qualified(&t.function).name && f.args.is_empty()).map(|(&id,_)| id).ok_or_else(invalid)?;
            }
            let builtin = crate::search_triggers::name(t.function_oid).is_some();
            if t.from_oid != 0 && !tables.values().any(|r| r.oid == t.from_oid) { return Err(invalid()); }
            if !tables.values().any(|r| r.oid == t.table_oid) ||
                !builtin && !self.functions.get(&t.function_oid).map_or(false, |f| f.trigger) { return Err(invalid()); }
        }
        Ok(())
    }

    fn install(&mut self, oid: u32, mut f: Routine) -> Result<(), SqlError> {
        f.config.clear();
        routine_options::merge(&mut f.config, &f.options)?;
        // A body that doesn't parse was taken with `check_function_bodies`
        // off, and each call of it reports why.
        self.programs.remove(&oid);
        if f.language == "plpgsql" {
            if let Ok(program) = plpgsql::parse(&f.body) { self.programs.insert(oid, Arc::new(program)); }
        }
        self.functions.insert(oid, Arc::new(f));
        Ok(())
    }
}

/// SQL identifiers cannot contain NUL, even when quoted.
pub(super) fn qualified(name: &str) -> QualifiedName {
    let (schema,local) = name.split_once('\0').map_or((None,name),|(s,n)| (Some(s.to_string()),n));
    QualifiedName { name:local.to_string(),schema,position:0 }
}

impl Engine {
    /// Persist the links before a legacy table can move out of public.
    pub(super) fn upgrade_triggers(&mut self) -> Result<(),SqlError> {
        for oid in std::mem::take(&mut self.objects.legacy) {
            let (t,source) = self.objects.triggers.get(&oid).cloned().ok_or_else(invalid)?;
            self.save_trigger(Some(oid),&t,&source)?;
        }
        Ok(())
    }

    /// The implicit pg_catalog precedes user overloads with the same
    /// signature. Explicit placement in search_path can reverse the order.
    /// `system` marks a call written `pg_catalog.name`, which no user routine
    /// takes. It still records its binding, for stored text that lost the schema.
    pub(super) fn user_call(&self, name:&str, args:&[Bound], system:bool) -> Result<bool,SqlError> {
        let user=match self.pinned()? {
            Some(id) => id!=0,
            None => !system && self.resolve_call(name,args),
        };
        if !user { self.record_binding(0,false)?; }
        Ok(user)
    }

    pub(super) fn has_user_function(&self,name:&str) -> bool {
        self.objects.functions.values().any(|f| f.name==name)
    }

    fn resolve_call(&self, name:&str, args:&[Bound]) -> bool {
        if let (Some(space),local) = crate::extension_schemas::split(name) {
            // An extension's function, unless the user has one of that name there.
            return self.extension_shadowed(space,local) || !self.extension_function_in(space,local).unwrap_or(true);
        }
        if !self.objects.functions.values().any(|f| f.name==name) { return false; }
        // Only a routine of the user's own types goes past a built-in aggregate.
        if self.has_aggregate(name) && aggregates::builtin_aggregate(name) && !self.takes_aggregate(name,args) {
            return false;
        }
        let builtin = metadata::PROCS.lines().any(|line| {
            let mut fields = line.split('|');
            if fields.nth(1)!=Some(name) { return false; }
            let mut types = fields.next().unwrap_or("").split_whitespace();
            for a in args {
                match types.next().and_then(|n| n.parse::<u32>().ok()) {
                    Some(oid) if a.ty==Type::Unknown || oid==a.ty.oid() => {}
                    _ => return false,
                }
            }
            types.next().is_none()
        });
        for schema in self.path_ids(true) {
            if schema==11 && builtin { return false; }
            if self.objects.functions.values().any(|f| f.name==name && f.schema==schema && !f.procedure &&
                (!builtin || call_names::score(self,f,args,&[],false,false).is_some())) { return true; }
        }
        false
    }

    pub(super) fn candidates(&self, raw: &str) -> Result<Vec<u32>,SqlError> {
        let n = qualified(raw);
        let path = match &n.schema { Some(s) => { let id=self.required_schema(s)?; self.require(id,"schema",s,"usage")?; vec![id] }, None => self.path_ids(true) };
        let mut seen = Vec::new();
        let mut ids = Vec::new();
        for schema in path {
            for (&oid,f) in &self.objects.functions {
                if f.schema != schema || f.name != n.name { continue; }
                let types = inputs(&f.args);
                if !seen.contains(&types) { seen.push(types); ids.push(oid); }
            }
        }
        Ok(ids)
    }

    fn save_object(&mut self, oid: Option<u32>, kind: u8, parent: u32, function: u32, src: &str, bindings:&[u32]) -> Result<u32, SqlError> {
        let tx = self.batch.get_mut().as_mut().ok_or_else(no_transaction)?;
        let oid = match oid { Some(n) => n, None => tx.catalog_oid()? };
        let mut bytes = vec![kind, if bindings.is_empty() { 2 } else { 3 }];
        bytes.extend_from_slice(&parent.to_le_bytes());
        bytes.extend_from_slice(&function.to_le_bytes());
        if !bindings.is_empty() {
            let count=u16::try_from(bindings.len()).map_err(|_|SqlError::new("54000","too many stored expression dependencies".to_string()))?;
            bytes.extend_from_slice(&count.to_le_bytes());
            for id in bindings { bytes.extend_from_slice(&id.to_le_bytes()); }
        }
        bytes.extend_from_slice(src.as_bytes());
        tx.catalog_put(oid, &bytes)?;
        Ok(oid)
    }

    fn create_routine(&mut self, mut f: Routine, src: &str) -> Result<QueryResult, SqlError> {
        let n = qualified(&f.name);
        f.schema = self.creation_schema(&n)?;
        if f.schema == temporary::TEMP { return Err(SqlError::new("0A000","temporary routines are not supported".to_string())); }
        self.check_options(&f,&f.options)?;
        if self.settings.current("check_function_bodies")?.as_deref() != Some("off") {
            let checked = if f.language == "plpgsql" { plpgsql::parse(&f.body).map(drop) } else { sql::parse_in(&f.body,Some(&self.settings.database)).map(drop) };
            // The position is in the statement, where the body is written as it is.
            checked.map_err(|mut e| {
                e.position = e.position.and_then(|p| src.find(&f.body).and_then(|at| at.checked_add(p)));
                e
            })?;
        }
        let written = f.options.clone();
        self.settle_config(&mut f.options)?;
        // `FROM CURRENT` is stored as the value it stood for.
        let mut edits = BTreeMap::new();
        for (c,was) in f.options.config.iter().zip(&written.config) {
            if was.value == plpgsql::Setting::Current {
                if let plpgsql::Setting::Set(v) = &c.value {
                    edits.insert(c.span.0,(c.span.1,routine_options::clause(&c.name,v)));
                }
            }
        }
        let src = signature::splice(src,edits)?;
        let Utility::Create(mut spelled) = parse_utility(&src)? else { return Err(invalid()); };
        let stored = self.resolve_routine(&mut spelled,&src)?;
        f.args = spelled.args;
        f.outputs = spelled.outputs;
        f.results = spelled.results;
        f.name = n.name;
        polymorphic::check_results(&f)?;
        if f.sql_body && f.args.iter().any(|a| a.declared.poly != 0) {
            return Err(SqlError::new("42P13","SQL function with unquoted function body cannot have polymorphic arguments".to_string()));
        }
        let args = inputs(&f.args);
        let old = self.objects.functions.iter().find(|(_,o)| f.replace && o.schema == f.schema && o.name == f.name
            && inputs(&o.args) == args).map(|(&oid,_)| oid);
        self.hold_routine(f.schema, &f.name, &args, f.replace, old)?;
        let mut id = None;
        for (&oid, other) in &self.objects.functions {
            if other.schema != f.schema || other.name != f.name || inputs(&other.args) != args { continue; }
            if !f.replace {
                return Err(SqlError::new("42723", format!("function \"{}\" already exists with same argument types", f.name)));
            }
            if self.objects.aggregates.contains_key(&oid) {
                return Err(SqlError::new("42809", "cannot change routine kind".to_string())
                    .with_detail(format!("\"{}\" is an aggregate function.", f.name)));
            }
            if other.procedure != f.procedure || other.outputs != f.outputs || other.set != f.set || other.trigger != f.trigger || other.event != f.event
                || other.results.iter().map(|d| (d.domain,d.poly)).ne(f.results.iter().map(|d| (d.domain,d.poly))) {
                return Err(SqlError::new("42P13", "cannot change return type of existing function".to_string()));
            }
            for (a,b) in other.args.iter().zip(&f.args) {
                if !a.name.is_empty() && a.name != b.name {
                    return Err(SqlError::new("42P13", format!("cannot change name of input parameter \"{}\"", a.name)));
                }
            }
            self.require_owner(oid,if f.procedure {"procedure"} else {"function"},&f.name)?;
            id = Some(oid);
        }
        if f.trigger && !args.is_empty() { return Err(SqlError::new("42P13", "trigger functions cannot have declared arguments".to_string())); }
        if f.event { check_event_function(&f,src.find(&f.body))?; }
        for arg in &mut f.args {
            if !arg.default.is_empty() { arg.bindings=self.argument_default(&arg.default,None)?.1; }
        }
        if f.sql_body {
            // SQL-standard RETURN / BEGIN ATOMIC bodies are parsed at
            // definition. Quoted SQL and PL/pgSQL retain runtime lookup.
            let mut db=self.schema().0;
            db.stack=self.stack;
            db.settings=self.settings.clone();
            db.sql_arguments=true;
            let vars=f.args.iter().filter(|a|a.mode!="out").map(|a|self.typed_var(&a.name,a.ty,a.declared.domain,Value::Null)).collect::<Vec<_>>();
            db.parameters(&vars);
            for mut stmt in sql::parse_stored(&f.body)? {
                let saved=db.begin_bindings(None,true)?;
                db.routine_inputs(&mut stmt)?;
                db.analyze(&stmt)?;
                // modify() binds the joined sources for its physical scan.
                let from=match &stmt { Statement::Update(s)=>Some(&s.from),Statement::Delete(s)=>Some(&s.from),_=>None };
                if let Some(from)=from { join::bind_from(&db,&Scope::default(),from,None)?; }
                if let Statement::Merge(s)=&stmt { join::bind_from(&db,&Scope::default(),&s.from,None)?; }
                let ids=db.end_bindings(saved,Ok(()))?.1;
                f.body_bindings.push(ids);
            }
        }
        let tag = if f.procedure { "CREATE PROCEDURE" } else { "CREATE FUNCTION" };
        let schema = f.schema;
        // The places of the clauses are those of the stored statement.
        let Utility::Create(kept) = parse_utility(&stored)? else { return Err(invalid()); };
        f.options = kept.options;
        f.options_at = kept.options_at;
        f.name_span = kept.name_span;
        f.source = stored;
        let oid = self.store_routine(id, f)?;
        if id.is_none() { self.initial_acl(oid,"function",schema,self.uid())?; }
        Ok(QueryResult::command(tag.to_string()))
    }

    /// Write the statement `f.source` as the routine `id`, or as a new one,
    /// with the resolutions that its defaults and body pinned.
    pub(super) fn store_routine(&mut self, id: Option<u32>, f: Routine) -> Result<u32, SqlError> {
        let mut bindings=Vec::new();
        for ids in f.args.iter().map(|a| &a.bindings).filter(|ids| !ids.is_empty()).chain(&f.body_bindings) {
            append_bindings(&mut bindings,ids)?;
        }
        let oid = self.save_object(id, ROUTINE, f.schema, 0, &f.source,&bindings)?;
        self.objects.install(oid, f)?;
        Ok(oid)
    }

    /// The record of a trigger. Only a constraint trigger with a FROM table or
    /// a constraint name of its own needs version 4, which has those, and only
    /// ENABLE REPLICA or ALWAYS needs version 5, which adds that letter.
    pub(super) fn save_trigger(&mut self, id: Option<u32>, t: &Trigger, src: &str) -> Result<u32, SqlError> {
        let kind = if t.enabled == b'D' { DISABLED } else { ENABLED };
        let fires = matches!(t.enabled, b'R' | b'A');
        if t.from_oid == 0 && t.renamed.is_empty() && !fires { return self.save_object(id,kind,t.table_oid,t.function_oid,src,&t.bindings); }
        let tx = self.batch.get_mut().as_mut().ok_or_else(no_transaction)?;
        let id = match id { Some(n) => n, None => tx.catalog_oid()? };
        let count = u16::try_from(t.bindings.len()).map_err(|_| SqlError::new("54000","too many stored expression dependencies".to_string()))?;
        let mut bytes = vec![kind,if fires { 5 } else { 4 }];
        for part in [t.table_oid,t.function_oid,t.from_oid] { bytes.extend_from_slice(&part.to_le_bytes()); }
        if fires { bytes.push(t.enabled); }
        let length = u8::try_from(t.renamed.len()).map_err(|_| SqlError::new("42622","constraint name is too long".to_string()))?;
        bytes.push(length);
        bytes.extend_from_slice(t.renamed.as_bytes());
        bytes.extend_from_slice(&count.to_le_bytes());
        for part in &t.bindings { bytes.extend_from_slice(&part.to_le_bytes()); }
        bytes.extend_from_slice(src.as_bytes());
        tx.catalog_put(id,&bytes)?;
        Ok(id)
    }

    /// Without a name, a dropped table takes the triggers that are FROM it too.
    pub(super) fn remove_triggers(&mut self, table: u32, name: Option<&str>) -> Result<(), SqlError> {
        let ids: Vec<_> = self.objects.triggers.iter().filter(|(_, (t,_))| t.table_oid == table && name.map_or(true, |s| s == t.name)
                || name.is_none() && t.from_oid == table)
            .map(|(&id,_)| id).collect();
        for id in ids {
            self.batch.get_mut().as_mut().ok_or_else(no_transaction)?.catalog_delete(id)?;
            self.objects.triggers.remove(&id);
        }
        if name.is_none() { self.remove_rules(table)?; }
        Ok(())
    }

    /// Let the triggers on `table` name its column `old` as `new`.
    pub(super) fn rename_trigger_column(&mut self,table:u32,old:&str,new:&str) -> Result<(),SqlError> {
        use sql::lexer::TokenKind::{Word,Dot};
        let mut changed=Vec::new();
        for (&id,(t,src)) in &self.objects.triggers {
            if t.table_oid!=table { continue; }
            let tokens=sql::lexer::tokenize(src)?;
            let word=|i:Option<usize>| match i.and_then(|i|tokens.get(i)).map(|t|&t.kind) { Some(Word { text,.. }) => text.as_str(),_ => "" };
            let (mut out,mut at)=(String::new(),0);
            let mut listed=false;
            for (i,token) in tokens.iter().enumerate() {
                let Word { text,.. }=&token.kind else { continue; };
                match text.as_str() { "of" if word(i.checked_sub(1))=="update" => listed=true,"on" => listed=false,"execute" => break,_ => {} }
                let of=i.checked_sub(1).and_then(|i|tokens.get(i)).map_or(false,|t|t.kind==Dot) && matches!(word(i.checked_sub(2)),"new"|"old");
                if text!=old || !(listed || of) { continue; }
                out.push_str(src.get(at..token.start).ok_or_else(invalid)?);
                out.push_str(&system::quote(new));
                at=token.end;
            }
            if at==0 { continue; }
            out.push_str(src.get(at..).ok_or_else(invalid)?);
            let Utility::Trigger(mut now)=parse_utility(&out)? else { return Err(invalid()); };
            now.table_oid=t.table_oid; now.function_oid=t.function_oid; now.table=t.table.clone();
            now.enabled=t.enabled; now.bindings=t.bindings.clone();
            now.oid=id; now.from_oid=t.from_oid; now.renamed=t.renamed.clone();
            changed.push((id,now,out));
        }
        for (id,t,src) in changed {
            self.save_trigger(Some(id),&t,&src)?;
            self.objects.triggers.insert(id,(t,src));
        }
        Ok(())
    }

    /// The triggers whose UPDATE OF list or condition names a column.
    pub(super) fn column_triggers(&self,table:u32,column:&str) -> Result<Vec<(u32,String)>,SqlError> {
        let mut found=Vec::new();
        for (&id,(t,_)) in &self.objects.triggers {
            if t.table_oid!=table { continue; }
            if t.columns.iter().any(|c|c==column) || !policies::mentions(&t.condition,column)?.is_empty() { found.push((id,t.name.clone())); }
        }
        Ok(found)
    }

    /// `DROP FUNCTION | PROCEDURE | ROUTINE`. Every entry is looked up before
    /// any is dropped, so the statement is all or nothing.
    fn drop_routine(&mut self, proc_: Option<bool>, missing: bool, targets: Vec<(String,Option<Vec<plpgsql::Argument>>)>,
                    cascade: bool) -> Result<QueryResult, SqlError> {
        let kind = match proc_ { Some(true) => "procedure", Some(false) => "function", None => "routine" };
        let mut result = QueryResult::command(format!("DROP {}", kind.to_ascii_uppercase()));
        let mut ids: Vec<(u32,String)> = Vec::new();
        for (raw,mut args) in targets {
            if let Some(a) = &mut args {
                match self.resolve_arguments(a,false) {
                    Err(e) if missing && e.code == "42704" => {
                        let message = a.iter().find(|x| !x.declared.name.is_empty() && self.signature_type(&x.declared.name,signature::Place::Argument).is_err())
                            .map_or(String::new(), |x| format!("type \"{}\" does not exist, skipping",x.declared.name));
                        result = result.with_notice("NOTICE", SqlError::new("00000",message));
                        continue;
                    }
                    Err(e) if e.code == "42704" => return Err(SqlError::new("42704",quoted_type(&e.message))),
                    other => other?,
                }
            }
            let (id,name) = match self.find_routine(proc_,&raw,args.as_deref())? {
                Found::Routine(id,name) => (id,name),
                Found::Missing(sig) => {
                    let name = namespace::display_name(&qualified(&raw));
                    if !missing { return Err(routine_alter::not_found(proc_,sig,&name)); }
                    let sig = sig.map(|s| s.replace(", ", ",")).unwrap_or_else(|| format!("{}()", name));
                    result = result.with_notice("NOTICE", SqlError::new("00000",
                        format!("{} {} does not exist, skipping", kind, sig)));
                    continue;
                }
            };
            let f = self.objects.functions.get(&id).ok_or_else(invalid)?;
            if self.objects.aggregates.contains_key(&id) && proc_ == Some(false) {
                let mut e = SqlError::new("42809", format!("\"{}\" is an aggregate function", name));
                e.hint = Some("Use DROP AGGREGATE to drop aggregate functions.".to_string());
                return Err(e);
            }
            self.require_owner(id, if f.procedure { "procedure" } else { "function" }, &name)?;
            if !ids.iter().any(|(other,_)| *other == id) { ids.push((id,name)); }
        }
        let ids: Vec<u32> = ids.into_iter().map(|(id,_)| id).collect();
        let root = match ids.as_slice() { [id] => Some(self.routine_label(*id)), _ => None };
        let gone = sequence::Gone { objects: ids.iter().copied().collect(),column: None };
        let mut found = views::Cascade::default();
        self.drop_dependents(&ids,&gone,cascade,&mut found)?;
        found.finish(cascade,root.as_deref(),&mut result)?;
        for id in ids { self.delete_function(id)?; }
        Ok(result)
    }

    /// Drops a routine, if it's still there, with what depends on it.
    pub(super) fn cascade_routine(&mut self, id: u32) -> Result<(),SqlError> {
        if !self.objects.functions.contains_key(&id) { return Ok(()); }
        let ids = [id];
        let gone = sequence::Gone { objects: ids.iter().copied().collect(),column: None };
        self.drop_dependents(&ids,&gone,true,&mut views::Cascade::default())?;
        self.delete_function(id)
    }

    pub(super) fn delete_function(&mut self, id: u32) -> Result<(),SqlError> {
        let deps: Vec<_> = self.objects.triggers.values().filter(|(t,_)| t.function_oid == id)
            .map(|(t,_)| (t.table_oid,t.name.clone())).collect();
        for (table,name) in deps { self.remove_triggers(table,Some(&name))?; }
        let events: Vec<_> = self.objects.events.iter().filter(|(_,t)| t.function == id).map(|(n,_)| n.clone()).collect();
        for name in events { self.delete_event_trigger(&name)?; }
        self.batch.get_mut().as_mut().ok_or_else(no_transaction)?.catalog_delete(id)?;
        self.remove_acl(id)?;
        self.objects.functions.remove(&id);
        self.objects.programs.remove(&id);
        self.objects.aggregates.remove(&id);
        Ok(())
    }

    /// "function f(integer)", as dependency reports name a routine.
    pub(super) fn routine_label(&self, id: u32) -> String {
        let Some(f) = self.objects.functions.get(&id) else { return String::new(); };
        // PostgreSQL calls a procedure a function here too.
        format!("function {}",self.signature(&self.reg_name(24,id),&f.args))
    }

    pub(super) fn utility(&mut self, src: &str) -> Result<QueryResult, SqlError> {
        if let Some(command) = sql::rule_command(src)? { return self.rule_command(command,src); }
        let mut cursor = plpgsql::Cursor::new(src)?;
        if let Some(result) = self.security_command(&mut cursor)? {
            if cursor.word(0) != "" { return Err(cursor.bad()); }
            return Ok(result);
        }
        let utility = parse_utility(src)?;
        self.check_write(match &utility {
            Utility::Do(_) => "",
            Utility::Object(command) => command_name(command),
            Utility::Create(f) => if f.procedure { "CREATE PROCEDURE" } else { "CREATE FUNCTION" },
            Utility::Drop(proc_, ..) => match proc_ {
                Some(true) => "DROP PROCEDURE", Some(false) => "DROP FUNCTION", None => "DROP ROUTINE",
            },
            Utility::Trigger(_) => "CREATE TRIGGER",
            Utility::DropTrigger(..) => "DROP TRIGGER",
            Utility::Enable(..) => "ALTER TABLE",
            Utility::RenameTrigger(..) => "ALTER TRIGGER",
            Utility::Alter(proc_,..) => match proc_ {
                Some(true) => "ALTER PROCEDURE", Some(false) => "ALTER FUNCTION", None => "ALTER ROUTINE",
            },
        })?;
        match utility {
            Utility::Object(command) => self.object_command(command),
            Utility::Create(f) => self.create_routine(f, src),
            Utility::Drop(proc_, missing, targets, cascade) => self.drop_routine(proc_, missing, targets, cascade),
            Utility::Do(body) => {
                let program = procedures::program(&body, src)?;
                let marker = 0u8;
                let saved = self.stack;
                self.stack = saved.enter(&marker)?;
                let result = procedures::block(self, &program, None, Default::default());
                self.stack = saved;
                result?;
                Ok(QueryResult::command("DO".to_string()))
            }
            Utility::Trigger(mut t) => {
                let table = self.ddl_table(&qualified(&t.table))?;
                if table.kind() == "materialized view" {
                    return Err(SqlError::new("42809",format!("relation \"{}\" cannot have triggers",table.name))
                        .with_detail("This operation is not supported for materialized views.".to_string()));
                }
                self.require(table.oid,"table",&table.name,"trigger")?;
                if table.schema == temporary::TEMP { return Err(SqlError::new("0A000","temporary triggers are not supported".to_string())); }
                if t.instead && table.kind() != "view" {
                    return Err(SqlError::new("42809",format!("\"{}\" is a table",table.name))
                        .with_detail("Tables cannot have INSTEAD OF triggers.".to_string()));
                }
                if t.row && !t.instead && table.kind() == "view" {
                    return Err(SqlError::new("42809",format!("\"{}\" is a view",table.name))
                        .with_detail("Views cannot have row-level BEFORE or AFTER triggers.".to_string()));
                }
                t.table_oid = table.oid;
                t.table = table.name.clone();
                self.check_referencing(&t,table)?;
                for col in &t.columns {
                    if table.column_index(col).is_none() {
                        return Err(SqlError::new("42703", format!("column \"{}\" of relation \"{}\" does not exist", col, table.name)));
                    }
                }
                let ids = self.candidates(&t.function)?;
                let own = self.objects.functions.iter().find(|(oid,f)| ids.contains(oid) && f.args.is_empty());
                let fid = if let Some(fid) = crate::search_triggers::function(&t.function).filter(|_| own.is_none()) {
                    fid
                } else {
                    let (&fid,f) = own.ok_or_else(|| SqlError::new("42883", format!("function {}() does not exist",namespace::display_name(&qualified(&t.function)))))?;
                    if !f.trigger { return Err(SqlError::new("42P17", format!("function {} must return type trigger",f.name))); }
                    self.require(fid,"function",&f.name,"execute")?;
                    fid
                };
                t.function_oid = fid;
                if !t.condition.is_empty() {
                    trigger::check_condition(table,&t)?;
                    t.bindings=self.bind_when(table,&t,None)?.1;
                }
                let old = self.objects.triggers.iter().find(|(_, (other,_))| t.name == other.name && t.table_oid == other.table_oid)
                    .map(|(&id,(other,_))| (id,other.constraint));
                if let Some((_,constraint)) = old.filter(|(_,constraint)| *constraint || !t.replace) {
                    return Err(SqlError::new("42710", format!("trigger \"{}\" for relation \"{}\" {}", t.name, t.table,
                        if constraint && t.replace { "is a constraint trigger" } else { "already exists" })));
                }
                let id = old.map(|(id,_)| id);
                self.settle_constraint_trigger(&mut t,table)?;
                let below: Vec<u32> = if t.row { self.tree(table).into_iter().map(|t| t.oid).collect() } else { vec![table.oid] };
                self.guard_trigger_name(&t.name,table,t.row,&below)?;
                t.oid = self.save_trigger(id,&t,src)?;
                let id = t.oid;
                self.objects.triggers.insert(id, (t, src.to_string()));
                Ok(QueryResult::command("CREATE TRIGGER".to_string()))
            }
            Utility::DropTrigger(missing, name, table) => {
                let result = QueryResult::command("DROP TRIGGER".to_string());
                let oid = self.ddl_table(&qualified(&table))?.oid;
                self.require_owner(oid,"table",&table)?;
                if let Some(root) = self.trigger_above(oid,&name) {
                    let label = |oid| self.reg_name(2205,oid);
                    return Err(SqlError::new("2BP01",format!("cannot drop trigger {} on table {} because trigger {} on table {} requires it",
                        name,label(oid),name,label(root))).with_hint(format!("You can drop trigger {} on table {} instead.",name,label(root))));
                }
                if !self.objects.triggers.values().any(|(t,_)| t.name == name && t.table_oid == oid) {
                    let msg = format!("trigger \"{}\" for table \"{}\" does not exist", name, table);
                    if missing { return Ok(result.with_notice("NOTICE", SqlError::new("00000", format!("{}, skipping", msg)))); }
                    return Err(SqlError::new("42704", msg));
                }
                self.remove_triggers(oid, Some(&name))?;
                Ok(result)
            }
            Utility::Alter(proc_,name,args,action) => self.alter_routine(proc_,&name,args,action),
            Utility::RenameTrigger(name, table, new) => self.rename_trigger(&name, &table, &new),
            Utility::Enable(table, name, enabled) => {
                let target = self.ddl_table(&qualified(&table))?;
                let (relation,view) = (target.oid,target.view.as_ref().map_or(false,|v| !v.materialized));
                self.require_owner(relation,"table",&table)?;
                if view {
                    let action = match enabled { b'D' => "DISABLE", b'R' => "ENABLE REPLICA", b'A' => "ENABLE ALWAYS", _ => "ENABLE" };
                    let which = match name.as_str() { "all" => " ALL", "user" => " USER", _ => "" };
                    return Err(SqlError::new("42809",format!("ALTER action {} TRIGGER{} cannot be performed on relation \"{}\"",action,which,qualified(&table).name))
                        .with_detail("This operation is not supported for views.".to_string()));
                }
                self.guard_events(self.trigger_table(relation)?,"ALTER TABLE")?;
                let all = matches!(name.as_str(), "all" | "user");
                let handed = self.objects.triggers.values().find(|(t,_)| (all || t.name == name) && self.trigger_above(relation,&t.name) == Some(t.table_oid));
                if let Some((t,_)) = handed {
                    return Err(SqlError::new("0A000",format!("enabling or disabling trigger \"{}\" for one partition is not supported",t.name))
                        .with_hint("Use ALTER TABLE on the partitioned table.".to_string()));
                }
                let mut changed = Vec::new();
                for (&id,(t,source)) in &mut self.objects.triggers {
                    if t.table_oid == relation && (all || t.name == name) {
                        t.enabled = enabled;
                        changed.push((id,t.clone(),source.clone()));
                    }
                }
                if !all && changed.is_empty() {
                    return Err(SqlError::new("42704", format!("trigger \"{}\" for table \"{}\" does not exist", name, table)));
                }
                for (id,t,source) in changed { self.save_trigger(Some(id),&t,&source)?; }
                if name == "all" { self.switch_keys(relation,enabled != b'D')?; }
                Ok(QueryResult::command("ALTER TABLE".to_string()))
            }
        }
    }
}

impl Engine {
    /// The table that a partition has the row trigger `name` from.
    pub(super) fn trigger_above(&self, oid: u32, name: &str) -> Option<u32> {
        let table = self.trigger_table(oid).ok()?;
        self.above(table).into_iter().map(|t| t.oid)
            .find(|oid| self.objects.triggers.values().any(|(t,_)| t.row && t.name == name && t.table_oid == *oid))
    }

    /// A partition has the row triggers of the tables above it under their
    /// own names, so `below` must not have the name of a new one.
    pub(super) fn guard_trigger_name(&self, name: &str, table: &Table, row: bool, below: &[u32]) -> Result<(),SqlError> {
        let taken = if self.trigger_above(table.oid,name).is_some() { Some(table.oid) } else if row {
            self.objects.triggers.values().find(|(t,_)| t.name == name && t.table_oid != table.oid && below.contains(&t.table_oid)).map(|t| t.0.table_oid)
        } else { None };
        match taken {
            Some(oid) => Err(SqlError::new("42710",format!("trigger \"{}\" for relation \"{}\" already exists",name,self.trigger_table(oid)?.name))),
            None => Ok(()),
        }
    }

    /// Whether `child` can take on the row triggers of its new parent.
    pub(super) fn guard_triggers(&self, parent: &Table, child: &Table) -> Result<(),SqlError> {
        let below: Vec<u32> = self.tree(child).into_iter().map(|t| t.oid).collect();
        if let Some((t,_)) = self.objects.triggers.values().find(|(t,_)| t.row && !t.referencing.is_empty() && t.table_oid == child.oid) {
            return Err(SqlError::new("0A000",format!("trigger \"{}\" prevents table \"{}\" from becoming a partition",t.name,child.name))
                .with_detail("ROW triggers with transition tables are not supported on partitions.".to_string()));
        }
        let mut over: Vec<u32> = self.above(parent).into_iter().map(|t| t.oid).collect();
        over.push(parent.oid);
        let from = |name: &str| self.objects.triggers.values().any(|(t,_)| t.row && t.name == name && over.contains(&t.table_oid));
        match self.objects.triggers.values().find(|(t,_)| below.contains(&t.table_oid) && from(&t.name)) {
            Some((t,_)) => Err(SqlError::new("42710",format!("trigger \"{}\" for relation \"{}\" already exists",t.name,self.trigger_table(t.table_oid)?.name))),
            None => Ok(()),
        }
    }
}

/// Prefer exact matches, then preferred types, then text for unknown strings.
/// Keep ties ambiguous. OUT-only positions are present in CALL, absent in SELECT.
/// Whether a pin still names this function as it is. One that a client wrote
/// itself must not bind arguments or a result of other types.
pub(super) fn fits(db: &Engine, f: &Routine, pin: &literals::Pin) -> bool {
    let concrete;
    let f = if polymorphic::is(f) {
        match db.instance(f,&passed(&pin.arguments,pin.pack)) {
            Ok(x) => { concrete = x; &concrete }
            Err(_) => return false,
        }
    } else { f };
    let types: Vec<Type> = f.args.iter().filter(|a| a.mode != "out").map(|a| a.ty).collect();
    if f.procedure || f.set || result_type(f) != pin.result { return false; }
    match pin.pack {
        None => pin.arguments.len() <= types.len() && pin.arguments.iter().zip(&types).all(|(a,b)| a == b),
        Some(n) => n.checked_add(1) == Some(types.len()) && n < pin.arguments.len()
            && f.args.iter().any(|a| a.mode == "variadic") && pin.arguments.iter().enumerate().all(|(i,a)| {
                let t = types.get(i.min(n)).copied();
                Some(*a) == if i < n { t } else { t.and_then(Type::element) }
            }),
    }
}

/// The type of a call's value. Several OUT parameters make a row.
pub(super) fn result_type(f: &Routine) -> Type {
    match f.outputs.as_slice() {
        [_, _, ..] if !f.procedure => Type::Named(2249),
        outputs => outputs.first().map_or(Type::Text, |o| o.1),
    }
}

/// The type of each parameter that a call passes: the packed arguments of a
/// variadic call are one array.
fn passed(arguments: &[Type], pack: Option<usize>) -> Vec<Type> {
    match pack {
        None => arguments.to_vec(),
        Some(n) => arguments.iter().take(n).copied().chain(arguments.last().map(|t| t.array())).collect(),
    }
}

impl Engine {
    pub(super) fn bind_user(&self, binder: &mut Binder, name: &str, source: &[sql::Expr], args: Vec<Bound>, at: usize, procedure: bool)
        -> Result<Bound, SqlError> {
        let explicit = matches!(source.last().map(|a| &a.kind),
            Some(ExprKind::Function { name, .. }) if name == "\0variadic");
        let names = call_names::names(source)?;
        let ids = match self.pinned()? {
            // The pin holds through a rename or a move to another schema.
            Some(id) => vec![id],
            None => self.candidates(name).map_err(|e| e.or_at(at))?,
        };
        let label = namespace::display_name(&qualified(name));
        let name = label.as_str();
        let mut choices = Vec::new();
        for (&oid,f) in &self.objects.functions {
            if !ids.contains(&oid) || f.procedure != procedure { continue; }
            if let Some(m) = call_names::score(self,f,&args,&names,procedure,explicit) {
                choices.push((m.rank,oid,m.types,m.order));
            }
        }
        choices.sort_by(|x,y| x.0.cmp(&y.0));
        let labels = |all: bool| args.iter().map(|b| if all { self.type_name(b.ty) } else { b.ty.name().to_string() }).collect::<Vec<_>>();
        let (rank,oid,types,order) = choices.pop().ok_or_else(|| {
            let user = args.iter().any(|b| matches!(b.ty.element().unwrap_or(b.ty),Type::Named(_)));
            let mut e = call_names::no_match(name,source,&labels(user),at);
            if procedure { e.message = e.message.replacen("function", "procedure", 1); }
            e
        })?;
        if choices.last().map_or(false, |c| c.0 == rank) {
            let mut e = call_names::no_match(name,source,&labels(true),at);
            e.code = "42725";
            e.message = e.message.replacen("does not exist", "is not unique", 1);
            e.hint = Some("Could not choose a best candidate function. You might need to add explicit type casts.".to_string());
            return Err(e);
        }
        let f = self.objects.functions.get(&oid).ok_or_else(invalid)?;
        let pack = f.args.iter().filter(|a| procedure || a.mode != "out").position(|a| a.mode == "variadic")
            .filter(|&i| !explicit && i < types.len());
        let concrete;
        let f = if polymorphic::is(f) {
            if types.contains(&Type::Unknown) { return Err(polymorphic::undetermined()); }
            concrete = self.instance(f,&passed(&types,pack))?;
            &concrete
        } else { f.as_ref() };
        let (args,order) = self.in_order(binder,f,args,&order,procedure)?;
        // A literal for an `oid` or `reg*` parameter is read as one.
        let mut converted = Vec::new();
        let mut parameters = f.args.iter().filter(|a| procedure || a.mode != "out");
        for b in args {
            let (id,array) = parameters.next().filter(|a| a.mode != "variadic").map_or((0,false),|a| (a.declared.domain,a.ty.element().is_some()));
            converted.push(match b.ty.element().unwrap_or(b.ty) {
                Type::Unknown | Type::Int2 | Type::Int4 if builtin_domains::is(id) => {
                    binder.builtin_coerce(b.clone(),id,array,false)?.unwrap_or(b)
                }
                _ => b,
            });
        }
        let args = converted;
        self.check_constants(f,&args,&types,procedure)?;
        let pin = literals::Pin { oid,result: result_type(f),arguments: types,pack,order,operator: 0 };
        self.note_call(at,&pin);
        // The arguments are in the order of the parameters already.
        let call = binder.pinned_call(&literals::Pin { order: Vec::new(),..pin },args,at)?;
        self.record_binding(oid,true)?;
        // A function that returns an `oid` or the like shows as one.
        let result = f.results.first().filter(|_| f.results.len() == 1 && !procedure).map_or(0,|d| d.domain);
        let wrapped = builtin_domains::is(result) && !self.objects.aggregates.contains_key(&oid) && !self.returns_set(&call);
        if !self.defining_view.get() {
            let aggregate = self.objects.aggregates.contains_key(&oid);
            self.require(oid,if f.procedure {"procedure"} else {"function"},&f.name,"execute").map_err(|mut e| {
                if aggregate { e.message = e.message.replacen("function","aggregate",1); }
                e
            })?;
        }
        if wrapped {
            let array = call.ty.element().is_some();
            return binder.builtin_coerce(call,result,array,true)?.ok_or_else(invalid);
        }
        Ok(call)
    }

    /// What PostgreSQL refuses where the call is written, before it runs: a
    /// `ROW(...)` of the wrong width, and a literal that a domain doesn't take.
    fn check_constants(&self,f:&Routine,args:&[Bound],types:&[Type],procedure:bool) -> Result<(),SqlError> {
        let declared = f.args.iter().filter(|a| procedure || a.mode != "out");
        for ((b,to),a) in args.iter().zip(types).zip(declared) {
            if let Kind::Call(name,items) = &b.kind {
                if let Some(fields) = self.row_fields(to.oid()).filter(|x| name == "#row" && x.len() != items.len()) {
                    let detail = if items.len() < fields.len() { "few" } else { "many" };
                    return Err(SqlError::at("42846",format!("cannot cast type record to {}",self.type_name(*to)),b.pos)
                        .with_detail(format!("Input has too {} columns.",detail)));
                }
            }
            if a.declared.domain != 0 && !builtin_domains::is(a.declared.domain) && b.ty == Type::Unknown {
                if let Kind::Const(v @ Value::Text(_)) = &b.kind {
                    let value = self.converted(v,Type::Unknown,*to).map_err(|e| e.or_at(b.pos))?;
                    self.check_typed(a.declared.domain,*to,&value).map_err(|e| e.or_at(b.pos))?;
                }
            }
        }
        Ok(())
    }

    pub(super) fn local(&self, scope: Option<&Scope>, table: Option<&str>, name: &str, pos: usize)
        -> Result<Option<Bound>, SqlError> {
        if self.locals.is_empty() { return Ok(None); }
        let key = table.map_or_else(|| name.to_string(), |t| format!("{}.{}",t,name));
        // `record.*` where a value is wanted is the record itself.
        let key = match table { Some(t) if name == sql::WHOLE_ROW => t.to_string(), _ => key };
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
            let oid = self.params.as_ref().and_then(|p| p.oid(i)).unwrap_or(0);
            return self.parameter(i.saturating_add(1),pos).map(|b| Some(builtin_domains::shown_as(b,oid)));
        }
        // A field that a record variable doesn't have, unless a FROM item of
        // that name has it.
        if let Some(t) = table {
            if let Some(i) = self.locals.iter().rposition(|s| s == t) {
                if self.parameter(i.saturating_add(1),pos)?.ty == Type::Named(2249)
                    && scope.map_or(Ok(None),|s| s.entry(None,t,pos))?.is_none() {
                    let prefix = format!("{}.",t);
                    return Err(if self.locals.iter().any(|s| s.starts_with(&prefix)) {
                        SqlError::at("42703",format!("record \"{}\" has no field \"{}\"",t,name),pos)
                    } else {
                        SqlError::new("55000",format!("record \"{}\" is not assigned yet",t))
                            .with_detail("The tuple structure of a not-yet-assigned record is indeterminate.".to_string())
                    });
                }
            }
        }
        Ok(None)
    }

    pub(super) fn procedure(&self, e: &sql::Expr) -> Result<Bound, SqlError> {
        if let ExprKind::Function { name, args, .. } = &e.kind {
            let mut binder = Binder::query(self,None,"CALL");
            let mut values = Vec::new();
            for a in args { values.push(binder.bind(a)?); }
            return self.bind_user(&mut binder,name,args,values,e.position,true);
        }
        Err(SqlError::new("42601", "expected procedure call".to_string()))
    }

    /// The fields that a function in FROM expands into, if its one result is
    /// composite.
    pub(super) fn function_record(&self, b: &Bound) -> Vec<rows::Field> {
        let Ok(f) = self.called(b) else { return Vec::new(); };
        match (f.outputs.as_slice(),f.results.first()) {
            ([(_,ty)],Some(d)) if d.domain == 0 && self.has_fields(*ty) => self.row_columns(ty.oid()).unwrap_or_default(),
            _ => Vec::new(),
        }
    }

    pub(super) fn function_columns(&self, b: &Bound, alias: &str) -> Result<Vec<join::Slot>,SqlError> {
        let record = self.function_record(b);
        if !record.is_empty() {
            return Ok(record.iter().map(|f| join::Slot { wire: builtin_domains::column_wire(f.domain,f.ty),
                name: f.name.clone(), table: alias.to_string(), ty: f.ty, typmod: -1, origin: None }).collect());
        }
        Ok(self.called(b)?.outputs.iter().map(|(n,ty)| join::Slot { wire: None,
            name: if n.is_empty() { alias.to_string() } else { n.clone() },
            table: alias.to_string(), ty: *ty, typmod: -1, origin: None,
        }).collect())
    }

    pub(super) fn call_columns(&self, e: &sql::Expr) -> Result<Option<Vec<Column>>,SqlError> {
        let b = self.procedure(e)?;
        let f = self.called(&b)?;
        let outputs = &f.outputs;
        if outputs.is_empty() { return Ok(None); }
        Ok(Some(outputs.iter().map(|(name,ty)| Column {
            name: name.clone(), type_oid: ty.oid(), type_size: ty.size(), type_modifier: -1, table_oid: 0, column_number: 0,
        }).collect()))
    }

    /// The fields of the row that a call with several OUT parameters gives.
    pub(super) fn output_fields(&self, b: &Bound) -> Option<Vec<(String,Type)>> {
        let f = self.called(b).ok()?;
        if f.outputs.len() < 2 || f.procedure { return None; }
        Some(f.outputs.iter().enumerate().map(|(i,(n,t))|
            (if n.is_empty() { format!("column{}",i.saturating_add(1)) } else { n.clone() },*t)).collect())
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
        if self.called(b)?.outputs.is_empty() {
            return Ok(if rows.is_empty() { Value::Null } else { Value::Text(String::new()) });
        }
        if let Some(fields) = self.output_fields(b) {
            let Some(row) = rows.into_iter().next() else { return Ok(Value::Null); };
            let (names, types): (Vec<String>, Vec<Type>) = fields.into_iter().unzip();
            return Ok(Value::Record(2249, types.into_iter().zip(row).collect(), Some(names.into())));
        }
        Ok(rows.first().and_then(|r| r.first()).cloned().unwrap_or(Value::Null))
    }

    pub(super) fn function_rows(&self, exec: &Execution, b: &Bound, row: &[Value], aggs: &[Value]) -> Result<Vec<Row>, SqlError> {
        self.function_rows_of(exec,b,row,aggs,Vec::new())
    }

    /// `function_rows`, with the columns that the caller of a `record`
    /// function asks for.
    pub(super) fn function_rows_of(&self, exec: &Execution, b: &Bound, row: &[Value], aggs: &[Value],
        columns: Vec<plpgsql::Expected>) -> Result<Vec<Row>, SqlError> {
        let (id, vals, types) = self.call_arguments(exec,b,row,aggs)?;
        self.enter_routine(id, vals, types, Vec::new(), Default::default(), !self.reading.alone.get(), columns, false)
    }

    /// The routine that `b` calls, once its use is allowed, and the values
    /// and types of its arguments.
    pub(super) fn call_arguments(&self, exec: &Execution, b: &Bound, row: &[Value], aggs: &[Value]) -> Result<(u32,Row,Vec<Type>), SqlError> {
        let (id, args) = match &b.kind { Kind::User(id,args) => (*id,args), _ => return Err(invalid()) };
        let f = self.objects.functions.get(&id).ok_or_else(invalid)?;
        self.require(id,if f.procedure {"procedure"} else {"function"},&f.name,"execute")?;
        if f.trigger || f.event { return Err(SqlError::new("0A000","trigger functions can only be called as triggers".to_string())); }
        let mut vals = Vec::new();
        for arg in args { vals.push(eval(exec,arg,row,aggs)?); }
        Ok((id, vals, args.iter().map(|a| a.ty).collect()))
    }

    /// Call a routine that isn't part of an expression: a trigger's function,
    /// which may have transition tables, or a procedure.
    pub(super) fn invoke_with(&self, id: u32, values: Row, types: Vec<Type>, extra: Vec<Var>,
        transitions: transition::Relations) -> Result<Vec<Row>, SqlError> {
        self.enter_routine(id,values,types,extra,transitions,false,Vec::new(),false)
    }

    /// Call the function of a trigger, which `pg_trigger_depth` counts.
    pub(super) fn invoke_trigger(&self, id: u32, extra: Vec<Var>, transitions: transition::Relations) -> Result<Vec<Row>, SqlError> {
        self.enter_routine(id,Vec::new(),Vec::new(),extra,transitions,false,Vec::new(),true)
    }

    /// Relinquish the writer during the call, including on errors. The frame
    /// gets an independent parameter vector and shares the same undo chain.
    /// `within` is set for a call in the middle of a query.
    fn enter_routine(&self, id: u32, values: Row, types: Vec<Type>, extra: Vec<Var>,
        transitions: transition::Relations, within: bool, columns: Vec<plpgsql::Expected>, trigger: bool) -> Result<Vec<Row>, SqlError> {
        if crate::search_triggers::name(id).is_some() {
            return crate::search_triggers::run(self, id, &extra);
        }
        // The caller counts the rows of the result that it keeps.
        let _memory = crate::memory::scope(&self.memory);
        let marker = 0u8;
        let stack = self.stack.enter(&marker)?;
        self.check_cancel()?;
        let mut child = self.callee(stack);
        child.transitions = transitions;
        child.reading.nested |= within;
        if trigger { child.settings.trigger_depth = child.settings.trigger_depth.saturating_add(1); }
        let mut slot = self.batch.try_borrow_mut().map_err(|_| no_transaction())?;
        *child.batch.get_mut() = slot.take();
        let result = child.refresh().and_then(|_| child.invoke_inner(id,values,types,extra,None,Default::default(),columns));
        *slot = child.batch.get_mut().take();
        if result.is_ok() {
            child.settings.settle();
            let (kept,identity) = self.objects.functions.get(&id).map_or((Vec::new(),false),|f| {
                let mut kept: Vec<&str> = f.config.iter().map(|c| c.0.as_str()).collect();
                if f.definer { kept.push("search_path"); }
                let identity = f.definer || kept.iter().any(|n| matches!(*n,"role"|"session_authorization"));
                (kept,identity)
            });
            self.settings.adopt(&child.settings,&kept,identity);
            self.take_back(&child);
        }
        result
    }

    /// The engine that a called routine runs in, still without a transaction.
    pub(super) fn callee(&self, stack: CallStack) -> Engine {
        let mut child = self.schema().0;
        child.settings = self.settings.frame();
        child.settings.forget_touched();
        child.tx_start = self.tx_start;
        child.stmt_start = self.stmt_start;
        child.store = self.store.clone();
        child.replication = self.replication.clone();
        child.admin = self.admin;
        child.cancel = self.cancel.clone();
        child.memory = self.memory.clone();
        child.stack = stack;
        // What a routine does is not part of a rule's own rewriting.
        child.objects.rules.active.clear();
        child.event = self.event.clone();
        child.timing = self.timing.share();
        child.journal = self.journal.clone();
        child.runtime = self.runtime.clone();
        child.edits = self.edits;
        child.reading.nested = self.reading.nested;
        child.plans = self.plans.clone();
        child.temporary.cursors = self.temporary.cursors.clone();
        child.temporary.signals = self.temporary.signals.clone();
        self.hand_over(&mut child);
        child
    }

    fn routine_relation(&self,n:&mut QualifiedName) -> Result<(),SqlError> {
        let t=match self.pinned()? {
            Some(id)=>self.input_table(id)?,
            None=>self.lookup(n)?,
        };
        self.record_binding(t.oid,false)?;
        n.name=t.name.clone();
        n.schema=Some(self.space_name(t.schema).to_string());
        Ok(())
    }

    /// Qualify stored table inputs by their recorded identities, including
    /// subqueries. The normal binder still checks the effective role.
    fn routine_inputs(&self,stmt:&mut Statement) -> Result<(),SqlError> {
        let mut queries=Vec::new();
        let mut exprs=Vec::new();
        let mut extra=Select::default();
        let mut joined=None;
        let mut returning=None;
        match stmt {
            Statement::Select(s)=>queries.push(s),
            Statement::Insert(s)=>{
                self.routine_relation(&mut s.table)?;
                match &mut s.source {
                    InsertSource::Select(q)=>{ queries.push(&mut **q); exprs.extend(s.places.iter_mut().flatten()); }
                    InsertSource::Values(rows)=>exprs.extend(rows.iter_mut().flatten()),
                    _=>{}
                }
                if let Some(c)=&mut s.conflict {
                    exprs.extend(c.assignments.iter_mut().map(|a|&mut a.value));
                    exprs.extend(c.filter.iter_mut());
                }
                returning=Some(&mut s.returning);
            }
            Statement::Update(s)=>{
                self.routine_relation(&mut s.table.name)?;
                exprs.extend(s.assignments.iter_mut().map(|a|&mut a.value));
                exprs.extend(s.filter.iter_mut());
                joined=Some(&mut s.from);
                returning=Some(&mut s.returning);
            }
            Statement::Merge(s)=>{
                self.routine_relation(&mut s.table.name)?;
                exprs.push(&mut s.on);
                for clause in &mut s.clauses {
                    exprs.extend(clause.condition.iter_mut());
                    match &mut clause.action {
                        sql::MergeAction::Update(list)=>exprs.extend(list.iter_mut().map(|a|&mut a.value)),
                        sql::MergeAction::Insert { values: Some(values),.. }=>exprs.extend(values.iter_mut()),
                        _=>{}
                    }
                }
                joined=Some(&mut s.from);
                returning=Some(&mut s.returning);
            }
            Statement::Delete(s)=>{
                self.routine_relation(&mut s.table.name)?;
                exprs.extend(s.filter.iter_mut());
                joined=Some(&mut s.from);
                returning=Some(&mut s.returning);
            }
            _=>{}
        }
        if let Some(items)=returning {
            for item in items { if let SelectItem::Expr { expr,.. }=item { exprs.push(expr); } }
        }
        while let Some(e)=exprs.pop() { views::children(e,&mut exprs,&mut queries); }
        if let Some(from)=joined.as_mut() { extra.from=std::mem::take(*from); }
        queries.push(&mut extra);
        for q in queries {
            for r in views::references(q) { self.routine_relation(&mut r.name)?; }
        }
        if let Some(from)=joined { *from=extra.from; }
        Ok(())
    }

    /// Defaults are caller-evaluated expressions, distinct from routine
    /// bodies. A shadowing helper must not change an omitted argument.
    pub(super) fn argument_default(&self,text:&str,ids:Option<&[u32]>) -> Result<(Bound,Vec<u32>),SqlError> {
        self.stored(ids,|| {
            let Some(Statement::Select(s))=sql::parse_stored(&format!("SELECT ({})",text))?.pop() else { return Err(invalid()); };
            let [SelectItem::Expr { expr,.. }]=s.items.as_slice() else { return Err(invalid()); };
            Binder::query(self,None,"DEFAULT expression").bind(expr)
        })
    }

    /// Keep binding temporaries and the SQL parser off recursive PL/pgSQL
    /// frames. Most invocations supply all arguments.
    fn omitted_argument(&self,a:&plpgsql::Argument) -> Result<Value,SqlError> {
        let b=if a.bindings.is_empty() {
            let mut db = self.schema().0;
            db.stack = self.stack;
            db.argument_default(&a.default,None)?.0
        } else { self.argument_default(&a.default,Some(&a.bindings))?.0 };
        let value=eval(&Execution::new(self),&b,&[],&[])?;
        self.converted(&value,b.ty,a.ty)
    }

    /// A value made of the type `to`, a user type included.
    pub(super) fn converted(&self,value:&Value,from:Type,to:Type) -> Result<Value,SqlError> {
        if matches!(to.element().unwrap_or(to),Type::Named(_)) { return self.named_value(to,value); }
        types::cast_in(value,from,to,self.clock()?)
    }

    fn invoke_sql(&mut self,f:&Routine,args:Vec<Var>) -> Result<Vec<Row>,SqlError> {
        self.sql_arguments = true;
        let mut last = Rows::default();
        let statements = if f.sql_body { sql::parse_stored(&f.body)? } else { sql::parse_in(&f.body,Some(&self.settings.database))? };
        for (i,mut stmt) in statements.into_iter().enumerate() {
            self.parameters(&args);
            if let Some(ids)=f.body_bindings.get(i) {
                let saved=self.begin_bindings(Some(ids),true)?;
                let result=self.routine_inputs(&mut stmt).and_then(|_|self.spi_statement(&stmt));
                last=self.end_bindings(saved,result)?.0;
            } else { last=self.spi_statement(&stmt)?; }
        }
        if f.outputs.is_empty() { return Ok(Vec::new()); }
        if !f.set { last.rows.truncate(1); }
        if matches!(f.outputs.as_slice(), [(_,ty)] if ty.oid() == 2249) { return self.record_results(f,last); }
        let composite = match f.outputs.as_slice() { [(_,ty)] => self.has_fields(*ty), _ => false };
        for row in &mut last.rows {
            if let ([(_,to)],true) = (f.outputs.as_slice(),composite) {
                // The query gives the row as one value, or field by field.
                let whole = match (row.as_slice(),last.columns.as_slice()) {
                    ([v],[(_,from)]) if self.has_fields(*from) || matches!(v,Value::Record(..)) => Some((v.clone(),*from)),
                    _ => None,
                };
                let (source,from) = whole.unwrap_or_else(|| (Value::Record(2249,
                    last.columns.iter().zip(row.iter()).map(|((_,ty),v)| (*ty,v.clone())).collect(),None),Type::Named(2249)));
                *row = vec![self.converted(&source,from,*to)?];
                continue;
            }
            if row.len() != f.outputs.len() { return Err(SqlError::new("42P13","return type mismatch in function declared result".to_string())); }
            for ((v,(_,from)),(_,to)) in row.iter_mut().zip(&last.columns).zip(&f.outputs) {
                *v = self.converted(v,*from,*to)?;
            }
        }
        Ok(last.rows)
    }

    /// Results of a domain type hold its constraints.
    fn check_results(&self,f:&Routine,rows:&[Row]) -> Result<(),SqlError> {
        for (i,((_,ty),d)) in f.outputs.iter().zip(&f.results).enumerate() {
            if d.domain == 0 { continue; }
            for row in rows {
                if let Some(v) = row.get(i) { self.check_typed(d.domain,*ty,v)?; }
            }
        }
        Ok(())
    }

    pub(super) fn invoke_inner(&mut self, id: u32, values: Row, types: Vec<Type>, mut extra: Vec<Var>,
        turn: Option<&mut dyn procedures::Turn>, guard: procedures::Guard, columns: Vec<plpgsql::Expected>)
        -> Result<Vec<Row>, SqlError> {
        let mut f = self.objects.functions.get(&id).cloned().ok_or_else(invalid)?;
        if polymorphic::is(&f) { f = Arc::new(self.instance(&f,&types)?); }
        if !columns.is_empty() { Arc::make_mut(&mut f).columns = columns; }
        self.reading.steady = f.volatility != "volatile";
        let mut args = Vec::new();
        let mut vals = values.into_iter();
        for a in &f.args {
            if a.mode == "out" {
                if f.procedure { vals.next(); }
                continue;
            }
            let value = match vals.next() {
                Some(x) => x,
                None => self.omitted_argument(a)?,
            };
            self.check_typed(a.declared.domain,a.ty,&value)?;
            if f.strict && value.is_null() {
                return Ok(if f.set { Vec::new() } else { vec![vec![Value::Null; f.outputs.len()]] });
            }
            args.push(self.typed_var(&a.name, a.ty, a.declared.domain, value));
        }
        let elevated=f.definer && self.uid()!=self.owner_id(id);
        if f.definer {
            let owner=self.owner_id(id);
            let [login,session,_]=self.settings.identities;
            self.settings.identities=[login,session,owner];
            self.settings.user=self.sec().name(owner).to_string();
            self.settings.is_superuser=self.sec().admin(owner);
            self.settings.restricted=true;
            self.settings.maintaining=false;
        }
        // Do not let an invoker supply the namespace of an elevated call.
        if elevated && !f.config.iter().any(|c| c.0 == "search_path") {
            self.settings.run("set","search_path",Some("pg_catalog"))?;
        }
        self.enter_config(&f.config)?;
        if f.language == "sql" {
            let rows = self.invoke_sql(&f,args)?;
            self.check_results(&f,&rows)?;
            return Ok(rows);
        }
        for ((n,t),d) in f.outputs.iter().zip(&f.results) {
            if !n.is_empty() && !args.iter().any(|a| a.name == *n) { args.push(self.typed_var(n,*t,d.domain,Value::Null)); }
        }
        args.append(&mut extra);
        let program = match self.objects.programs.get(&id) {
            Some(program) => program.clone(),
            None => Arc::new(plpgsql::parse(&f.body)?),
        };
        let signature = self.signature(&f.name,&f.args);
        let rows = plpgsql::execute(&mut procedures::Session::new(self,turn,guard),&program,args,&f,&signature)?;
        self.check_results(&f,&rows).map_err(|mut e| {
            e.context = Some(format!("PL/pgSQL function {} while casting return value to function's return type",signature));
            e
        })?;
        Ok(rows)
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
    /// Counts the changes of definitions, whichever frame makes them.
    edits: Arc<AtomicUsize>,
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

    /// A notice raised by a built-in function.
    pub(super) fn note(&self, message: String) {
        let error = SqlError::new("00000", message);
        self.runtime.notices.lock().unwrap_or_else(|e| e.into_inner()).push(Notice { severity:"NOTICE",error });
    }

    /// Sends a NOTICE from code that only reads the engine.
    pub(crate) fn inform(&self, error: SqlError) {
        self.runtime.notices.lock().unwrap_or_else(|e| e.into_inner()).push(Notice { severity:"NOTICE",error });
    }

    pub(crate) fn notice_count(&self) -> usize {
        self.runtime.notices.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    /// Takes the positions off the notices after the first `from`, for those that a text of its
    /// own raised.
    pub(crate) fn unplace_notices(&self, from: usize) {
        let mut all = self.runtime.notices.lock().unwrap_or_else(|e| e.into_inner());
        for notice in all.iter_mut().skip(from) {
            notice.error.position = None;
        }
    }

    /// Pass on what a statement run for another one said.
    pub(super) fn keep_notices(&self, notices: Vec<Notice>) {
        self.runtime.notices.lock().unwrap_or_else(|e| e.into_inner()).extend(notices);
    }

    pub(super) fn remark(&self, error: SqlError) {
        self.runtime.notices.lock().unwrap_or_else(|e| e.into_inner()).push(Notice { severity:"NOTICE",error });
    }

    pub(super) fn warn(&self, error: SqlError) {
        self.runtime.notices.lock().unwrap_or_else(|e| e.into_inner()).push(Notice { severity:"WARNING",error });
    }

    /// This engine is about to change its definitions.
    pub(super) fn invalidate(&mut self) {
        let before = self.runtime.edits.fetch_add(1,Order::Relaxed);
        // What a called routine changed is still to be loaded.
        if self.edits == before { self.edits = before.wrapping_add(1); }
        self.forget_plans();
    }

    /// The definitions are those of the transaction now.
    pub(super) fn current(&mut self) {
        self.edits = self.runtime.edits.load(Order::Relaxed);
        self.forget_plans();
    }

    /// See the changes of definitions made by the routines called so far.
    pub(super) fn refresh(&mut self) -> Result<(),SqlError> {
        self.absorb();
        if self.edits == self.runtime.edits.load(Order::Relaxed) { return Ok(()); }
        self.reload_transaction()
    }

    fn forget_plans(&mut self) {
        self.changed_catalog=true;
        self.runtime.generation.fetch_add(1,Order::Relaxed);
        if self.stack.base.is_some() { self.runtime.changed.store(true, Order::Relaxed); }
        self.plans.0.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }

    pub(super) fn parameters(&mut self, vars: &[Var]) -> Vec<(String,u32)> {
        let mut shape = Vec::new();
        let mut values = Vec::new();
        // One parameter for each variable, so that `$n` counts them, and
        // then one for each field of those that have fields.
        for v in vars {
            let oid = if builtin_domains::is(v.domain) { builtin_domains::wire_oid(v.domain,v.ty.element().is_some()) } else { v.ty.oid() };
            shape.push((v.name.clone(),oid));
            values.push(v.whole());
        }
        for v in vars {
            for f in v.fields.iter().flatten() {
                shape.push((format!("{}.{}", v.name, f.name), f.ty.oid()));
                values.push(f.value.clone());
            }
        }
        self.locals = shape.iter().map(|(n,_)| n.clone()).collect();
        self.params = Some(params::Parameters::new(shape.iter().map(|(_,t)| *t).collect(),values));
        shape
    }

    fn spi_select(&mut self, plan: &query::Plan) -> Result<Rows, SqlError> {
        let columns = plan.targets.iter().map(|t| (t.name.clone(),t.bound.ty)).collect();
        let rows = self.select_advanced(plan)?;
        Ok(Rows { columns, count: rows.len(), rows })
    }

    pub(super) fn spi_statement(&mut self, stmt: &Statement) -> Result<Rows, SqlError> {
        match stmt {
            Statement::Select(s) => {
                let plan = self.plan(s,None,None)?;
                return self.spi_select(&plan);
            }
            _ => {}
        }
        if let Some(tag) = procedures::control(stmt) {
            return Err(SqlError::new("0A000",if self.sql_arguments { format!("{} is not allowed in an SQL function",tag) }
                else { "unsupported transaction command in PL/pgSQL".to_string() }));
        }
        self.advance()?;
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
        // A routine always runs inside of a transaction, so that's no news.
        for n in result.notices.into_iter().filter(|n| n.error.code != "25P01") { self.notice(n.severity, n.error); }
        Ok(r)
    }

    /// Keep the statement and plan construction temporaries off the stack
    /// during execution. Cached recursive calls only need the shared plan.
    fn prepare_spi(&self, stmt: Statement) -> Result<Arc<Prepared>,SqlError> {
        Ok(Arc::new(match stmt {
            Statement::Select(s) => Prepared::Select(self.plan(&s,None,None)?),
            Statement::Insert(s) if self.ruled(&s.table,crate::rules::INSERT)?.is_some() => Prepared::Command(Statement::Insert(s)),
            Statement::Update(s) if self.ruled(&s.table.name,crate::rules::UPDATE)?.is_some() => Prepared::Command(Statement::Update(s)),
            Statement::Delete(s) if self.ruled(&s.table.name,crate::rules::DELETE)?.is_some() => Prepared::Command(Statement::Delete(s)),
            Statement::Insert(s) => {
                let plan = self.bind_insert(&s)?;
                Prepared::Insert(s,plan)
            }
            Statement::Update(s) if current_of::named(&s.filter).is_none() && !crate::sets_convalidated(&s) => {
                let (filter,values) = self.bind_update(&s)?;
                Prepared::Update(s,filter,values)
            }
            Statement::Delete(s) if current_of::named(&s.filter).is_none() => {
                let filter = self.bind_delete(&s)?;
                Prepared::Delete(s,filter)
            }
            other => Prepared::Command(other),
        }))
    }

    fn spi_query(&mut self, text: &str, vars: &[Var], dynamic: bool) -> Result<Rows, SqlError> {
        let _memory = crate::memory::scope(&self.memory);
        let shape = self.parameters(vars);
        let key = (self.runtime.generation.load(Order::Relaxed),format!("{}:{:?}:{}\0{}",self.uid(),self.path_ids(true),self.transitions.shape(),text),shape);
        let cached = if dynamic { None } else {
            self.plans.0.lock().unwrap_or_else(|e| e.into_inner()).get(&key).cloned()
        };
        let plan = if let Some(p) = cached { p } else {
            let mut last = Rows::default();
            let mut statements = sql::parse_in(text,Some(&self.settings.database))?.into_iter().peekable();
            while let Some(stmt) = statements.next() {
                if dynamic && procedures::control(&stmt).is_some() {
                    return Err(SqlError::new("0A000", "EXECUTE of transaction commands is not implemented".to_string()));
                }
                if statements.peek().is_some() || dynamic {
                    last = self.spi_statement(&stmt)?;
                    continue;
                }
                let p = self.prepare_spi(stmt)?;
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
        match p {
            Prepared::Select(plan) => return self.spi_select(plan),
            Prepared::Command(stmt) => return self.spi_statement(stmt),
            _ => self.advance()?,
        }
        let result = match p {
            Prepared::Select(_) | Prepared::Command(_) => return Err(invalid()),
            // A rule may have been made since the statement was bound.
            Prepared::Insert(s,plan) => match self.ruled(&s.table,crate::rules::INSERT)? {
                Some(_) => self.insert(s)?,
                None => self.insert_bound(s,plan)?,
            },
            Prepared::Update(s,filter,values) => match self.ruled(&s.table.name,crate::rules::UPDATE)? {
                Some(_) => self.update(s)?,
                None => self.update_bound(s,filter,values)?,
            },
            Prepared::Delete(s,filter) => match self.ruled(&s.table.name,crate::rules::DELETE)? {
                Some(_) => self.delete(s)?,
                None => self.delete_bound(s,filter)?,
            },
        };
        self.spi_result(result)
    }
}

impl Spi for Engine {
    fn hold(&mut self, rows: &[Vec<Value>]) -> Result<usize, SqlError> {
        let bytes = crate::memory::rows_bytes(rows);
        self.memory.add(bytes)?;
        Ok(bytes)
    }
    fn release(&mut self, bytes: usize) { self.memory.sub(bytes); }

    fn portal(&mut self) { self.temporary.cursors.count_unnamed(); }

    type Mark = (store::Mark, Settings, constraints::Moment, (u64, signals::Mark, u64), usize);
    fn query(&mut self, text: &str, vars: &[Var], dynamic: bool) -> Result<Rows, SqlError> {
        let saved = self.params.take();
        let names = std::mem::take(&mut self.locals);
        let result = self.spi_query(text,vars,dynamic).and_then(|rows| self.refresh().map(|_| rows));
        if result.is_ok() { self.settings.settle(); } else { self.settings.discard_live(); }
        self.params = saved;
        self.locals = names;
        result
    }

    fn call(&mut self, text: &str, vars: &[Var]) -> Result<(Rows, Vec<String>), SqlError> {
        procedures::Session::new(self,None,Default::default()).call(text,vars)
    }

    fn place(&mut self, base: &str, path: &str, value: &str, vars: &[Var]) -> Result<Rows, SqlError> {
        let saved = self.params.take();
        let names = std::mem::take(&mut self.locals);
        self.parameters(vars);
        let (row, name) = match base.split_once('.') { Some((row, name)) => (Some(row), name), None => (None, base) };
        let result = sql::parse_place(row, name, path, value).and_then(|s| self.prepare_spi(Statement::Select(s))).and_then(|p| self.prepared(&p));
        self.params = saved;
        self.locals = names;
        result
    }

    fn open(&mut self, name: Option<&str>, text: &str, vars: &[Var], dynamic: bool, scroll: Option<bool>) -> Result<String, SqlError> {
        let saved = self.params.take();
        let names = std::mem::take(&mut self.locals);
        self.parameters(vars);
        let result = sql::parse_in(text,Some(&self.settings.database)).and_then(|statements| match statements.as_slice() {
            [statement] => self.advance().and_then(|_| self.open_query(name,text,statement,scroll)),
            _ => Err(SqlError::new("42P11", if dynamic { "cannot open multi-query plan as cursor" }
                else { "syntax error in cursor query" }.to_string())),
        });
        self.params = saved;
        self.locals = names;
        result
    }

    fn fetch(&mut self, name: &str, direction: sql::FetchDirection, is_move: bool) -> Result<Rows, SqlError> {
        self.temporary.cursors.step(name,direction,is_move)
    }

    fn close(&mut self, name: &str) -> Result<(), SqlError> { self.close_cursor(Some(name)).map(|_| ()) }

    fn declare(&self, name: &str, spec: &str) -> Result<Var, SqlError> { self.declare_var(name,spec) }

    fn assign_row(&self, var: &mut Var, from: Type, value: &Value) -> Result<(), SqlError> { self.assign_fields(var,from,value) }

    fn fields(&self, ty: Type) -> Option<Vec<Var>> { self.field_vars(ty) }

    fn domain(&self,id: u32,v: &Value) -> Result<(),SqlError> { self.check_domain(id,v) }
    fn input(&self,id: u32,array: bool,v: &Value) -> Result<Option<Value>,SqlError> {
        if !builtin_domains::is(id) { return Ok(None); }
        self.builtin_value(id,array,v).map(Some)
    }

    fn coerce(&self, value: &Value, from: Type, to: Type, modifier: Option<usize>) -> Result<Value, SqlError> {
        let clock = self.clock()?;
        if matches!(to,Type::Named(_)) { return self.named_value(to,value); }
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

    fn mark(&self) -> Result<Self::Mark, SqlError> { Ok((self.tx()?.mark(),self.settings.clone(),self.timing.moment(exclusion::enter(self)),(self.temporary.cursors.mark(),self.temporary.signals.mark(),self.temporary.large.mark()),self.journal.mark())) }
    fn rollback(&mut self, mark: Self::Mark) -> Result<(), SqlError> {
        self.batch.get_mut().as_mut().ok_or_else(no_transaction)?.rollback_to(mark.0)?;
        self.journal.rewind(mark.4);
        // The handler continues outside the exception block.
        self.timing.rewind(&mark.2);
        exclusion::leave(self,mark.2.exclusion,mark.2.exclusion.0);
        self.settings = mark.1;
        self.temporary.cursors.rewind((mark.3).0);
        self.temporary.large.rewind((mark.3).2);
        self.temporary.signals.rewind((mark.3).1);
        self.reload_transaction()
    }
    fn check(&self) -> Result<(), SqlError> { self.check_cancel() }
    fn notice(&mut self, severity: &'static str, error: SqlError) {
        self.runtime.notices.lock().unwrap_or_else(|e| e.into_inner()).push(Notice { severity,error });
    }
}
