//! Table functions are materialized like derived tables, with a fresh
//! ordinality counter for every invocation.
use super::*;
use scalar::bad;

#[derive(Clone,Debug,PartialEq)]
pub(super) struct Function {
    name: String,
    args: Vec<Bound>,
    ord: bool,
    user: Option<Bound>,
}

pub(super) fn bind(db: &Engine, scope: &Scope, expr: &sql::Expr, ord: bool, alias: &str)
    -> Result<(Function,Vec<join::Slot>),SqlError> {
    use Type::*;
    let (name,args) = match &expr.kind {
        ExprKind::Function { name,args,star:false,distinct:false } => (name,args),
        _ => return Err(bad()),
    };
    let mut b = Binder::query(db,Some(scope),"functions in FROM");
    let mut values = Vec::new();
    for a in args { values.push(b.bind(a)?); }
    if db.user_call(name,&values) {
        let call = db.bind_user(&mut b,name,args,values,expr.position,false)?;
        let mut columns = db.function_columns(&call,alias)?;
        if ord {
            columns.push(join::Slot { name: "ordinality".to_string(), table: alias.to_string(),
                ty: Int8, typmod: -1, origin: None });
        }
        return Ok((Function { name: name.clone(), args: Vec::new(), ord, user: Some(call) },columns));
    }
    let n = values.len();
    let first = values.first().map_or(Unknown,|a| a.ty);
    let json = if name.starts_with("jsonb") { Jsonb } else { Json };
    let result = if name.ends_with("_text") { Text } else { json };
    let (params,fields) = match (name.as_str(),n) {
        ("unnest",1..) => {
            let mut fields = Vec::new();
            for v in &values {
                let t = if v.ty.multi() { v.ty.family().map(|f| f.0) } else { v.ty.element() };
                fields.push((if n == 1 { alias } else { "unnest" },t.ok_or_else(bad)?));
            }
            (values.iter().map(|v| v.ty).collect(),fields)
        }
        ("generate_subscripts",2 | 3) if first.element().is_some() =>
            (vec![first,Int4,Bool],vec![(alias,Int4)]),
        ("string_to_table",2 | 3) => (vec![Text;n],vec![(alias,Text)]),
        ("pg_partition_ancestors",1) => (vec![Int8],vec![(alias,Int8)]),
        ("aclexplode",1) => (vec![Array(25)],vec![("grantor",Int8),("grantee",Int8),("privilege_type",Text),("is_grantable",Bool)]),
        ("pg_options_to_table",1) => (vec![Array(25)],vec![("option_name",Text),("option_value",Text)]),
        ("regexp_matches" | "regexp_split_to_table",2..=3) =>
            (vec![Text;n],vec![(alias,if name == "regexp_matches" { Array(25) } else { Text })]),
        ("jsonb_each" | "jsonb_each_text" | "json_each" | "json_each_text",1) =>
            (vec![json],vec![("key",Text),("value",result)]),
        ("jsonb_object_keys" | "json_object_keys",1) => (vec![json],vec![(alias,Text)]),
        ("jsonb_array_elements" | "jsonb_array_elements_text" | "json_array_elements" | "json_array_elements_text",1) =>
            (vec![json],vec![("value",result)]),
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
        _ => return Err(bind::not_exist_function(name,&values,expr.position)),
    };
    let mut args = Vec::new();
    for (a,t) in values.into_iter().zip(params) { args.push(b.coerce_implicit(a,t)?); }
    let slot = |name: &str,ty| join::Slot {
        name: name.to_string(), table: alias.to_string(), ty, typmod: -1, origin: None,
    };
    let mut columns: Vec<_> = fields.into_iter().map(|(s,t)| slot(s,t)).collect();
    if ord { columns.push(slot("ordinality",Int8)); }
    Ok((Function { name: name.clone(),args,ord,user: None },columns))
}

impl Function {
    pub fn rows(&self, engine: &Execution, outer: &[Value]) -> Result<Vec<Row>,SqlError> {
        let mut rows = if let Some(call) = &self.user {
            engine.engine.function_rows(engine,call,outer,&[])?
        } else { self.builtin(engine,outer)? };
        if self.ord {
            for (i,row) in rows.iter_mut().enumerate() {
                row.push(Value::Int8(i64::try_from(i.saturating_add(1)).map_err(|_| bad())?));
            }
        }
        Ok(rows)
    }

    fn builtin(&self, engine: &Execution, outer: &[Value]) -> Result<Vec<Row>,SqlError> {
        use Value::*;
        let mut args = Vec::new();
        for b in &self.args {
            let v = eval(engine,b,outer,&[])?;
            if v.is_null() && !matches!(self.name.as_str(),"unnest" | "string_to_table") { return Ok(Vec::new()); }
            args.push(v);
        }
        let db = engine.engine;
        let name = self.name.as_str();
        let text = |s: Option<String>| s.map(Text).unwrap_or(Null);
        let rows: Vec<Row> = match (name,args.as_slice()) {
            // PostgreSQL returns no ancestors for a non-partitioned table.
            ("aclexplode",[Array(_,a)]) => grants::explode(db,a)?,
            ("pg_partition_ancestors",_) => Vec::new(),
            ("generate_series",_) => series(db,&args)?,
            ("unnest",_) => crate::arrays::unnest(&args)?,
            ("generate_subscripts",[Array(_,a),Int4(d),..]) => a.generate_subscripts(*d,
                args.get(2) == Some(&Bool(true))).map(|x| vec![Int4(x)]).collect(),
            ("string_to_table",_) => crate::arrays::unnest(&[crate::arrays::apply("string_to_array",&args,Type::Array(25))?])?,
            ("pg_options_to_table",[Array(_,a)]) => a.unnest().filter_map(|s| {
                let value = types::format_text(s.as_ref()?)?;
                let (k,v) = value.split_once('=')?;
                Some(vec![Text(k.to_string()),Text(v.to_string())])
            }).collect(),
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
        Ok(rows)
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
        out.push(vec![x.clone()]);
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
