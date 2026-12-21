//! Index access methods other than btree. Hash, GIN and GiST indexes are
//! ordinary WAL-logged B+trees whose physical keys come from crate `am`.
//! This module resolves operator classes and storage parameters, maps a
//! logical key to physical entries, plans bitmap probes from WHERE terms
//! and serves the pg_am/pg_opclass/pg_opfamily/pg_amop/pg_amproc rows.
//! Probes only discard impossible rows; the heap always rechecks.
use super::*;
use am::Method;
use index::Index;
use store::Tid;

/// The access method part of an index definition.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Access {
    pub method: Method,
    /// pg_opclass OID per key column.
    pub classes: Vec<u32>,
    /// Exclusion operator per key column; empty for a plain index.
    pub operators: Vec<String>,
    /// Storage parameters in written order, normalized.
    pub options: Vec<(String,String)>,
}

/// One operator class, shipped from PostgreSQL 17 or btree_gist.
#[derive(Clone, Copy)]
pub(super) struct Class {
    pub oid: u32,
    pub method: u32,
    pub name: &'static str,
    pub family: u32,
    pub intype: u32,
    pub default: bool,
    pub keytype: u32,
}

/// btree_gist scalar classes. PostgreSQL assigns these OIDs when the
/// extension is created; Krait has fixed ones (family 15000+2k, class +1).
const GIST_SCALARS: [(u32,&str);18] = [(16,"gist_bool_ops"),(17,"gist_bytea_ops"),(20,"gist_int8_ops"),
    (21,"gist_int2_ops"),(23,"gist_int4_ops"),(25,"gist_text_ops"),(26,"gist_oid_ops"),(700,"gist_float4_ops"),
    (701,"gist_float8_ops"),(1042,"gist_bpchar_ops"),(1082,"gist_date_ops"),(1083,"gist_time_ops"),
    (1114,"gist_timestamp_ops"),(1184,"gist_timestamptz_ops"),(1186,"gist_interval_ops"),(1266,"gist_timetz_ops"),
    (1700,"gist_numeric_ops"),(2950,"gist_uuid_ops")];

fn number(s: &str) -> u32 { s.parse().unwrap_or(0) }

fn gist_scalar(k: usize) -> Option<(u32,u32,&'static str,u32)> {
    let (ty,name) = *GIST_SCALARS.get(k)?;
    let family = 15000u32.checked_add(u32::try_from(k).ok()?.checked_mul(2)?)?;
    Some((family,family.checked_add(1)?,name,ty))
}

pub(super) fn classes() -> Vec<Class> {
    let mut out = Vec::new();
    for line in opclasses::OPCLASSES.lines() {
        let f: Vec<_> = line.split('|').collect();
        if let [oid,method,name,family,intype,default,keytype] = f.as_slice() {
            out.push(Class { oid:number(oid),method:number(method),name,family:number(family),
                intype:number(intype),default:*default=="t",keytype:number(keytype) });
        }
    }
    out.extend(register_btree_gist());
    out
}

/// The btree_gist extension's operator classes: the single place they are
/// registered. They are always present for now; once extensions are
/// durable catalog records (w16-stats' tag 247), callers should include
/// them only while btree_gist is installed.
pub(super) fn register_btree_gist() -> Vec<Class> {
    (0..GIST_SCALARS.len()).filter_map(gist_scalar)
        .map(|(family,oid,name,ty)| Class { oid,method:783,name,family,intype:ty,default:true,keytype:0 }).collect()
}

fn class(oid: u32) -> Option<Class> { classes().into_iter().find(|c| c.oid == oid) }

pub(super) fn class_name(oid: u32) -> String { class(oid).map_or_else(String::new,|c| c.name.to_string()) }

