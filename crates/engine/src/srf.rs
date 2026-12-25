//! Table functions are materialized like derived tables, with a fresh
//! ordinality counter for every invocation.
use super::*;
use scalar::bad;

#[derive(Clone,Debug,PartialEq)]
pub(super) struct Function {
    pub pos: usize,
    pub args: Vec<Bound>,
    pub name: String,
    pub user: Option<Bound>,
    /// The columns JSON fills, for the functions that make rows of it.
    pub record: Vec<rows::Field>,
    /// JSON_TABLE's columns and paths.
    pub table: Option<Box<json_table::Table>>,
}

pub fn supported(name: &str) -> bool {
    matches!(name, "pg_partition_ancestors" | "regexp_matches" | "regexp_split_to_table" | "jsonb_path_query" |
        "generate_series" | "unnest" | "generate_subscripts" | "string_to_table" | "json_object_keys" |
        "jsonb_object_keys" | "json_array_elements" | "json_array_elements_text" |
        "jsonb_array_elements" | "jsonb_array_elements_text" | "pg_listening_channels" | "pg_partition_tree"
        | "pg_event_trigger_ddl_commands" | "pg_event_trigger_dropped_objects" | "pg_prepared_xact" | "pg_prepared_statement")
        || crate::search::supported(name) || crate::hstore_ext::SETS.contains(&name)
}

/// The built-ins with several OUT parameters that a select list can call.
pub fn has_outputs(name: &str) -> bool {
    matches!(name, "json_each" | "jsonb_each" | "json_each_text" | "jsonb_each_text" | "pg_options_to_table" | "aclexplode")
}

/// The value a FROM item of functions has where its name stands for it.
pub(super) fn row_kind(parts: &[(Function,usize)]) -> join::RowKind {
    match parts {
        [(f,n)] => match f.name.as_str() {
            name if crate::tablefunc::is_call(name) => crate::tablefunc::row_kind(name).unwrap_or(join::RowKind::Record),
            "json_to_record" | "jsonb_to_record" | "json_to_recordset" | "jsonb_to_recordset" => join::RowKind::Record,
            name if name.starts_with("#json table") => join::RowKind::Record,
            "json_populate_record" | "jsonb_populate_record" | "json_populate_recordset" | "jsonb_populate_recordset" =>
                join::RowKind::Table(f.args.first().map_or(2249,|a| a.ty.oid())),
            _ if *n == 1 => join::RowKind::Scalar,
            _ => join::RowKind::Record,
        },
        _ => join::RowKind::Record,
    }
}

