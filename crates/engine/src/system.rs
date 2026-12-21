//! Virtual relations use the ordinary binder, joins, grouping and sorting.
//! Build only the requested relation, from the transaction's current definitions.
use super::*;
use index::{Index,Owner};
use Value::{Int4 as I, Bool as B, Null as N};

fn text(s: &str) -> Value { Value::Text(s.to_string()) }
fn id(n: u32) -> Value { Value::Int8(i64::from(n)) }
fn num(n: usize) -> Value { I(i32::try_from(n).unwrap_or(0)) }
// pg_dump compares a database's public ACL to its initial privileges.
// PostgreSQL 17 grants the database owner CREATE and everyone USAGE.
const PUBLIC_ACL: &str = "{pg_database_owner=UC/pg_database_owner,=U/pg_database_owner}";

fn yn(b: bool) -> Value { text(if b { "YES" } else { "NO" }) }
fn int(s: &str) -> u32 { s.parse().unwrap_or(0) }

pub(super) fn definitions() -> BTreeMap<String,Table> {
    let mut out = BTreeMap::new();
    for line in metadata::LAYOUT.lines() {
        let mut fields = line.split('|');
        let oid = int(fields.next().unwrap_or(""));
        let schema = int(fields.next().unwrap_or(""));
        let name = fields.next().unwrap_or("").to_string();
        fields.next();
        let mut columns = Vec::new();
        for col in fields.next().unwrap_or("").split_whitespace() {
            if let Some((name,wire)) = col.split_once(':') {
                let ty = match int(wire) {
                    24 if !matches!(name,"typinput"|"typoutput"|"amhandler"|"amproc") => Type::Int8,
                    22 => Type::Array(21),
                    30 | 1028 => Type::Array(20),
                    1002 | 1003 | 1009 | 1034 => Type::Array(25),
                    _ => parameter_type(int(wire)).unwrap_or(Type::Text),
                };
                columns.push(ColumnDef { generated:None, domain:0, identity: None, small: false, dimensions: u16::from(ty.element().is_some()), name: name.to_string(),ty,max_length: None,not_null: false,default: None });
            }
        }
        let table = Table { generated:Vec::new(), view:None, rules: Vec::new(),name,oid,schema,columns,owner: "rattledb".to_string(),key_name: None,
            primary_key: Vec::new(), indexes: Vec::new(), comments: BTreeMap::new() };
        out.insert(table.key(),table);
    }
    out
}

pub(super) fn layout(oid: u32) -> Option<(&'static str,&'static str)> {
    if oid >= 16384 { return None; }
    for line in metadata::LAYOUT.lines() {
        let mut fields = line.split('|');
        if int(fields.next()?) == oid { return Some((fields.nth(2)?,fields.next()?)); }
    }
    None
}

pub(super) fn wire(oid: u32, n: i16) -> Option<(u32,i16)> {
    let (_,cols) = layout(oid)?;
    let wire = int(cols.split_whitespace().nth(usize::try_from(n).ok()?.checked_sub(1)?)?.split_once(':')?.1);
    let len = match wire { 16|18 => 1, 19 => 64, 21 => 2, 23|24|26|28|700 => 4, 20|701|1184 => 8, _ => -1 };
    Some((wire,len))
}

struct Rows<'a> {
    table: &'a Table,
    rows: Vec<Row>,
}

impl Rows<'_> {
    /// Unknown optional metadata is NULL. Catalog flags default to false.
    fn push(&mut self,fields: &[(&str,Value)]) {
        self.rows.push(self.table.columns.iter().map(|c| {
            if let Some((_,v)) = fields.iter().find(|(k,_)| *k == c.name) {
                return match (c.ty,v) {
                    (Type::Int2,I(n)) => i16::try_from(*n).map_or(N,Value::Int2),
                    (Type::Float4,Value::Float8(n)) => Value::Float4(*n as f32),
                    (Type::Array(_),Value::Text(s)) => types::parse_text(c.ty,s).unwrap_or(N),
                    _ => v.clone(),
                };
            }
            match c.ty { Type::Bool => B(false), _ => N }
        }).collect());
    }
}

pub(super) fn quote(s: &str) -> String {
    if s.as_bytes().first().map_or(false, |c| c.is_ascii_lowercase() || *c == b'_') &&
        s.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_') &&
        !matches!(s,"user"|"table"|"select"|"from"|"where"|"order"|"group"|"index"|"constraint"|"primary"|"default"|"column"|"limit"|"null"|"check"|"unique"|"references"|"as"|"and"|"or"|"not"|"case"|"end") {
        return s.to_string();
    }
    format!("\"{}\"",s.replace('"',"\"\""))
}

pub(super) fn index_columns(t: &Table,x: &Index,order: bool) -> Vec<String> {
    let mut keys = Vec::new();
    let plain = btree::Column::new(Type::Int4,false);
    for (n,&k) in x.keys.iter().enumerate() {
        let col = if x.extra.access.is_some() { &plain } else { x.spec.columns.get(n).unwrap_or(&plain) };
        let mut name = if let Some((e,_)) = x.extra.expressions.get(&n) {
            let sql = expression(e).unwrap_or_default();
            if matches!(e.kind,ExprKind::Function {..}) { sql } else { format!("({})",sql) }
        } else { t.columns.get(k).map(|c|quote(&c.name)).unwrap_or_default() };
        if order {
            if let Some(c) = methods::shown_class(t,x,n) { name.push(' '); name.push_str(&c); }
            if col.desc { name.push_str(" DESC"); }
            if col.nulls_first != col.desc { name.push_str(if col.nulls_first { " NULLS FIRST" } else { " NULLS LAST" }); }
        }
        keys.push(name);
    }
    keys
}

fn timing(mode:Option<bool>) -> &'static str {
    match mode { None=>"",Some(false)=>" DEFERRABLE",Some(true)=>" DEFERRABLE INITIALLY DEFERRED" }
}

pub(super) fn constraint(t: &Table,x: &Index,pretty: bool) -> String {
    let opts = &x.extra.options;
    if !opts.exclude {
        let kind = if x.owner == Owner::Primary { "PRIMARY KEY" }
            else if opts.nulls_equal { "UNIQUE NULLS NOT DISTINCT" } else { "UNIQUE" };
        return format!("{} ({}){}",kind,index_columns(t,x,false).join(", "),timing(opts.mode));
    }
    let access = x.extra.access.as_deref();
    let mut keys = index_columns(t,x,true);
    for (n,k) in keys.iter_mut().enumerate() {
        let op = access.and_then(|a| a.operators.get(n)).map_or("=",|o| o.as_str());
        k.push_str(" WITH ");
        k.push_str(op);
    }
    let mut out = format!("EXCLUDE USING {} ({})",access.map_or("btree",|a| a.method.name()),keys.join(", "));
    out.push_str(&storage(x));
    if let Some(p) = x.extra.predicate.as_ref().and_then(|(e,_)| expression(e)) {
        if pretty && p.starts_with('(') { out.push_str(&format!(" WHERE {}",p)); }
        else { out.push_str(&format!(" WHERE ({})",p)); }
    }
    out.push_str(timing(opts.mode));
    out
}

/// Storage parameters as pg_get_indexdef prints them.
fn storage(x: &Index) -> String {
    match &x.extra.access {
        Some(a) if !a.options.is_empty() => methods::reloptions(&a.options),
        Some(_) => String::new(),
        None => x.extra.fillfactor.map_or_else(String::new,|n| format!(" WITH (fillfactor='{}')",n)),
    }
}

pub(super) fn indexdef(db: &Engine,t: &Table,x: &Index,pretty: bool) -> String {
    let table = if pretty && db.visible(t.oid) { quote(&t.name) }
        else { format!("{}.{}",quote(if t.schema==temporary::TEMP {"pg_temp"} else {db.space_name(t.schema)}),quote(&t.name)) };
    let method = x.extra.access.as_ref().map_or("btree",|a| a.method.name());
    let mut out = format!("CREATE {}INDEX {} ON {} USING {} ({})",if x.unique() && !x.extra.options.exclude { "UNIQUE " } else { "" },
        quote(&x.spec.name),table,method,index_columns(t,x,true).join(", "));
    if !x.extra.include.is_empty() {
        let cols:Vec<_> = x.extra.include.iter().filter_map(|&i|t.columns.get(i).map(|c|quote(&c.name))).collect();
        out.push_str(&format!(" INCLUDE ({})",cols.join(", ")));
    }
    if x.extra.options.nulls_equal { out.push_str(" NULLS NOT DISTINCT"); }
    out.push_str(&storage(x));
    if let Some((e,_)) = &x.extra.predicate {
        if let Some(p) = expression(e) {
            let clause = if pretty && matches!(e.kind,ExprKind::Binary {..} | ExprKind::IsNull {..} | ExprKind::IsBool {..}) {
                p.strip_prefix('(').and_then(|s|s.strip_suffix(')')).unwrap_or(&p)
            } else { p.as_str() };
            out.push_str(" WHERE ");
            out.push_str(clause);
        }
    }
    out
}

/// Stored expressions have already passed the parser and catalog depth checks.
pub(super) fn expression(e: &sql::Expr) -> Option<String> {
    use ExprKind::*;
    Some(match &e.kind {
        Null => "NULL".to_string(), Bool(b) => b.to_string(), Number(n) => n.clone(),
        String(s) => format!("'{}'",s.replace('\'',"''")),
        Column {name,..} => quote(name),
        IsNull {operand,negated} => format!("({} IS {}NULL)",expression(operand)?,if *negated {"NOT "} else {""}),
        Unary {op,operand} => format!("{}{}",match op {
            sql::UnaryOp::Not=>"NOT ",sql::UnaryOp::Minus=>"-",sql::UnaryOp::Plus=>"+",sql::UnaryOp::Other(op)=>op.as_str()
        },expression(operand)?),
        Binary {op,left,right} => format!("({} {} {})",expression(left)?,op.symbol(),expression(right)?),
        Cast {operand,type_name} => format!("{}::{}",expression(operand)?,type_name.name),
        IsBool {operand,value,negated} => format!("({} IS {}{})",expression(operand)?,
            if *negated {"NOT "} else {""},match value { Some(true)=>"TRUE",Some(false)=>"FALSE",None=>"UNKNOWN" }),
        IsDistinctFrom {left,right,negated} => format!("({} IS {}DISTINCT FROM {})",
            expression(left)?,if *negated {"NOT "} else {""},expression(right)?),
        Between {operand,low,high,negated,symmetric} => format!("({} {}BETWEEN {}{} AND {})",
            expression(operand)?,if *negated {"NOT "} else {""},if *symmetric {"SYMMETRIC "} else {""},expression(low)?,expression(high)?),
        InList {operand,list,negated} => {
            let items:Option<Vec<_>> = list.iter().map(expression).collect();
            format!("({} {}IN ({}))",expression(operand)?,if *negated {"NOT "} else {""},items?.join(", "))
        }
        Like {operand,pattern,negated,case_insensitive,escape} => {
            let mut s = format!("({} {}{}LIKE {}",expression(operand)?,if *negated {"NOT "} else {""},
                if *case_insensitive {"I"} else {""},expression(pattern)?);
            if let Some(e) = escape { s.push_str(&format!(" ESCAPE {}",expression(e)?)); }
            s.push(')');
            s
        }
        Case {operand,whens,else_result} => {
            let mut s = "CASE".to_string();
            if let Some(e) = operand { s.push_str(&format!(" {}",expression(e)?)); }
            for w in whens { s.push_str(&format!(" WHEN {} THEN {}",expression(&w.condition)?,expression(&w.result)?)); }
            if let Some(e) = else_result { s.push_str(&format!(" ELSE {}",expression(e)?)); }
            s.push_str(" END");
            s
        }
        Function {name,star:true,..} => format!("{}(*)",name),
        Function {name,args,..} => {
            if name == "array" {
                let items:Option<Vec<_>> = args.iter().map(expression).collect();
                format!("ARRAY[{}]",items?.join(", "))
            } else if let Some(axes) = name.strip_prefix("#get") {
                let mut it = args.iter();
                let mut out = expression(it.next()?)?;
                for axis in axes.chars() {
                    out.push('[');
                    if matches!(axis,'i'|'b'|'l') { out.push_str(&expression(it.next()?)?); }
                    if axis!='i' { out.push(':'); }
                    if matches!(axis,'r'|'b') { out.push_str(&expression(it.next()?)?); }
                    out.push(']');
                }
                out
            } else if name.starts_with("current_") { name.to_ascii_uppercase() }
            else {
                let args: Option<Vec<_>> = args.iter().map(expression).collect();
                format!("{}({})",name,args?.join(", "))
            }
        }
        _ => return None,
    })
}