fn family_name(oid: u32) -> String {
    if let Some(c) = classes().into_iter().find(|c| c.family == oid && c.oid > 15000) { return c.name.to_string(); }
    opclasses::OPFAMILIES.lines().find_map(|l| {
        let f: Vec<_> = l.split('|').collect();
        match f.as_slice() { [o,_,name] if number(o) == oid => Some(name.to_string()), _ => None }
    }).unwrap_or_default()
}

/// Polymorphic input types accept their whole family; varchar uses text.
fn accepts(intype: u32, ty: Type) -> bool {
    let oid = ty.oid();
    intype == oid || (intype == 25 && oid == 1043) || (intype == 2277 && ty.element().is_some())
        || (intype == 3831 && ty.family().is_some() && !ty.multi()) || (intype == 4537 && ty.multi())
}

fn method_of(name: &str) -> Result<Option<Method>,SqlError> {
    match name {
        "btree" => Ok(None),
        "hash" => Ok(Some(Method::Hash)),
        "gin" => Ok(Some(Method::Gin)),
        "gist" => Ok(Some(Method::Gist)),
        "brin" | "spgist" => Err(SqlError::new("0A000",format!("access method \"{}\" is not supported",name))),
        _ => Err(SqlError::new("42704",format!("access method \"{}\" does not exist",name))),
    }
}

fn unsupported(method: &str, what: &str) -> SqlError {
    SqlError::new("0A000",format!("access method \"{}\" does not support {}",method,what))
}

fn default_class(am: u32, ty: Type) -> Option<Class> {
    let all = classes();
    all.iter().find(|c| c.method == am && c.default && c.intype == ty.oid()).copied()
        .or_else(|| all.into_iter().find(|c| c.method == am && c.default && accepts(c.intype,ty)))
}

fn resolve_class(method: &str, am: u32, name: Option<&str>, ty: Type) -> Result<Class,SqlError> {
    let Some(name) = name else {
        return default_class(am,ty).ok_or_else(|| {
            let mut e = SqlError::new("42704",format!(
                "data type {} has no default operator class for access method \"{}\"",ty.name(),method));
            e.hint = Some("You must specify an operator class for the index or define a default operator class for the data type.".to_string());
            e
        });
    };
    let named: Vec<_> = classes().into_iter().filter(|c| c.method == am && c.name == name).collect();
    if named.is_empty() {
        if am == 403 { return Err(SqlError::new("0A000",format!("operator class \"{}\" is not supported",name))); }
        return Err(SqlError::new("42704",format!("operator class \"{}\" does not exist for access method \"{}\"",name,method)));
    }
    named.into_iter().find(|c| accepts(c.intype,ty)).ok_or_else(|| SqlError::new("42804",
        format!("operator class \"{}\" does not accept data type {}",name,ty.name())))
}

fn boolean(v: &str) -> bool {
    matches!(v.to_ascii_lowercase().as_str(),"on"|"off"|"true"|"false"|"yes"|"no"|"1"|"0"|"t"|"f"|"y"|"n")
}

fn bounded(name: &str, v: &str, lo: i64, hi: i64) -> Result<(),SqlError> {
    let n = v.parse::<i64>().map_err(|_| SqlError::new("22023",format!("invalid value for integer option \"{}\": {}",name,v)))?;
    if n < lo || n > hi {
        return Err(SqlError::new("22023",format!("value {} out of bounds for option \"{}\"",v,name))
            .with_detail(format!("Valid values are between \"{}\" and \"{}\".",lo,hi)));
    }
    Ok(())
}

fn check_options(method: Method, options: &[(String,String)]) -> Result<(),SqlError> {
    for (k,v) in options {
        match (method,k.as_str()) {
            (Method::Hash | Method::Gist,"fillfactor") => bounded(k,v,10,100)?,
            (Method::Gin,"gin_pending_list_limit") => bounded(k,v,64,2147483647)?,
            (Method::Gin,"fastupdate") if !boolean(v) => return Err(SqlError::new("22023",
                format!("invalid value for boolean option \"{}\": {}",k,v))),
            (Method::Gin,"fastupdate") => {}
            (Method::Gist,"buffering") if !matches!(v.to_ascii_lowercase().as_str(),"on"|"off"|"auto") =>
                return Err(SqlError::new("22023",format!("invalid value for enum option \"buffering\": {}",v))
                    .with_detail("Valid values are \"on\", \"off\", and \"auto\".".to_string())),
            (Method::Gist,"buffering") => {}
            _ => return Err(SqlError::new("22023",format!("unrecognized parameter \"{}\"",k))),
        }
    }
    Ok(())
}