/// `definitions` are the names and types of the FROM item's column definition list.
pub(super) fn bind(db: &Engine, scope: &Scope, expr: &sql::Expr, alias: &str, definitions: &[(sql::Ident,sql::TypeName)])
    -> Result<(Function,Vec<join::Slot>),SqlError> {
    let rewritten = crate::builtin_names::rewritten(Some(db),expr)?;
    let expr = rewritten.as_ref().unwrap_or(expr);
    let system;
    let (name,args) = match &expr.kind {
        ExprKind::Function { name,args,star:false,distinct:false,builtin } => { system = *builtin; (name,args) }
        _ => return Err(bad()),
    };
    let mut b = Binder::query(db,Some(scope),"functions in FROM");
    if name.starts_with("#json table") {
        return db.json_table(&mut b,name,args,alias,expr.position);
    }
    let mut values = Vec::new();
    for a in args { values.push(b.bind(a)?); }
    let untyped = matches!(name.as_str(),"json_to_record" | "jsonb_to_record" | "json_to_recordset" | "jsonb_to_recordset");
    if untyped && values.len() == 1 {
        if definitions.is_empty() {
            return Err(SqlError::at("42601","a column definition list is required for functions returning \"record\"".to_string(),expr.position));
        }
        return record_function(db,&mut b,name,values,definitions,alias,expr.position);
    }
    let user = db.user_call(name,&values,system)?;
    let (space,local) = crate::extension_schemas::split(name);
    let tablefunc = !user && crate::tablefunc::is_name(local);
    if tablefunc && db.extension_reached(crate::tablefunc::NAME,space) {
        if let Some(s) = space { db.extension_function_in(s,local).map_err(|e| e.or_at(expr.position))?; }
        if let Some(found) = crate::tablefunc::find(local,&values) {
            return crate::tablefunc::from_item(db,&mut b,found,values,definitions,alias,expr.position);
        }
    }
    // Without its extension, or a signature that fits, the name is unknown,
    // whatever follows it.
    if tablefunc {
        b.bind(expr)?;
    }
    if let Some((first,_)) = definitions.first().filter(|_| !user) {
        let message = if matches!(name.as_str(),"json_each" | "jsonb_each" | "json_each_text" | "jsonb_each_text") {
            "a column definition list is redundant for a function with OUT parameters"
        } else { "a column definition list is only allowed for functions returning \"record\"" };
        return Err(SqlError::at("42601",message.to_string(),first.position));
    }
    if matches!(name.as_str(),"json_populate_record" | "jsonb_populate_record" | "json_populate_recordset"
        | "jsonb_populate_recordset") && matches!(values.len(),2 | 3) {
        return record_function(db,&mut b,name,values,definitions,alias,expr.position);
    }
    if user {
        let call = db.bind_user(&mut b,name,args,values,expr.position,false)?;
        return db.user_item(call,definitions,alias,expr.position);
    }
    if args.iter().any(|a| crate::call_names::label(a).is_some()) {
        let types: Vec<String> = values.iter().map(|b| b.ty.name().to_string()).collect();
        return Err(crate::call_names::no_match(name,args,&types,expr.position));
    }
    let types: Vec<Type> = values.iter().map(|v| v.ty).collect();
    match resolve(&mut b,name,values,alias,expr.position) {
        // Any other function is a table of one row and one column.
        Err(missing) if missing.code == "42883" => {
            let call = b.bind(expr).map_err(|e| if e.code == "42883" && !types.is_empty() { missing.clone() } else { e })?;
            let slot = join::Slot { wire: None, name: alias.to_string(), table: alias.to_string(), ty: call.ty,
                typmod: -1, origin: None };
            Ok((Function { args: vec![call],name: "#scalar".to_string(),pos: expr.position,user: None,
                record: Vec::new(),table: None },vec![slot]))
        }
        found => found,
    }
}

/// `json[b]_to_record(set)` and `json[b]_populate_record(set)`.
fn record_function(db: &Engine,b: &mut Binder,name: &str,values: Vec<Bound>,definitions: &[(sql::Ident,sql::TypeName)],
    alias: &str,pos: usize) -> Result<(Function,Vec<join::Slot>),SqlError> {
    let populate = name.contains("populate");
    let record = if populate {
        let base = values.first().map_or(Type::Unknown,|a| a.ty);
        db.row_columns(base.oid()).filter(|_| matches!(base,Type::Named(_))).ok_or_else(||
            SqlError::new("42804",format!("first argument of {} must be a row type",name)))?
    } else {
        db.definition_fields(definitions)?
    };
    let json = if name.starts_with("jsonb") { Type::Jsonb } else { Type::Json };
    let mut args = Vec::new();
    for (i,a) in values.into_iter().enumerate() {
        args.push(match (populate,i) {
            (true,0) => a,
            (true,2) => b.coerce_implicit(a,Type::Bool)?,
            _ => b.coerce_implicit(a,json)?,
        });
    }
    let columns = crate::record_call::slots(&record,alias);
    Ok((Function { pos,name: name.to_string(),args,user:None,record,table:None },columns))
}

