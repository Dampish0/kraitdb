//! Catalog functions operate on the same definitions used by name lookup.
//! Keep OIDs numeric through joins. Resolve symbolic output at a text cast
//! or at the protocol boundary.
use super::*;
use system::quote;
use Value::{Int8 as L,Int4 as I,Bool as B,Null as N,Text as S};

pub(super) fn cast_alias(name: &str) -> Option<(Type,u32)> {
    if name == "regoperator" { return Some((Type::Int8,2204)); }
    let (id,array) = builtin_domains::lookup(name)?;
    Some((builtin_domains::base(id,array),builtin_domains::wire_oid(id,array)))
}

/// The type of an expression whose branches are all of one built-in domain.
/// The binder has converted them to it, so only NULL says nothing.
fn agreed<'a>(branches: impl Iterator<Item = &'a Bound>) -> Option<(u32,i16)> {
    let mut found = None;
    for b in branches {
        if matches!(b.kind,Kind::Const(N)) { continue; }
        let oid = b.wire().or_else(|| wire(b).map(|w| w.0)).filter(|&o| builtin_domains::is_wire(o))?;
        if found.replace(oid).is_some_and(|f| f != oid) { return None; }
    }
    found.map(|oid| (oid,builtin_domains::size(oid)))
}

pub(super) fn wire(b: &Bound) -> Option<(u32,i16)> {
    // An element of an array of `oid` or the like is one.
    if let Kind::Call(name,args) = &b.kind {
        if name.starts_with("#ext#get") && b.ty.element().is_none() {
            let outer = args.first()?.wire()?;
            if outer == 30 { return Some((26,4)); }
            let (id,array) = builtin_domains::of_wire(outer)?;
            return array.then(|| (id,builtin_domains::size(id)));
        }
    }
    match &b.kind {
        Kind::Case { whens,else_result } => return agreed(whens.iter().map(|w| &w.1).chain(else_result.as_deref())),
        Kind::Coalesce(args) | Kind::Extreme { args,.. } => return agreed(args.iter()),
        Kind::NullIf { value,.. } => return agreed(std::iter::once(&**value)),
        Kind::Call(name,items) if name == "array" || name == "#matrix" => {
            let (id,_) = builtin_domains::of_wire(agreed(items.iter())?.0)?;
            let oid = builtin_domains::wire_oid(id,true);
            return Some((oid,builtin_domains::size(oid)));
        }
        // A sub-query shows what its column does, and `ARRAY(...)` an array of it.
        Kind::Scalar(plan) => return plan.targets.first().and_then(|t| t.seen()).map(|oid| (oid,builtin_domains::size(oid))),
        Kind::ArrayQuery(plan) => {
            let (id,array) = builtin_domains::of_wire(plan.targets.first().and_then(|t| t.seen())?)?;
            return (!array).then(|| builtin_domains::wire_oid(id,true)).map(|oid| (oid,builtin_domains::size(oid)));
        }
        Kind::Once { test,.. } => return wire(test),
        Kind::Held(_,seen) => return *seen,
        _ => {}
    }
    let name = match &b.kind { Kind::Call(name,_) => name.as_str(), _ => return None };
    if let Some(oid) = name.strip_prefix("#pseudo") {
        let oid: u32 = oid.parse().ok()?;
        return Some((oid,if oid == 2275 { -2 } else { -1 }));
    }
    Some(match name {
        "pg_get_userbyid"|"current_user"|"current_role"|"user"|"session_user"|"current_database"|
        "current_schema"|"current_catalog"|"pg_encoding_to_char"|"pg_client_encoding"|"cast_name" => (19,64),
        "current_schemas" => (1003,-1),
        "pg_my_temp_schema" => (26,4),
        "acldefault" => (1034,-1),
        "lo_creat"|"lo_create"|"lo_from_bytea"|"lo_import" => (26,4),
        "pg_event_trigger_table_rewrite_oid" => (26,4),
        "pg_get_statisticsobjdef_expressions" => (1009,-1),
        "pg_partition_root" => (2205,4),
        "cast_int2vector" => (22,-1),
        "cast_oidvector" => (30,-1),
        _ => {
            let oid = cast_alias(name.strip_prefix("cast_").or_else(|| name.strip_prefix("to_"))?)?.1;
            (oid,if oid == 2204 { 4 } else { builtin_domains::size(oid) })
        }
    })
}