/// Operators a class can enforce in an exclusion constraint.
fn exclusion_operator(c: &Class, ty: Type, op: &str) -> Result<(),SqlError> {
    let range = matches!(c.intype,3831|4537);
    // PostgreSQL checks commutativity first, then operator family membership.
    let ok = op == "=" || c.method == 783 && if range { matches!(op,"&&"|"-|-") } else { op == "<>" };
    if ok { return Ok(()); }
    let poly = match c.intype { 3831 => "anyrange", 4537 => "anymultirange", _ => ty.name() };
    let signature = format!("{}({},{})",op,poly,poly);
    let ordered = if range { matches!(op,"<<"|">>"|"&<"|"&>"|"@>"|"<@") } else { matches!(op,"<"|"<="|">"|">=") };
    if ordered {
        return Err(SqlError::new("42809",format!("operator {} is not commutative",signature))
            .with_detail("Only commutative operators can be used in exclusion constraints.".to_string()));
    }
    Err(SqlError::new("42809",format!("operator {} is not a member of operator family \"{}\"",signature,family_name(c.family)))
        .with_detail("The exclusion operator must be related to the index operator class for the constraint.".to_string()))
}

/// Validate a USING clause. Plain btree yields None; every other method
/// yields its definition. `columns` are (type, descending, nulls first).
pub(super) fn resolve(spec: &sql::Access, columns: &[(Type,bool,bool)], unique: bool, include: bool)
    -> Result<Option<Access>,SqlError> {
    let name = spec.method.as_str();
    let method = method_of(name)?;
    let exclusion = !spec.operators.is_empty();
    let am = method.map_or(403,Method::oid);
    if let Some(m) = method {
        if unique { return Err(unsupported(name,"unique indexes")); }
        if include && m != Method::Gist { return Err(unsupported(name,"included columns")); }
        if columns.len() > 1 && m == Method::Hash { return Err(unsupported(name,"multicolumn indexes")); }
        if exclusion && m == Method::Gin { return Err(unsupported(name,"exclusion constraints")); }
        check_options(m,&spec.options)?;
    }
    let mut classes = Vec::new();
    for (n,(ty,desc,first)) in columns.iter().enumerate() {
        let written = spec.opclasses.get(n).and_then(|c| c.as_deref());
        let c = resolve_class(name,am,written,*ty)?;
        if method.is_none() && Some(c.oid) != default_class(403,*ty).map(|d| d.oid) {
            return Err(SqlError::new("0A000",format!("operator class \"{}\" is not supported",c.name)));
        }
        if let Some(op) = spec.operators.get(n) {
            exclusion_operator(&c,*ty,op)?;
        }
        if method.is_some() && *desc { return Err(unsupported(name,"ASC/DESC options")); }
        if method.is_some() && *first { return Err(unsupported(name,"NULLS FIRST/LAST options")); }
        classes.push(c.oid);
    }
    Ok(method.map(|method| Access { method, classes, operators: spec.operators.clone(), options: spec.options.clone() }))
}

/// Whether a stored definition names classes of its method for these key types.
pub(super) fn stored(access: &Access, types: &[Type]) -> bool {
    access.classes.len() == types.len() && (access.operators.is_empty() || access.operators.len() == types.len())
        && !(access.method == Method::Hash && types.len() != 1)
        && access.classes.iter().zip(types).all(|(&oid,&ty)| class(oid).map_or(false,|c| c.method == access.method.oid() && accepts(c.intype,ty)))
        && check_options(access.method,&access.options).is_ok()
}