pub(super) fn resolve(b: &mut Binder,name: &str, values: Vec<Bound>,alias: &str,pos: usize)
    -> Result<(Function,Vec<join::Slot>),SqlError> {
    use Type::*;
    // hstore's set functions may be written with their schema.
    let (space,name) = match crate::extension_schemas::split(name) {
        (Some(s),local) if crate::hstore_ext::SETS.contains(&local)
            && b.engine.map_or(false,|db| db.extension_function_in(s,local).unwrap_or(false)) => (Some(s),local),
        _ => (None,name),
    };
    let n = values.len();
    let first = values.first().map_or(Unknown,|a| a.ty);
    let json = if name.starts_with("jsonb") { Jsonb } else { Json };
    let result = if name.ends_with("_text") { Text } else { json };
    let types: Vec<Type> = values.iter().map(|v| v.ty).collect();
    let (params,fields) = match (name,n) {
        _ if crate::search::table(name,&types).is_some() => crate::search::table(name,&types).ok_or_else(bad)?,
        ("unnest",1..) => {
            let mut fields = Vec::new();
            for v in &values {
                let family = b.engine.map_or_else(|| v.ty.family(),|db| db.range_family(v.ty));
                let t = match family { Some(f) if f.1 == v.ty => Some(f.0), _ => v.ty.element() };
                fields.push((if n == 1 { alias } else { "unnest" },t.ok_or_else(bad)?));
            }
            (values.iter().map(|v| v.ty).collect(),fields)
        }
        ("generate_subscripts",2 | 3) if first.element().is_some() =>
            (vec![first,Int4,Bool],vec![(alias,Int4)]),
        ("string_to_table",2 | 3) => (vec![Text;n],vec![(alias,Text)]),
        ("pg_listening_channels",0) => (vec![],vec![(alias,Text)]),
        ("pg_event_trigger_ddl_commands",0) => (vec![],vec![("classid",Int8),("objid",Int8),("objsubid",Int4),
            ("command_tag",Text),("object_type",Text),("schema_name",Text),("object_identity",Text),("in_extension",Bool),
            ("command",Text)]),
        ("pg_event_trigger_dropped_objects",0) => (vec![],vec![("classid",Int8),("objid",Int8),("objsubid",Int4),
            ("original",Bool),("normal",Bool),("is_temporary",Bool),("object_type",Text),("schema_name",Text),
            ("object_name",Text),("object_identity",Text),("address_names",Array(25)),("address_args",Array(25))]),
        ("pg_prepared_statement",0) => (vec![],vec![("name",Text),("statement",Text),("prepare_time",Timestamptz),
            ("parameter_types",Array(20)),("result_types",Array(20)),("from_sql",Bool),("generic_plans",Int8),("custom_plans",Int8)]),
        ("pg_prepared_xact",0) => (vec![],vec![("transaction",Int8),("gid",Text),("prepared",Timestamptz),
            ("ownerid",Int8),("dbid",Int8)]),
        ("pg_partition_ancestors",1) => (vec![Int8],vec![("relid",Int8)]),
        ("pg_partition_tree",1) => (vec![Int8],vec![("relid",Int8),("parentrelid",Int8),("isleaf",Bool),("level",Int4)]),
        ("aclexplode",1) => (vec![Array(25)],vec![("grantor",Int8),("grantee",Int8),("privilege_type",Text),("is_grantable",Bool)]),
        ("pg_options_to_table",1) => (vec![Array(25)],vec![("option_name",Text),("option_value",Text)]),
        ("regexp_matches" | "regexp_split_to_table",2..=3) =>
            (vec![Text;n],vec![(alias,if name == "regexp_matches" { Array(25) } else { Text })]),
        ("jsonb_each" | "jsonb_each_text" | "json_each" | "json_each_text",1) =>
            (vec![json],vec![("key",Text),("value",result)]),
        ("jsonb_object_keys" | "json_object_keys",1) => (vec![json],vec![(alias,Text)]),
        ("jsonb_array_elements" | "jsonb_array_elements_text" | "json_array_elements" | "json_array_elements_text",1) =>
            (vec![json],vec![("value",result)]),
        ("skeys" | "svals",1) if b.engine.map_or(true,|db| db.extension_reached("hstore",space)) =>
            (vec![Hstore],vec![(alias,Text)]),
        ("each",1) if b.engine.map_or(true,|db| db.extension_reached("hstore",space)) =>
            (vec![Hstore],vec![("key",Text),("value",Text)]),
        ("jsonb_path_query",2..=4) =>
            (vec![Jsonb,JsonPath,Jsonb,Bool],vec![(alias,Jsonb)]),
        ("generate_series",3) if first.temporal().is_some() || values.get(2).map(|a| a.ty) == Some(Interval) => {
            let t = if first == Timestamp { Timestamp } else { Timestamptz };
            (vec![t,t,Interval],vec![(alias,t)])
        }
        ("generate_series",2..=3) => {
            let t = if values.iter().any(|a| a.ty == Numeric) { Numeric }
                else if values.iter().any(|a| a.ty == Int8) { Int8 } else { Int4 };
            (vec![t;n],vec![(alias,t)])
        }
        _ => return Err(bind::not_exist_function(name,&values,pos)),
    };
    let relations = matches!(name,"pg_partition_tree" | "pg_partition_ancestors");
    let values = if relations { crate::builtin::relation_args(b.engine,values)? } else { values };
    let mut args = Vec::new();
    for (a,t) in values.into_iter().zip(params) { args.push(b.coerce_implicit(a,t)?); }
    let slot = |name: &str,ty| join::Slot { wire: if relations && ty == Int8 { Some(2205) } else { None },
        name: name.to_string(), table: alias.to_string(), ty, typmod: -1, origin: None,
    };
    let columns: Vec<_> = fields.into_iter().map(|(s,t)| slot(s,t)).collect();
    Ok((Function { pos,name: name.to_string(),args,user:None,record:Vec::new(),table:None },columns))
}

