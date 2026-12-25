//! Rows and definitions of functions, procedures and triggers.

use super::*;

pub(crate) fn routine_return(f: &plpgsql::Routine) -> u32 {
    if f.trigger { return 2279; }
    if f.event { return 3838; }
    match f.outputs.as_slice() {
        [] => 2278,
        [(_,ty)] if !f.procedure => f.results.first().map_or(ty.oid(),|d| signature::declared_oid(*ty,d)),
        _ => 2249,
    }
}

/// The planner estimates a routine declares, or PostgreSQL's defaults.
fn cost(f: &plpgsql::Routine) -> f32 { f.cost.as_ref().and_then(|n| n.parse().ok()).unwrap_or(100.0) }

fn rows_estimate(f: &plpgsql::Routine) -> f32 { f.rows.as_ref().and_then(|n| n.parse().ok()).unwrap_or(1000.0) }

impl Engine {
    fn parameter_text(&self, name: &str, ty: Type, declared: &plpgsql::Declared) -> String {
        let ty = self.declared_label(ty,declared);
        if name.is_empty() { ty } else { format!("{} {}",quote(name),ty) }
    }

    fn argument_text(&self, f: &plpgsql::Routine, defaults: bool) -> String {
        f.args.iter().map(|a| {
            let mut s = if a.mode=="in" && !f.procedure { String::new() } else { format!("{} ",a.mode.to_ascii_uppercase()) };
            s.push_str(&self.parameter_text(&a.name,a.ty,&a.declared));
            if defaults && !a.default.is_empty() { s.push_str(" DEFAULT "); s.push_str(&a.default); }
            s
        }).collect::<Vec<_>>().join(", ")
    }

    fn result_text(&self, f: &plpgsql::Routine) -> Option<String> {
        if f.procedure { return None; }
        if f.table_result {
            let fields: Vec<_> = f.outputs.iter().zip(&f.results).map(|((n,t),d)| self.parameter_text(n,*t,d)).collect();
            return Some(format!("TABLE({})",fields.join(", ")));
        }
        let ty = match (f.outputs.as_slice(),f.results.first()) {
            ([(_,ty)],Some(d)) if !f.trigger => self.declared_label(*ty,d),
            _ => builtin::format_type(routine_return(f),None)?,
        };
        Some(if f.set { format!("SETOF {}",ty) } else { ty })
    }

    pub(crate) fn function_definition(&self,oid:u32,kind:&str) -> Option<String> {
        let Some(f) = self.objects.functions.get(&oid) else { return self.extension_definition(oid,kind) };
        if kind=="pg_get_function_result" { return self.result_text(f); }
        let args = self.argument_text(f,kind!="pg_get_function_identity_arguments");
        if kind!="pg_get_functiondef" { return Some(args); }
        let label = if f.procedure {"procedure"} else {"function"};
        let mut sql = format!("CREATE OR REPLACE {} {}.{}({})\n",label.to_ascii_uppercase(),
            quote(self.space_name(f.schema)),quote(&f.name),args);
        if let Some(ret) = self.result_text(f) { sql.push_str(&format!(" RETURNS {}\n",ret)); }
        sql.push_str(&format!(" LANGUAGE {}\n",f.language));
        let mut flags = Vec::new();
        if f.volatility!="volatile" { flags.push(f.volatility.to_ascii_uppercase()); }
        if f.parallel!="unsafe" { flags.push(format!("PARALLEL {}",f.parallel.to_ascii_uppercase())); }
        if f.strict { flags.push("STRICT".to_string()); }
        if f.definer { flags.push("SECURITY DEFINER".to_string()); }
        if f.leakproof { flags.push("LEAKPROOF".to_string()); }
        if cost(f)!=100.0 { flags.push(format!("COST {}",cost(f))); }
        if f.set && rows_estimate(f)!=1000.0 { flags.push(format!("ROWS {}",rows_estimate(f))); }
        if !flags.is_empty() { sql.push_str(&format!(" {}\n",flags.join(" "))); }
        sql.push_str(&routine_options::definition_lines(f));
        // Quote independently of the delimiter in the original DDL.
        let mut tag = format!("${}$",label);
        while f.body.contains(&tag) { tag = format!("$_{}",tag.strip_prefix('$').unwrap_or("")); }
        sql.push_str(&format!("AS {}{}{}\n",tag,f.body,tag));
        Some(sql)
    }