/// CREATE EXTENSION: btree_gist's classes are built in, plpgsql is installed.
/// Interim: replaced at merge by w16-stats' extension framework, which
/// should call [`register_btree_gist`].
pub(super) fn extension(name: &str, skip: bool) -> Result<QueryResult,SqlError> {
    let result = QueryResult::command("CREATE EXTENSION".to_string());
    match name {
        "btree_gist" => Ok(result),
        "plpgsql" if skip => Ok(result.with_notice("NOTICE",SqlError::new("42710","extension \"plpgsql\" already exists, skipping".to_string()))),
        "plpgsql" => Err(SqlError::new("42710","extension \"plpgsql\" already exists".to_string())),
        _ => Err(SqlError::new("0A000",format!("extension \"{}\" is not available",name))),
    }
}

/// DROP EXTENSION: btree_gist is built in, so dropping it changes nothing.
/// Interim, like [`extension`].
pub(super) fn drop_extension(names: &[String], skip: bool) -> Result<QueryResult,SqlError> {
    let mut result = QueryResult::command("DROP EXTENSION".to_string());
    for name in names {
        match name.as_str() {
            "btree_gist" => {}
            "plpgsql" => return Err(SqlError::new("0A000","DROP EXTENSION plpgsql is not supported".to_string())),
            _ if skip => result = result.with_notice("NOTICE",SqlError::new("00000",format!("extension \"{}\" does not exist, skipping",name))),
            _ => return Err(SqlError::new("42704",format!("extension \"{}\" does not exist",name))),
        }
    }
    Ok(result)
}

/// Access method handlers: PostgreSQL's pg_proc OIDs, for `amhandler::regproc`.
const HANDLERS: [(u32,&str); 5] = [(3,"heap_tableam_handler"),(330,"bthandler"),(331,"hashhandler"),
    (332,"gisthandler"),(333,"ginhandler")];

pub(super) fn handler_oid(name: &str) -> Option<u32> {
    HANDLERS.iter().find(|h| h.1 == name).map(|h| h.0)
}

pub(super) fn handler_name(oid: u32) -> Option<&'static str> {
    HANDLERS.iter().find(|h| h.0 == oid).map(|h| h.1)
}

/// GIN class of an opclass OID.
fn gin_class(oid: u32) -> Option<am::gin::Class> {
    match oid { 10064 => Some(am::gin::Class::ArrayOps), 10090 => Some(am::gin::Class::JsonbOps),
        10091 => Some(am::gin::Class::JsonbPathOps), _ => None }
}

fn corrupt() -> SqlError { SqlError::new("XX001","index does not match its access method".to_string()) }

impl Access {
    /// GiST: leading scalar columns and the first range column, if any.
    fn split(&self, types: &[Type]) -> (usize,Option<usize>) {
        let range = types.iter().position(|t| t.family().is_some());
        (range.unwrap_or(types.len()),range)
    }

    pub fn spec(&self, types: &[Type]) -> Vec<btree::Column> {
        match self.method {
            Method::Hash => am::hash_spec(),
            Method::Gin => am::gin::spec(),
            Method::Gist => {
                let (n,range) = self.split(types);
                am::gist::spec(types.get(..n).unwrap_or(&[]),range.and_then(|r| types.get(r).copied()))
            }
        }
    }