fn default_sql(db:&Engine,c: &ColumnDef) -> Option<String> {
    if c.identity.is_some() { return None; }
    let e = c.default.as_ref()?;
    if let ExprKind::Function {name,args,..} = &e.kind {
        if name=="nextval" {
            if let ExprKind::String(raw) = &args.first()?.kind {
                let oid = db.reg_oid("regclass",raw)?;
                return Some(format!("nextval('{}'::regclass)",db.reg_name(2205,oid).replace('\'',"''")));
            }
        }
    }
    let mut s = expression(e)?;
    if matches!(e.kind,ExprKind::String(_)) { s.push_str("::"); s.push_str(c.ty.name()); }
    Some(s)
}

fn row_type(relation: u32) -> u32 {
    if relation >= 16384 { return relation; }
    for line in metadata::COMPOSITES.lines() {
        let mut f = line.split('|');
        let oid = int(f.next().unwrap_or(""));
        if int(f.nth(1).unwrap_or("")) == relation { return oid; }
    }
    0
}

/// PostgreSQL implements both sides of an FK with internal triggers.
/// psql and pg_dump use this flag to decide whether to query constraints.
fn has_triggers(db:&Engine,t:&Table) -> bool {
    db.objects.triggers.values().any(|(tr,_)| tr.table_oid==t.oid) ||
        t.rules.iter().any(|r| matches!(r.test,constraints::Test::Foreign(_))) ||
        !db.incoming(&t.key()).is_empty()
}

fn class(db: &Engine,rows: &mut Rows,t: &Table,index: Option<&Index>) {
    let (oid,name,kind,n,am) = match index {
        Some(x) => (x.oid,x.spec.name.as_str(),"i",x.keys.len().saturating_add(x.extra.include.len()),
            x.extra.access.as_ref().map_or(403,|a| a.method.oid())),
        None => {
            let kind = match &t.view {
                Some(v) if v.materialized => "m",
                Some(_) => "v",
                None => layout(t.oid).map_or("r",|v| v.0),
            };
            (t.oid,t.name.as_str(),kind,t.columns.len(),if matches!(kind,"r"|"m") { 2 } else { 0 })
        }
    };
    // ANALYZE and VACUUM leave the row count; an index shares its table's count.
    let (pages,tuples) = match db.objects.statistics.relations.get(&t.oid).or_else(|| db.temporary.stats.relations.get(&t.oid)) {
        Some(s) if matches!(kind,"r"|"i"|"m") => (if kind=="i" { s.relpages.min(1) } else { s.relpages },f64::from(s.reltuples)),
        _ => (0,-1.0),
    };
    rows.push(&[("oid",id(oid)),("relname",text(name)),("relnamespace",id(t.schema)),("relkind",text(kind)),
        ("reltype",id(if kind == "i" { 0 } else { row_type(oid) })),("reloftype",id(0)),("relowner",id(db.owner_id(t.oid))),
        ("reloptions",if kind=="v" && t.view.as_ref().map_or(false,|v|v.invoker) {
            types::arrays::strings(vec![Some("security_invoker=true".to_string())]).unwrap_or(N)
        } else { N }),
        ("relacl",db.acl_value(oid,"table","").unwrap_or(N)),
        ("relrowsecurity",B(db.sec().acls.get(&oid).map_or(false,|a|a.enabled))),
        ("relforcerowsecurity",B(db.sec().acls.get(&oid).map_or(false,|a|a.force))),
        ("relam",id(am)),("relfilenode",id(oid)),("reltablespace",id(0)),("relpages",I(pages)),
        ("reltuples",Value::Float8(tuples)),("relallvisible",I(0)),("reltoastrelid",id(0)),
        ("relhasindex",B(index.is_none() && !t.indexes.is_empty())),("relpersistence",text(if t.schema == temporary::TEMP { "t" } else { "p" })),
        ("relnatts",num(n)),("relchecks",num(if index.is_some() {0} else {t.rules.iter().filter(|r| matches!(r.test,constraints::Test::Check(_))).count()})),("relispopulated",B(t.view.as_ref().map_or(true,|v| v.populated))),("relhasrules",B(t.view.is_some())),("relreplident",text(if matches!(kind,"r"|"m") {"d"} else {"n"})),
        ("relhastriggers",B(index.is_none() && oid>=16384 && has_triggers(db,t))),("relrewrite",id(0))]);
}

fn attribute(db: &Engine,rows: &mut Rows,oid: u32,n: usize,c: &ColumnDef,index: bool) {
    let at = n.saturating_add(1);
    let (ty,len) = wire(oid,column_number(n)).unwrap_or((if c.domain != 0 { c.domain } else { c.ty.oid() },c.ty.size()));
    let len = if matches!(db.objects.types.get(&ty).map(|t| &t.kind),Some(named::Data::Enum(_))) { 4 } else { len };
    let align = match len { 1 => "c", 2 => "s", 8 => "d", _ => "i" };
    let storage = if matches!(ty,650|869|1700) { "m" } else if len < 0 { "x" } else { "p" };
    rows.push(&[("attrelid",id(oid)),("attacl",db.acl_value(oid,"table",&c.name).unwrap_or(N)),("attname",text(&c.name)),("atttypid",id(ty)),("attnum",num(at)),
        ("attlen",I(i32::from(len))),("attcacheoff",I(-1)),("atttypmod",I(c.typmod())),("attndims",I(i32::from(c.dimensions))),
        ("attbyval",B(matches!(len,1|2|4|8))),("attalign",text(align)),("attstorage",text(storage)),
        ("attcompression",text("")),("attnotnull",B(!index && c.not_null)),("atthasdef",B(!index && (c.default.is_some() || c.generated.is_some()) && c.identity.is_none())),
        ("attidentity",text(match (index,c.identity) { (false,Some(true))=>"a",(false,Some(false))=>"d",_=>"" })),("attgenerated",text(if !index && c.generated.is_some() {"s"} else {""})),("attislocal",B(true)),("attinhcount",I(0)),
        ("attcollation",id(if c.ty.is_text() { 100 } else { 0 }))]);
}

/// PostgreSQL 17 default B-tree operator classes, including the shared
/// array, range and multirange classes rather than one per concrete type.
fn opclass(ty:Type) -> u32 {
    if ty.element().is_some() { return 10000; }
    if ty.multi() { return 10080; }
    if ty.family().is_some() { return 10076; }
    match ty.oid() {
        16=>10003,17=>10006,20=>3124,21=>1979,23=>1978,25|1043=>3126,
        700=>10012,701=>3123,774=>10026,829=>10024,650|869=>10015,
        1042=>10004,1082=>3122,1083=>10038,1114=>3128,1184=>3127,
        1186=>10022,1266=>10041,1700=>3125,2950=>10065,3802=>10088,
        _=>0,
    }
}

fn indexes(db: &Engine,rows: &mut Rows,t: &Table,x: &Index) {
    let name = text(&x.spec.name);
    let keys: Vec<_> = x.keys.iter().chain(&x.extra.include).map(|&i| if i==index::EXPR {"0".to_string()} else {i.saturating_add(1).to_string()}).collect();
    let opts = &x.extra.options;
    match rows.table.name.as_str() {
        "pg_class" => class(db,rows,t,Some(x)),
        "pg_attribute" => for (n,&k) in x.keys.iter().chain(&x.extra.include).enumerate() {
            if let Some(c) = t.columns.get(k) { attribute(db,rows,x.oid,n,c,true); }
            else if let Some((e,b)) = x.extra.expressions.get(&n) {
                let name = match &e.kind { ExprKind::Function { name,.. }=>name.clone(),_=>"expr".to_string() };
                attribute(db,rows,x.oid,n,&ColumnDef {generated:None,identity:None,small:false,domain:0,name,ty:b.ty,
                    dimensions:0,max_length:None,not_null:false,default:None},true);
            }
        }
        "pg_indexes" => rows.push(&[("schemaname",text(db.space_name(t.schema))),("tablename",text(&t.name)),
            ("indexname",name),("indexdef",text(&indexdef(db,t,x,false)))]),
        "pg_index" => {
            let exprs:Vec<_> = x.extra.expressions.values().filter_map(|(e,_)|expression(e)).collect();
            let (opts,classes,collations): (Vec<_>,Vec<_>,Vec<_>) = match &x.extra.access {
                Some(a) => (x.keys.iter().map(|_| "0".to_string()).collect(),a.classes.iter().map(u32::to_string).collect(),
                    methods::types(t,x).iter().map(|ty| if ty.is_text() {"100"} else {"0"}).collect()),
                None => (x.spec.columns.iter().map(|c| (u8::from(c.desc)+2*u8::from(c.nulls_first)).to_string()).collect(),
                    x.spec.columns.iter().map(|c| opclass(c.ty).to_string()).collect(),
                    x.spec.columns.iter().map(|c| if c.ty.is_text() {"100"} else {"0"}).collect()),
            };
            rows.push(&[("indexrelid",id(x.oid)),("indrelid",id(t.oid)),("indnatts",num(keys.len())),
                ("indnkeyatts",num(x.keys.len())),("indisunique",B(x.unique() && !x.extra.options.exclude)),
                ("indexprs",if exprs.is_empty() {N} else {text(&exprs.join(", "))}),
                ("indpred",x.extra.predicate.as_ref().and_then(|(e,_)|expression(e)).map_or(N,Value::Text)),
                ("indnullsnotdistinct",B(x.extra.options.nulls_equal)),("indisexclusion",B(x.extra.options.exclude)),("indisprimary",B(x.owner==Owner::Primary)),
                ("indimmediate",B(x.extra.options.mode.is_none())),("indisvalid",B(true)),("indisready",B(true)),("indislive",B(true)),
                ("indkey",vector(Type::Int2,&keys.join(" "))),("indoption",vector(Type::Int2,&opts.join(" "))),
                ("indclass",vector(Type::Int8,&classes.join(" "))),
                ("indcollation",vector(Type::Int8,&collations.join(" ")))]);
        }
        "pg_constraint" if x.owner != Owner::None => rows.push(&[("oid",id(x.oid)),("conname",name),
            ("connamespace",id(t.schema)),("contype",text(if opts.exclude {"x"} else if x.owner==Owner::Primary { "p" } else { "u" })),
            ("condeferrable",B(opts.mode.is_some())),("condeferred",B(opts.mode==Some(true))),
            ("convalidated",B(true)),("conrelid",id(t.oid)),("contypid",id(0)),("conindid",id(x.oid)),
            ("conparentid",id(0)),("confrelid",id(0)),("conislocal",B(true)),("coninhcount",I(0)),
            ("confupdtype",text(" ")),("confdeltype",text(" ")),("confmatchtype",text(" ")),
            ("connoinherit",B(true)),("conkey",text(&format!("{{{}}}",keys.join(",")))),
            ("conexclop",if opts.exclude { text(&methods::exclusion_operators(t,x)) } else { N })]),
        _ => {}
    }
}

fn type_rows(rows: &mut Rows) {
    for line in metadata::COMPOSITES.lines() {
        let f: Vec<_> = line.split('|').collect();
        if let [oid,name,relation,array] = f.as_slice() {
            rows.push(&[("oid",id(int(oid))),("typname",text(name)),("typnamespace",id(11)),("typowner",id(10)),
                ("typlen",I(-1)),("typtype",text("c")),("typcategory",text("C")),("typisdefined",B(true)),
                ("typdelim",text(",")),("typrelid",id(int(relation))),("typelem",id(0)),("typarray",id(int(array))),
                ("typalign",text("d")),("typstorage",text("x")),("typcollation",id(0)),("typbasetype",id(0)),
                ("typtypmod",I(-1)),("typndims",I(0))]);
        }
    }
    for line in metadata::TYPES.lines() {
        let f: Vec<_> = line.split('|').collect();
        if let [oid,name,_,kind,cat,elem,array,len,byval,align,storage,coll,delim,input,output] = f.as_slice() {
            rows.push(&[("oid",id(int(oid))),("typname",text(name)),("typnamespace",id(11)),("typowner",id(10)),
                ("typlen",I(len.parse().unwrap_or(-1))),("typbyval",B(*byval=="t")),("typtype",text(kind)),
                ("typcategory",text(cat)),("typisdefined",B(true)),("typdelim",text(delim)),("typrelid",id(0)),
                ("typelem",id(int(elem))),("typarray",id(int(array))),("typalign",text(align)),
                ("typstorage",text(storage)),("typcollation",id(int(coll))),("typinput",text(input)),("typoutput",text(output)),
                ("typbasetype",id(0)),("typtypmod",I(-1)),("typndims",I(0))]);
        }
    }
}

/// int2vector and oidvector have a zero lower bound and space-delimited output.
fn vector(ty: Type, s: &str) -> Value {
    let items: Vec<_> = s.split_whitespace().map(|n| types::parse_text(ty,n).ok()).collect();
    let n = i32::try_from(items.len()).unwrap_or(0);
    types::Array::new(if n==0 {Vec::new()} else {vec![(n,0)]},items)
        .map_or(N,|a| Value::Array(ty,Box::new(a)))
}

pub(super) fn vector_text(v: &Value) -> Option<String> {
    if let Value::Array(_,items) = v {
        return Some(items.unnest().filter_map(|x| format_text(x.as_ref()?)).collect::<Vec<_>>().join(" "));
    }
    None
}