    pub(crate) fn routine_rows(&self, rows: &mut Rows) -> Result<(),SqlError> {
        let db = &self.settings.database;
        for (&oid,f) in &self.objects.functions {
            self.check_cancel()?;
            // information_schema lists no aggregates.
            if f.language=="aggregate" && rows.table.name!="pg_proc" { continue; }
            let schema = self.space_name(f.schema);
            let specific = format!("{}_{}",f.name,oid);
            let mut params: Vec<_> = f.args.iter().map(|a| (a.name.as_str(),a.ty,a.mode.as_str(),a.default.as_str(),&a.declared)).collect();
            if f.table_result { params.extend(f.outputs.iter().zip(&f.results).map(|((n,t),d)| (n.as_str(),*t,"table","",d))); }
            let ret = routine_return(f);
            let source = if f.sql_body { "" } else { &f.body };
            if rows.table.name=="parameters" {
                for (i,(name,ty,mode,default,declared)) in params.iter().enumerate() {
                    let udt = self.udt(*ty,declared.domain);
                    let mode = match *mode { "table"|"out"=>"OUT","inout"=>"INOUT",_=>"IN" };
                    rows.push(&[("specific_catalog",text(db)),("specific_schema",text(schema)),("specific_name",text(&specific)),
                        ("ordinal_position",num(i.saturating_add(1))),("parameter_mode",text(mode)),("is_result",yn(false)),
                        ("as_locator",yn(false)),("parameter_name",if name.is_empty() {N} else {text(name)}),
                        ("data_type",text(if ty.element().is_some() {"ARRAY"} else if udt.is_some() {"USER-DEFINED"}
                            else {builtin_domains::label(declared.domain).unwrap_or_else(|| ty.name())})),
                        ("udt_catalog",text(db)),("udt_schema",text(udt.as_ref().map_or("pg_catalog",|u| &u.0))),
                        ("udt_name",text(&udt.as_ref().map_or_else(|| internal(*ty,declared.domain),|u| u.1.clone()))),
                        ("dtd_identifier",text(&i.saturating_add(1).to_string())),
                        ("parameter_default",if default.is_empty() {N} else {text(default)})]);
                }
            } else if rows.table.name=="routines" {
                let user = match (f.outputs.as_slice(),f.results.first()) {
                    ([(_,ty)],Some(d)) if !f.procedure => self.udt(*ty,d.domain),
                    _ => None,
                };
                let ty = match &user {
                    Some((_,name)) if name.starts_with('_') => "ARRAY".to_string(),
                    Some(_) => "USER-DEFINED".to_string(),
                    None => builtin::format_type(f.results.first().filter(|d| builtin_domains::is(d.domain))
                        .map_or(ret,|d| builtin_domains::wire_oid(d.domain,d.array)),None).unwrap_or_default(),
                };
                let ret = f.results.first().filter(|d| builtin_domains::is(d.domain)).map_or(ret,|d| builtin_domains::wire_oid(d.domain,d.array));
                let (udt_schema,udt) = user.clone().unwrap_or_else(|| ("pg_catalog".to_string(),
                    metadata::TYPES.lines().find(|line| line.split('|').next().and_then(|n| n.parse::<u32>().ok())==Some(ret))
                        .and_then(|line| line.split('|').nth(1)).unwrap_or("").to_string()));
                rows.push(&[("specific_catalog",text(db)),("specific_schema",text(schema)),("specific_name",text(&specific)),
                    ("routine_catalog",text(db)),("routine_schema",text(schema)),("routine_name",text(&f.name)),
                    ("routine_type",text(if f.procedure {"PROCEDURE"} else {"FUNCTION"})),
                    ("data_type",if f.procedure {N} else {text(if ty.ends_with("[]") {"ARRAY"} else {&ty})}),
                    ("type_udt_catalog",text(db)),("type_udt_schema",text(&udt_schema)),("type_udt_name",text(&udt)),
                    ("routine_body",text(if f.language=="sql" {"SQL"} else {"EXTERNAL"})),
                    ("routine_definition",text(source)),("external_language",text(&f.language.to_ascii_uppercase())),
                    ("parameter_style",text("GENERAL")),("is_deterministic",yn(f.volatility=="immutable")),
                    ("is_null_call",if f.procedure {N} else {yn(f.strict)}),("sql_data_access",text("MODIFIES")),
                    ("security_type",text(if f.definer {"DEFINER"} else {"INVOKER"}))]);
            } else {
                let inputs: Vec<_> = signature::inputs(&f.args).iter().map(u32::to_string).collect();
                let modes = params.iter().any(|a| a.2!="in");
                let names = params.iter().any(|a| !a.0.is_empty());
                let variadic = f.args.iter().find(|a| a.mode=="variadic").map_or(0,|a| match a.declared.poly {
                    0 => a.ty.element().map_or(0,Type::oid),
                    p => polymorphic::item(p),
                });
                rows.push(&[("oid",id(oid)),("proname",text(&f.name)),("pronamespace",id(f.schema)),("proowner",id(self.owner_id(oid))),
                    ("proacl",self.acl_value(oid,"function","")?),
                    ("proconfig",if f.config.is_empty() { N } else {
                        types::arrays::strings(f.config.iter().map(|(n,v)| Some(format!("{}={}",n,v))).collect())? }),
                    ("prolang",id(match f.language.as_str() { "sql" => 14, "aggregate" => 12, _ => 13671 })),
                    ("prokind",text(if f.language=="aggregate" {"a"} else if f.procedure {"p"} else {"f"})),
                    ("prorettype",id(ret)),("proargtypes",vector(Type::Int8,&inputs.join(" "))),
                    ("proallargtypes",if modes { types::arrays::vector(Type::Int8,params.iter().map(|a| id(signature::declared_oid(a.1,a.4))).collect())? } else {N}),
                    ("proargmodes",if modes { types::arrays::vector(Type::Text,params.iter().map(|a| text(match a.2 {
                        "out"=>"o","inout"=>"b","variadic"=>"v","table"=>"t",_=>"i" })).collect())? } else {N}),
                    ("proargnames",if names {types::arrays::vector(Type::Text,params.iter().map(|a| text(a.0)).collect())?} else {N}),
                    ("pronargs",num(inputs.len())),("pronargdefaults",num(f.args.iter().filter(|a| !a.default.is_empty()).count())),
                    ("provariadic",id(variadic)),("prosrc",text(if f.language=="aggregate" {"aggregate_dummy"} else {source})),("proisstrict",B(f.strict)),("proretset",B(f.set)),
                    ("provolatile",text(f.volatility.get(..1).unwrap_or("v"))),("prosecdef",B(f.definer)),
                    ("proparallel",text(f.parallel.get(..1).unwrap_or("u"))),("proleakproof",B(f.leakproof)),
                    ("procost",Value::Float4(cost(f))),("prorows",Value::Float4(if f.set { rows_estimate(f) } else { 0.0 })),
                    ("prosupport",id(0))]);
            }
        }
        Ok(())
    }