    /// Physical keys of one logical key; none for a NULL hash or range key.
    pub fn entries(&self, types: &[Type], key: &[Value]) -> Result<Vec<Row>,SqlError> {
        match self.method {
            Method::Hash => {
                let (Some(ty),Some(v)) = (types.first(),key.first()) else { return Err(corrupt()); };
                Ok(am::hash_key(*ty,v)?.into_iter().collect())
            }
            Method::Gin => {
                let mut out = Vec::new();
                for (n,v) in key.iter().enumerate() {
                    let c = self.classes.get(n).and_then(|c| gin_class(*c)).ok_or_else(corrupt)?;
                    out.extend(am::gin::keys(c,n,v)?);
                }
                Ok(out)
            }
            Method::Gist => {
                let (n,range) = self.split(types);
                let prefix = key.get(..n).ok_or_else(corrupt)?;
                let r = match range { Some(r) => Some(key.get(r).ok_or_else(corrupt)?), None => None };
                Ok(am::gist::physical(prefix,r)?.into_iter().collect())
            }
        }
    }
}

/// A bitmap probe: the intersection of groups, each the union (or, if
/// `all`, the intersection) of inclusive physical spans. An empty bound
/// is unbounded; a shorter bound covers every key with that prefix.
#[derive(Clone, Debug, Default)]
pub(super) struct Probe {
    pub groups: Vec<(bool,Vec<(Row,Row)>)>,
}

fn edge(key: &[Value]) -> btree::Bound<'_> {
    if key.is_empty() { btree::Bound::Unbounded } else { btree::Bound::Included(key) }
}

impl Probe {
    /// Row locators in TID order.
    pub fn tids(&self, engine: &Engine, tx: &Txn, index: u32) -> Result<Vec<Tid>,SqlError> {
        let mut result: Option<BTreeSet<Tid>> = None;
        for (all,spans) in &self.groups {
            let mut group: Option<BTreeSet<Tid>> = None;
            for (lo,hi) in spans {
                engine.check_cancel()?;
                let mut found = BTreeSet::new();
                tx.range(index,edge(lo),edge(hi),btree::Direction::Forward,|_,tid| { found.insert(tid); Ok(true) })?;
                group = Some(match group {
                    None => found,
                    Some(g) if *all => g.intersection(&found).copied().collect(),
                    Some(mut g) => { g.extend(found); g }
                });
            }
            let group = group.unwrap_or_default();
            result = Some(match result { None => group, Some(r) => r.intersection(&group).copied().collect() });
        }
        Ok(result.unwrap_or_default().into_iter().collect())
    }
}

/// Operators that probes can serve, as bound by the binder.
pub(super) fn folds(name: &str) -> bool {
    matches!(name,"#ext&&"|"#ext@>"|"#ext<@"|"#ext<<"|"#ext>>"|"#ext&<"|"#ext&>"|"#ext-|-"|"@>"|"<@"|"?"|"?|"|"?&")
}

/// The operator with its operands swapped, if it has a commutator.
fn commute(op: &str) -> Option<&'static str> {
    Some(match op { "&&" => "&&", "@>" => "<@", "<@" => "@>", "<<" => ">>", ">>" => "<<", "-|-" => "-|-", "=" => "=", _ => return None })
}

/// `column OP value` for one term against key column `n`, with the
/// operator commuted when the column is on the right.
fn term(engine: &Execution, index: &Index, n: usize, ty: Type, b: &Bound) -> Option<(String,Value)> {
    let (op,l,r) = match &b.kind {
        Kind::Cmp(bind::CmpOp::Eq,l,r) => ("=".to_string(),&**l,&**r),
        Kind::Call(name,args) if folds(name) => match args.as_slice() {
            [l,r] => (name.trim_start_matches("#ext").to_string(),l,r),
            _ => return None,
        },
        _ => return None,
    };
    if index.matches(n,l) { return Some((op,access::literal(engine,r,ty)?)); }
    if index.matches(n,r) {
        let value = access::literal(engine,l,ty)?;
        return Some((commute(&op)?.to_string(),value));
    }
    None
}

fn hash_probe(engine: &Execution, index: &Index, ty: Type, tests: &[&Bound]) -> Option<(Probe,Vec<usize>)> {
    for (i,b) in tests.iter().enumerate() {
        let Some((op,v)) = term(engine,index,0,ty,b) else { continue; };
        if op != "=" { continue; }
        let spans = match am::hash_key(ty,&v) {
            Ok(Some(k)) => vec![(k.clone(),k)],
            Ok(None) => Vec::new(),
            Err(_) => continue,
        };
        return Some((Probe { groups: vec![(false,spans)] },vec![i]));
    }
    None
}