fn procs(rows: &mut Rows) {
    for line in metadata::PROCS.lines() {
        let f: Vec<_> = line.split('|').collect();
        if let [oid,name,args,ret,kind,vol,strict,set,src] = f.as_slice() {
            rows.push(&[("oid",id(int(oid))),("proname",text(name)),("pronamespace",id(11)),("proowner",id(10)),
                ("proargtypes",vector(Type::Int8,args)),("pronargs",num(args.split_whitespace().count())),("prorettype",id(int(ret))),
                ("prokind",text(kind)),("provolatile",text(vol)),("proisstrict",B(*strict=="t")),("proretset",B(*set=="t")),
                ("prosrc",text(src)),("prolang",id(12)),("provariadic",id(0)),("pronargdefaults",I(0))]);
        }
    }
}

fn columns(db:&Engine,rows: &mut Rows,t: &Table,base: &[(&str,Value)]) {
    for (n,c) in t.columns.iter().enumerate() {
        let (precision,scale,radix) = match c.ty {
            Type::Int2 => (I(16),I(0),I(2)), Type::Float4 => (I(24),N,I(2)),
            Type::Int4 => (I(32),I(0),I(2)), Type::Int8 => (I(64),I(0),I(2)),
            Type::Float8 => (I(53),N,I(2)),
            Type::Numeric => match c.max_length {
                Some(raw) => { let (p,s) = bind::precision(raw); (I(p),I(s),I(10)) }
                None => (N,N,I(10)),
            }
            _ => (N,N,N),
        };
        let len = if c.ty.is_text() { c.max_length } else { None };
        let mut fields = base.to_vec();
        if let Some(always) = c.identity {
            fields.push(("identity_generation",text(if always {"ALWAYS"} else {"BY DEFAULT"})));
            if let Some(s) = db.owned_sequences(&t.key(),Some(&c.name)).first() {
                fields.extend([("identity_start",text(&s.start.to_string())),("identity_increment",text(&s.step.to_string())),
                    ("identity_maximum",text(&s.max.to_string())),("identity_minimum",text(&s.min.to_string())),("identity_cycle",yn(s.cycle))]);
            }
        }
        fields.extend([
            ("column_name",text(&c.name)),("ordinal_position",num(n.saturating_add(1))),
            ("column_default",default_sql(db,c).map(Value::Text).unwrap_or(N)),("is_nullable",yn(!c.not_null)),
            ("data_type",text(if c.ty.element().is_some() {"ARRAY"} else {c.ty.name()})),("udt_name",text(c.ty.internal_name())),("udt_schema",text("pg_catalog")),
            ("character_maximum_length",len.map(num).unwrap_or(N)),
            ("character_octet_length",len.and_then(|n| n.checked_mul(4)).map(num).unwrap_or(N)),
            ("numeric_precision",precision),("numeric_scale",scale),("numeric_precision_radix",radix),
            ("is_identity",yn(c.identity.is_some())),("is_generated",text(if c.generated.is_some() {"ALWAYS"} else {"NEVER"})),
            ("generation_expression",c.generated.as_ref().and_then(expression).map_or(N,Value::Text)),("is_updatable",yn(true)),
            ("is_self_referencing",yn(false)),("dtd_identifier",text(&n.saturating_add(1).to_string()))]);
        rows.push(&fields);
    }
}

fn information(db: &Engine,rows: &mut Rows,t: &Table) {
    let schema = db.space_name(t.schema);
    let database = &db.settings.database;
    let base = [("table_catalog",text(database)),("table_schema",text(schema)),("table_name",text(&t.name)),
        ("udt_catalog",text(database)),("constraint_catalog",text(database)),("constraint_schema",text(schema)),
        ("is_deferrable",yn(false)),("initially_deferred",yn(false)),("enforced",yn(true))];
    let name = rows.table.name.as_str();
    match name {
        "views" if t.kind() == "view" => {
            if let Some(v) = &t.view {
                let mut fields = base.to_vec();
                let up = db.expand(t.oid,v).map_or(false,|p| p.read_only().is_none());
                let triggered = |op: &str| yn(db.objects.triggers.values().any(|(tr,_)| tr.table_oid==t.oid && tr.instead && tr.events.iter().any(|e| e == op)));
                fields.extend([("view_definition",text(&db.view_sql(t,false))),("check_option",text(if v.check.is_empty() { "NONE" } else { &v.check })),
                    ("is_updatable",yn(up)),("is_insertable_into",yn(up)),("is_trigger_insertable_into",triggered("INSERT")),
                    ("is_trigger_updatable",triggered("UPDATE")),("is_trigger_deletable",triggered("DELETE"))]);
                rows.push(&fields);
            }
        }
        "tables" if t.kind() != "materialized view" => {
            let mut fields = base.to_vec();
            fields.extend([("table_type",text(if t.view.is_some() { "VIEW" } else if t.schema == temporary::TEMP { "LOCAL TEMPORARY" } else { "BASE TABLE" })),("is_insertable_into",yn(true)),("is_typed",yn(false))]);
            rows.push(&fields);
        }
        "columns" => columns(db,rows,t,&base),
        "role_table_grants"|"column_privileges"|"table_privileges" => {
            let a=db.acl(t.oid,"table");
            let mut seen=BTreeSet::new();
            for g in &a.items {
                if name=="role_table_grants" && g.to==0 { continue; }
                if g.to!=0 && !db.sec().has(db.uid(),g.to,"usage") && !db.sec().has(db.uid(),g.by,"usage") { continue; }
                if g.right=="maintain" { continue; }
                let mut fields=base.to_vec();
                fields.extend([("grantor",text(db.sec().name(g.by))),("grantee",text(db.sec().name(g.to))),
                    ("privilege_type",text(&g.right.to_ascii_uppercase())),("with_hierarchy",yn(g.right=="select")),
                    ("is_grantable",yn(g.option || db.sec().has(g.to,a.owner,"usage")))]);
                if name!="column_privileges" {
                    if g.column.is_empty() { rows.push(&fields); }
                } else if grants::rights("column").contains(&g.right.as_str()) {
                    for c in &t.columns {
                        if !g.column.is_empty() && c.name!=g.column { continue; }
                        if !seen.insert((g.by,g.to,g.right.clone(),c.name.clone())) { continue; }
                        fields.push(("column_name",text(&c.name)));
                        rows.push(&fields);
                        fields.pop();
                    }
                }
            }
        }
        "table_constraints"|"key_column_usage"|"constraint_column_usage"|"constraint_table_usage" => {
            if name == "table_constraints" {
                for (i,c) in t.columns.iter().enumerate() {
                    if c.not_null {
                        let mut fields = base.to_vec();
                        fields.push(("constraint_type",text("CHECK")));
                        fields.push(("constraint_name",text(&format!("{}_{}_{}_not_null",t.schema,t.oid,i.saturating_add(1)))));
                        rows.push(&fields);
                    }
                }
            }
            for x in t.indexes.iter().filter(|x| x.owner != Owner::None && !x.extra.options.exclude) {
                let mut fields = base.to_vec();
                fields.retain(|(n,_)| !matches!(*n,"is_deferrable"|"initially_deferred"));
                fields.push(("is_deferrable",yn(x.extra.options.mode.is_some())));
                fields.push(("initially_deferred",yn(x.extra.options.mode==Some(true))));
                if x.owner==Owner::Unique { fields.push(("nulls_distinct",yn(!x.extra.options.nulls_equal))); }
                fields.push(("constraint_name",text(&x.spec.name)));
                fields.push(("constraint_type",text(if x.owner == Owner::Primary { "PRIMARY KEY" } else { "UNIQUE" })));
                if matches!(name,"table_constraints"|"constraint_table_usage") { rows.push(&fields); }
                else {
                    for (n,&i) in x.keys.iter().enumerate() {
                        if let Some(c) = t.columns.get(i) {
                            let mut f = fields.clone();
                            f.push(("column_name",text(&c.name)));
                            f.push(("ordinal_position",num(n.saturating_add(1))));
                            rows.push(&f);
                        }
                    }
                }
            }
        }
        _ => {}
    }
}

/// One pg_locks row.
struct LockRow { database: u32, kind: &'static str, rel: Option<u32>, slot: Option<i32>, xid: Option<u64>, pid: u32, mode: u8, granted: bool }

impl Engine {
    /// Sessions waiting in the row/table lock manager, with PostgreSQL's
    /// wait_event names, so pg_stat_activity can report lock waits.
    fn lock_waits(&self) -> Result<Vec<(u32,&'static str)>, SqlError> {
        let mut waits = Vec::new();
        for lock in self.pg_locks()? {
            if lock.granted { continue; }
            if !waits.iter().any(|(p,_)| *p == lock.pid) { waits.push((lock.pid,lock.kind)); }
        }
        Ok(waits)
    }

    /// The lock table as PostgreSQL shows it. A row lock lives in the
    /// tuple, not the lock table: a holder shows only its transaction ID.
    /// The first waiter for a row holds the heavyweight tuple lock and
    /// waits on a holder's ID (transactionid); later waiters queue on the
    /// tuple lock (tuple). A unique-key waiter waits on the inserter's ID.
    /// Lists every database's lock table (each database has its own).
    fn pg_locks(&self) -> Result<Vec<LockRow>, SqlError> {
        let tables = match &self.replication {
            Some(node) => node.sessions.lock_tables(),
            None => self.tx()?.locks.as_ref().map_or_else(Vec::new,|c| vec![(self.sec().database,c.manager.clone())]),
        };
        let mut out = Vec::new();
        for (database,manager) in tables { Self::lock_rows(database,&manager,&mut out); }
        Ok(out)
    }

    fn lock_rows(database: u32, manager: &locks::Manager, out: &mut Vec<LockRow>) {
        use locks::Resource::*;
        let xids = manager.xids();
        let xid_of = |pid: u32| xids.iter().find(|(p,_)| *p == pid).map(|(_,x)| *x);
        for &(pid,xid) in &xids {
            out.push(LockRow { database, kind: "transactionid", rel: None, slot: None, xid: Some(xid), pid, mode: 6 /* ExclusiveLock */, granted: true });
        }
        let report = manager.report();
        let mut first: Vec<locks::Resource> = Vec::new();
        for (resource,pid,mode,granted) in &report {
            let (pid,mode,granted) = (*pid,*mode,*granted);
            match resource {
                Schema | Writers => {}
                Table(oid) => out.push(LockRow { database, kind: "relation", rel: Some(*oid), slot: None, xid: None, pid, mode, granted }),
                Row(oid,_,n) if !granted => {
                    let holder = report.iter().find(|(r,p,_,g)| r == resource && *g && *p != pid).map(|(_,p,_,_)| *p);
                    // Tuple lock strength: key share, share, no key update, update.
                    let tuple = match mode { locks::KEY_SHARE => 0, locks::SHARE => 1, locks::NO_KEY => 6, _ => 7 };
                    let slot = i32::try_from(*n).ok();
                    if holder.is_some() && !first.contains(resource) {
                        first.push(resource.clone());
                        out.push(LockRow { database, kind: "tuple", rel: Some(*oid), slot, xid: None, pid, mode: tuple, granted: true });
                        out.push(LockRow { database, kind: "transactionid", rel: None, slot: None, xid: holder.and_then(|h| xid_of(h)), pid, mode: locks::SHARE, granted: false });
                    } else {
                        out.push(LockRow { database, kind: "tuple", rel: Some(*oid), slot, xid: None, pid, mode: tuple, granted: false });
                    }
                }
                Key(..) if !granted => {
                    let holder = report.iter().find(|(r,p,_,g)| r == resource && *g && *p != pid).map(|(_,p,_,_)| *p);
                    out.push(LockRow { database, kind: "transactionid", rel: None, slot: None, xid: holder.and_then(|h| xid_of(h)), pid, mode: locks::SHARE, granted: false });
                }
                Row(..) | Key(..) => {}
            }
        }
    }

