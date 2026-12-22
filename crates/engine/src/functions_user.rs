//! Durable routines and the SQL execution interface for procedural code.
//! Metadata records are versioned independently of table definitions.
use super::*;
use plpgsql::{parse_utility, Routine, Rows, Spi, Trigger, Utility, Var};
pub(super) use signature::inputs;
use signature::quoted_type;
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
    base: Option<usize>,
    budget: usize,
}

impl Default for CallStack {
    fn default() -> Self {
        Self { base: None, budget: 1024 * 1024 }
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
    pub types: BTreeMap<u32,named::Named>,
    pub security: roles::Security,
    pub functions: BTreeMap<u32, Arc<Routine>>,
    programs: BTreeMap<u32, Arc<plpgsql::Program>>,
    legacy: Vec<u32>,
    pub triggers: BTreeMap<u32, (Trigger, String)>,
    pub statistics: statistics::Statistics,
}

fn invalid() -> SqlError { SqlError::new("XX001", "invalid routine catalog entry".to_string()) }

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
        let mut bindings=Vec::new();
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
                if f.args.iter().map(|a| &a.declared).chain(&f.results).any(|d| !d.name.is_empty()) { return Err(invalid()); }
                if !bindings.is_empty() {
                    let mut parts=bindings.iter().skip(1);
                    for arg in &mut f.args {
                        if !arg.default.is_empty() {
                            arg.bindings=read_bindings(&mut parts)?;
                        }
                    }
                    if f.sql_body {
                        for _ in sql::parse(&f.body)? { f.body_bindings.push(read_bindings(&mut parts)?); }
                    }
                    if parts.next().is_some() { return Err(invalid()); }
                }
                f.name = qualified(&f.name).name;
                f.schema = parent;
                self.install(oid, f)?;
            }
            Utility::Trigger(mut t) if tag != ROUTINE => {
                t.enabled = tag == ENABLED;
                t.bindings=bindings;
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
        for (t,_) in self.triggers.values_mut() {
            if t.function_oid == 0 {
                t.table_oid = tables.get(&qualified(&t.table).name).ok_or_else(invalid)?.oid;
                t.function_oid = self.functions.iter().find(|(_,f)| f.schema == 2200 &&
                    f.name == qualified(&t.function).name && f.args.is_empty()).map(|(&id,_)| id).ok_or_else(invalid)?;
            }
            let builtin = matches!(t.function_oid, crate::search_triggers::UPDATE | crate::search_triggers::UPDATE_COLUMN);
            if !tables.values().any(|r| r.oid == t.table_oid) ||
                !builtin && !self.functions.get(&t.function_oid).map_or(false, |f| f.trigger) { return Err(invalid()); }
        }
        Ok(())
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

/// SQL identifiers cannot contain NUL, even when quoted.
fn qualified(name: &str) -> QualifiedName {
    let (schema,local) = name.split_once('\0').map_or((None,name),|(s,n)| (Some(s.to_string()),n));
    QualifiedName { name:local.to_string(),schema,position:0 }
}

impl Engine {
    /// Persist the links before a legacy table can move out of public.
    pub(super) fn upgrade_triggers(&mut self) -> Result<(),SqlError> {
        for oid in std::mem::take(&mut self.objects.legacy) {
            let (t,source) = self.objects.triggers.get(&oid).cloned().ok_or_else(invalid)?;
            let kind = if t.enabled { ENABLED } else { DISABLED };
            self.save_object(Some(oid),kind,t.table_oid,t.function_oid,&source,&t.bindings)?;
        }
        Ok(())
    }

    /// The implicit pg_catalog precedes user overloads with the same
    /// signature. Explicit placement in search_path can reverse the order.
    pub(super) fn user_call(&self, name:&str, args:&[Bound]) -> Result<bool,SqlError> {
        let user=match self.pinned()? {
            Some(id) => id!=0,
            None => self.resolve_call(name,args),
        };
        if !user { self.record_binding(0,false)?; }
        Ok(user)
    }

    fn resolve_call(&self, name:&str, args:&[Bound]) -> bool {
        if name.contains('\0') { return true; }
        if !self.objects.functions.values().any(|f| f.name==name) { return false; }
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
                (!builtin || score(f,args,false,false,&|t| self.has_fields(t)).is_some())) { return true; }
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
        let stored = self.resolve_routine(&mut f,src)?;
        f.name = n.name;
        let args = inputs(&f.args);
        let mut id = None;
        for (&oid, other) in &self.objects.functions {
            if other.schema != f.schema || other.name != f.name || inputs(&other.args) != args { continue; }
            if !f.replace {
                return Err(SqlError::new("42723", format!("function \"{}\" already exists with same argument types", f.name)));
            }
            if other.procedure != f.procedure || other.outputs != f.outputs || other.set != f.set || other.trigger != f.trigger
                || other.results.iter().map(|d| d.domain).ne(f.results.iter().map(|d| d.domain)) {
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
        let mut bindings=Vec::new();
        for arg in &mut f.args {
            if !arg.default.is_empty() {
                arg.bindings=self.argument_default(&arg.default,None)?.1;
                append_bindings(&mut bindings,&arg.bindings)?;
            }
        }
        if f.sql_body {
            // SQL-standard RETURN / BEGIN ATOMIC bodies are parsed at
            // definition. Quoted SQL and PL/pgSQL retain runtime lookup.
            let mut db=self.schema().0;
            db.settings=self.settings.clone();
            db.sql_arguments=true;
            let vars=f.args.iter().filter(|a|a.mode!="out").map(|a|self.typed_var(&a.name,a.ty,a.declared.domain,Value::Null)).collect::<Vec<_>>();
            db.parameters(&vars);
            for mut stmt in sql::parse(&f.body)? {
                let saved=db.begin_bindings(None,true)?;
                db.routine_inputs(&mut stmt)?;
                db.analyze(&stmt)?;
                // modify() binds the joined sources for its physical scan.
                let from=match &stmt { Statement::Update(s)=>Some(&s.from),Statement::Delete(s)=>Some(&s.from),_=>None };
                if let Some(from)=from { join::bind_from(&db,&Scope::default(),from,None)?; }
                if let Statement::Merge(s)=&stmt { join::bind_from(&db,&Scope::default(),&s.from,None)?; }
                let ids=db.end_bindings(saved,Ok(()))?.1;
                append_bindings(&mut bindings,&ids)?;
                f.body_bindings.push(ids);
            }
        }
        let oid = self.save_object(id, ROUTINE, f.schema, 0, &stored,&bindings)?;
        let tag = if f.procedure { "CREATE PROCEDURE" } else { "CREATE FUNCTION" };
        if id.is_none() { self.initial_acl(oid,"function",f.schema,self.uid())?; }
        self.objects.install(oid, f)?;
        Ok(QueryResult::command(tag.to_string()))
    }

    pub(super) fn remove_triggers(&mut self, table: u32, name: Option<&str>) -> Result<(), SqlError> {
        let ids: Vec<_> = self.objects.triggers.iter().filter(|(_, (t,_))| t.table_oid == table && name.map_or(true, |s| s == t.name))
            .map(|(&id,_)| id).collect();
        for id in ids {
            self.batch.get_mut().as_mut().ok_or_else(no_transaction)?.catalog_delete(id)?;
            self.objects.triggers.remove(&id);
        }
        Ok(())
    }

    /// `DROP FUNCTION | PROCEDURE | ROUTINE`. Every entry is looked up before
    /// any is dropped, so the statement is all or nothing.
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
            changed.push((id,now,out));
        }
        for (id,t,src) in changed {
            self.save_object(Some(id),if t.enabled { ENABLED } else { DISABLED },table,t.function_oid,&src,&t.bindings)?;
            self.objects.triggers.insert(id,(t,src));
        }
        Ok(())
    }

    fn drop_routine(&mut self, proc_: Option<bool>, missing: bool, targets: Vec<(String,Option<Vec<plpgsql::Argument>>)>,
                    cascade: bool) -> Result<QueryResult, SqlError> {
        let kind = match proc_ { Some(true) => "procedure", Some(false) => "function", None => "routine" };
        // PostgreSQL's lookup errors call a routine a function.
        let looked_up = if proc_ == Some(true) { "procedure" } else { "function" };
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
            let candidates = self.candidates(&raw)?;
            let name = namespace::display_name(&qualified(&raw));
            let wanted = |f: &Routine| proc_.map_or(true, |p| p == f.procedure);
            // An argument list picks among all routines; a bare name only
            // among those of the requested kind.
            let mut found = self.objects.functions.iter().filter(|(id, f)| candidates.contains(id) && match &args {
                Some(a) => inputs(a) == inputs(&f.args),
                None => wanted(f),
            });
            let sig = args.as_ref().map(|a| self.signature(&name, a));
            let Some((&id, f)) = found.next() else {
                if missing {
                    let sig = sig.unwrap_or_else(|| format!("{}()", name));
                    result = result.with_notice("NOTICE", SqlError::new("00000",
                        format!("{} {} does not exist, skipping", kind, sig)));
                    continue;
                }
                let mut e = SqlError::new("42883", match sig {
                    Some(sig) => format!("{} {} does not exist", looked_up, sig),
                    None => format!("could not find a {} named \"{}\"", looked_up, name),
                });
                e.hint = Some(String::new());
                return Err(e);
            };
            if found.next().is_some() {
                let mut e = SqlError::new("42725", format!("{} name \"{}\" is not unique", kind, name));
                e.hint = Some(format!("Specify the argument list to select the {} unambiguously.", kind));
                return Err(e);
            }
            if !wanted(f) {
                return Err(SqlError::new("42809", format!("{} is not a {}", sig.unwrap_or_default(), kind)));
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

    pub(super) fn delete_function(&mut self, id: u32) -> Result<(),SqlError> {
        let deps: Vec<_> = self.objects.triggers.values().filter(|(t,_)| t.function_oid == id)
            .map(|(t,_)| (t.table_oid,t.name.clone())).collect();
        for (table,name) in deps { self.remove_triggers(table,Some(&name))?; }
        self.batch.get_mut().as_mut().ok_or_else(no_transaction)?.catalog_delete(id)?;
        self.remove_acl(id)?;
        self.objects.functions.remove(&id);
        self.objects.programs.remove(&id);
        Ok(())
    }

    /// "function f(integer)", as dependency reports name a routine.
    pub(super) fn routine_label(&self, id: u32) -> String {
        let Some(f) = self.objects.functions.get(&id) else { return String::new(); };
        // PostgreSQL calls a procedure a function here too.
        format!("function {}",self.signature(&self.reg_name(24,id),&f.args))
    }

    pub(super) fn utility(&mut self, src: &str) -> Result<QueryResult, SqlError> {
        let mut cursor = plpgsql::Cursor::new(src)?;
        if let Some(result) = self.security_command(&mut cursor)? {
            if cursor.word(0) != "" { return Err(cursor.bad()); }
            return Ok(result);
        }
        let utility = parse_utility(src)?;
        self.check_write(match &utility {
            Utility::Do(_) => "",
            Utility::Create(f) => if f.procedure { "CREATE PROCEDURE" } else { "CREATE FUNCTION" },
            Utility::Drop(proc_, ..) => match proc_ {
                Some(true) => "DROP PROCEDURE", Some(false) => "DROP FUNCTION", None => "DROP ROUTINE",
            },
            Utility::Trigger(_) => "CREATE TRIGGER",
            Utility::DropTrigger(..) => "DROP TRIGGER",
            Utility::Enable(..) => "ALTER TABLE",
            Utility::Owner(proc_,..) => if *proc_ {"ALTER PROCEDURE"} else {"ALTER FUNCTION"},
        })?;
        match utility {
            Utility::Create(f) => self.create_routine(f, src),
            Utility::Drop(proc_, missing, targets, cascade) => self.drop_routine(proc_, missing, targets, cascade),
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
            Utility::Trigger(mut t) => {
                let table = self.writable(&qualified(&t.table))?;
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
                    t.bindings=self.bind_when(table,&t,None)?.1;
                }
                let id = self.objects.triggers.iter().find(|(_, (other,_))| t.name == other.name && t.table_oid == other.table_oid)
                    .map(|(&id,_)| id);
                if id.is_some() && !t.replace {
                    return Err(SqlError::new("42710", format!("trigger \"{}\" for relation \"{}\" already exists", t.name, t.table)));
                }
                let id = self.save_object(id, ENABLED, t.table_oid, t.function_oid, src,&t.bindings)?;
                self.objects.triggers.insert(id, (t, src.to_string()));
                Ok(QueryResult::command("CREATE TRIGGER".to_string()))
            }
            Utility::DropTrigger(missing, name, table) => {
                let result = QueryResult::command("DROP TRIGGER".to_string());
                let oid = self.writable(&qualified(&table))?.oid;
                self.require_owner(oid,"table",&table)?;
                if !self.objects.triggers.values().any(|(t,_)| t.name == name && t.table_oid == oid) {
                    let msg = format!("trigger \"{}\" for table \"{}\" does not exist", name, table);
                    if missing { return Ok(result.with_notice("NOTICE", SqlError::new("00000", format!("{}, skipping", msg)))); }
                    return Err(SqlError::new("42704", msg));
                }
                self.remove_triggers(oid, Some(&name))?;
                Ok(result)
            }
            Utility::Owner(proc_,name,mut args,owner) => {
                self.resolve_arguments(&mut args,false)?;
                let ids = self.candidates(&name)?;
                let kind = if proc_ {"PROCEDURE"} else {"FUNCTION"};
                if !self.objects.functions.iter().any(|(id,f)| ids.contains(id) && f.procedure==proc_ && inputs(&args)==inputs(&f.args)) {
                    return Err(SqlError::new("42883",format!("{} {} does not exist",kind,namespace::display_name(&qualified(&name)))));
                }
                let (&id,f)=self.objects.functions.iter().find(|(id,f)|ids.contains(id) && f.procedure==proc_ && inputs(&args)==inputs(&f.args)).ok_or_else(invalid)?;
                self.change_owner(id,if proc_ {"procedure"} else {"function"},&f.name.clone(),&owner,f.schema)?;
                Ok(QueryResult::command(format!("ALTER {}",kind)))
            }
            Utility::Enable(table, name, enabled) => {
                let relation = self.writable(&qualified(&table))?.oid;
                self.require_owner(relation,"table",&table)?;
                let all = matches!(name.as_str(), "all" | "user");
                let mut changed = Vec::new();
                for (&id,(t,source)) in &mut self.objects.triggers {
                    if t.table_oid == relation && (all || t.name == name) {
                        t.enabled = enabled;
                        changed.push((id,t.function_oid,source.clone(),t.bindings.clone()));
                    }
                }
                if !all && changed.is_empty() {
                    return Err(SqlError::new("42704", format!("trigger \"{}\" for table \"{}\" does not exist", name, table)));
                }
                for (id,fid,source,bindings) in changed { self.save_object(Some(id), if enabled { ENABLED } else { DISABLED }, relation, fid, &source,&bindings)?; }
                Ok(QueryResult::command("ALTER TABLE".to_string()))
            }
        }
    }
}

/// Prefer exact matches, then preferred types, then text for unknown strings.
/// Keep ties ambiguous. OUT-only positions are present in CALL, absent in SELECT.
/// Whether a pin still names this function as it is. One that a client wrote
/// itself must not bind arguments or a result of other types.
pub(super) fn fits(f: &Routine, pin: &literals::Pin) -> bool {
    let types: Vec<Type> = f.args.iter().filter(|a| a.mode != "out").map(|a| a.ty).collect();
    if f.procedure || f.set || f.outputs.first().map_or(Type::Text, |o| o.1) != pin.result { return false; }
    match pin.pack {
        None => pin.arguments.len() <= types.len() && pin.arguments.iter().zip(&types).all(|(a,b)| a == b),
        Some(n) => n.checked_add(1) == Some(types.len()) && n < pin.arguments.len()
            && f.args.iter().any(|a| a.mode == "variadic") && pin.arguments.iter().enumerate().all(|(i,a)| {
                let t = types.get(i.min(n)).copied();
                Some(*a) == if i < n { t } else { t.and_then(Type::element) }
            }),
    }
}

/// How well a routine takes these arguments. A parameter of the argument's
/// own type beats one of a domain over it, and `composite` says whether a
/// record can convert to a parameter's type.
fn score(f: &Routine, args: &[Bound], procedure: bool, explicit: bool, composite: &dyn Fn(Type) -> bool)
    -> Option<((usize,usize,usize,bool),Vec<Type>)> {
    let params: Vec<_> = f.args.iter().filter(|a| procedure || a.mode != "out").collect();
    let variadic = params.last().map_or(false, |a| a.mode == "variadic");
    if explicit && (!variadic || params.len() != args.len()) { return None; }
    if !variadic && args.len() > params.len() || params.iter().skip(args.len()).any(|a| a.default.is_empty()) {
        return None;
    }
    let mut exact = 0usize;
    let mut preferred = 0usize;
    let mut strings = 0usize;
    let mut types = Vec::new();
    for (i,b) in args.iter().enumerate() {
        let a = params.get(i).or_else(|| params.last())?;
        let t = if a.mode == "variadic" && !explicit { a.ty.element()? } else { a.ty };
        if b.ty == t { exact = exact.saturating_add(if a.declared.domain == 0 { 2 } else { 1 }); }
        else if b.ty == Type::Named(2249) && composite(t) {}
        else if b.ty != Type::Unknown && !bind::implicit_cast(b.ty, t) { return None; }
        else if b.ty == Type::Unknown {
            if t.is_text() { strings = strings.saturating_add(if t == Type::Text { 2 } else { 1 }); }
        } else if matches!(t, Type::Float8 | Type::Text) { preferred = preferred.saturating_add(1); }
        types.push(t);
    }
    Some(((exact,preferred,strings,!variadic),types))
}

impl Engine {
    pub(super) fn bind_user(&self, binder: &mut Binder, name: &str, source: &[sql::Expr], args: Vec<Bound>, at: usize, procedure: bool)
        -> Result<Bound, SqlError> {
        let explicit = matches!(source.last().map(|a| &a.kind),
            Some(ExprKind::Function { name, .. }) if name == "\0variadic");
        let ids = match self.pinned()? {
            Some(id) => {
                let f=self.objects.functions.get(&id).ok_or_else(invalid)?;
                if f.name!=qualified(name).name { return Err(invalid()); }
                vec![id]
            }
            None => self.candidates(name).map_err(|e| e.or_at(at))?,
        };
        let label = namespace::display_name(&qualified(name));
        let name = label.as_str();
        let mut choices = Vec::new();
        for (&oid,f) in &self.objects.functions {
            if !ids.contains(&oid) || f.procedure != procedure { continue; }
            if let Some((rank,types)) = score(f,&args,procedure,explicit,&|t| self.has_fields(t)) { choices.push((rank,oid,types)); }
        }
        choices.sort_by(|x,y| x.0.cmp(&y.0));
        let labels = || args.iter().map(|b| self.type_name(b.ty)).collect::<Vec<_>>().join(", ");
        let (rank,oid,types) = choices.pop().ok_or_else(|| {
            let mut e = bind::not_exist_function(name,&args,at);
            if args.iter().any(|b| matches!(b.ty.element().unwrap_or(b.ty),Type::Named(_))) {
                e.message = format!("function {}({}) does not exist",name,labels());
            }
            if procedure { e.message = e.message.replacen("function", "procedure", 1); }
            e
        })?;
        if choices.last().map_or(false, |c| c.0 == rank) {
            let mut e = SqlError::at("42725", format!("function {}({}) is not unique", name, labels()), at);
            e.hint = Some("Could not choose a best candidate function. You might need to add explicit type casts.".to_string());
            return Err(e);
        }
        let f = self.objects.functions.get(&oid).ok_or_else(invalid)?;
        let pack = f.args.iter().filter(|a| procedure || a.mode != "out").position(|a| a.mode == "variadic")
            .filter(|&i| !explicit && i < types.len());
        self.check_constants(f,&args,&types,procedure)?;
        let pin = literals::Pin { oid,result: f.outputs.first().map_or(Type::Text, |o| o.1),arguments: types,pack };
        let call = binder.pinned_call(&pin,args,at)?;
        self.note_call(at,&pin);
        self.record_binding(oid,true)?;
        if !self.defining_view.get() {
            self.require(oid,if f.procedure {"procedure"} else {"function"},&f.name,"execute")?;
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
            if a.declared.domain != 0 && b.ty == Type::Unknown {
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
            return self.parameter(i.saturating_add(1),pos).map(Some);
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

    fn procedure(&self, e: &sql::Expr) -> Result<Bound, SqlError> {
        if let ExprKind::Function { name, args, .. } = &e.kind {
            let mut binder = Binder::query(self,None,"CALL");
            let mut values = Vec::new();
            for a in args { values.push(binder.bind(a)?); }
            return self.bind_user(&mut binder,name,args,values,e.position,true);
        }
        Err(SqlError::new("42601", "expected procedure call".to_string()))
    }

    fn outputs(&self, b: &Bound) -> Result<&[(String,Type)], SqlError> {
        match b.kind {
            Kind::User(id,_) => self.objects.functions.get(&id).map(|f| f.outputs.as_slice()).ok_or_else(invalid),
            _ => Err(SqlError::new("0A000", "functions in FROM is not supported yet".to_string())),
        }
    }

    /// The fields that a function in FROM expands into, if its one result is
    /// composite.
    pub(super) fn function_record(&self, b: &Bound) -> Vec<rows::Field> {
        let Kind::User(id,_) = b.kind else { return Vec::new(); };
        let Some(f) = self.objects.functions.get(&id) else { return Vec::new(); };
        match (f.outputs.as_slice(),f.results.first()) {
            ([(_,ty)],Some(d)) if d.domain == 0 && self.has_fields(*ty) => self.row_columns(ty.oid()).unwrap_or_default(),
            _ => Vec::new(),
        }
    }

    pub(super) fn function_columns(&self, b: &Bound, alias: &str) -> Result<Vec<join::Slot>,SqlError> {
        let record = self.function_record(b);
        if !record.is_empty() {
            return Ok(record.iter().map(|f| join::Slot { wire: None, name: f.name.clone(), table: alias.to_string(),
                ty: f.ty, typmod: -1, origin: None }).collect());
        }
        Ok(self.outputs(b)?.iter().map(|(n,ty)| join::Slot { wire: None,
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
        self.require(id,if f.procedure {"procedure"} else {"function"},&f.name,"execute")?;
        if f.trigger { return Err(SqlError::new("0A000","trigger functions can only be called as triggers".to_string())); }
        let mut vals = Vec::new();
        for arg in args { vals.push(eval(exec,arg,row,aggs)?); }
        self.invoke(id, vals, Vec::new())
    }

    /// Relinquish the writer during the call, including on errors. The frame
    /// gets an independent parameter vector and shares the same undo chain.
    pub(super) fn invoke(&self, id: u32, values: Row, extra: Vec<Var>) -> Result<Vec<Row>, SqlError> {
        if matches!(id, crate::search_triggers::UPDATE | crate::search_triggers::UPDATE_COLUMN) {
            return crate::search_triggers::run(self, id, &extra);
        }
        let marker = 0u8;
        let stack = self.stack.enter(&marker)?;
        self.check_cancel()?;
        let mut child = self.schema().0;
        child.settings = self.settings.frame();
        child.tx_start = self.tx_start;
        child.stmt_start = self.stmt_start;
        child.store = self.store.clone();
        child.replication = self.replication.clone();
        child.admin = self.admin;
        child.cancel = self.cancel.clone();
        child.stack = stack;
        child.runtime = self.runtime.clone();
        child.plans = self.plans.clone();
        child.temporary.cursors = self.temporary.cursors.clone();
        child.temporary.signals = self.temporary.signals.clone();
        let mut slot = self.batch.try_borrow_mut().map_err(|_| no_transaction())?;
        *child.batch.get_mut() = slot.take();
        let result = child.invoke_inner(id,values,extra);
        *slot = child.batch.get_mut().take();
        if result.is_ok() {
            child.settings.settle();
            let (path,definer) = self.objects.functions.get(&id).map_or((false,false),|f| (f.path.is_some() || f.definer,f.definer));
            self.settings.adopt(&child.settings,path,definer);
        }
        result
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
                    InsertSource::Select(q)=>queries.push(&mut **q),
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
    fn argument_default(&self,text:&str,ids:Option<&[u32]>) -> Result<(Bound,Vec<u32>),SqlError> {
        self.stored(ids,|| {
            let Some(Statement::Select(s))=sql::parse(&format!("SELECT ({})",text))?.pop() else { return Err(invalid()); };
            let [SelectItem::Expr { expr,.. }]=s.items.as_slice() else { return Err(invalid()); };
            Binder::query(self,None,"DEFAULT expression").bind(expr)
        })
    }

    /// Keep binding temporaries and the SQL parser off recursive PL/pgSQL
    /// frames. Most invocations supply all arguments.
    fn omitted_argument(&self,a:&plpgsql::Argument) -> Result<Value,SqlError> {
        let b=if a.bindings.is_empty() {
            self.schema().0.argument_default(&a.default,None)?.0
        } else { self.argument_default(&a.default,Some(&a.bindings))?.0 };
        let value=eval(&Execution::new(self),&b,&[],&[])?;
        self.converted(&value,b.ty,a.ty)
    }

    /// A value made of the type `to`, a user type included.
    fn converted(&self,value:&Value,from:Type,to:Type) -> Result<Value,SqlError> {
        if matches!(to.element().unwrap_or(to),Type::Named(_)) { return self.named_value(to,value); }
        types::cast_in(value,from,to,self.clock()?)
    }

    fn invoke_sql(&mut self,f:&Routine,args:Vec<Var>) -> Result<Vec<Row>,SqlError> {
        self.sql_arguments = true;
        let mut last = Rows::default();
        for (i,mut stmt) in sql::parse(&f.body)?.into_iter().enumerate() {
            self.parameters(&args);
            if let Some(ids)=f.body_bindings.get(i) {
                let saved=self.begin_bindings(Some(ids),true)?;
                let result=self.routine_inputs(&mut stmt).and_then(|_|self.spi_statement(&stmt));
                last=self.end_bindings(saved,result)?.0;
            } else { last=self.spi_statement(&stmt)?; }
        }
        if f.outputs.is_empty() { return Ok(Vec::new()); }
        if !f.set { last.rows.truncate(1); }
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
        }
        if let Some(path)=&f.path { self.settings.run("set","search_path",Some(path))?; }
        else if elevated {
            // Do not let an invoker supply the namespace of an elevated call.
            self.settings.run("set","search_path",Some("pg_catalog"))?;
        }
        if f.language == "sql" {
            let rows = self.invoke_sql(&f,args)?;
            self.check_results(&f,&rows)?;
            return Ok(rows);
        }
        for ((n,t),d) in f.outputs.iter().zip(&f.results) {
            if !n.is_empty() && !args.iter().any(|a| a.name == *n) { args.push(self.typed_var(n,*t,d.domain,Value::Null)); }
        }
        args.append(&mut extra);
        let program = self.objects.programs.get(&id).cloned().ok_or_else(invalid)?;
        let signature = self.signature(&f.name,&f.args);
        let rows = plpgsql::execute(self,&program,args,&f,&signature)?;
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

    /// A warning raised by a built-in function.
    /// Sends a NOTICE from code that only reads the engine.
    pub(crate) fn inform(&self, error: SqlError) {
        self.runtime.notices.lock().unwrap_or_else(|e| e.into_inner()).push(Notice { severity:"NOTICE",error });
    }
    pub(super) fn warn(&self, error: SqlError) {
        self.runtime.notices.lock().unwrap_or_else(|e| e.into_inner()).push(Notice { severity:"WARNING",error });
    }

    pub(super) fn invalidate(&mut self) {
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
            shape.push((v.name.clone(),v.ty.oid()));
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

    fn spi_select(&self, plan: &query::Plan) -> Result<Rows, SqlError> {
        let columns = plan.targets.iter().map(|t| (t.name.clone(),t.bound.ty)).collect();
        let rows = plan.execute(&Execution::new(self), &[])?;
        Ok(Rows { columns, count: rows.len(), rows })
    }

    pub(super) fn spi_statement(&mut self, stmt: &Statement) -> Result<Rows, SqlError> {
        match stmt {
            Statement::Select(s) => return self.spi_select(&self.plan(s,None,None)?),
            Statement::Savepoint(_) | Statement::RollbackTo(_) | Statement::Release(_) |
            Statement::Commit | Statement::Rollback | Statement::Start(_) | Statement::Begin | Statement::BeginReadOnly | Statement::BeginReadWrite =>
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

    /// Keep the statement and plan construction temporaries off the stack
    /// during execution. Cached recursive calls only need the shared plan.
    fn prepare_spi(&self, stmt: Statement) -> Result<Arc<Prepared>,SqlError> {
        Ok(Arc::new(match stmt {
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
        }))
    }

    fn spi_query(&mut self, text: &str, vars: &[Var], dynamic: bool) -> Result<Rows, SqlError> {
        let shape = self.parameters(vars);
        let key = (self.runtime.generation.load(Order::Relaxed),format!("{}:{:?}\0{}",self.uid(),self.path_ids(true),text),shape);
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
    type Mark = (store::Mark, Settings, (Option<u64>,u64), (u64, signals::Mark));
    fn query(&mut self, text: &str, vars: &[Var], dynamic: bool) -> Result<Rows, SqlError> {
        let saved = self.params.take();
        let names = std::mem::take(&mut self.locals);
        let result = self.spi_query(text,vars,dynamic);
        if result.is_ok() { self.settings.settle(); } else { self.settings.discard_live(); }
        self.params = saved;
        self.locals = names;
        result
    }

    fn open(&mut self, name: Option<&str>, text: &str, vars: &[Var], dynamic: bool, scroll: Option<bool>) -> Result<String, SqlError> {
        let saved = self.params.take();
        let names = std::mem::take(&mut self.locals);
        self.parameters(vars);
        let result = sql::parse(text).and_then(|statements| match statements.as_slice() {
            [statement] => self.open_query(name,text,statement,scroll),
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

    fn mark(&self) -> Result<Self::Mark, SqlError> { Ok((self.tx()?.mark(),self.settings.clone(),exclusion::enter(self),(self.temporary.cursors.mark(),self.temporary.signals.mark()))) }
    fn rollback(&mut self, mark: Self::Mark) -> Result<(), SqlError> {
        self.batch.get_mut().as_mut().ok_or_else(no_transaction)?.rollback_to(mark.0)?;
        // The handler continues outside the exception block.
        exclusion::leave(self,mark.2,mark.2.0);
        self.settings = mark.1;
        self.temporary.cursors.rewind((mark.3).0);
        self.temporary.signals.rewind((mark.3).1);
        self.reload_transaction()
    }
    fn check(&self) -> Result<(), SqlError> { self.check_cancel() }
    fn notice(&mut self, severity: &'static str, error: SqlError) {
        self.runtime.notices.lock().unwrap_or_else(|e| e.into_inner()).push(Notice { severity,error });
    }
}