fn gin_probe(engine: &Execution, index: &Index, access: &Access, types: &[Type], tests: &[&Bound]) -> Option<(Probe,Vec<usize>)> {
    let mut probe = Probe::default();
    let mut used = Vec::new();
    for (i,b) in tests.iter().enumerate() {
        for (n,ty) in types.iter().enumerate() {
            let Some(class) = access.classes.get(n).and_then(|c| gin_class(*c)) else { continue; };
            let Some((op,v)) = term(engine,index,n,*ty,b) else { continue; };
            let Ok(Some(need)) = am::gin::query(class,&op,&v) else { continue; };
            let column = Value::Int2(i16::try_from(n).ok()?);
            let span = |e: Vec<u8>| { let k = vec![column.clone(),Value::Bytea(e)]; (k.clone(),k) };
            probe.groups.push(match need {
                am::gin::Need::All(e) => (true,e.into_iter().map(span).collect()),
                am::gin::Need::Any(e) => (false,e.into_iter().map(span).collect()),
                am::gin::Need::Full => (false,vec![(vec![column.clone()],vec![column.clone()])]),
            });
            used.push(i);
            break;
        }
    }
    if used.is_empty() { None } else { Some((probe,used)) }
}

fn gist_probe(engine: &Execution, index: &Index, access: &Access, types: &[Type], tests: &[&Bound]) -> Option<(Probe,Vec<usize>)> {
    let (scalars,range) = access.split(types);
    let mut prefix = Vec::new();
    let mut used = Vec::new();
    for n in 0..scalars {
        let ty = *types.get(n)?;
        let found = tests.iter().enumerate().find_map(|(i,b)| match term(engine,index,n,ty,b) {
            Some((op,v)) if op == "=" && !v.is_null() => Some((i,v)),
            _ => None,
        });
        let Some((i,v)) = found else { break; };
        prefix.push(v);
        used.push(i);
    }
    let complete = prefix.len() == scalars;
    if let (true,Some(r)) = (complete,range) {
        let ty = *types.get(r)?;
        for (i,b) in tests.iter().enumerate() {
            let Some((op,v)) = term(engine,index,r,ty,b) else { continue; };
            let Ok(Some(windows)) = am::gist::windows(&op,ty,&v) else { continue; };
            let spans = windows.into_iter().map(|w| {
                let mut lo = prefix.clone();
                lo.push(Value::Int2(w.class));
                let mut hi = lo.clone();
                lo.extend(w.lo);
                hi.extend(w.hi);
                (lo,hi)
            }).collect();
            used.push(i);
            return Some((Probe { groups: vec![(false,spans)] },used));
        }
    }
    if prefix.is_empty() { return None; }
    Some((Probe { groups: vec![(false,vec![(prefix.clone(),prefix)])] },used))
}

/// Logical key types of an index.
pub(super) fn types(table: &Table, index: &Index) -> Vec<Type> {
    index.keys.iter().enumerate().map(|(n,&k)| match index.extra.expressions.get(&n) {
        Some((_,b)) => b.ty,
        None => table.columns.get(k).map_or(Type::Unknown,|c| c.ty),
    }).collect()
}

/// The non-btree index serving the most WHERE terms.
pub(super) fn probe<'a>(engine: &Execution, table: &'a Table, tests: &[&Bound]) -> Option<(&'a Index,Probe,Vec<usize>)> {
    let mut best: Option<(&Index,Probe,Vec<usize>)> = None;
    for index in &table.indexes {
        let Some(access) = &index.extra.access else { continue; };
        if !index.implied(tests) { continue; }
        let types = types(table,index);
        let found = match access.method {
            Method::Hash => hash_probe(engine,index,*types.first()?,tests),
            Method::Gin => gin_probe(engine,index,access,&types,tests),
            Method::Gist => gist_probe(engine,index,access,&types,tests),
        };
        if let Some((p,used)) = found {
            if best.as_ref().map_or(true,|b| used.len() > b.2.len()) { best = Some((index,p,used)); }
        }
    }
    best
}