    fn statistics(&self, node: &repl::Node, rows: &mut Rows, name: &str, waits: &[(u32,&'static str)]) -> Result<(), SqlError> {
        let stamp = |n: u64| if n == 0 { N } else {
            types::Temporal::recv(types::TimeKind::Timestamptz, &n.to_be_bytes()).map(Value::Temporal).unwrap_or(N)
        };
        let all = self.sec().has(self.uid(), 3375, "usage");
        if name == "pg_stat_archiver" {
            let s = node.archiver_stats()?;
            rows.push(&[("archived_count",Value::Int8(s.archived)),("failed_count",Value::Int8(s.failed)),
                ("last_archived_wal",s.last.map_or(N,Value::Text)),("last_archived_time",stamp(s.time)),
                ("last_failed_wal",s.failure.map_or(N,Value::Text)),("last_failed_time",stamp(s.failed_at))]);
            return Ok(());
        }
        if name == "pg_stat_wal_receiver" {
            if let Some(r) = node.receiver()? {
                if !all { rows.push(&[("pid",I(2000000001))]); return Ok(()); }
                rows.push(&[("pid",I(2000000001)),("status",text("streaming")),
                    ("receive_start_lsn",Value::Text(repl::lsn(r.start))),("receive_start_tli",I(r.timeline as i32)),
                    ("written_lsn",Value::Text(repl::lsn(r.written))),("flushed_lsn",Value::Text(repl::lsn(r.flushed))),
                    ("received_tli",I(r.timeline as i32)),("last_msg_send_time",stamp(r.sent)),
                    ("last_msg_receipt_time",stamp(r.receipt)),("latest_end_lsn",Value::Text(repl::lsn(r.latest))),
                    ("slot_name",r.slot.map_or(N,Value::Text)),("sender_host",Value::Text(r.host)),("sender_port",I(r.port))]);
            }
            return Ok(());
        }
        let sessions = node.sessions.list();
        let senders = node.senders()?;
        for r in sessions {
            let visible = all || self.sec().has(self.uid(),r.role,"usage");
            let mut fields = vec![("pid",I(r.pid as i32)),("usesysid",id(r.role)),
                ("usename",text(self.sec().name(r.role))),("application_name",text(&r.application))];
            if !r.database.is_empty() {
                fields.push(("datid",id(r.datid)));
                fields.push(("datname",text(&r.database)));
            }
            if visible {
                fields.push(("client_addr",types::Inet::parse(types::NetKind::Inet,&r.addr).map(Value::Inet).unwrap_or(N)));
                fields.push(("client_port",I(i32::from(r.port))));
                fields.push(("backend_start",stamp(r.start)));
            }
            if name == "pg_stat_replication" {
                let Some(p) = senders.iter().find(|p| p.pid == r.pid) else { continue; };
                if visible {
                    fields.extend_from_slice(&[("state",text(&p.state)),("sync_state",text(&p.sync)),("sent_lsn",text(&p.sent)),
                        ("write_lsn",text(&p.write)),("flush_lsn",text(&p.flush)),("replay_lsn",text(&p.apply)),
                        ("reply_time",stamp(p.reply)),("sync_priority",I(if p.sync == "async" { 0 } else { 1 }))]);
                }
            } else if visible {
                fields.extend_from_slice(&[("state",text(&r.state)),("backend_type",text(&r.backend)),
                    ("xact_start",stamp(r.transaction)),("query_start",stamp(r.query_start)),("state_change",stamp(r.changed)),
                    ("query",text(&r.query)),("backend_xid",r.xid.map_or(N,|x| text(&x.to_string())))]);
                if let Some((kind, event)) = &r.wait {
                    fields.push(("wait_event_type",text(kind)));
                    fields.push(("wait_event",text(event)));
                } else if let Some((_, event)) = waits.iter().find(|(p,_)| *p == r.pid) {
                    fields.push(("wait_event_type",text("Lock")));
                    fields.push(("wait_event",text(event)));
                }
            } else {
                fields.push(("query",text("<insufficient privilege>")));
            }
            rows.push(&fields);
        }
        if name == "pg_stat_activity" {
            if node.receiver()?.is_some() { rows.push(&[("pid",I(2000000001)),("backend_type",text("walreceiver"))]); }
            if node.archiving()? { rows.push(&[("pid",I(2000000002)),("backend_type",text("archiver"))]); }
        }
        Ok(())
    }

    pub(super) fn system_rows(&self,table: &Table) -> Result<Vec<Row>,SqlError> {
        let mut rows = Rows { table,rows: Vec::new() };
        let name = table.name.as_str();
        let db = &self.settings.database;
        match name {
            "pg_type" => type_rows(&mut rows),
            "pg_statistic" | "pg_stats" => self.statistic_rows(&mut rows)?,
            "pg_proc" | "routines" | "parameters" => {
                if name=="pg_proc" { procs(&mut rows); }
                self.routine_rows(&mut rows)?;
            }
            "pg_trigger" | "triggers" => self.trigger_rows(&mut rows)?,
            "pg_language" => for (oid,lang) in [(12,"internal"),(13,"c"),(14,"sql"),(13671,"plpgsql")] {
                rows.push(&[("oid",id(oid)),("lanname",text(lang)),("lanowner",id(10)),
                    ("lanispl",B(oid==13671)),("lanpltrusted",B(oid>=14))]);
            }
            "pg_range" => for (oid,sub,multi,opc,canonical,diff) in [
                (3904,23,4451,1978,3914,3922),(3906,1700,4532,3125,0,3924),
                (3908,1114,4533,3128,0,3929),(3910,1184,4534,3127,0,3930),
                (3912,1082,4535,3122,3915,3925),(3926,20,4536,3124,3928,3923)] {
                rows.push(&[("rngtypid",id(oid)),("rngsubtype",id(sub)),("rngmultitypid",id(multi)),
                    ("rngcollation",id(0)),("rngsubopc",id(opc)),
                    ("rngcanonical",id(canonical)),("rngsubdiff",id(diff))]);
            }
            "pg_am"|"pg_opclass"|"pg_opfamily"|"pg_amop"|"pg_amproc" => for row in methods::catalog(name,self.extension_installed("btree_gist")).unwrap_or_default() {
                rows.push(&row);
            }
            "pg_collation" => for (oid,coll) in [(100,"default"),(950,"C")] {
                rows.push(&[("oid",id(oid)),("collname",text(coll)),("collnamespace",id(11)),("collowner",id(10)),
                    ("collprovider",text(if oid==100 {"d"} else {"c"})),("collisdeterministic",B(true)),("collencoding",I(-1))]);
            }
            "pg_roles"|"pg_authid"|"pg_shadow"|"pg_user"|"pg_db_role_setting" => {
                let secret=matches!(name,"pg_authid"|"pg_shadow");
                if secret && !self.superuser() { return Err(roles::denied(format!("permission denied for table {}",name))); }
                for (&oid,r) in &self.sec().roles {
                    if matches!(name,"pg_shadow"|"pg_user") && !r.login { continue; }
                    if name=="pg_db_role_setting" && r.config.is_empty() { continue; }
                    let pass=if !secret { text("********") } else if r.password.is_empty() { N } else { text(&r.password) };
                    let until=if r.until.is_empty() { N } else { types::parse_in(Type::Timestamptz,&r.until,self.clock()?)? };
                    let config=if r.config.is_empty() { N } else {
                        types::arrays::strings(r.config.iter().map(|(k,v)|Some(format!("{}={}",k,v))).collect())?
                    };
                    rows.push(&[("oid",id(oid)),("rolname",text(&r.name)),("rolsuper",B(r.admin)),("rolinherit",B(r.inherit)),
                        ("rolcreatedb",B(r.createdb)),("rolcreaterole",B(r.createrole)),("rolreplication",B(r.replication)),
                        ("rolbypassrls",B(r.bypass)),("rolcanlogin",B(r.login)),("rolconnlimit",I(r.limit)),
                        ("rolpassword",pass.clone()),("rolvaliduntil",until.clone()),("rolconfig",config.clone()),
                        ("usename",text(&r.name)),("usesysid",id(oid)),("usecreatedb",B(r.createdb)),("usesuper",B(r.admin)),
                        ("userepl",B(r.replication)),("usebypassrls",B(r.bypass)),("passwd",pass),("valuntil",until),
                        ("useconfig",config.clone()),("setrole",id(oid)),("setdatabase",id(0)),("setconfig",config)]);
                }
                if name=="pg_db_role_setting" {
                    for x in self.sec().db_settings.values() {
                        let config=types::arrays::strings(x.config.iter().map(|(k,v)|Some(format!("{}={}",k,v))).collect())?;
                        rows.push(&[("setdatabase",id(x.database)),("setrole",id(x.role)),("setconfig",config)]);
                    }
                }
            }
            "pg_auth_members"|"applicable_roles" => for (&oid,m) in &self.sec().members {
                if name=="applicable_roles" && !self.sec().has(self.uid(),m.member,"member") { continue; }
                rows.push(&[("oid",id(oid)),("roleid",id(m.role)),("member",id(m.member)),("grantor",id(m.grantor)),
                    ("admin_option",B(m.admin)),("inherit_option",B(m.inherit)),("set_option",B(m.set)),
                    ("grantee",text(self.sec().name(m.member))),("role_name",text(self.sec().name(m.role))),("is_grantable",yn(m.admin))]);
            }
            "pg_default_acl" => for a in self.sec().acls.values().filter(|a|a.defaults) {
                let k=match a.kind.as_str() { "table"=>"r","schema"=>"n","sequence"=>"S","type"=>"T",_=>"f" };
                rows.push(&[("oid",id(a.id)),("defaclrole",id(a.owner)),("defaclnamespace",id(a.schema)),
                    ("defaclobjtype",text(k)),("defaclacl",self.acl_value(a.object,&a.kind,"")?)]);
            }
            "pg_policies"|"pg_policy" => for (&oid,p) in &self.sec().policies {
                let t=self.trigger_table(p.table)?;
                let cmd=match p.command.as_str() { "select"=>"r","update"=>"w","insert"=>"a","delete"=>"d",_=>"*" };
                let expr=|s:&str| if s.is_empty() { N } else if matches!(s,"true"|"false") { text(s) }
                    else { text(&format!("({})",s)) };
                rows.push(&[("oid",id(oid)),("polrelid",id(t.oid)),("polname",text(&p.name)),("polcmd",text(cmd)),
                    ("polpermissive",B(p.permissive)),("polroles",types::arrays::vector(Type::Int8,p.roles.iter().map(|&r|id(r)).collect())?),
                    ("polqual",expr(&p.using)),("polwithcheck",expr(&p.check)),("schemaname",text(self.space_name(t.schema))),
                    ("tablename",text(&t.name)),("policyname",text(&p.name)),("cmd",text(&p.command.to_ascii_uppercase())),
                    ("permissive",text(if p.permissive {"PERMISSIVE"} else {"RESTRICTIVE"})),
                    ("roles",types::arrays::strings(p.roles.iter().map(|&r|Some(if r==0 {"public"} else {self.sec().name(r)}.to_string())).collect())?),
                    ("qual",expr(&p.using)),("with_check",expr(&p.check))]);
            }
            "pg_database" => for (&oid,d) in &self.sec().databases {
                // initdb gives the templates an explicit ACL without TEMP for PUBLIC.
                let acl = if !self.sec().db_acls.contains_key(&oid) && matches!(oid,1|4) {
                    types::arrays::strings(self.acl(oid,"database").strings(self.sec(),"").into_iter().map(Some).collect())?
                } else { self.acl_value(oid,"database","")? };
                rows.push(&[("oid",id(oid)),("datname",text(&d.name)),("datdba",id(d.owner)),
                    ("encoding",I(if d.encoding=="UTF8" {6} else {0})),("datlocprovider",text(&d.provider)),
                    ("datistemplate",B(d.template)),("datallowconn",B(d.allow)),("dathasloginevt",B(false)),
                    ("datconnlimit",I(d.limit)),("dattablespace",id(1663)),("datacl",acl),
                    ("datcollate",text(&d.collate)),("datctype",text(&d.ctype)),
                    ("datlocale",if d.locale.is_empty() {N} else {text(&d.locale)})]);
            }
            // initdb's two tablespaces; only pg_default holds databases.
            "pg_tablespace" => for (oid,name) in [(1663u32,"pg_default"),(1664,"pg_global")] {
                rows.push(&[("oid",id(oid)),("spcname",text(name)),("spcowner",id(10)),("spcacl",N),("spcoptions",N)]);
            }
            "pg_stat_database" => {
                let sessions = self.replication.as_ref().map_or_else(Vec::new,|n| n.sessions.list());
                let mut all = vec![(0u32,N)];
                all.extend(self.sec().databases.iter().filter(|(_,d)| d.allow).map(|(&oid,d)| (oid,text(&d.name))));
                for (oid,name) in all {
                    let backends = sessions.iter().filter(|a| a.datid==oid && oid!=0).count();
                    let mut fields = vec![("datid",id(oid)),("datname",name),("numbackends",I(i32::try_from(backends).unwrap_or(i32::MAX)))];
                    for c in ["xact_commit","xact_rollback","blks_read","blks_hit","tup_returned","tup_fetched","tup_inserted",
                        "tup_updated","tup_deleted","conflicts","temp_files","temp_bytes","deadlocks","sessions",
                        "sessions_abandoned","sessions_fatal","sessions_killed"] { fields.push((c,Value::Int8(0))); }
                    for c in ["blk_read_time","blk_write_time","session_time","active_time","idle_in_transaction_time"] {
                        fields.push((c,Value::Float8(0.0)));
                    }
                    if oid==0 { fields.retain(|(c,_)| !c.starts_with("session") && *c!="idle_in_transaction_time" && *c!="active_time"); }
                    rows.push(&fields);
                }
            }
            "pg_extension" => {
                rows.push(&[("oid",id(13667)),("extname",text("plpgsql")),("extowner",id(10)),("extnamespace",id(11)),("extrelocatable",B(false)),("extversion",text("1.0"))]);
                for (n,(oid,version)) in self.objects.statistics.extensions.iter() {
                    rows.push(&[("oid",id(*oid)),("extname",text(n)),("extowner",id(10)),("extnamespace",id(2200)),("extrelocatable",B(true)),("extversion",text(version))]);
                }
            }
            "pg_stat_statements" | "pg_stat_statements_info" => self.statement_rows(&mut rows),
            "pg_stat_ssl" => {
                let suite = &self.settings.cipher;
                let bits = if suite.contains("AES_128") {128} else {256};
                rows.push(&[("pid",I(self.settings.pid as i32)),("ssl",B(self.settings.encrypted)),
                    ("version",if suite.is_empty() {N} else {text("TLSv1.3")}),
                    ("cipher",if suite.is_empty() {N} else {text(suite)}),
                    ("bits",if suite.is_empty() {N} else {I(bits)})]);
            }
            "pg_locks" => {
                // Every database's locks, as PostgreSQL lists them.
                for l in self.pg_locks()? {
                    let xid = l.xid.and_then(|x| i64::try_from(x).ok()).map(Value::Int8).unwrap_or(N);
                    rows.push(&[("locktype",text(l.kind)),
                        ("database",if l.rel.is_some() {id(l.database)} else {N}),
                        ("relation",l.rel.map(id).unwrap_or(N)),("page",l.slot.map(I).unwrap_or(N)),
                        ("transactionid",xid),("pid",I(l.pid as i32)),("mode",text(locks::name(l.mode))),
                        ("granted",B(l.granted)),("fastpath",B(false))]);
                }
            }
            "pg_stat_activity" | "pg_stat_archiver" | "pg_stat_replication" | "pg_stat_wal_receiver" => {
                let waits = self.lock_waits()?;
                if let Some(node) = &self.replication { self.statistics(node, &mut rows, name, &waits)?; }
                else if name == "pg_stat_activity" {
                    for (pid,event) in &waits {
                        if *pid == self.settings.pid { continue; }
                        rows.push(&[("pid",I(*pid as i32)),("wait_event_type",text("Lock")),
                            ("wait_event",text(event)),("state",text("active"))]);
                    }
                    rows.push(&[
                    ("client_addr",types::Inet::parse(types::NetKind::Inet,&self.settings.client_addr).map(Value::Inet).unwrap_or(N)),
                    ("client_port",I(i32::from(self.settings.client_port))),("pid",I(self.settings.pid as i32)),("datid",id(self.sec().database)),("datname",text(db)),
                    ("usesysid",id(10)),("usename",text(&self.settings.user)),("state",text("active")),("backend_type",text("client backend")),
                    ("application_name",self.settings.values.get("application_name").cloned().map(Value::Text).unwrap_or(N))]);
                }
            }
            "pg_timezone_names" | "pg_timezone_abbrevs" => {
                let now = if self.tx_start == 0 { settings::micros()? } else { self.tx_start };
                let offset = |o: i32| datetime::make_interval(0,0,0,0,0,0,f64::from(o)).map(Value::Temporal);
                if name == "pg_timezone_names" {
                    for (zone,abbrev,o,dst) in types::zone_names(now) {
                        rows.push(&[("name",text(&zone)),("abbrev",text(&abbrev)),("utc_offset",offset(o)?),("is_dst",B(dst))]);
                    }
                } else {
                    for (abbrev,o,dst) in types::zone_abbrevs(now) {
                        rows.push(&[("abbrev",text(&abbrev)),("utc_offset",offset(o)?),("is_dst",B(dst))]);
                    }
                }
            }
            "pg_settings" => for (k,v) in self.settings.values.iter() {
                rows.push(&[("name",text(k)),("setting",text(v)),("context",text("user")),("vartype",text("string"))]);
            }
            "enabled_roles" => for (&oid,r) in &self.sec().roles {
                if self.sec().has(self.uid(),oid,"usage") { rows.push(&[("role_name",text(&r.name))]); }
            }
            "character_sets" => rows.push(&[("character_set_name",text("UTF8")),("character_repertoire",text("UCS")),
                ("form_of_use",text("UTF8")),("default_collate_catalog",text(db)),("default_collate_schema",text("pg_catalog")),
                ("default_collate_name",text("C"))]),
            "pg_init_privs" if self.spaces.contains_key(&2200) => {
                rows.push(&[("objoid",id(2200)),("classoid",id(2615)),("objsubid",I(0)),
                    ("privtype",text("i")),("initprivs",text(PUBLIC_ACL))]);
            }
            "schemata"|"pg_namespace" => for (&oid,s) in &self.spaces {
                rows.push(&[("oid",id(oid)),("nspname",text(&s.name)),
                    ("nspacl",self.acl_value(oid,"schema","")?),("nspowner",id(self.owner_id(oid))),
                    ("catalog_name",text(db)),("schema_name",text(&s.name)),("schema_owner",text(self.sec().name(self.owner_id(oid))))]);
            }
            _ => {}
        }
        if name == "pg_description" {
            for (&oid,s) in &self.spaces {
                if !s.comment.is_empty() {
                    rows.push(&[("objoid",id(oid)),("classoid",id(2615)),("objsubid",I(0)),("description",text(&s.comment))]);
                }
            }
        }
        if matches!(name,"pg_type"|"pg_enum"|"domains"|"pg_class"|"pg_attribute"|"pg_constraint") {
            self.named_rows(&mut rows);
        }
        if name == "pg_class" {
            for t in self.virtuals.values().filter(|t| !self.extension_hidden(&t.name)) { class(self,&mut rows,t,None); }
        } else if name == "pg_attribute" {
            for t in self.virtuals.values().filter(|t| !self.extension_hidden(&t.name)) {
                self.check_cancel()?;
                for (n,c) in t.columns.iter().enumerate() { attribute(self,&mut rows,t.oid,n,c,false); }
            }
        }
        for seq in self.objects.sequences.values() {
            sequence_rows(self,&mut rows,seq)?;
        }
        for t in self.tables.values() {
            self.check_cancel()?;
            if matches!(name,"pg_constraint"|"table_constraints"|"check_constraints"|"key_column_usage"|"referential_constraints"|"pg_depend") {
                rule_rows(self,&mut rows,t)?;
            }
            match name {
                "pg_type" => rows.push(&[("oid",id(t.oid)),("typname",text(&t.name)),("typnamespace",id(t.schema)),
                    ("typowner",id(self.owner_id(t.oid))),("typlen",I(-1)),("typtype",text("c")),("typcategory",text("C")),
                    ("typisdefined",B(true)),("typdelim",text(",")),("typrelid",id(t.oid)),("typelem",id(0)),
                    ("typarray",id(0)),("typalign",text("d")),("typstorage",text("x")),("typcollation",id(0)),
                    ("typbasetype",id(0)),("typtypmod",I(-1)),("typndims",I(0))]),
                "pg_class" => class(self,&mut rows,t,None),
                "pg_attribute" => for (n,c) in t.columns.iter().enumerate() { attribute(self,&mut rows,t.oid,n,c,false); }
                "pg_attrdef" => for (n,c) in t.columns.iter().enumerate() {
                    if let Some(expr) = c.generated.as_ref().and_then(expression).or_else(||default_sql(self,c)) {
                        let oid = t.oid.wrapping_mul(1601).wrapping_add(n as u32);
                        rows.push(&[("oid",id(oid)),("adrelid",id(t.oid)),("adnum",num(n.saturating_add(1))),("adbin",text(&expr))]);
                    }
                }
                "pg_description" => for ((oid,n),comment) in &t.comments {
                    rows.push(&[("objoid",id(*oid)),("classoid",id(1259)),("objsubid",num(*n)),("description",text(comment))]);
                }
                "pg_views" if t.kind()=="view" => rows.push(&[("schemaname",text(self.space_name(t.schema))),
                    ("viewname",text(&t.name)),("viewowner",text(self.sec().name(self.owner_id(t.oid)))),("definition",text(&self.view_sql(t,false)))]),
                "pg_matviews" if t.kind()=="materialized view" => rows.push(&[("schemaname",text(self.space_name(t.schema))),
                    ("matviewname",text(&t.name)),("matviewowner",text(self.sec().name(self.owner_id(t.oid)))),("definition",text(&self.view_sql(t,false))),
                    ("hasindexes",B(!t.indexes.is_empty())),("ispopulated",B(t.view.as_ref().map_or(false,|v| v.populated)))]),
                "pg_tables" if t.view.is_none() => rows.push(&[("schemaname",text(self.space_name(t.schema))),("tablename",text(&t.name)),
                    ("tableowner",text(self.sec().name(self.owner_id(t.oid)))),("rowsecurity",B(self.sec().acls.get(&t.oid).map_or(false,|a|a.enabled))),("hastriggers",B(has_triggers(self,t))),("hasindexes",B(!t.indexes.is_empty()))]),
                "pg_stat_all_tables"|"pg_stat_user_tables"|"pg_stat_sys_tables"|"pg_statio_all_tables"|"pg_statio_user_tables"|"pg_statio_sys_tables"
                    if t.view.as_ref().map_or(true,|v| v.materialized) => self.stat_table_row(&mut rows,t),
                _ if table.schema == 13317 => information(self,&mut rows,t),
                _ => {}
            }
            if matches!(name,"pg_class"|"pg_attribute"|"pg_indexes"|"pg_index"|"pg_constraint") {
                for x in &t.indexes { indexes(self,&mut rows,t,x); }
            } else if name.starts_with("pg_stat_") && name.ends_with("_indexes") || name.starts_with("pg_statio_") && name.ends_with("_indexes") {
                if t.view.as_ref().map_or(true,|v| v.materialized) {
                    for x in &t.indexes { self.stat_index_row(&mut rows,t,x); }
                }
            }
        }
        Ok(rows.rows)
    }
}

fn routine_return(f: &plpgsql::Routine) -> u32 {
    if f.trigger { return 2279; }
    match f.outputs.as_slice() {
        [] => 2278,
        [(_,ty)] if !f.procedure => ty.oid(),
        _ => 2249,
    }
}

fn parameter(name: &str, ty: Type) -> String {
    if name.is_empty() { ty.name().to_string() } else { format!("{} {}",quote(name),ty.name()) }
}

fn arguments(f: &plpgsql::Routine, defaults: bool) -> String {
    f.args.iter().map(|a| {
        let mut s = if a.mode=="in" && !f.procedure { String::new() } else { format!("{} ",a.mode.to_ascii_uppercase()) };
        s.push_str(&parameter(&a.name,a.ty));
        if defaults && !a.default.is_empty() { s.push_str(" DEFAULT "); s.push_str(&a.default); }
        s
    }).collect::<Vec<_>>().join(", ")
}

fn result_type(f: &plpgsql::Routine) -> Option<String> {
    if f.procedure { return None; }
    if f.table_result {
        let fields: Vec<_> = f.outputs.iter().map(|(n,t)| parameter(n,*t)).collect();
        return Some(format!("TABLE({})",fields.join(", ")));
    }
    let ty = builtin::format_type(routine_return(f),None)?;
    Some(if f.set { format!("SETOF {}",ty) } else { ty })
}

impl Engine {
    pub(super) fn function_definition(&self,oid:u32,kind:&str) -> Option<String> {
        let f = self.objects.functions.get(&oid)?;
        if kind=="pg_get_function_result" { return result_type(f); }
        let args = arguments(f,kind!="pg_get_function_identity_arguments");
        if kind!="pg_get_functiondef" { return Some(args); }
        let label = if f.procedure {"procedure"} else {"function"};
        let mut sql = format!("CREATE OR REPLACE {} {}.{}({})\n",label.to_ascii_uppercase(),
            quote(self.space_name(f.schema)),quote(&f.name),args);
        if let Some(ret) = result_type(f) { sql.push_str(&format!(" RETURNS {}\n",ret)); }
        sql.push_str(&format!(" LANGUAGE {}\n",f.language));
        let mut flags = Vec::new();
        if f.volatility!="volatile" { flags.push(f.volatility.to_ascii_uppercase()); }
        if f.strict { flags.push("STRICT".to_string()); }
        if f.definer { flags.push("SECURITY DEFINER".to_string()); }
        if !flags.is_empty() { sql.push_str(&format!(" {}\n",flags.join(" "))); }
        if let Some(path)=&f.path { sql.push_str(&format!(" SET search_path TO {}\n",path)); }
        // Quote independently of the delimiter in the original DDL.
        let mut tag = format!("${}$",label);
        while f.body.contains(&tag) { tag = format!("$_{}",tag.strip_prefix('$').unwrap_or("")); }
        sql.push_str(&format!("AS {}{}{}\n",tag,f.body,tag));
        Some(sql)
    }

    fn routine_rows(&self, rows: &mut Rows) -> Result<(),SqlError> {
        let db = &self.settings.database;
        for (&oid,f) in &self.objects.functions {
            self.check_cancel()?;
            let schema = self.space_name(f.schema);
            let specific = format!("{}_{}",f.name,oid);
            let mut params: Vec<_> = f.args.iter().map(|a| (a.name.as_str(),a.ty,a.mode.as_str(),a.default.as_str())).collect();
            if f.table_result { params.extend(f.outputs.iter().map(|(n,t)| (n.as_str(),*t,"table",""))); }
            let ret = routine_return(f);
            let source = if f.sql_body { "" } else { &f.body };
            if rows.table.name=="parameters" {
                for (i,(name,ty,mode,default)) in params.iter().enumerate() {
                    let mode = match *mode { "table"|"out"=>"OUT","inout"=>"INOUT",_=>"IN" };
                    rows.push(&[("specific_catalog",text(db)),("specific_schema",text(schema)),("specific_name",text(&specific)),
                        ("ordinal_position",num(i.saturating_add(1))),("parameter_mode",text(mode)),("is_result",yn(false)),
                        ("as_locator",yn(false)),("parameter_name",if name.is_empty() {N} else {text(name)}),
                        ("data_type",text(if ty.element().is_some() {"ARRAY"} else {ty.name()})),
                        ("udt_catalog",text(db)),("udt_schema",text("pg_catalog")),("udt_name",text(ty.internal_name())),
                        ("dtd_identifier",text(&i.saturating_add(1).to_string())),
                        ("parameter_default",if default.is_empty() {N} else {text(default)})]);
                }
            } else if rows.table.name=="routines" {
                let ty = builtin::format_type(ret,None).unwrap_or_default();
                let udt = metadata::TYPES.lines().find(|line| line.split('|').next().and_then(|n| n.parse::<u32>().ok())==Some(ret))
                    .and_then(|line| line.split('|').nth(1)).unwrap_or("");
                rows.push(&[("specific_catalog",text(db)),("specific_schema",text(schema)),("specific_name",text(&specific)),
                    ("routine_catalog",text(db)),("routine_schema",text(schema)),("routine_name",text(&f.name)),
                    ("routine_type",text(if f.procedure {"PROCEDURE"} else {"FUNCTION"})),
                    ("data_type",if f.procedure {N} else {text(if ty.ends_with("[]") {"ARRAY"} else {&ty})}),
                    ("type_udt_catalog",text(db)),("type_udt_schema",text("pg_catalog")),("type_udt_name",text(udt)),
                    ("routine_body",text(if f.language=="sql" {"SQL"} else {"EXTERNAL"})),
                    ("routine_definition",text(source)),("external_language",text(&f.language.to_ascii_uppercase())),
                    ("parameter_style",text("GENERAL")),("is_deterministic",yn(f.volatility=="immutable")),
                    ("is_null_call",if f.procedure {N} else {yn(f.strict)}),("sql_data_access",text("MODIFIES")),
                    ("security_type",text(if f.definer {"DEFINER"} else {"INVOKER"}))]);
            } else {
                let inputs: Vec<_> = f.args.iter().filter(|a| a.mode!="out").map(|a| a.ty.oid().to_string()).collect();
                let modes = params.iter().any(|a| a.2!="in");
                let names = params.iter().any(|a| !a.0.is_empty());
                let variadic = f.args.iter().find(|a| a.mode=="variadic").and_then(|a| a.ty.element()).map_or(0,Type::oid);
                rows.push(&[("oid",id(oid)),("proname",text(&f.name)),("pronamespace",id(f.schema)),("proowner",id(self.owner_id(oid))),
                    ("proacl",self.acl_value(oid,"function","")?),
                    ("proconfig",if let Some(path)=&f.path { types::arrays::strings(vec![Some(format!("search_path={}",path))])? } else { N }),
                    ("prolang",id(if f.language=="sql" {14} else {13671})),("prokind",text(if f.procedure {"p"} else {"f"})),
                    ("prorettype",id(ret)),("proargtypes",vector(Type::Int8,&inputs.join(" "))),
                    ("proallargtypes",if modes { types::arrays::vector(Type::Int8,params.iter().map(|a| id(a.1.oid())).collect())? } else {N}),
                    ("proargmodes",if modes { types::arrays::vector(Type::Text,params.iter().map(|a| text(match a.2 {
                        "out"=>"o","inout"=>"b","variadic"=>"v","table"=>"t",_=>"i" })).collect())? } else {N}),
                    ("proargnames",if names {types::arrays::vector(Type::Text,params.iter().map(|a| text(a.0)).collect())?} else {N}),
                    ("pronargs",num(inputs.len())),("pronargdefaults",num(f.args.iter().filter(|a| !a.default.is_empty()).count())),
                    ("provariadic",id(variadic)),("prosrc",text(source)),("proisstrict",B(f.strict)),("proretset",B(f.set)),
                    ("provolatile",text(f.volatility.get(..1).unwrap_or("v"))),("prosecdef",B(f.definer)),
                    ("proparallel",text("u")),("procost",I(100)),("prorows",I(if f.set {1000} else {0})),("prosupport",id(0))]);
            }
        }
        Ok(())
    }

    fn trigger_action(&self,t:&plpgsql::Trigger) -> String {
        let args: Vec<_> = t.args.iter().map(|s| format!("'{}'",s.replace('\'',"''"))).collect();
        format!("EXECUTE FUNCTION {}({})",self.reg_name(24,t.function_oid),args.join(", "))
    }

    pub(super) fn trigger_definition(&self,oid:u32,pretty:bool) -> Option<String> {
        let (t,_) = self.objects.triggers.get(&oid)?;
        let table = self.trigger_table(t.table_oid).ok()?;
        let rel = if pretty { self.reg_name(2205,table.oid) }
            else { format!("{}.{}",quote(self.space_name(table.schema)),quote(&table.name)) };
        let mut events = Vec::new();
        for event in ["INSERT","DELETE","UPDATE","TRUNCATE"] {
            if !t.events.iter().any(|s| s==event) { continue; }
            if event=="UPDATE" && !t.columns.is_empty() {
                events.push(format!("UPDATE OF {}",t.columns.iter().map(|c| quote(c)).collect::<Vec<_>>().join(", ")));
            } else { events.push(event.to_string()); }
        }
        let condition = if t.condition.is_empty() { String::new() } else { format!(" WHEN ({})",t.condition) };
        Some(format!("CREATE TRIGGER {} {} {} ON {} FOR EACH {}{} {}",quote(&t.name),
            if t.before {"BEFORE"} else {"AFTER"},events.join(" OR "),rel,if t.row {"ROW"} else {"STATEMENT"},
            condition,self.trigger_action(t)))
    }

    fn trigger_rows(&self,rows:&mut Rows) -> Result<(),SqlError> {
        let db = &self.settings.database;
        for (&oid,(t,_)) in &self.objects.triggers {
            self.check_cancel()?;
            let table = self.trigger_table(t.table_oid)?;
            let schema = self.space_name(table.schema);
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
                        ("action_condition",if t.condition.is_empty() {N} else {text(&t.condition)})]);
                }
            }
            if rows.table.name=="pg_trigger" {
                let mut args = Vec::new();
                for s in &t.args { args.extend_from_slice(s.as_bytes()); args.push(0); }
                let keys: Vec<_> = t.columns.iter().filter_map(|s| table.column_index(s).map(|i| i.saturating_add(1).to_string())).collect();
                rows.push(&[("oid",id(oid)),("tgname",text(&t.name)),("tgrelid",id(table.oid)),("tgfoid",id(t.function_oid)),
                    ("tgtype",I(kind)),("tgenabled",text(if t.enabled {"O"} else {"D"})),("tgparentid",id(0)),
                    ("tgconstrrelid",id(0)),("tgconstrindid",id(0)),("tgconstraint",id(0)),("tgnargs",num(t.args.len())),
                    ("tgattr",vector(Type::Int2,&keys.join(" "))),("tgargs",Value::Bytea(args))]);
            }
        }
        Ok(())
    }
}