impl Function {
    pub fn user(call: Bound,pos: usize) -> Function {
        Function { pos, name:String::new(), args:Vec::new(), user:Some(call), record:Vec::new(), table:None }
    }

    pub fn arguments(&self) -> &[Bound] {
        match &self.user {
            Some(Bound { kind: Kind::User(_,args), .. }) => args,
            _ => &self.args,
        }
    }

    /// The rows JSON makes. These functions aren't strict: a NULL document
    /// gives one row of the base value, or no rows of a set.
    fn record_rows(&self, engine: &Execution, outer: &[Value], finished: &[Value]) -> Result<Vec<Row>,SqlError> {
        let db = engine.engine;
        let populate = self.name.contains("populate");
        let mut args = Vec::new();
        for b in &self.args { args.push(eval(engine,b,outer,finished)?); }
        let base = match args.first() { Some(Value::Record(_,parts,_)) if populate => Some(parts.as_slice()), _ => None };
        let doc = match args.get(usize::from(populate)) {
            Some(Value::Json(j)) => Some(j.clone()),
            Some(Value::Jsonb(j)) => Some(json::Json::parse(&j.to_string())?),
            _ => None,
        };
        let set = self.name.ends_with("set");
        let Some(doc) = doc else {
            let row = |i: usize| base.and_then(|b| b.get(i)).map_or(Value::Null,|p| p.1.clone());
            return Ok(if set { Vec::new() } else { vec![(0..self.record.len()).map(row).collect()] });
        };
        let docs = if set { rows::recordset(&self.name,&doc)? } else { vec![doc] };
        let mut out = Vec::new();
        for doc in &docs {
            db.check_cancel()?;
            out.push(db.populate_row(doc,&self.record,base)?);
        }
        Ok(out)
    }

    pub fn can_call(&self) -> bool {
        self.user.is_some() || crate::tablefunc::runs_queries(&self.name) || self.args.iter().any(Bound::can_call)
    }