pub(super) fn signature(name: &str,n: usize) -> Option<Type> {
    use Type::*;
    Some(match (name,n) {
        ("current_user"|"session_user"|"user"|"current_role"|"current_catalog"|"current_schema"|"current_database"|"pg_client_encoding",0) => Text,
        ("acldefault",2)|("current_schemas",1) => Array(25),
        ("pg_get_function_sqlbody"|"vector_text"|"pg_get_functiondef"|"pg_get_function_identity_arguments"|"quote_ident"|"quote_literal"|"pg_get_function_result"|"pg_get_function_arguments",1) |
        ("pg_get_triggerdef",1|2) | ("catalog_byte",2) | ("set_config",3) => Text,
        ("pg_get_ruledef",1|2) | ("pg_get_viewdef",1|2) | ("current_setting",1|2) | ("format_type",2) | ("pg_get_indexdef",1|3) |
        ("pg_get_constraintdef",1|2) | ("pg_get_expr",2|3) | ("pg_get_userbyid"|"pg_size_pretty"|"pg_encoding_to_char"|"pg_tablespace_location",1) |
        ("pg_get_partkeydef"|"pg_get_partition_constraintdef",1) |
        ("obj_description",1|2) | ("col_description"|"shobj_description",2) => Text,
        ("to_regrole"|"to_regclass"|"to_regtype"|"to_regproc"|"to_regnamespace"|"to_regcollation"|"pg_partition_root",1) |
        ("pg_relation_size",1|2) | ("pg_indexes_size"|"pg_table_size"|"pg_total_relation_size"|"pg_database_size",1) => Int8,
        ("pg_stat_get_numscans"|"pg_stat_get_tuples_returned"|"pg_stat_get_tuples_fetched"|"pg_stat_get_tuples_inserted"|"pg_stat_get_tuples_updated"|
         "pg_stat_get_tuples_deleted"|"pg_stat_get_tuples_hot_updated"|"pg_stat_get_tuples_newpage_updated"|"pg_stat_get_live_tuples"|
         "pg_stat_get_dead_tuples"|"pg_stat_get_mod_since_analyze"|"pg_stat_get_ins_since_vacuum"|"pg_stat_get_vacuum_count"|
         "pg_stat_get_analyze_count"|"pg_stat_get_autovacuum_count"|"pg_stat_get_autoanalyze_count",1) => Int8,
        ("pg_stat_get_lastscan"|"pg_stat_get_last_vacuum_time"|"pg_stat_get_last_analyze_time"|"pg_stat_get_last_autovacuum_time"|
         "pg_stat_get_last_autoanalyze_time",1) => Timestamptz,
        ("pg_stat_reset"|"pg_stat_clear_snapshot"|"pg_stat_force_next_flush",0) | ("pg_stat_reset_single_table_counters"|"pg_stat_reset_shared",1) => Text,
        ("pg_stat_statements_reset",0..=4) => Timestamptz,
        ("pg_my_temp_schema",0) => Int8,
        ("to_regtypemod",1) => Int4,
        ("pg_event_trigger_table_rewrite_oid",0) => Int8,
        ("pg_event_trigger_table_rewrite_reason",0) => Int4,
        ("pg_get_statisticsobjdef"|"pg_get_statisticsobjdef_columns"|"pg_get_statisticsobjdef_expressions",1) => Text,
        ("pg_statistics_obj_is_visible",1) => Bool,
        ("brin_summarize_new_values",1) | ("brin_summarize_range",2) => Int4,
        ("brin_desummarize_range",2) => Text,
        ("ssl_is_used",0) => Bool,
        ("pg_backend_pid"|"inet_server_port"|"pg_trigger_depth",0) | ("pg_relation_is_updatable",2) => Int4,
        ("pg_postmaster_start_time"|"pg_conf_load_time",0) => Timestamptz,
        ("has_column_privilege",3|4) | ("pg_has_role"|"has_type_privilege"|"has_function_privilege"|"has_table_privilege"|"has_sequence_privilege"|"has_schema_privilege"|"has_database_privilege",2|3) |
        ("pg_column_is_updatable",3) | ("pg_table_is_visible"|"pg_type_is_visible"|"pg_function_is_visible"|"pg_relation_is_publishable",1) => Bool,
        ("pg_ts_config_is_visible"|"pg_ts_dict_is_visible"|"pg_ts_parser_is_visible"|"pg_ts_template_is_visible",1) => Bool,
        (name,1) if object_visibility::known(name) => Bool,
        _ => return None,
    })
}

/// Arguments of type `regclass`, which text converts to. A literal's name is
/// looked up now, so that the error has its position.
pub(super) fn relation_args(db: Option<&Engine>,args: Vec<Bound>) -> Result<Vec<Bound>,SqlError> {
    let mut out = Vec::new();
    for b in args {
        if b.ty != Type::Unknown && !b.ty.is_text() || matches!(b.kind,Kind::Const(N)) { out.push(b); continue; }
        if let (Some(db),Kind::Const(S(name))) = (db,&b.kind) { db.literal_oid("regclass",name,b.pos)?; }
        let pos = b.pos;
        out.push(Bound::new(Kind::Call("cast_regclass".to_string(),vec![b]),Type::Int8,pos));
    }
    Ok(out)
}

fn number(v: &Value) -> Option<i64> {
    match v { L(n) => Some(*n), I(n) => Some(i64::from(*n)), Value::Enum(3734 | 3769,n,_) => Some(i64::from(*n)), _ => format_text(v)?.parse().ok() }
}

/// An `oid` argument as PostgreSQL coerces it: int4 reinterprets its
/// bits, int8 must lie in 0..=4294967295 (22003 otherwise).
fn oid_arg(v: &Value) -> Result<Option<u32>, SqlError> {
    match v {
        I(n) => Ok(Some(*n as u32)),
        L(n) => u32::try_from(*n).map(Some).map_err(|_| SqlError::new("22003", "OID out of range".to_string())),
        Value::Enum(3734 | 3769,n,_) => Ok(Some(*n)),
        _ => Ok(format_text(v).and_then(|t| t.parse::<u32>().ok())),
    }
}

pub(crate) fn object(s: &str) -> Option<QualifiedName> {
    use sql::lexer::TokenKind::*;
    let tokens = sql::lexer::tokenize(s).ok()?;
    let kinds: Vec<_> = tokens.into_iter().map(|t| t.kind).collect();
    let (schema,name) = match kinds.as_slice() {
        [Word { text,.. },Eof] => (None,text),
        [Word { text: schema,.. },Dot,Word { text,.. },Eof] => (Some(schema.clone()),text),
        _ => return None,
    };
    Some(QualifiedName { schema,name: name.clone(),position: 0 })
}