/// Sequence counters are separate from transactional table rows. Read the
/// durable reservation only when a view actually displays its value.
fn sequence_rows(db:&Engine, rows:&mut Rows, s:&sequence::Sequence) -> Result<(),SqlError> {
    use Value::Int8 as L;
    let schema = db.space_name(s.schema);
    let ty = match s.width { 2=>Type::Int2,4=>Type::Int4,_=>Type::Int8 };
    let owner = s.owner.as_ref().and_then(|(key,col)| {
        let t = db.tables.get(key)?;
        let i = t.column_index(col)?;
        Some((t,i,t.columns.get(i)?.identity.is_some()))
    });
    match rows.table.name.as_str() {
        "pg_class" => rows.push(&[("oid",id(s.id)),("relname",text(&s.name)),("relnamespace",id(s.schema)),
            ("relkind",text("S")),("reltype",id(0)),("reloftype",id(0)),("relowner",id(db.owner_id(s.id))),("relacl",db.acl_value(s.id,"sequence","")?),("relam",id(0)),
            ("relfilenode",id(s.heap)),("reltablespace",id(0)),("relpages",I(1)),("reltuples",Value::Float8(1.0)),
            ("relallvisible",I(0)),("reltoastrelid",id(0)),("relpersistence",text(if s.schema==temporary::TEMP {"t"} else {"p"})),("relnatts",I(3)),
            ("relchecks",I(0)),("relispopulated",B(true)),("relreplident",text("n")),("relrewrite",id(0))]),
        "pg_sequence" => rows.push(&[("seqrelid",id(s.id)),("seqtypid",id(ty.oid())),("seqstart",L(s.start)),
            ("seqincrement",L(s.step)),("seqmax",L(s.max)),("seqmin",L(s.min)),("seqcache",L(s.cache)),("seqcycle",B(s.cycle))]),
        "pg_sequences" => {
            let (last,called) = s.state(&db.tx()?)?;
            rows.push(&[("schemaname",text(schema)),("sequencename",text(&s.name)),("sequenceowner",text(db.sec().name(db.owner_id(s.id)))),
                ("data_type",id(ty.oid())),("start_value",L(s.start)),("min_value",L(s.min)),("max_value",L(s.max)),
                ("increment_by",L(s.step)),("cycle",B(s.cycle)),("cache_size",L(s.cache)),("last_value",if called && (db.allowed(db.uid(),s.id,"sequence","select","",false) || db.allowed(db.uid(),s.id,"sequence","usage","",false)) {L(last)} else {N})]);
        }
        "sequences" if !matches!(owner,Some((_,_,true))) && grants::rights("sequence").iter().any(|r|db.allowed(db.uid(),s.id,"sequence",r,"",false)) => {
            rows.push(&[("sequence_catalog",text(&db.settings.database)),("sequence_schema",text(schema)),("sequence_name",text(&s.name)),
                ("data_type",text(ty.name())),("numeric_precision",I(s.width.saturating_mul(8))),("numeric_precision_radix",I(2)),
                ("numeric_scale",I(0)),("start_value",text(&s.start.to_string())),("minimum_value",text(&s.min.to_string())),
                ("maximum_value",text(&s.max.to_string())),("increment",text(&s.step.to_string())),("cycle_option",yn(s.cycle))]);
        }
        "pg_depend" => if let Some((t,i,identity)) = owner {
            rows.push(&[("classid",id(1259)),("objid",id(s.id)),("objsubid",I(0)),("refclassid",id(1259)),
                ("refobjid",id(t.oid)),("refobjsubid",num(i.saturating_add(1))),("deptype",text(if identity {"i"} else {"a"}))]);
            if !identity && t.columns.get(i).map_or(false,|c| c.default.is_some()) {
                rows.push(&[("classid",id(2604)),("objid",id(t.oid.wrapping_mul(1601).wrapping_add(i as u32))),
                    ("objsubid",I(0)),("refclassid",id(1259)),("refobjid",id(s.id)),("refobjsubid",I(0)),("deptype",text("n"))]);
            }
        }
        _ => {}
    }
    Ok(())
}