/// A used term as PostgreSQL prints it in Index Cond: column first.
pub(super) fn index_cond(index: &Index, b: &Bound) -> Bound {
    let swap = |l: &Bound, r: &Bound| (0..index.keys.len()).any(|n| index.matches(n,r)) && !(0..index.keys.len()).any(|n| index.matches(n,l));
    let mut out = b.clone();
    match &b.kind {
        Kind::Cmp(op,l,r) if swap(l,r) => out.kind = Kind::Cmp(*op,r.clone(),l.clone()),
        Kind::Call(name,args) if folds(name) => if let [l,r] = args.as_slice() {
            if swap(l,r) {
                let op = name.trim_start_matches("#ext");
                if let Some(c) = commute(op) {
                    let prefix = if name.starts_with("#ext") { "#ext" } else { "" };
                    out.kind = Kind::Call(format!("{}{}",prefix,c),vec![r.clone(),l.clone()]);
                }
            }
        },
        _ => {}
    }
    out
}

/// Catalog rows of the access method relations, or None for others.
pub(super) fn catalog(relation: &str) -> Option<Vec<Vec<(&'static str,Value)>>> {
    let id = |n: u32| Value::Int8(i64::from(n));
    let text = |s: &str| Value::Text(s.to_string());
    let mut rows = Vec::new();
    match relation {
        "pg_am" => for (oid,name,handler,kind) in [(2,"heap","heap_tableam_handler","t"),(403,"btree","bthandler","i"),
            (405,"hash","hashhandler","i"),(783,"gist","gisthandler","i"),(2742,"gin","ginhandler","i")] {
            rows.push(vec![("oid",id(oid)),("amname",text(name)),("amhandler",text(handler)),("amtype",text(kind))]);
        }
        "pg_opclass" => for c in classes() {
            rows.push(vec![("oid",id(c.oid)),("opcmethod",id(c.method)),("opcname",text(c.name)),("opcnamespace",id(11)),
                ("opcowner",id(10)),("opcfamily",id(c.family)),("opcintype",id(c.intype)),("opcdefault",Value::Bool(c.default)),
                ("opckeytype",id(c.keytype))]);
        }
        "pg_opfamily" => {
            for l in opclasses::OPFAMILIES.lines() {
                if let [oid,method,name] = l.split('|').collect::<Vec<_>>().as_slice() {
                    rows.push(vec![("oid",id(number(oid))),("opfmethod",id(number(method))),("opfname",text(name)),
                        ("opfnamespace",id(11)),("opfowner",id(10))]);
                }
            }
            for (k,_) in GIST_SCALARS.iter().enumerate() {
                if let Some((family,_,name,_)) = gist_scalar(k) {
                    rows.push(vec![("oid",id(family)),("opfmethod",id(783)),("opfname",text(name)),
                        ("opfnamespace",id(11)),("opfowner",id(10))]);
                }
            }
        }
        "pg_amop" => for l in opclasses::AMOPS.lines() {
            if let [oid,family,left,right,strategy,purpose,opr,method,sort] = l.split('|').collect::<Vec<_>>().as_slice() {
                rows.push(vec![("oid",id(number(oid))),("amopfamily",id(number(family))),("amoplefttype",id(number(left))),
                    ("amoprighttype",id(number(right))),("amopstrategy",Value::Int4(i32::try_from(number(strategy)).unwrap_or(0))),
                    ("amoppurpose",text(purpose)),("amopopr",id(number(opr))),("amopmethod",id(number(method))),
                    ("amopsortfamily",id(number(sort)))]);
            }
        }
        "pg_amproc" => for l in opclasses::AMPROCS.lines() {
            if let [oid,family,left,right,n,proc] = l.split('|').collect::<Vec<_>>().as_slice() {
                rows.push(vec![("oid",id(number(oid))),("amprocfamily",id(number(family))),("amproclefttype",id(number(left))),
                    ("amprocrighttype",id(number(right))),("amprocnum",Value::Int4(i32::try_from(number(n)).unwrap_or(0))),
                    ("amproc",text(proc))]);
            }
        }
        _ => return None,
    }
    Some(rows)
}