    /// The schema and catalog name of a user type, for information_schema.
    fn udt(&self, ty: Type, domain: u32) -> Option<(String,String)> {
        let elem = ty.element().unwrap_or(ty);
        let oid = if domain != 0 { domain } else if matches!(elem,Type::Named(n) if n != 2249) { elem.oid() } else { return None; };
        let (schema,name) = match self.objects.types.get(&oid) {
            Some(t) => (t.schema,t.name.clone()),
            None => { let t = self.tables.of(oid)?; (t.schema,t.name.clone()) }
        };
        let name = if ty.element().is_some() { format!("_{}",name) } else { name };
        Some((self.space_name(schema).to_string(),name))
    }

    pub(crate) fn trigger_action(&self,t:&plpgsql::Trigger) -> String {
        let args: Vec<_> = t.args.iter().map(|s| format!("'{}'",s.replace('\'',"''"))).collect();
        format!("EXECUTE FUNCTION {}({})",self.reg_name(24,t.function_oid),args.join(", "))
    }

    /// Every trigger with its OID, that of the trigger it comes from, and its
    /// table. Partitions have a row trigger of the table above them too.
    pub(crate) fn placed_triggers(&self) -> Result<Vec<(u32,u32,&plpgsql::Trigger,&Table)>,SqlError> {
        let mut all = Vec::new();
        for (&oid,(t,_)) in &self.objects.triggers {
            let table = self.trigger_table(t.table_oid)?;
            all.push((oid,0,t,table));
            if !t.row || table.part.key.is_none() { continue; }
            let name = |part: u32| if part == table.oid { oid } else {
                0x8000_0000 | oid.wrapping_mul(0x9E37_79B1).wrapping_add(part)
            };
            for part in self.tree(table).into_iter().skip(1) {
                let parent = part.part.parent.as_ref().map_or(0,|p| name(p.0));
                all.push((name(part.oid),parent,t,part));
            }
        }
        Ok(all)
    }