fn action(a:&sql::Action) -> (&'static str,&'static str) {
    match a {
        sql::Action::NoAction=>("a","NO ACTION"),sql::Action::Restrict=>("r","RESTRICT"),
        sql::Action::Cascade=>("c","CASCADE"),sql::Action::SetNull(_)=>("n","SET NULL"),
        sql::Action::SetDefault(_)=>("d","SET DEFAULT"),
    }
}

/// Domain CHECK constraints have no stored OID. Give each one in a range
/// that allocated OIDs do not reach (they count up from 16384): the top
/// bit set, the domain OID and the check's position. The mapping is
/// one-to-one; a domain OID of 2^23 or more, or a 256th check, gets none.
pub(super) fn domain_check_oid(domain: u32, index: usize) -> Option<u32> {
    let index = u32::try_from(index).ok().filter(|i| *i < 256)?;
    if domain >= 1 << 23 { return None; }
    Some(0x8000_0000 | domain << 8 | index)
}

/// The domain OID and check position behind `domain_check_oid`.
pub(super) fn domain_check_of(oid: u32) -> Option<(u32, usize)> {
    if oid & 0x8000_0000 == 0 { return None; }
    Some((oid >> 8 & 0x7f_ffff, (oid & 0xff) as usize))
}

/// A domain CHECK as pg_get_constraintdef shows it: the domain value is the
/// keyword VALUE, and parentheses follow the table CHECK rule below.
pub(super) fn domain_check(check: &sql::Expr, pretty: bool) -> Option<String> {
    const MARK: &str = "\u{1}";
    let mut e = check.clone();
    let mut pending = vec![&mut e];
    let mut steps = 0usize;
    while let Some(x) = pending.pop() {
        steps = steps.checked_add(1)?;
        if steps > 100_000 { return None; }
        if matches!(&x.kind, ExprKind::Column { .. }) {
            if let ExprKind::Column { table: None, name } = &mut x.kind {
                if name.as_str() == "value" { *name = MARK.to_string(); }
            }
            continue;
        }
        let mut subqueries = Vec::new();
        views::children(x, &mut pending, &mut subqueries);
    }
    let clause = expression(&e)?.replace(&quote(MARK), "VALUE");
    Some(if pretty && matches!(e.kind,ExprKind::Binary {..}|ExprKind::IsNull {..}) {
        format!("CHECK {}",clause)
    } else { format!("CHECK ({})",clause) })
}