    pub fn rows(&self, engine: &Execution, outer: &[Value], finished: &[Value]) -> Result<Vec<Row>,SqlError> {
        if let Some(call) = &self.user {
            let db = engine.engine;
            let expected = db.expected_columns(call,&self.record);
            let mut rows = db.function_rows_of(engine,call,outer,finished,expected)?;
            if self.record.is_empty() { return Ok(rows); }
            // A function that gives one row gives a NULL one for no result.
            if rows.is_empty() && !db.returns_set(call) { rows.push(Vec::new()); }
            // A composite result becomes a column for each field.
            let width = self.record.len();
            return Ok(rows.into_iter().map(|row| {
                let mut row: Row = match row.into_iter().next() {
                    Some(Value::Record(_,parts,_)) => parts.into_iter().map(|p| p.1).collect(),
                    _ => Vec::new(),
                };
                row.resize(width,Value::Null);
                row
            }).collect());
        }
        if let Some(table) = &self.table {
            return engine.engine.json_table_rows(engine,table,&self.args,outer,finished);
        }
        if self.name == "#scalar" {
            let value = self.args.first().ok_or_else(bad)?;
            return Ok(vec![vec![eval(engine,value,outer,finished)?]]);
        }
        use Value::*;
        if matches!(self.name.as_str(),"json_to_record" | "jsonb_to_record" | "json_to_recordset" | "jsonb_to_recordset"
            | "json_populate_record" | "jsonb_populate_record" | "json_populate_recordset" | "jsonb_populate_recordset") {
            return self.record_rows(engine,outer,finished);
        }
        let mut args = Vec::new();
        for b in &self.args {
            let v = eval(engine,b,outer,finished)?;
            if v.is_null() && !matches!(self.name.as_str(),"unnest" | "string_to_table") { return Ok(Vec::new()); }
            args.push(v);
        }
        let db = engine.engine;
        let name = self.name.as_str();
        let text = |s: Option<String>| s.map(Text).unwrap_or(Null);
        let rows: Vec<Row> = match (name,args.as_slice()) {
            // These give records themselves where one is wanted.
            (_,_) if crate::tablefunc::is_call(name) => return crate::tablefunc::rows(db,self,&args),
            ("aclexplode",[Array(_,a)]) => grants::explode(db,a)?,
            // Both give no rows for a table that has nothing to do with partitions.
            ("pg_partition_ancestors",[Int8(n)]) => db.lineage(u32::try_from(*n).unwrap_or(0)).into_iter().map(|o| vec![Int8(i64::from(o))]).collect(),
            ("pg_partition_tree",[Int8(n)]) => db.offspring(u32::try_from(*n).unwrap_or(0)).into_iter().map(|(o,parent,leaf,level)|
                vec![Int8(i64::from(o)),parent.map_or(Null,|p| Int8(i64::from(p))),Bool(leaf),Int4(level)]).collect(),
            ("pg_event_trigger_ddl_commands",_) => db.event_command_rows()?,
            ("pg_event_trigger_dropped_objects",_) => db.event_dropped_rows()?,
            ("pg_prepared_xact",_) => db.prepared_rows()?,
            ("pg_prepared_statement",_) => db.prepared_statement_rows()?,
            ("pg_listening_channels",_) => db.temporary.signals.channels().into_iter().map(|c| vec![Text(c)]).collect(),
            ("generate_series",_) => {
                // The caller counts the rows that it keeps.
                let mark = db.memory.mark();
                let rows = series(db,&args)?;
                db.memory.release(mark);
                rows
            }
            ("unnest",[TsVector(_)]) => crate::search::rows(db,name,&args)?,
            (_,_) if crate::search::supported(name) => crate::search::rows(db,name,&args)?,
            ("unnest",_) => crate::arrays::unnest(&args)?,
            ("generate_subscripts",[Array(_,a),Int4(d),..]) => a.generate_subscripts(*d,
                args.get(2) == Some(&Bool(true))).map(|x| vec![Int4(x)]).collect(),
            ("string_to_table",_) => crate::arrays::unnest(&[crate::arrays::apply("string_to_array",&args,Type::Array(25))?])?,
            ("pg_options_to_table",[Array(_,a)]) => a.unnest().filter_map(|s| {
                let value = types::format_text(s.as_ref()?)?;
                let (k,v) = value.split_once('=')?;
                Some(vec![Text(k.to_string()),Text(v.to_string())])
            }).collect(),
            (_,[Hstore(h)]) => crate::hstore_ext::rows(name,h),
            ("json_each",[Json(j)]) => j.each()?.into_iter().map(|(k,v)| vec![Text(k),Json(v)]).collect(),
            ("jsonb_each",[Jsonb(j)]) => j.each()?.iter().map(|(k,v)| vec![Text(k.clone()),Jsonb(v.clone())]).collect(),
            ("json_each_text",[Json(j)]) => j.each_text()?.into_iter().map(|(k,v)| vec![Text(k),text(v)]).collect(),
            ("jsonb_each_text",[Jsonb(j)]) => j.each_text()?.into_iter().map(|(k,v)| vec![Text(k),text(v)]).collect(),
            ("json_object_keys",[Json(j)]) => j.object_keys()?.into_iter().map(|s| vec![Text(s)]).collect(),
            ("jsonb_object_keys",[Jsonb(j)]) => j.object_keys()?.into_iter().map(|s| vec![Text(s)]).collect(),
            ("json_array_elements",[Json(j)]) => j.elements()?.into_iter().map(|v| vec![Json(v)]).collect(),
            ("jsonb_array_elements",[Jsonb(j)]) => j.elements()?.iter().map(|v| vec![Jsonb(v.clone())]).collect(),
            ("json_array_elements_text",[Json(j)]) => j.elements_text()?.into_iter().map(|v| vec![text(v)]).collect(),
            ("jsonb_array_elements_text",[Jsonb(j)]) => j.elements_text()?.into_iter().map(|v| vec![text(v)]).collect(),
            ("jsonb_path_query",[Jsonb(j),JsonPath(p),..]) => {
                let vars = match args.get(2) { Some(Jsonb(v)) => Some(v), _ => None };
                let silent = args.get(3) == Some(&Bool(true));
                p.query(j,vars,silent)?.into_iter().map(|v| vec![Jsonb(v)]).collect()
            }
            (_,[Text(s),Text(p),..]) => {
                let flags = match args.get(2) { Some(Text(v)) => v.as_str(), _ => "" };
                let re = scalar::compile(db,p,flags)?;
                let mut m = re.on(s,|| db.check_cancel().is_err())?;
                if name == "regexp_matches" {
                    let mut out = Vec::new();
                    for v in m.regexp_matches()? { out.push(vec![types::arrays::strings(v)?]); }
                    out
                } else {
                    m.regexp_split_to_table()?.into_iter().map(|v| vec![Text(v)]).collect()
                }
            }
            _ => return Err(bad()),
        };
        // In a select list each row is one record; in FROM `record` is empty.
        if self.record.is_empty() { return Ok(rows); }
        let names: types::FieldNames = Some(self.record.iter().map(|f| f.name.clone()).collect::<Vec<_>>().into());
        Ok(rows.into_iter().map(|row| vec![Value::Record(2249,self.record.iter().map(|f| f.ty).zip(row).collect(),names.clone())]).collect())
    }
}