    pub(crate) fn trigger_definition(&self,oid:u32,pretty:bool) -> Option<String> {
        let (_,_,t,table) = if oid < 0x8000_0000 {
            let (t,_) = self.objects.triggers.get(&oid)?;
            (oid,0,t,self.trigger_table(t.table_oid).ok()?)
        } else { self.placed_triggers().ok()?.into_iter().find(|t| t.0 == oid)? };
        let rel = if pretty { self.reg_name(2205,table.oid) }
            else { format!("{}.{}",quote(self.space_name(table.schema)),quote(&table.name)) };
        let mut events = Vec::new();
        for event in ["INSERT","DELETE","UPDATE","TRUNCATE"] {
            if !t.events.iter().any(|s| s==event) { continue; }
            if event=="UPDATE" && !t.columns.is_empty() {
                events.push(format!("UPDATE OF {}",t.columns.iter().map(|c| quote(c)).collect::<Vec<_>>().join(", ")));
            } else { events.push(event.to_string()); }
        }
        let condition = if t.condition.is_empty() { String::new() } else { format!(" WHEN ({})",trigger_condition(self,table,&t.condition,pretty).unwrap_or_else(|| t.condition.clone())) };
        let mut referencing = String::new();
        for (clause,name) in [("OLD",t.old_table()),("NEW",t.new_table())] {
            if let Some(name) = name { referencing.push_str(&format!("{} TABLE AS {} ",clause,quote(name))); }
        }
        if !referencing.is_empty() { referencing.insert_str(0,"REFERENCING "); }
        if t.constraint {
            if let Ok(from) = self.trigger_table(t.from_oid) {
                referencing = format!("FROM {} ",self.reg_name(2205,from.oid));
            }
            referencing.push_str(constraint_triggers::timing(t.mode));
            referencing.push(' ');
        }
        Some(format!("CREATE {}TRIGGER {} {} {} ON {} {}FOR EACH {}{} {}",if t.constraint { "CONSTRAINT " } else { "" },quote(&t.name),
            if t.before {"BEFORE"} else {"AFTER"},events.join(" OR "),rel,referencing,if t.row {"ROW"} else {"STATEMENT"},
            condition,self.trigger_action(t)))
    }