pub(super) fn rule_sql(db:&Engine,r:&constraints::Rule,pretty:bool) -> Option<String> {
    let mut out = match &r.test {
        constraints::Test::Check(expr) => {
            let clause = expression(expr)?;
            if pretty && matches!(expr.kind,ExprKind::Binary {..}|ExprKind::IsNull {..}) {
                format!("CHECK {}",clause)
            } else { format!("CHECK ({})",clause) }
        }
        constraints::Test::Foreign(f) => {
            let names = |cols:&[String]| cols.iter().map(|n| quote(n)).collect::<Vec<_>>().join(", ");
            let parent = db.tables.get(&f.parent)?;
            let mut def = format!("FOREIGN KEY ({}) REFERENCES {}({})",names(&f.columns),
                db.reg_name(2205,parent.oid),names(&f.keys));
            if f.full { def.push_str(" MATCH FULL"); }
            for (event,a) in [("UPDATE",&f.update),("DELETE",&f.delete)] {
                if matches!(a,sql::Action::NoAction) { continue; }
                def.push_str(&format!(" ON {} {}",event,action(a).1));
                if let sql::Action::SetNull(cols) | sql::Action::SetDefault(cols) = a {
                    if !cols.is_empty() {
                        def.push_str(&format!(" ({})",cols.iter().map(|c| quote(&c.name)).collect::<Vec<_>>().join(", ")));
                    }
                }
            }
            def.push_str(timing(f.mode));
            def
        }
    };
    if !r.valid { out.push_str(" NOT VALID"); }
    Some(out)
}

fn ordinals(keys:&[usize]) -> Value {
    if keys.is_empty() { return N; }
    text(&format!("{{{}}}",keys.iter().map(|n| n.saturating_add(1).to_string()).collect::<Vec<_>>().join(",")))
}

/// pg_constraint and the information schema use the same ordinal mapping.
fn rule_rows(db:&Engine, rows:&mut Rows, t:&Table) -> Result<(),SqlError> {
    let view = rows.table.name.as_str();
    let schema = db.space_name(t.schema);
    let database = &db.settings.database;
    let base = [("constraint_catalog",text(database)),("constraint_schema",text(schema)),
        ("table_catalog",text(database)),("table_schema",text(schema)),("table_name",text(&t.name))];
    if view=="check_constraints" {
        for (i,c) in t.columns.iter().enumerate().filter(|(_,c)| c.not_null) {
            let mut fields = base.to_vec();
            fields.push(("constraint_name",text(&format!("{}_{}_{}_not_null",t.schema,t.oid,i.saturating_add(1)))));
            fields.push(("check_clause",text(&format!("{} IS NOT NULL",quote(&c.name)))));
            rows.push(&fields);
        }
    }
    for r in &t.rules {
        let mut fields = base.to_vec();
        let fk = matches!(r.test,constraints::Test::Foreign(_));
        let mode = match &r.test { constraints::Test::Foreign(f)=>f.mode,_=>None };
        fields.extend([("constraint_name",text(&r.name)),("constraint_type",text(if fk {"FOREIGN KEY"} else {"CHECK"})),
            ("condeferrable",B(mode.is_some())),("condeferred",B(mode==Some(true))),
            ("is_deferrable",yn(mode.is_some())),("initially_deferred",yn(mode==Some(true))),("enforced",yn(true))]);
        if view=="table_constraints" { rows.push(&fields); continue; }
        fields.extend([("oid",id(r.oid)),("conname",text(&r.name)),("connamespace",id(t.schema)),
            ("contype",text(if fk {"f"} else {"c"})),("convalidated",B(r.valid)),("conrelid",id(t.oid)),
            ("contypid",id(0)),("conparentid",id(0)),("conislocal",B(true)),("coninhcount",I(0)),("connoinherit",B(fk))]);
        match &r.test {
            constraints::Test::Check(expr) => {
                if !matches!(view,"pg_constraint"|"check_constraints") { continue; }
                let keys:Vec<_> = constraints::references(&constraints::check(t,expr)?).into_iter().collect();
                let clause = expression(expr).map_or(N,Value::Text);
                fields.extend([("conkey",ordinals(&keys)),("conbin",clause.clone()),("check_clause",clause),
                    ("conindid",id(0)),("confrelid",id(0)),("confupdtype",text(" ")),("confdeltype",text(" ")),("confmatchtype",text(" "))]);
                rows.push(&fields);
            }
            constraints::Test::Foreign(f) => {
                let p = db.tables.get(&f.parent).ok_or_else(no_transaction)?;
                let keys:Vec<_> = f.columns.iter().filter_map(|n| t.column_index(n)).collect();
                let refs:Vec<_> = f.keys.iter().filter_map(|n| p.column_index(n)).collect();
                let ix = p.indexes.iter().find(|x| x.spec.unique && x.eligible() && x.keys.len()==refs.len() && x.keys.iter().all(|i| refs.contains(i)));
                let (u,update) = action(&f.update);
                let (d,delete) = action(&f.delete);
                match view {
                    "pg_constraint" => {
                        fields.extend([("conindid",id(ix.map_or(0,|x| x.oid))),("confrelid",id(p.oid)),("conkey",ordinals(&keys)),
                            ("confkey",ordinals(&refs)),("confupdtype",text(u)),("confdeltype",text(d)),("confmatchtype",text(if f.full {"f"} else {"s"}))]);
                        rows.push(&fields);
                    }
                    "referential_constraints" => {
                        fields.extend([("unique_constraint_catalog",text(database)),("unique_constraint_schema",text(db.space_name(p.schema))),
                            ("unique_constraint_name",ix.map_or(N,|x| text(&x.spec.name))),("match_option",text(if f.full {"FULL"} else {"NONE"})),
                            ("update_rule",text(update)),("delete_rule",text(delete))]);
                        rows.push(&fields);
                    }
                    "key_column_usage" => for (n,(col,key)) in f.columns.iter().zip(&refs).enumerate() {
                        let mut row = fields.clone();
                        let position = ix.and_then(|x| x.keys.iter().position(|k| k==key)).map_or(N,|i| num(i.saturating_add(1)));
                        row.extend([("column_name",text(col)),("ordinal_position",num(n.saturating_add(1))),("position_in_unique_constraint",position)]);
                        rows.push(&row);
                    }
                    "pg_depend" => rows.push(&[("classid",id(2606)),("objid",id(r.oid)),("objsubid",I(0)),("refclassid",id(1259)),
                        ("refobjid",id(p.oid)),("refobjsubid",I(0)),("deptype",text("n"))]),
                    _=>{}
                }
            }
        }
    }
    Ok(())
}

impl Engine {
    fn named_rows(&self,rows: &mut Rows) {
        use named::Data;
        let name = rows.table.name.as_str();
        for (&oid,t) in &self.objects.types {
            let (kind,category,base,len,required,default) = match &t.kind {
                Data::Composite(fields) => {
                    if name == "pg_class" {
                        rows.push(&[("oid",id(oid)),("relname",text(&t.name)),("relnamespace",id(t.schema)),("relowner",id(self.owner_id(oid))),
                            ("relkind",text("c")),("reltype",id(oid)),("relam",id(0)),("relnatts",num(fields.len())),("relpersistence",text("p"))]);
                    }
                    if name == "pg_attribute" {
                        for (i,(field,ty)) in fields.iter().enumerate() {
                            attribute(self,rows,oid,i,&ColumnDef { generated:None, identity:None,small:false,domain:0,name:field.clone(),ty:*ty,max_length:None,
                                dimensions:u16::from(ty.element().is_some()),not_null:false,default:None },false);
                        }
                    }
                    ("c","C",0,-1,false,N)
                }
                Data::Enum(labels) => {
                    if name == "pg_enum" {
                        for (i,label) in labels.iter().enumerate() {
                            rows.push(&[("oid",id(oid.wrapping_mul(65536).wrapping_add(i as u32))),("enumtypid",id(oid)),
                                ("enumsortorder",Value::Float4(i as f32 + 1.0)),("enumlabel",text(label))]);
                        }
                    }
                    ("e","E",0,4,false,N)
                }
                Data::Domain(d) => {
                    let default = d.default.as_ref().and_then(expression).map_or(N,Value::Text);
                    if name == "domains" {
                        rows.push(&[("domain_catalog",text(&self.settings.database)),("domain_schema",text(self.space_name(t.schema))),
                            ("domain_name",text(&t.name)),("data_type",text(d.ty.name())),
                            ("domain_default",default.clone()),("udt_catalog",text(&self.settings.database)),("udt_schema",text("pg_catalog")),
                            ("udt_name",text(d.ty.internal_name())),("dtd_identifier",text("1"))]);
                    }
                    if name == "pg_constraint" {
                        for (i,(key,e)) in d.checks.iter().enumerate() {
                            rows.push(&[("oid",id(domain_check_oid(oid,i).unwrap_or(0))),("conname",text(key)),
                                ("connamespace",id(t.schema)),("contype",text("c")),("convalidated",B(true)),("conrelid",id(0)),
                                ("contypid",id(oid)),("conindid",id(0)),("conbin",expression(e).map_or(N,Value::Text))]);
                        }
                    }
                    ("d",if d.ty.is_numeric() { "N" } else { "S" },d.ty.oid(),i32::from(d.ty.size()),d.required,default)
                }
            };
            if name != "pg_type" { continue; }
            rows.push(&[("oid",id(oid)),("typname",text(&t.name)),("typnamespace",id(t.schema)),("typowner",id(self.owner_id(oid))),
                ("typacl",self.acl_value(oid,"type","").unwrap_or(N)),("typlen",I(len)),("typbyval",B(len==4)),("typtype",text(kind)),("typcategory",text(category)),("typisdefined",B(true)),
                ("typdelim",text(",")),("typrelid",id(if kind=="c" { oid } else { 0 })),("typelem",id(0)),
                ("typarray",id(oid.saturating_add(1))),("typalign",text("i")),("typstorage",text(if len>0 {"p"} else {"x"})),
                ("typcollation",id(0)),("typbasetype",id(base)),("typnotnull",B(required)),("typdefault",default),
                ("typtypmod",I(-1)),("typndims",I(0))]);
            rows.push(&[("oid",id(oid.saturating_add(1))),("typname",text(&format!("_{}",t.name))),("typnamespace",id(t.schema)),
                ("typowner",id(self.owner_id(oid))),("typlen",I(-1)),("typtype",text("b")),("typcategory",text("A")),("typisdefined",B(true)),
                ("typdelim",text(",")),("typrelid",id(0)),("typelem",id(oid)),("typarray",id(0)),("typalign",text("i")),
                ("typstorage",text("x")),("typcollation",id(0)),("typbasetype",id(0)),("typtypmod",I(-1)),("typndims",I(0))]);
        }
    }
}

/// `anyarray` text of a statistics slot, built like `array_out` over the element texts.
fn slot_text(values: &[Value]) -> Value {
    let items = values.iter().map(|v| format_text(v)).collect();
    types::arrays::strings(items).ok().and_then(|a| format_text(&a)).map_or(N,|s| Value::Text(s))
}

fn slot_numbers(numbers: &[f32]) -> Value {
    types::arrays::vector(Type::Float4,numbers.iter().map(|f| Value::Float4(*f)).collect()).unwrap_or(N)
}