pub(super) fn type_oid(s: &str) -> Option<u32> {
    let lower = s.trim().to_ascii_lowercase();
    let name = lower.strip_prefix("pg_catalog.").unwrap_or(&lower);
    let name = match name { "char" if !lower.starts_with("pg_catalog.") => "bpchar", "int" => "int4", "int[]" => "_int4", "decimal" => "numeric", "float" => "float8", _ => name };
    for line in metadata::TYPES.lines().chain(metadata::COMPOSITES.lines()) {
        let mut f = line.split('|');
        let id = f.next()?;
        let internal = f.next()?;
        let sql = f.next()?;
        if internal == name || (sql == name && !sql.bytes().all(|c| c.is_ascii_digit())) || internal.strip_prefix('_').map_or(false, |n| name.strip_suffix("[]") == Some(n)) {
            return id.parse().ok();
        }
    }
    None
}

pub(super) fn fields(data: &'static str,oid: u32) -> Option<&'static str> {
    let key = oid.to_string();
    data.lines().find(|line| line.split('|').next() == Some(key.as_str()))
}

pub(super) fn format_type(oid: u32,modifier: Option<i64>) -> Option<String> {
    if let Some(element) = Type::extended(oid).and_then(|t| t.element()) {
        return Some(format!("{}[]",scalar_name(element.oid(),modifier)?));
    }
    scalar_name(oid,modifier)
}

fn scalar_name(oid: u32,modifier: Option<i64>) -> Option<String> {
    if oid == Type::Citext.oid() { return Some("citext".to_string()); }
    if oid == Type::Hstore.oid() { return Some("hstore".to_string()); }
    if let Some(t) = crate::ltree_ext::TYPES.iter().find(|t| t.oid() == oid) { return Some(t.name().to_string()); }
    if let Some(line) = fields(metadata::COMPOSITES,oid) { return Some(line.split('|').nth(1)?.to_string()); }
    let sql = fields(metadata::TYPES,oid)?.split('|').nth(2)?;
    if let Some(n) = modifier {
        if n >= 0 && matches!(oid,1083|1114|1184|1266) {
            let base = if matches!(oid,1083|1266) {"time"} else {"timestamp"};
            let zone = if matches!(oid,1184|1266) {"with"} else {"without"};
            return Some(format!("{}({}) {} time zone",base,n,zone));
        }
        if n >= 0 && matches!(oid,1560|1562) { return Some(format!("{}({})",sql,n)); }
        if oid == 1560 && n == -1 { return Some("\"bit\"".to_string()); }
        if n >= 4 && n <= i64::from(i32::MAX) {
            if matches!(oid,1042|1043) { return Some(format!("{}({})",sql,n-4)); }
            if oid == 1700 {
                let (p,s) = bind::precision((n-4) as usize);
                return Some(format!("numeric({},{})",p,s));
            }
        }
        if oid == 1042 && n == -1 { return Some("bpchar".to_string()); }
        if oid == 1186 && n >= 0 {
            let typmod = i32::try_from(n).ok()?;
            let mut out = sql.to_string();
            let fields = types::interval_fields(typmod);
            if !fields.is_empty() { out = format!("{} {}", out, fields); }
            let precision = typmod & types::INTERVAL_ANY_PRECISION;
            if precision != types::INTERVAL_ANY_PRECISION { out = format!("{}({})", out, precision); }
            return Some(out);
        }
    }
    Some(sql.to_string())
}

impl Engine {
    fn relation(&self,oid: u32) -> Option<(u32,&str)> {
        if let Some(t) = self.tables.holder(oid) {
            let index = t.indexes.iter().find(|x| x.oid == oid && t.oid != oid);
            return Some((t.schema,index.map_or(&t.name,|x| &x.spec.name)));
        }
        if let Some(s) = self.objects.sequences.values().find(|s| s.id == oid) { return Some((s.schema,&s.name)); }
        self.virtuals.values().find(|t| t.oid == oid).map(|t| (t.schema,t.name.as_str()))
    }

    /// Only literal reg* inputs are early bound. Explicit text and
    /// to_regclass expressions retain PostgreSQL's runtime lookup.
    pub(super) fn literal_oid(&self,kind:&str,raw:&str,pos:usize) -> Result<u32,SqlError> {
        self.reg_oid(kind,raw).ok_or_else(|| {
            let mut e = self.unfound(cast_alias(kind).map_or(2205,|t| t.1),raw);
            e.position = Some(pos);
            e
        })
    }

    pub(super) fn stored_literal(&self,kind:&str,arg:&sql::Expr,b:&mut Bound) -> Result<(),SqlError> {
        let ExprKind::String(raw)=&arg.kind else { return Ok(()); };
        if self.bindings.try_borrow().map_err(|_|no_transaction())?.is_none() { return Ok(()); }
        let id=match self.pinned()? {
            Some(id)=>id,
            None=>self.literal_oid(kind,raw,arg.position)?,
        };
        self.record_binding(id,false)?;
        self.note_temporary(kind,id);
        b.kind=Kind::Const(Value::Text(id.to_string()));
        Ok(())
    }

    pub(super) fn reg_oid(&self,kind: &str,s: &str) -> Option<u32> {
        if let Ok(n) = s.parse::<u32>() { return Some(n); }
        if kind == "regcollation" {
            if s == "-" { return Some(0); }
            let n = object(s)?;
            let name = match n.schema { Some(schema) => format!("{}\0{}",schema,n.name), None => n.name };
            return self.collation_oid(&name).ok();
        }
        if kind == "regtype" { return self.type_expression(s).ok().flatten().map(|t| t.0); }
        if kind == "regprocedure" { return self.procedure_oid(s); }
        let n = object(s)?;
        match kind {
            "regrole" => self.sec().id(&n.name),
            "regnamespace" => self.space_id(&n.name),
            "regproc" => {
                let raw = n.schema.as_ref().map_or_else(|| n.name.clone(),|s| format!("{}\0{}",s,n.name));
                let ids = self.candidates(&raw).ok()?;
                if !ids.is_empty() { return if ids.len()==1 { ids.first().copied() } else { None }; }
                let added = self.extension_named(n.schema.as_deref(),&n.name);
                if !added.is_empty() { return if added.len()==1 { added.first().copied() } else { None }; }
                if n.schema.as_deref().unwrap_or("pg_catalog") != "pg_catalog" { return None; }
                if let Some(id) = methods::handler_oid(&n.name) { return Some(id); }
                let mut matches = system::proc_lines().filter(|l| l.split('|').nth(1) == Some(n.name.as_str()));
                let id = matches.next()?.split('|').next()?.parse().ok();
                if matches.next().is_some() { None } else { id }
            }
            "regclass" => {
                let schema = self.resolve_schema(&n);
                let key = namespace::key(schema,&n.name);
                if let Some(s) = self.objects.sequences.get(&key) { return Some(s.id); }
                if let Some(t) = self.tables.get(&key).or_else(|| self.virtuals.get(&key)) { return Some(t.oid); }
                self.tables.values().filter(|t| t.schema == schema).find_map(|t|
                    t.indexes.iter().find(|x| x.spec.name == n.name).map(|x| x.oid))
            }
            _ => None,
        }
    }

    pub(super) fn function_visible(&self,oid:u32) -> bool {
        self.objects.functions.get(&oid).map_or(false, |f|
            self.candidates(&f.name).map_or(false,|ids| ids.contains(&oid)))
    }

    /// Whether a user type is found by its name alone. A built-in type of
    /// the same name hides it unless its schema precedes `pg_catalog`.
    pub(super) fn type_visible(&self,id: u32,name: &str) -> bool {
        let Some((found,t)) = self.named(name) else { return false; };
        if found != id { return false; }
        if !metadata::TYPES.lines().any(|line| line.split('|').nth(1) == Some(name)) { return true; }
        let path = self.path_ids(true);
        let place = |schema: u32| path.iter().position(|&s| s == schema);
        t.schema == 11 || place(t.schema).is_some_and(|mine| place(11).is_some_and(|catalog| mine < catalog))
    }

    pub(super) fn visible(&self,oid: u32) -> bool {
        self.relation(oid).map_or(false,|(schema,name)| self.resolve_schema(&QualifiedName {
            schema: None,name: name.to_string(),position: 0 }) == schema)
    }

    /// A value's type as `pg_typeof` prints it.
    pub(super) fn type_name(&self,ty: Type) -> String {
        let id = ty.element().unwrap_or(ty).oid();
        let suffix = if ty.element().is_some() { "[]" } else { "" };
        match self.type_label(id).filter(|_| matches!(ty.element().unwrap_or(ty),Type::Named(_) | Type::Citext | Type::Hstore | Type::Ltree | Type::Lquery | Type::Ltxtquery)) {
            Some(name) => format!("{}{}",name,suffix),
            None => ty.name().to_string(),
        }
    }

    pub(super) fn type_label(&self,oid: u32) -> Option<String> {
        if let Some(name) = builtin_domains::label(oid) { return Some(name.to_string()); }
        if let Some(name) = self.extension_type_label(oid) { return Some(name); }
        if oid >= 16384 {
            if let Some(t) = self.tables.of(oid) {
                return Some(if self.visible(oid) { quote(&t.name) }
                    else { format!("{}.{}",quote(self.space_name(t.schema)),quote(&t.name)) });
            }
        }
        let (id,ty,suffix) = match self.objects.types.get(&oid) {
            Some(t) => (oid,t,""),
            None => { let id = types::element_oid(oid); (id,self.objects.types.get(&id)?,"[]") }
        };
        let prefix = if self.type_visible(id,&ty.name) { String::new() }
            else { format!("{}.",quote(self.space_name(ty.schema))) };
        Some(format!("{}{}{}",prefix,quote(&ty.name),suffix))
    }

    pub(super) fn reg_name(&self,kind: u32,oid: u32) -> String {
        if oid == 0 { return "-".to_string(); }
        let name = match kind {
            2205 => self.relation(oid).map(|(schema,name)| if self.visible(oid) { quote(name) }
                else { format!("{}.{}",quote(self.space_name(schema)),quote(name)) }),
            2206 => self.type_label(oid).or_else(|| format_type(oid,None)),
            2202 => self.procedure_name(oid),
            2204 => self.objects.operators.contains_key(&oid)
                .then(|| self.operator_label(oid).replacen("operator ","",1)),
            4096 => self.sec().roles.get(&oid).map(|r|quote(&r.name)),
            4089 => self.spaces.get(&oid).map(|s| quote(&s.name)),
            4191 => Some(self.collation_label(oid)).filter(|s| !s.is_empty()),
            24 => system::proc_line(oid).and_then(|l| l.split('|').nth(1)).or_else(|| methods::handler_name(oid)).or_else(|| crate::search_triggers::name(oid))
                .or_else(|| system::text_search_function(oid)).map(quote)
                .or_else(|| self.extension_routine(oid).map(|f| self.extension_shown(f.0,f.1)))
                .or_else(|| self.objects.functions.get(&oid).map(|f|
                    if self.function_visible(oid) { quote(&f.name) }
                    else { format!("{}.{}",quote(self.space_name(f.schema)),quote(&f.name)) })),
            _ => None,
        };
        name.unwrap_or_else(|| oid.to_string())
    }

    /// A function with its argument types, as `regprocedure` prints it.
    fn procedure_name(&self,oid: u32) -> Option<String> {
        if let Some(f) = self.objects.functions.get(&oid) {
            return Some(self.signature(&self.reg_name(24,oid),&f.args));
        }
        if let Some((ext,name,args)) = self.extension_routine(oid) {
            let types: Vec<String> = args.iter().map(|&t| self.reg_name(2206,t)).collect();
            return Some(format!("{}({})",self.extension_shown(ext,name),types.join(",")));
        }
        let (name,args,..) = aggregates::builtin_line(oid)?;
        let types: Vec<String> = args.iter().map(|&t| self.reg_name(2206,t)).collect();
        Some(format!("{}({})",quote(name),types.join(",")))
    }

    fn size(&self,oid: u32,kind: &str) -> Result<Value,SqlError> {
        for t in self.tables.values() {
            if t.oid == oid {
                let mut bytes = if kind == "pg_indexes_size" { 0 } else { self.tx()?.relation_bytes(oid)? };
                if matches!(kind,"pg_indexes_size"|"pg_total_relation_size") {
                    for x in &t.indexes { bytes = bytes.saturating_add(self.tx()?.relation_bytes(x.oid)?); }
                }
                return Ok(L(bytes));
            }
            if t.indexes.iter().any(|x| x.oid == oid) { return Ok(L(self.tx()?.relation_bytes(oid)?)); }
        }
        Ok(if self.relation(oid).is_some() { L(0) } else { N })
    }
}

fn pretty(n: i64) -> String {
    let v = i128::from(n).abs();
    let mut unit = 1i128;
    for label in ["bytes","kB","MB","GB","TB","PB"] {
        if v < unit * 10240 || label == "PB" {
            return format!("{}{} {}",if n < 0 { "-" } else { "" },(v+unit/2)/unit,label);
        }
        unit *= 1024;
    }
    n.to_string()
}

pub(super) fn apply(db: &Engine,name: &str,a: &[Value]) -> Result<Value,SqlError> {
    let v = a.first().unwrap_or(&N);
    let s = format_text(v).unwrap_or_default();
    let oid = number(v).unwrap_or(0) as u32;
    let settings = &db.settings;
    if v.is_null() && !a.is_empty() && name != "set_config" { return Ok(N); }
    if let Some(kind) = name.strip_prefix("regout_") {
        return db.builtin_names(kind.parse().unwrap_or(0),v);
    }
    if let Some(wire) = name.strip_prefix("cast_").and_then(vectors::wire_of) { return db.vector_value(wire,v); }
    if let Some((id,array)) = name.strip_prefix("cast_").and_then(builtin_domains::lookup) {
        return db.builtin_value(id,array,v);
    }
    if matches!(name,"to_regtype"|"to_regtypemod") {
        if s.trim().is_empty() { return Ok(N); }
        let found = db.type_expression(&s).map_err(|mut e| {
            // A syntax error points into the text of the type.
            if let Err(syntax) = sql::parse_type(&s) { e.position = syntax.position; }
            e
        })?;
        return Ok(found.map_or(N,|(id,modifier)| if name == "to_regtype" { L(i64::from(id)) } else { I(modifier) }));
    }
    if let Some(kind) = name.strip_prefix("cast_").or_else(|| name.strip_prefix("to_").filter(|k| k.starts_with("reg"))) {
        if let Some(id) = db.reg_oid(kind,&s) { return Ok(L(i64::from(id))); }
        if name.starts_with("to_") { return Ok(N); }
        return Err(SqlError::new("22P02",format!("invalid input syntax for type oid: \"{}\"",s)));
    }
    Ok(match name {
        "session_user" => S(settings.identity().1),
        "current_user"|"current_role"|"user" => S(settings.identity().0),
        "current_database"|"current_catalog" => S(db.sec().databases.get(&db.sec().database).map_or_else(|| settings.database.clone(),|d| d.name.clone())),
        "current_schema" => db.session_path(false).first().map_or(N,|id| S(db.space_name(*id).to_string())),
        "pg_client_encoding" => S(settings.current("client_encoding")?.unwrap_or_else(|| "UTF8".to_string())),
        "current_schemas" => types::arrays::strings(db.session_path(matches!(v,B(true))).iter().map(|id| Some(db.space_name(*id).to_string())).collect())?,
        "pg_event_trigger_table_rewrite_oid" => L(i64::from(db.event_rewrite(name)?.0)),
        "pg_event_trigger_table_rewrite_reason" => I(db.event_rewrite(name)?.1),
        "pg_my_temp_schema" => L(i64::from(db.space_id("pg_temp").unwrap_or(0))),
        "ssl_is_used" => B(settings.encrypted),
        "pg_backend_pid" => I(settings.pid as i32),
        "inet_server_port" => I(settings.port),
        "pg_trigger_depth" => I(i32::try_from(settings.trigger_depth).unwrap_or(i32::MAX)),
        "pg_postmaster_start_time" => Value::Temporal(types::Clock::new(settings.zone,db.started)?.parse(types::TimeKind::Timestamptz,"now")?),
        "pg_conf_load_time" => {
            let loaded = db.replication.as_ref().and_then(|n| n.sessions.loaded()).unwrap_or(db.started);
            Value::Temporal(types::Clock::new(settings.zone,loaded)?.parse(types::TimeKind::Timestamptz,"now")?)
        }
        "catalog_byte" => a.get(1).and_then(number).and_then(|n| s.as_bytes().get(n as usize))
            .map_or(N,|c| S(char::from(*c).to_string())),
        "pg_get_function_sqlbody" => db.objects.functions.get(&oid).filter(|f| f.sql_body)
            .map_or(N,|f| S(format!("BEGIN ATOMIC\n {};\nEND",f.body))),
        "vector_text" => system::vector_text(v).map_or(N,S),
        "pg_get_ruledef" => db.rule_text(oid,a.get(1)==Some(&B(true))).map_or(N,S),
        "pg_get_viewdef" => {
            let id = if oid == 0 { db.reg_oid("regclass",&s).unwrap_or(0) } else { oid };
            db.tables.values().find(|t| t.oid == id && t.view.is_some()).map_or(N,|t| S(db.view_sql(t,a.get(1)==Some(&B(true)))))
        }
        "pg_relation_is_updatable" => I(db.updatable_oid(oid,a.get(1)==Some(&B(true))).0),
        "pg_column_is_updatable" => {
            let at = a.get(1).and_then(number).and_then(|n| usize::try_from(n).ok()).and_then(|n| n.checked_sub(1));
            let (events,columns) = db.updatable_oid(oid,a.get(2)==Some(&B(true)));
            B(events & 20 == 20 && at.map_or(false,|i| columns.map_or(true,|c| c.contains(&i))))
        }
        "pg_get_triggerdef" => db.trigger_definition(oid,a.get(1)==Some(&B(true))).map_or(N,S),
        "pg_get_functiondef" if db.objects.aggregates.contains_key(&oid) => return Err(SqlError::new("42809",
            format!("\"{}\" is an aggregate function",db.objects.functions.get(&oid).map_or("",|f| f.name.as_str())))),
        "pg_get_functiondef"|"pg_get_function_identity_arguments"|"pg_get_function_result"|"pg_get_function_arguments"
            if db.objects.functions.contains_key(&oid) || crate::extensions::member(oid) =>
            db.function_definition(oid,name).map_or(N,S),
        "pg_get_function_result"|"pg_get_function_arguments" => {
            let mut f = system::proc_line(oid).unwrap_or("").split('|');
            let args = f.nth(2).unwrap_or("");
            let result = f.next().unwrap_or("");
            let parts: Vec<_> = (if name=="pg_get_function_result" { result } else { args }).split_whitespace()
                .filter_map(|n| format_type(n.parse().ok()?,None)).collect();
            S(parts.join(", "))
        }
        "quote_ident" => S(quote(&s)),
        "quote_literal" => S(format!("'{}'",s.replace('\'',"''"))),
        "set_config" => db.set_config(a)?,
        "acldefault" if s=="n" && a.get(1).and_then(number)==Some(6171) =>
            types::parse_text(Type::Array(25),"{pg_database_owner=UC/pg_database_owner}")?,
        "acldefault" if matches!(s.as_str(),"T"|"r"|"d") => {
            let owner=a.get(1).and_then(number).and_then(|n|u32::try_from(n).ok()).ok_or_else(no_transaction)?;
            let kind=match s.as_str() { "T" => "type", "d" => "database", _ => "table" };
            let acl=grants::Acl::new(16384,owner,kind);
            types::arrays::strings(acl.strings(db.sec(),"").into_iter().map(Some).collect())?
        }
        "acldefault" if s=="L" => {
            let owner=a.get(1).and_then(number).and_then(|n|u32::try_from(n).ok()).ok_or_else(no_transaction)?;
            let acl=grants::Acl::new(16384,owner,"large object");
            types::arrays::strings(acl.strings(db.sec(),"").into_iter().map(Some).collect())?
        }
        "acldefault" => types::arrays::strings(Vec::new())?,
        "current_setting" => match settings.current(&s)? {
            Some(value) => S(value),
            None if matches!(a.get(1),Some(B(true))) => N,
            None => return Err(crate::settings::unrecognized(&s)),
        }
        "pg_encoding_to_char" => S(match oid { 0=>"SQL_ASCII",6=>"UTF8",8=>"LATIN1",_=>"" }.to_string()),
        "pg_get_userbyid" => S(db.sec().roles.get(&oid).map_or_else(||format!("unknown (OID={})",oid),|r|r.name.clone())),
        "pg_table_is_visible" => db.relation(oid).map_or(N,|_| B(db.visible(oid))),
        "pg_get_statisticsobjdef"|"pg_get_statisticsobjdef_columns"|"pg_get_statisticsobjdef_expressions" => db.statistics_text(name,oid),
        "pg_statistics_obj_is_visible" => db.statistics_visible(oid),
        "brin_summarize_new_values"|"brin_summarize_range"|"brin_desummarize_range" => db.brin_call(name,a)?,
        "pg_type_is_visible" if db.objects.types.contains_key(&oid) => B(db.objects.types.get(&oid).is_some_and(|t| db.type_visible(oid,&t.name))),
        // The array types of named and relation row types.
        "pg_type_is_visible" if db.objects.types.contains_key(&types::element_oid(oid)) => B(db.objects.types.get(&types::element_oid(oid))
            .is_some_and(|t| db.type_visible(types::element_oid(oid),&t.name))),
        // The row type of a table or view, and its array type.
        "pg_type_is_visible" if db.tables.of(oid).is_some() && oid >= 16384 => B(db.visible(oid)),
        "pg_type_is_visible" if oid & 0x4000_0000 != 0 && db.tables.of(oid & !0x4000_0000).is_some() =>
            B(db.visible(oid & !0x4000_0000)),
        "pg_type_is_visible" => fields(metadata::TYPES,oid).or_else(|| fields(metadata::COMPOSITES,oid)).map_or(N,|_| B(true)),
        "pg_function_is_visible" if db.objects.functions.contains_key(&oid) => B(db.function_visible(oid)),
        "pg_function_is_visible" => system::proc_line(oid).map_or(N,|_| B(true)),
        // Every text search object is built in, so each is visible.
        "pg_ts_config_is_visible" => db.configuration_visible(oid).map_or(N,B),
        "pg_ts_dict_is_visible" => fts::Dictionary::of_oid(oid).map_or(N,|_| B(true)),
        "pg_ts_parser_is_visible" => if oid == 3722 { B(true) } else { N },
        "pg_ts_template_is_visible" => if matches!(oid,3727|13260) { B(true) } else { N },
        name if object_visibility::known(name) => db.object_visible(name,oid),
        "pg_relation_is_publishable" => B(db.tables.values().any(|t| t.oid == oid)),
        "format_type" => S(db.type_label(oid).or_else(|| format_type(oid,a.get(1).and_then(number))).unwrap_or_else(|| "???".to_string())),
        "pg_get_expr" => match (v,a.get(1).and_then(number),a.get(2)) {
            (Value::Text(s),Some(relation),Some(B(true))) => system::prettier(db,u32::try_from(relation).unwrap_or(0),s).map_or_else(|| v.clone(),S),
            _ => v.clone(),
        },
        "pg_partition_root" => db.lineage(oid).last().map_or(N,|&o| L(i64::from(o))),
        "pg_get_partkeydef" => db.tables.of(oid)
            .and_then(|t| t.part.key.as_ref().map(|k| partitions::key_text(db,t,k))).map_or(N,S),
        "pg_get_partition_constraintdef" => db.tables.of(oid)
            .and_then(|t| db.partition_check(t)).map_or(N,S),
        "pg_get_indexdef"|"pg_get_constraintdef" => {
            for t in db.tables.values() {
                if name=="pg_get_constraintdef" {
                    if let Some(rule) = t.rules.iter().find(|r| r.oid==oid) {
                        return Ok(system::rule_sql(db,t,rule,a.get(1)==Some(&B(true))).map_or(N,S));
                    }
                }
                if let Some(x) = t.indexes.iter().find(|x| x.oid==oid) {
                    if name == "pg_get_constraintdef" {
                        return Ok(if x.owner == index::Owner::None { N } else { S(system::constraint(db,t,x,a.get(1)==Some(&B(true)))) });
                    }
                    let n = a.get(1).and_then(number).unwrap_or(0);
                    if n > 0 {
                        let mut names = system::index_columns(db,t,x,false,matches!(a.get(2),Some(B(true))));
                        names.extend(x.extra.include.iter().filter_map(|&i| t.columns.get(i).map(|c| system::quote(&c.name))));
                        return Ok(S(names.get((n-1) as usize).cloned().unwrap_or_default()));
                    }
                    return Ok(S(system::indexdef(db,t,x,matches!(a.get(2),Some(B(true))))));
                }
            }
            if let Some(s) = db.trigger_constraint(oid).filter(|_| name == "pg_get_constraintdef") { return Ok(S(s)); }
            // Table rules, indexes and triggers first; then a domain CHECK (see system::domain_check_oid).
            if let (true, Some((domain,i))) = (name == "pg_get_constraintdef", system::domain_check_of(oid)) {
                if let Some(named::Data::Domain(d)) = db.objects.types.get(&domain).map(|t| &t.kind) {
                    if let Some((_,check)) = d.checks.iter().nth(i) {
                        return Ok(system::domain_check(db,if d.parent != 0 { d.parent } else { d.ty.oid() },check,a.get(1)==Some(&B(true))).map_or(N,S));
                    }
                }
            }
            N
        }
        "obj_description"|"col_description"|"shobj_description" => {
            let sub = if name=="col_description" { a.get(1).and_then(number).unwrap_or(-1) as u32 } else { 0 };
            let class = match a.get(1).and_then(format_text).as_deref() {
                _ if name=="col_description" => Some(comments::RELATION),
                Some(catalog) => Some(metadata::LAYOUT.lines().find_map(|line| {
                    let mut f = line.split('|');
                    let oid = f.next()?.parse().ok()?;
                    (f.nth(1) == Some(catalog)).then_some(oid)
                }).unwrap_or(0)),
                None => None,
            };
            db.description(class, oid, sub).map_or(N,S)
        }
        "has_schema_privilege"|"has_table_privilege"|"has_sequence_privilege"|"has_database_privilege"|"has_column_privilege"|
        "has_type_privilege"|"has_function_privilege"|"pg_has_role" => privilege(db,name,a)?,
        "pg_size_pretty" => S(pretty(number(v).unwrap_or(0))),
        // Both built-in tablespaces live in the data directory.
        "pg_tablespace_location" => if matches!(oid,1663|1664) { S(String::new()) } else { N },
        "pg_database_size" => {
            let found=match v {
                S(n)=>Some(db.database_id(n)?),
                _=>oid_arg(v)?.filter(|n|db.sec().databases.contains_key(n)),
            };
            let Some(id)=found else { return Ok(N); };
            if !db.allowed(db.uid(),id,"database","connect","",false) && !db.sec().has(db.uid(),3375,"usage") {
                return Err(SqlError::new("42501",format!("permission denied for database {}",db.sec().databases.get(&id).map_or("",|d|d.name.as_str()))));
            }
            L(db.store()?.space_bytes(id)?)
        }
        "pg_stat_statements_reset" => db.statements_reset(a)?,
        n if n.starts_with("pg_stat_get_") => db.stat_value(n,oid),
        "pg_stat_reset"|"pg_stat_reset_single_table_counters"|"pg_stat_reset_shared"|"pg_stat_force_next_flush" => db.stat_reset(name,oid)?,
        "pg_stat_clear_snapshot" => S(String::new()),
        "pg_relation_size"|"pg_table_size"|"pg_total_relation_size"|"pg_indexes_size" => {
            db.size(db.reg_oid("regclass",&s).unwrap_or(0),name)?
        }
        _ => N,
    })
}

fn privilege(db:&Engine,name:&str,a:&[Value]) -> Result<Value,SqlError> {
    if a.iter().any(Value::is_null) { return Ok(N); }
    let column=name=="has_column_privilege";
    let mut args=a.iter();
    let role=|v:&Value| match v {
        S(n)=>db.grantee(n),
        _=>Ok(number(v).unwrap_or(0) as u32),
    };
    let who=if a.len()==if column {4} else {3} { role(args.next().ok_or_else(no_transaction)?)? } else { db.uid() };
    let obj=args.next().ok_or_else(no_transaction)?;
    let raw=format_text(obj).unwrap_or_default();
    let input=a.last().and_then(format_text).unwrap_or_default();
    let (id,kind)=match name {
        "pg_has_role"=>(role(obj)?,"role"),
        "has_database_privilege"=>{
            let found=match obj {
                S(_)=>db.sec().databases.iter().find(|(_,d)|d.name==raw).map(|(&id,_)|id),
                _=>oid_arg(obj)?.filter(|n|db.sec().databases.contains_key(n)),
            };
            let Some(id)=found else {
                if !matches!(obj,S(_)) { return Ok(N); }
                return Err(SqlError::new("3D000",format!("database \"{}\" does not exist",raw)));
            };
            (id,"database")
        }
        "has_schema_privilege"=>{
            let Some(id)=db.reg_oid("regnamespace",&raw).filter(|n|db.spaces.contains_key(n)) else {
                if !matches!(obj,S(_)) { return Ok(N); }
                return Err(SqlError::new("3F000",format!("schema \"{}\" does not exist",raw)));
            };
            (id,"schema")
        }
        "has_type_privilege"=>{
            let Some(id)=db.reg_oid("regtype",&raw).filter(|n|db.objects.types.contains_key(n) || fields(metadata::TYPES,*n).is_some()) else {
                if !matches!(obj,S(_)) { return Ok(N); }
                return Err(SqlError::new("42704",format!("type \"{}\" does not exist",raw)));
            };
            (id,"type")
        }
        "has_function_privilege"=>{
            let id=if let Some(n)=number(obj) { n as u32 } else { db.routine_oid(&mut plpgsql::Cursor::new(&raw)?,"routine")? };
            if !db.objects.functions.contains_key(&id) && fields(metadata::PROCS,id).is_none() { return Ok(N); }
            (id,"function")
        }
        _=>{
            let Some(id)=db.reg_oid("regclass",&raw).filter(|&n|db.relation(n).is_some()) else {
                if !matches!(obj,S(_)) { return Ok(N); }
                return Err(SqlError::new("42P01",format!("relation \"{}\" does not exist",raw)));
            };
            if name=="has_sequence_privilege" {
                if !db.objects.sequences.values().any(|s|s.id==id) {
                    return Err(SqlError::new("42809",format!("\"{}\" is not a sequence",raw)));
                }
                (id,"sequence")
            } else { (id,"table") }
        }
    };
    let mut col=String::new();
    if column {
        let v=args.next().ok_or_else(no_transaction)?;
        let t=db.tables.values().chain(db.virtuals.values()).find(|t|t.oid==id).ok_or_else(no_transaction)?;
        col=match v {
            S(n) if t.column_index(n).is_some()=>n.clone(),
            S(n)=>return Err(SqlError::new("42703",format!("column \"{}\" of relation \"{}\" does not exist",n,t.name))),
            _=>match number(v).and_then(|i|usize::try_from(i).ok()).and_then(|i|i.checked_sub(1)).and_then(|i|t.columns.get(i)) {
                Some(c)=>c.name.clone(),None=>return Ok(N),
            }
        };
    }
    let mut result=false;
    for part in input.split(',') {
        let p=part.trim().to_ascii_lowercase();
        let base=p.strip_suffix(" with grant option").or_else(||p.strip_suffix(" with admin option"));
        let mut right=base.unwrap_or(&p);
        if right=="temporary" { right="temp"; }
        if kind=="role" && matches!(right,"member"|"usage"|"set") {
            result |= db.sec().has(who,id,if base.is_some() {"admin"} else {right});
        } else if grants::rights(if column {"column"} else {kind}).contains(&right) {
            result |= db.allowed(who,id,kind,right,&col,base.is_some());
        } else {
            return Err(SqlError::new("22023",format!("unrecognized privilege type: \"{}\"",part.trim())));
        }
    }
    Ok(B(result))
}