fn series(db: &Engine,args: &[Value]) -> Result<Vec<Row>,SqlError> {
    use Value::*;
    let mut x = args.first().ok_or_else(bad)?.clone();
    let end = args.get(1).ok_or_else(bad)?;
    let step = match args.get(2) {
        Some(v) => v.clone(),
        None => match x { Int4(_) => Int4(1), Int8(_) => Int8(1), _ => Number(types::Numeric::from_i64(1)) },
    };
    let zero = if matches!(step,Temporal(_)) { types::parse_text(Type::Interval,"0 seconds")? } else { Int4(0) };
    let direction = types::compare(&step,&zero)?.ok_or_else(bad)?;
    if direction == Ordering::Equal {
        return Err(SqlError::new("22023","step size cannot equal zero".to_string()));
    }
    let mut out = Vec::new();
    while types::compare(&x,end)? != Some(direction) {
        db.check_cancel()?;
        if out.len() >= 1_000_000 {
            return Err(SqlError::new("54000","too many rows in generate_series".to_string()));
        }
        let row = vec![x.clone()];
        db.memory.add(crate::memory::row_bytes(&row))?;
        out.push(row);
        if &x == end { break; }
        let next = match (&x,&step) {
            (Temporal(t),Temporal(d)) => Temporal(t.add(*d,db.settings.zone)?),
            (Int4(t),Int4(d)) => match t.checked_add(*d) { Some(v) => Int4(v), None => break },
            (Int8(t),Int8(d)) => match t.checked_add(*d) { Some(v) => Int8(v), None => break },
            _ => types::arithmetic(types::ArithmeticOp::Add,&x,&step)?,
        };
        if types::compare(&next,&x)? != Some(direction) { return Err(bad()); }
        x = next;
    }
    Ok(out)
}

/// ROWS FROM zips independent result sets and numbers the padded rows.
#[derive(Clone,Debug,PartialEq)]
pub struct Zip {
    pub parts: Vec<(Function,usize)>,
    pub ord: bool,
}

impl Zip {
    pub fn rows(&self,engine: &Execution,outer: &[Value]) -> Result<Vec<Row>,SqlError> {
        let mut out: Vec<Row> = Vec::new();
        let mut width = 0usize;
        for (f,n) in &self.parts {
            let rows = f.rows(engine,outer,&[])?;
            if width == 0 { out = rows; }
            else {
                if rows.len() > out.len() { out.resize(rows.len(),vec![Value::Null;width]); }
                for (i,r) in out.iter_mut().enumerate() {
                    if let Some(v) = rows.get(i) { r.extend_from_slice(v); }
                    else { r.resize(width.saturating_add(*n),Value::Null); }
                }
            }
            width = width.saturating_add(*n);
        }
        if self.ord {
            for (i,row) in out.iter_mut().enumerate() { row.push(Value::Int8((i as i64).saturating_add(1))); }
        }
        Ok(out)
    }
}