impl Engine {
    /// `pg_statistic` and `pg_stats` rows from the durable ANALYZE records.
    fn statistic_rows(&self,rows: &mut Rows) -> Result<(),SqlError> {
        let stats = rows.table.name == "pg_stats";
        // The values are samples of other users' data: only superusers read the catalog itself.
        if !stats && !self.superuser() { return Err(roles::denied("permission denied for table pg_statistic".to_string())); }
        let all: Vec<(&(u32,String,bool),&std::sync::Arc<statistics::ColumnStat>)> = self.objects.statistics.columns.iter()
            .chain(self.temporary.stats.columns.iter()).collect();
        for ((relid,column,inherited),s) in all {
            let Some(t) = self.tables.values().find(|t| t.oid == *relid) else { continue };
            let Some(attnum) = t.column_index(column) else { continue };
            if stats {
                // PostgreSQL's view: SELECT on the column and no row security in force.
                let readable = self.allowed(self.uid(),t.oid,"table","select","",false)
                    || self.allowed(self.uid(),t.oid,"table","select",column,false);
                if !readable || self.protected_as(t,self.uid()) { continue; }
                let mut f: Vec<(&str,Value)> = vec![("schemaname",text(self.space_name(t.schema))),("tablename",text(&t.name)),
                    ("attname",text(column)),("inherited",B(*inherited)),("null_frac",Value::Float8(f64::from(s.nullfrac))),
                    ("avg_width",I(s.width)),("n_distinct",Value::Float8(f64::from(s.distinct)))];
                for slot in &s.slots {
                    let vals = slot.values.as_ref().map_or(N,|v| slot_text(v));
                    let nums = slot.numbers.as_ref().map_or(N,|v| slot_numbers(v));
                    match slot.kind {
                        1 => { f.push(("most_common_vals",vals)); f.push(("most_common_freqs",nums)); }
                        2 => f.push(("histogram_bounds",vals)),
                        3 => f.push(("correlation",slot.numbers.as_ref().and_then(|n| n.first()).map_or(N,|c| Value::Float8(f64::from(*c))))),
                        4 => {
                            f.push(("most_common_elems",vals));
                            f.push(("most_common_elem_freqs",nums));
                        }
                        5 => f.push(("elem_count_histogram",nums)),
                        _ => {}
                    }
                }
                rows.push(&f);
            } else {
                let mut f: Vec<(String,Value)> = vec![("starelid".to_string(),id(*relid)),("staattnum".to_string(),num(attnum.saturating_add(1))),
                    ("stainherit".to_string(),B(*inherited)),("stanullfrac".to_string(),Value::Float8(f64::from(s.nullfrac))),
                    ("stawidth".to_string(),I(s.width)),("stadistinct".to_string(),Value::Float8(f64::from(s.distinct)))];
                for n in 0..5usize {
                    let k = n + 1;
                    let slot = s.slots.get(n);
                    f.push((format!("stakind{}",k),Value::Int2(slot.map_or(0,|s| s.kind))));
                    f.push((format!("staop{}",k),id(slot.map_or(0,|s| s.op))));
                    f.push((format!("stacoll{}",k),id(slot.map_or(0,|s| s.coll))));
                    f.push((format!("stanumbers{}",k),slot.and_then(|s| s.numbers.as_ref()).map_or(N,|v| slot_numbers(v))));
                    f.push((format!("stavalues{}",k),slot.and_then(|s| s.values.as_ref()).map_or(N,|v| slot_text(v))));
                }
                let borrowed: Vec<(&str,Value)> = f.iter().map(|(k,v)| (k.as_str(),v.clone())).collect();
                rows.push(&borrowed);
            }
        }
        Ok(())
    }
}

fn stamp(n: i64) -> Value {
    if n == 0 { return N; }
    types::Temporal::recv(types::TimeKind::Timestamptz, &n.to_be_bytes()).map(Value::Temporal).unwrap_or(N)
}

impl Engine {
    /// Whether a relation belongs in the `user` (rather than `sys`) flavour of a statistics view.
    fn stat_scope(&self,schema: u32,name: &str) -> bool {
        let system = matches!(self.space_name(schema),"pg_catalog"|"information_schema") || self.space_name(schema).starts_with("pg_toast");
        match name {
            n if n.contains("_user_") => !system,
            n if n.contains("_sys_") => system,
            _ => true,
        }
    }

    /// Rows of `pg_stat_statements` and `pg_stat_statements_info`.
    fn statement_rows(&self,rows: &mut Rows) {
        let (entries,dealloc,reset) = self.counters.statements.snapshot();
        if rows.table.name == "pg_stat_statements_info" {
            rows.push(&[("dealloc",Value::Int8(dealloc)),("stats_reset",stamp(if reset == 0 { self.started } else { reset }))]);
            return;
        }
        let me = self.uid();
        let see = self.superuser();
        for ((queryid,user,database),e) in entries {
            let shown = see || user == me;
            let f = Value::Float8;
            let big = Value::Int8;
            let zero = || Value::Numeric(types::Decimal { mantissa: 0, scale: 0 });
            let sd = if e.calls > 0 { (e.m2.max(0.0) / e.calls as f64).sqrt() } else { 0.0 };
            rows.push(&[("userid",id(user)),("dbid",id(database)),("toplevel",B(true)),
                ("queryid",if shown { big(queryid) } else { N }),
                ("query",text(if shown { &e.text } else { "<insufficient privilege>" })),
                ("plans",big(0)),("total_plan_time",f(0.0)),("min_plan_time",f(0.0)),("max_plan_time",f(0.0)),("mean_plan_time",f(0.0)),("stddev_plan_time",f(0.0)),
                ("calls",big(e.calls)),("total_exec_time",f(e.total)),("min_exec_time",f(e.min)),("max_exec_time",f(e.max)),
                ("mean_exec_time",f(e.mean)),("stddev_exec_time",f(sd)),("rows",big(e.rows)),
                ("shared_blks_hit",big(0)),("shared_blks_read",big(0)),("shared_blks_dirtied",big(0)),("shared_blks_written",big(0)),
                ("local_blks_hit",big(0)),("local_blks_read",big(0)),("local_blks_dirtied",big(0)),("local_blks_written",big(0)),
                ("temp_blks_read",big(0)),("temp_blks_written",big(0)),
                ("shared_blk_read_time",f(0.0)),("shared_blk_write_time",f(0.0)),("local_blk_read_time",f(0.0)),("local_blk_write_time",f(0.0)),
                ("temp_blk_read_time",f(0.0)),("temp_blk_write_time",f(0.0)),
                ("wal_records",big(0)),("wal_fpi",big(0)),("wal_bytes",zero()),
                ("jit_functions",big(0)),("jit_generation_time",f(0.0)),("jit_inlining_count",big(0)),("jit_inlining_time",f(0.0)),
                ("jit_optimization_count",big(0)),("jit_optimization_time",f(0.0)),("jit_emission_count",big(0)),("jit_emission_time",f(0.0)),
                ("jit_deform_count",big(0)),("jit_deform_time",f(0.0)),
                ("stats_since",stamp(e.since)),("minmax_stats_since",stamp(e.minmax_since))]);
        }
    }

    /// One row of `pg_stat_*_tables` or `pg_statio_*_tables` from the in-memory counters.
    fn stat_table_row(&self,rows: &mut Rows,t: &Table) {
        let view = rows.table.name.clone();
        if !self.stat_scope(t.schema,&view) { return; }
        let c = self.counters.table(t.oid).unwrap_or_default();
        let big = |n: i64| Value::Int8(n);
        if view.contains("statio") {
            let indexed = !t.indexes.is_empty();
            rows.push(&[("relid",id(t.oid)),("schemaname",text(self.space_name(t.schema))),("relname",text(&t.name)),
                ("heap_blks_read",big(0)),("heap_blks_hit",big(0)),
                ("idx_blks_read",if indexed { big(0) } else { N }),("idx_blks_hit",if indexed { big(0) } else { N })]);
            return;
        }
        let has = !t.indexes.is_empty();
        rows.push(&[("relid",id(t.oid)),("schemaname",text(self.space_name(t.schema))),("relname",text(&t.name)),
            ("seq_scan",big(c.seq_scan)),("last_seq_scan",stamp(c.last_seq)),("seq_tup_read",big(c.seq_tup_read)),
            ("idx_scan",if has { big(c.idx_scan) } else { N }),("last_idx_scan",if has { stamp(c.last_idx) } else { N }),
            ("idx_tup_fetch",if has { big(c.idx_tup_fetch) } else { N }),
            ("n_tup_ins",big(c.ins)),("n_tup_upd",big(c.upd)),("n_tup_del",big(c.del)),("n_tup_hot_upd",big(c.hot)),
            ("n_tup_newpage_upd",big(c.newpage)),("n_live_tup",big(c.live)),("n_dead_tup",big(c.dead)),
            ("n_mod_since_analyze",big(c.modified)),("n_ins_since_vacuum",big(c.ins_since_vacuum)),
            ("last_vacuum",stamp(c.last_vacuum)),("last_autovacuum",N),("last_analyze",stamp(c.last_analyze)),("last_autoanalyze",N),
            ("vacuum_count",big(c.vacuum_count)),("autovacuum_count",big(0)),("analyze_count",big(c.analyze_count)),("autoanalyze_count",big(0))]);
    }

    /// One row of `pg_stat_*_indexes` or `pg_statio_*_indexes`.
    fn stat_index_row(&self,rows: &mut Rows,t: &Table,x: &Index) {
        let view = rows.table.name.clone();
        if !self.stat_scope(t.schema,&view) { return; }
        let c = self.counters.index(x.oid).unwrap_or_default();
        let big = |n: i64| Value::Int8(n);
        if view.contains("statio") {
            rows.push(&[("relid",id(t.oid)),("indexrelid",id(x.oid)),("schemaname",text(self.space_name(t.schema))),
                ("relname",text(&t.name)),("indexrelname",text(&x.spec.name)),("idx_blks_read",big(0)),("idx_blks_hit",big(0))]);
            return;
        }
        rows.push(&[("relid",id(t.oid)),("indexrelid",id(x.oid)),("schemaname",text(self.space_name(t.schema))),
            ("relname",text(&t.name)),("indexrelname",text(&x.spec.name)),("idx_scan",big(c.scans)),("last_idx_scan",stamp(c.last)),
            ("idx_tup_read",big(c.tup_read)),("idx_tup_fetch",big(c.tup_fetch))]);
    }

    /// `pg_stat_get_*` for one table or index OID. An unknown OID counts as zero, as in PostgreSQL.
    pub(super) fn stat_value(&self,name: &str,oid: u32) -> Value {
        let table = self.counters.table(oid);
        let index = self.counters.index(oid);
        let is_index = index.is_some() || self.tables.values().any(|t| t.indexes.iter().any(|x| x.oid == oid));
        let t = table.unwrap_or_default();
        let i = index.unwrap_or_default();
        let big = |n: i64| Value::Int8(n);
        match name {
            "pg_stat_get_numscans" => big(if is_index { i.scans } else { t.seq_scan }),
            "pg_stat_get_tuples_returned" => big(if is_index { i.tup_read } else { t.seq_tup_read }),
            "pg_stat_get_tuples_fetched" => big(if is_index { i.tup_fetch } else { t.idx_tup_fetch }),
            "pg_stat_get_lastscan" => stamp(if is_index { i.last } else { t.last_seq.max(t.last_idx) }),
            "pg_stat_get_tuples_inserted" => big(t.ins),
            "pg_stat_get_tuples_updated" => big(t.upd),
            "pg_stat_get_tuples_deleted" => big(t.del),
            "pg_stat_get_tuples_hot_updated" => big(t.hot),
            "pg_stat_get_tuples_newpage_updated" => big(t.newpage),
            "pg_stat_get_live_tuples" => big(t.live),
            "pg_stat_get_dead_tuples" => big(t.dead),
            "pg_stat_get_mod_since_analyze" => big(t.modified),
            "pg_stat_get_ins_since_vacuum" => big(t.ins_since_vacuum),
            "pg_stat_get_vacuum_count" => big(t.vacuum_count),
            "pg_stat_get_analyze_count" => big(t.analyze_count),
            "pg_stat_get_autovacuum_count" | "pg_stat_get_autoanalyze_count" => big(0),
            "pg_stat_get_last_vacuum_time" => stamp(t.last_vacuum),
            "pg_stat_get_last_analyze_time" => stamp(t.last_analyze),
            "pg_stat_get_last_autovacuum_time" | "pg_stat_get_last_autoanalyze_time" => N,
            _ => N,
        }
    }

    /// `pg_stat_reset()` and friends; they need superuser, as PostgreSQL's default privileges do.
    pub(super) fn stat_reset(&self,name: &str,oid: u32) -> Result<Value,SqlError> {
        if matches!(name,"pg_stat_reset"|"pg_stat_reset_single_table_counters"|"pg_stat_reset_shared") && !self.superuser() {
            return Err(SqlError::new("42501",format!("permission denied for function {}",name)));
        }
        match name {
            "pg_stat_reset" => self.counters.reset(),
            "pg_stat_reset_single_table_counters" => self.counters.reset_one(oid),
            "pg_stat_force_next_flush" => self.counters.force_next_flush(),
            _ => {}
        }
        Ok(Value::Text(String::new()))
    }
}