    pub(crate) fn trigger_rows(&self,rows:&mut Rows) -> Result<(),SqlError> {
        let db = &self.settings.database;
        for (oid,parent,t,table) in self.placed_triggers()? {
            self.check_cancel()?;
            let schema = self.space_name(table.schema);
            let constraint = if t.constraint { constraint_triggers::constraint_oid(oid) } else { 0 };
            if rows.table.name=="pg_constraint" {
                if !t.constraint { continue; }
                rows.push(&[("oid",id(constraint)),("conname",text(t.constraint_name())),("connamespace",id(table.schema)),("contype",text("t")),
                    ("condeferrable",B(t.mode.is_some())),("condeferred",B(t.mode==Some(true))),("convalidated",B(true)),
                    ("conrelid",id(table.oid)),("contypid",id(0)),("conindid",id(0)),("confrelid",id(0)),
                    ("conparentid",id(if parent==0 {0} else {constraint_triggers::constraint_oid(parent)})),
                    ("confupdtype",text(" ")),("confdeltype",text(" ")),("confmatchtype",text(" ")),
                    ("conislocal",B(true)),("coninhcount",num(0)),("connoinherit",B(true))]);
                continue;
            }
            let mut kind = i32::from(t.row) | (i32::from(t.before)<<1);
            for event in &t.events {
                kind |= match event.as_str() { "INSERT"=>4,"DELETE"=>8,"UPDATE"=>16,"TRUNCATE"=>32,_=>0 };
                if rows.table.name=="triggers" {
                    let order = self.objects.triggers.values().filter(|(other,_)| other.table_oid==t.table_oid &&
                        other.before==t.before && other.row==t.row && other.events.contains(event) && other.name<=t.name).count();
                    rows.push(&[("trigger_catalog",text(db)),("trigger_schema",text(schema)),("trigger_name",text(&t.name)),
                        ("event_manipulation",text(event)),("event_object_catalog",text(db)),("event_object_schema",text(schema)),
                        ("event_object_table",text(&table.name)),("action_order",num(order)),("action_statement",text(&self.trigger_action(t))),
                        ("action_timing",text(if t.before {"BEFORE"} else {"AFTER"})),("action_orientation",text(if t.row {"ROW"} else {"STATEMENT"})),
                        ("action_reference_old_table",t.old_table().map_or(N,text)),("action_reference_new_table",t.new_table().map_or(N,text)),
                        ("action_condition",if t.condition.is_empty() {N} else {Value::Text(trigger_condition(self,table,&t.condition,false).unwrap_or_else(|| t.condition.clone()))})]);
                }
            }
            if rows.table.name=="pg_trigger" {
                let mut args = Vec::new();
                for s in &t.args { args.extend_from_slice(s.as_bytes()); args.push(0); }
                let keys: Vec<_> = t.columns.iter().filter_map(|s| table.column_index(s).map(|i| i.saturating_add(1).to_string())).collect();
                rows.push(&[("oid",id(oid)),("tgname",text(&t.name)),("tgrelid",id(table.oid)),("tgfoid",id(t.function_oid)),
                    ("tgtype",I(kind)),("tgenabled",text(&char::from(t.enabled).to_string())),("tgparentid",id(parent)),
                    ("tgconstrrelid",id(t.from_oid)),("tgconstrindid",id(0)),("tgconstraint",id(constraint)),
                    ("tgdeferrable",B(t.mode.is_some())),("tginitdeferred",B(t.mode==Some(true))),("tgnargs",num(t.args.len())),
                    ("tgoldtable",t.old_table().map_or(N,text)),("tgnewtable",t.new_table().map_or(N,text)),
                    ("tgattr",vector(Type::Int2,&keys.join(" "))),("tgargs",Value::Bytea(args))]);
            }
        }
        Ok(())
    }
}

/// The `udt_name` of a built-in type, `oid` or `_oid` for one held as another.
fn internal(ty: Type,domain: u32) -> String {
    match builtin_domains::label(domain) {
        Some(name) if ty.element().is_some() => format!("_{}",name),
        Some(name) => name.to_string(),
        None => ty.internal_name().to_string(),
    }
}