/// pg_operator OIDs of exclusion operators, for conexclop.
pub(super) fn operator_oid(op: &str, ty: Type) -> u32 {
    let (left,right) = if ty.multi() { (4537,4537) } else if ty.family().is_some() { (3831,3831) } else { (ty.oid(),ty.oid()) };
    let left = if left == 1043 { 25 } else { left };
    let right = if right == 1043 { 25 } else { right };
    opclasses::OPERATORS.lines().find_map(|l| match l.split('|').collect::<Vec<_>>().as_slice() {
        [oid,name,l,r,_] if *name == op && number(l) == left && number(r) == right => Some(number(oid)),
        _ => None,
    }).unwrap_or(0)
}

/// The operator class name pg_get_indexdef shows after key column `n`:
/// only a class that is not the column type's default.
pub(super) fn shown_class(table: &Table, index: &Index, n: usize) -> Option<String> {
    let access = index.extra.access.as_ref()?;
    let oid = *access.classes.get(n)?;
    let c = class(oid)?;
    let ty = *types(table,index).get(n)?;
    if default_class(c.method,ty).map(|d| d.oid) == Some(oid) { return None; }
    Some(c.name.to_string())
}

/// conexclop of an exclusion constraint as an oid[] literal.
pub(super) fn exclusion_operators(table: &Table, index: &Index) -> String {
    let types = types(table,index);
    let ops: Vec<String> = types.iter().enumerate().map(|(n,ty)| {
        let op = index.extra.access.as_ref().and_then(|a| a.operators.get(n)).map_or("=",|o| o.as_str());
        operator_oid(op,*ty).to_string()
    }).collect();
    format!("{{{}}}",ops.join(","))
}

/// `WITH (...)` as pg_get_indexdef prints storage parameters.
pub(super) fn reloptions(options: &[(String,String)]) -> String {
    let parts: Vec<_> = options.iter().map(|(k,v)| {
        let plain = v.bytes().next().map_or(false,|c| c.is_ascii_lowercase() || c == b'_')
            && v.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_');
        if plain { format!("{}={}",k,v) } else { format!("{}='{}'",k,v.replace('\'',"''")) }
    }).collect();
    format!(" WITH ({})",parts.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shipped_classes() {
        assert!(default_class(405,Type::Int4).map(|c| c.oid) == Some(10020));
        assert!(default_class(405,Type::Varchar).map(|c| c.oid) == Some(10037));
        assert!(default_class(2742,Type::Jsonb).map(|c| c.oid) == Some(10090));
        assert!(default_class(2742,Type::Array(23)).map(|c| c.oid) == Some(10064));
        assert!(default_class(783,Type::Int4Range).map(|c| c.oid) == Some(10078));
        assert!(default_class(783,Type::Int4Multi).map(|c| c.oid) == Some(10082));
        assert!(default_class(783,Type::Int4).map(|c| c.name) == Some("gist_int4_ops"));
        assert!(default_class(2742,Type::Int4).is_none());
        assert!(operator_oid("&&",Type::TsRange) == 3888);
        assert!(operator_oid("=",Type::Int4) == 96);
        assert!(reloptions(&[("fastupdate".to_string(),"off".to_string()),("fillfactor".to_string(),"80".to_string())])
            == " WITH (fastupdate=off, fillfactor='80')");
    }
}
