//! Operator classes, storage parameters and exclusion operators of the index
//! access methods: resolving a USING clause, the physical keys of a logical
//! key, and the pg_am/pg_opclass/pg_opfamily/pg_amop/pg_amproc rows.
use am::Method;
use std::collections::BTreeMap;
use crate::{btree_gin, opclasses};
use types::{SqlError, Type, Value};

type Row = Vec<Value>;

/// The access method part of an index definition.
#[derive(Clone, Debug, PartialEq)]
pub struct Access {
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
pub struct Class {
    pub oid: u32,
    pub method: u32,
    pub name: &'static str,
    pub family: u32,
    pub intype: u32,
    pub default: bool,
    pub keytype: u32,
}

/// btree_gist scalar classes. PostgreSQL assigns these OIDs when the
/// extension is created; rattleDB has fixed ones (family 15000+2k, class +1).
const GIST_SCALARS: [(u32,&str);18] = [(16,"gist_bool_ops"),(17,"gist_bytea_ops"),(20,"gist_int8_ops"),
    (21,"gist_int2_ops"),(23,"gist_int4_ops"),(25,"gist_text_ops"),(26,"gist_oid_ops"),(700,"gist_float4_ops"),
    (701,"gist_float8_ops"),(1042,"gist_bpchar_ops"),(1082,"gist_date_ops"),(1083,"gist_time_ops"),
    (1114,"gist_timestamp_ops"),(1184,"gist_timestamptz_ops"),(1186,"gist_interval_ops"),(1266,"gist_timetz_ops"),
    (1700,"gist_numeric_ops"),(2950,"gist_uuid_ops")];

/// The classes of other extensions, with fixed OIDs: (oid, access method,
/// name, family, input type, default). citext's are its btree and hash ones.
const CITEXT_CLASSES: [(u32,u32,&str,u32,u32,bool);2] =
    [(15503,403,"citext_ops",15502,15500,true),(15505,405,"citext_ops",15504,15500,true)];
const TRGM_CLASSES: [(u32,u32,&str,u32,u32,bool);1] = [(15511,2742,"gin_trgm_ops",15510,25,false)];

const HSTORE_CLASSES: [(u32,u32,&str,u32,u32,bool);3] = [(15513,403,"btree_hstore_ops",15512,15502,true),
    (15515,405,"hash_hstore_ops",15514,15502,true),(15517,2742,"gin_hstore_ops",15516,15502,true)];

const BLOOM_CLASSES: [(u32,u32,&str,u32,u32,bool);2] =
    [(15523,15520,"int4_ops",15522,23,true),(15525,15520,"text_ops",15524,25,true)];
/// bloom's pg_amop (oid, family, type, operator) and pg_amproc (oid, family, type, function).
const BLOOM_AMOPS: [(u32,u32,u32,u32);2] = [(15526,15522,23,96),(15527,15524,25,98)];
const BLOOM_AMPROCS: [(u32,u32,u32,&str);2] = [(15528,15522,23,"hashint4"),(15529,15524,25,"hashtext")];

/// Which extensions with operator classes the current database has.
#[derive(Clone, Copy)]
pub struct Installed {
    pub btree_gist: bool,
    pub citext: bool,
    pub trgm: bool,
    pub hstore: bool,
    pub bloom: bool,
    pub btree_gin: bool,
}

fn listed(list: &'static [(u32,u32,&'static str,u32,u32,bool)]) -> impl Iterator<Item=Class> {
    list.iter().map(|&(oid,method,name,family,intype,default)|
        Class { oid,method,name,family,intype,default,
            // Trigrams are int4 entries, hstore's keys and values text.
            keytype: if method != 2742 { 0 } else if intype == 25 { 23 } else { 25 } })
}

fn number(s: &str) -> u32 { s.parse().unwrap_or(0) }

fn gist_scalar(k: usize) -> Option<(u32,u32,&'static str,u32)> {
    let (ty,name) = *GIST_SCALARS.get(k)?;
    let family = 15000u32.checked_add(u32::try_from(k).ok()?.checked_mul(2)?)?;
    Some((family,family.checked_add(1)?,name,ty))
}

/// Every class rattleDB knows, the extensions' included: stored definitions
/// and names resolve against this (an index on an extension's class keeps
/// it installed, since DROP EXTENSION refuses with 2BP01).
pub fn classes() -> Vec<Class> { available(Installed { btree_gist: true, citext: true, trgm: true, hstore: true, bloom: true, btree_gin: true }) }

/// The classes a new index may use: the core ones, plus those of the
/// extensions installed in the current database.
fn available(installed: Installed) -> Vec<Class> {
    let mut out = Vec::new();
    for line in opclasses::OPCLASSES.lines() {
        let f: Vec<_> = line.split('|').collect();
        if let [oid,method,name,family,intype,default,keytype] = f.as_slice() {
            out.push(Class { oid:number(oid),method:number(method),name,family:number(family),
                intype:number(intype),default:*default=="t",keytype:number(keytype) });
        }
    }
    if installed.btree_gist { out.extend(register_btree_gist()); }
    if installed.citext { out.extend(listed(&CITEXT_CLASSES)); }
    if installed.trgm { out.extend(listed(&TRGM_CLASSES)); }
    if installed.hstore { out.extend(listed(&HSTORE_CLASSES)); }
    if installed.bloom { out.extend(listed(&BLOOM_CLASSES)); }
    if installed.btree_gin { out.extend(btree_gin::classes()); }
    out
}

/// The btree_gist extension's operator classes: the single place they are
/// registered. The installed state is the database's catalog record (tag
/// 247), read back on every open, so the classes return after a restart
/// or crash and travel with CREATE DATABASE ... TEMPLATE.
pub fn register_btree_gist() -> Vec<Class> {
    (0..GIST_SCALARS.len()).filter_map(gist_scalar)
        .map(|(family,oid,name,ty)| Class { oid,method:783,name,family,intype:ty,default:true,keytype:0 }).collect()
}

/// The class of extension `ext` that an index definition uses first, and its
/// access method: what DROP EXTENSION names as the dependency (2BP01).
pub fn extension_class(ext: &str, access: &Access) -> Option<(&'static str, &'static str)> {
    match ext {
        "btree_gin" => btree_gin::classes().find(|c| access.classes.contains(&c.oid)).map(|c| (c.name, "gin")),
        "btree_gist" => btree_gist_class(access).map(|c| (c, "gist")),
        "pg_trgm" => listed(&TRGM_CLASSES).find(|c| access.classes.contains(&c.oid)).map(|c| (c.name, "gin")),
        "hstore" => listed(&HSTORE_CLASSES).find(|c| c.method == 2742 && access.classes.contains(&c.oid)).map(|c| (c.name, "gin")),
        "bloom" => listed(&BLOOM_CLASSES).find(|c| access.classes.contains(&c.oid)).map(|c| (c.name, "bloom")),
        _ => None,
    }
}

/// The first btree_gist class an index definition uses.
pub fn btree_gist_class(access: &Access) -> Option<&'static str> {
    let ours = register_btree_gist();
    access.classes.iter().find_map(|oid| ours.iter().find(|c| c.oid == *oid).map(|c| c.name))
}

pub fn class(oid: u32) -> Option<Class> { classes().into_iter().find(|c| c.oid == oid) }

pub fn class_name(oid: u32) -> String { class(oid).map_or_else(String::new,|c| c.name.to_string()) }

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
    // cidr is binary-coercible to inet.
    intype == oid || (intype == 25 && oid == 1043) || (intype == 869 && oid == 650) || (intype == 2277 && ty.element().is_some())
        || (intype == 3831 && ty.family().is_some() && !ty.multi()) || (intype == 4537 && ty.multi())
}

/// Whether a class named in an index definition takes the type: text is also
/// binary-coercible to bpchar, though not for choosing a default class.
fn takes(intype: u32, ty: Type) -> bool { accepts(intype,ty) || intype == 1042 && matches!(ty,Type::Text | Type::Varchar) }

/// [`takes`] for a class: btree_gin's enum class (`anyenum`, 3500) also
/// takes a named type. The catalog layer refuses a composite, which only
/// it can tell from an enum.
fn fits(c: &Class, ty: Type) -> bool {
    takes(c.intype,ty) || c.method == 2742 && c.intype == ANYENUM && matches!(ty,Type::Named(_))
}

const ANYENUM: u32 = 3500;

/// Whether the class is for enum types only.
pub fn enum_class(oid: u32) -> bool { btree_gin::classes().any(|c| c.oid == oid && c.intype == ANYENUM) }

fn method_of(name: &str, installed: Installed) -> Result<Option<Method>,SqlError> {
    match name {
        "bloom" if installed.bloom => Ok(Some(Method::Bloom)),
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

/// Whether the btree operator class `name`, if there is one, accepts `ty`.
pub fn btree_class(name: &str, ty: Type) -> Option<bool> {
    let named: Vec<Class> = classes().into_iter().filter(|c| c.method == 403 && c.name == name).collect();
    if named.is_empty() { None } else { Some(named.iter().any(|c| accepts(c.intype,ty))) }
}

pub fn default_class(am: u32, ty: Type) -> Option<Class> { default_in(classes(),am,ty) }

fn default_in(all: Vec<Class>, am: u32, ty: Type) -> Option<Class> {
    all.iter().find(|c| c.method == am && c.default && c.intype == ty.oid()).copied()
        .or_else(|| all.into_iter().find(|c| c.method == am && c.default
            && (accepts(c.intype,ty) || c.intype == ANYENUM && am == 2742 && matches!(ty,Type::Named(_)))))
}

fn resolve_class(method: &str, am: u32, name: Option<&str>, ty: Type, installed: Installed) -> Result<Class,SqlError> {
    if method == "gist" && matches!(ty,Type::TsVector | Type::TsQuery) {
        let message = format!("GiST indexes on type {} are not supported; use GIN on tsvector",ty.name());
        return Err(SqlError::new("0A000",message));
    }
    // These have GiST opclasses in PostgreSQL, but not here.
    if method == "gist" && matches!(ty,Type::Point | Type::Rect | Type::Polygon | Type::Circle) {
        let message = format!("GiST indexes on type {} are not supported",ty.name());
        return Err(SqlError::new("0A000",message));
    }
    let Some(name) = name else {
        return default_in(available(installed),am,ty).ok_or_else(|| {
            let mut e = SqlError::new("42704",format!(
                "data type {} has no default operator class for access method \"{}\"",ty.name(),method));
            e.hint = Some("You must specify an operator class for the index or define a default operator class for the data type.".to_string());
            e
        });
    };
    let named: Vec<_> = available(installed).into_iter().filter(|c| c.method == am && c.name == name).collect();
    if named.is_empty() {
        return Err(SqlError::new("42704",format!("operator class \"{}\" does not exist for access method \"{}\"",name,method)));
    }
    named.into_iter().find(|c| fits(c,ty)).ok_or_else(|| SqlError::new("42804",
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
            (Method::Bloom,"length") => bounded(k,v,1,4096)?,
            // One for the bits of each column, `col1` to `col32`.
            (Method::Bloom,_) if (1..=32).any(|n| *k == format!("col{}",n)) => bounded(k,v,1,4095)?,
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
/// yields its definition. `columns` are (type, descending, nulls first);
/// `installed` says which extensions' classes there are.
pub fn resolve(spec: &sql::Access, columns: &[(Type,bool,bool)], unique: bool, include: bool, installed: Installed)
    -> Result<Option<Access>,SqlError> {
    let name = spec.method.as_str();
    let method = method_of(name,installed)?;
    let exclusion = !spec.operators.is_empty();
    let am = method.map_or(403,Method::oid);
    if let Some(m) = method {
        if unique { return Err(unsupported(name,"unique indexes")); }
        if include && m != Method::Gist { return Err(unsupported(name,"included columns")); }
        if columns.len() > 1 && m == Method::Hash { return Err(unsupported(name,"multicolumn indexes")); }
        if exclusion && matches!(m,Method::Gin | Method::Bloom) { return Err(unsupported(name,"exclusion constraints")); }
        check_options(m,&spec.options)?;
    }
    let mut classes = Vec::new();
    for (n,(ty,desc,first)) in columns.iter().enumerate() {
        let written = spec.opclasses.get(n).and_then(|c| c.as_deref());
        let c = resolve_class(name,am,written,*ty,installed)?;
        if let Some(op) = spec.operators.get(n) {
            exclusion_operator(&c,*ty,op)?;
        }
        if method.is_some() && *desc { return Err(unsupported(name,"ASC/DESC options")); }
        if method.is_some() && *first { return Err(unsupported(name,"NULLS FIRST/LAST options")); }
        classes.push(c.oid);
    }
    Ok(method.map(|method| Access { method, classes, operators: spec.operators.clone(), options: spec.options.clone() }))
}

/// The btree classes written that are not their column type's default, by
/// key position: what an index keeps besides its ordinary btree.
pub fn btree_classes(spec: &sql::Access, types: &[Type], installed: Installed) -> Result<BTreeMap<usize,u32>,SqlError> {
    let mut out = BTreeMap::new();
    if spec.method != "btree" { return Ok(out); }
    for (n,ty) in types.iter().enumerate() {
        let Some(name) = spec.opclasses.get(n).and_then(|c| c.as_deref()) else { continue; };
        let c = resolve_class("btree",403,Some(name),*ty,installed)?;
        if default_class(403,*ty).map(|d| d.oid) != Some(c.oid) { out.insert(n,c.oid); }
    }
    Ok(out)
}

/// Refuse a type that a written class can't index, as after ALTER COLUMN TYPE.
pub fn check_class(oid: u32, ty: Type) -> Result<(),SqlError> {
    let c = class(oid).ok_or_else(corrupt)?;
    if fits(&c,ty) { return Ok(()); }
    Err(SqlError::new("42804",format!("operator class \"{}\" does not accept data type {}",c.name,ty.name())))
}

/// Whether the class is one of the `pattern_ops`, whose operators PostgreSQL
/// prints as `~<~` and friends.
pub fn pattern_class(oid: u32) -> bool { matches!(oid,4217..=4219) }

/// Whether a stored definition names classes of its method for these key types.
pub fn stored(access: &Access, types: &[Type]) -> bool {
    access.classes.len() == types.len() && (access.operators.is_empty() || access.operators.len() == types.len())
        && !(access.method == Method::Hash && types.len() != 1)
        && access.classes.iter().zip(types).all(|(&oid,&ty)| class(oid).map_or(false,|c| c.method == access.method.oid() && fits(&c,ty)))
        && check_options(access.method,&access.options).is_ok()
}

/// Access method handlers: PostgreSQL's pg_proc OIDs, for `amhandler::regproc`.
const HANDLERS: [(u32,&str); 6] = [(3,"heap_tableam_handler"),(330,"bthandler"),(331,"hashhandler"),
    (332,"gisthandler"),(333,"ginhandler"),(15521,"blhandler")];

pub fn handler_oid(name: &str) -> Option<u32> {
    HANDLERS.iter().find(|h| h.1 == name).map(|h| h.0)
}

pub fn handler_name(oid: u32) -> Option<&'static str> {
    HANDLERS.iter().find(|h| h.0 == oid).map(|h| h.1)
}

/// GIN class of an opclass OID.
pub fn gin_class(oid: u32) -> Option<am::gin::Class> {
    match oid { 10064 => Some(am::gin::Class::ArrayOps), 10090 => Some(am::gin::Class::JsonbOps),
        10091 => Some(am::gin::Class::JsonbPathOps), 15511 => Some(am::gin::Class::TrgmOps),
        15517 => Some(am::gin::Class::HstoreOps),
        10073 => Some(am::gin::Class::TsVector),
        _ => btree_gin::is_class(oid).then_some(am::gin::Class::Scalar) }
}

fn corrupt() -> SqlError { SqlError::new("XX001","index does not match its access method".to_string()) }

impl Access {
    /// GiST: leading scalar columns and the first range column, if any.
    pub fn split(&self, types: &[Type]) -> (usize,Option<usize>) {
        let range = types.iter().position(|t| t.family().is_some());
        (range.unwrap_or(types.len()),range)
    }

    pub fn spec(&self, types: &[Type]) -> Vec<btree::Column> {
        match self.method {
            Method::Hash => am::hash_spec(),
            Method::Gin => am::gin::spec(),
            Method::Bloom => am::bloom::spec(),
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
            Method::Bloom => {
                let mut out = Vec::new();
                for (n,(ty,v)) in types.iter().zip(key).enumerate() { out.extend(am::bloom::key(n,*ty,v)?); }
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

/// Catalog rows of the access method relations, or None for others.
/// Rows of an access-method catalog; an extension's classes and families
/// appear only while it is installed.
pub fn catalog(relation: &str, installed: Installed) -> Option<Vec<Vec<(&'static str,Value)>>> {
    let id = |n: u32| Value::Int8(i64::from(n));
    let text = |s: &str| Value::Text(s.to_string());
    let mut rows = Vec::new();
    match relation {
        "pg_am" => {
            let bloom = installed.bloom.then_some((15520,"bloom","blhandler","i"));
            for (oid,name,handler,kind) in [(2,"heap","heap_tableam_handler","t"),(403,"btree","bthandler","i"),
                (405,"hash","hashhandler","i"),(783,"gist","gisthandler","i"),(2742,"gin","ginhandler","i")]
                .into_iter().chain(bloom) {
                rows.push(vec![("oid",id(oid)),("amname",text(name)),("amhandler",text(handler)),("amtype",text(kind))]);
            }
        }
        "pg_opclass" => for c in available(installed) {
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
            let citext = installed.citext.then(|| listed(&CITEXT_CLASSES)).into_iter().flatten();
            let trgm = installed.trgm.then(|| listed(&TRGM_CLASSES)).into_iter().flatten();
            let hstore = installed.hstore.then(|| listed(&HSTORE_CLASSES)).into_iter().flatten();
            let bloom = installed.bloom.then(|| listed(&BLOOM_CLASSES)).into_iter().flatten();
            let scalar = installed.btree_gin.then(btree_gin::classes).into_iter().flatten();
            for c in citext.chain(trgm).chain(hstore).chain(bloom).chain(scalar) {
                rows.push(vec![("oid",id(c.family)),("opfmethod",id(c.method)),("opfname",text(c.name)),
                    ("opfnamespace",id(11)),("opfowner",id(10))]);
            }
            for (k,_) in GIST_SCALARS.iter().enumerate().filter(|_| installed.btree_gist) {
                if let Some((family,_,name,_)) = gist_scalar(k) {
                    rows.push(vec![("oid",id(family)),("opfmethod",id(783)),("opfname",text(name)),
                        ("opfnamespace",id(11)),("opfowner",id(10))]);
                }
            }
        }
        "pg_amop" => {
            for l in opclasses::AMOPS.lines() {
                if let [oid,family,left,right,strategy,purpose,opr,method,sort] = l.split('|').collect::<Vec<_>>().as_slice() {
                    rows.push(vec![("oid",id(number(oid))),("amopfamily",id(number(family))),("amoplefttype",id(number(left))),
                        ("amoprighttype",id(number(right))),("amopstrategy",Value::Int4(i32::try_from(number(strategy)).unwrap_or(0))),
                        ("amoppurpose",text(purpose)),("amopopr",id(number(opr))),("amopmethod",id(number(method))),
                        ("amopsortfamily",id(number(sort)))]);
                }
            }
            for (oid,family,ty,strategy,opr) in btree_gin::operators().filter(|_| installed.btree_gin) {
                rows.push(vec![("oid",id(oid)),("amopfamily",id(family)),("amoplefttype",id(ty)),("amoprighttype",id(ty)),
                    ("amopstrategy",Value::Int4(strategy)),("amoppurpose",text("s")),("amopopr",id(opr)),
                    ("amopmethod",id(2742)),("amopsortfamily",id(0))]);
            }
            for (oid,family,ty,opr) in BLOOM_AMOPS.into_iter().filter(|_| installed.bloom) {
                rows.push(vec![("oid",id(oid)),("amopfamily",id(family)),("amoplefttype",id(ty)),("amoprighttype",id(ty)),
                    ("amopstrategy",Value::Int4(1)),("amoppurpose",text("s")),("amopopr",id(opr)),
                    ("amopmethod",id(15520)),("amopsortfamily",id(0))]);
            }
        }
        "pg_amproc" => {
            for l in opclasses::AMPROCS.lines() {
                if let [oid,family,left,right,n,proc] = l.split('|').collect::<Vec<_>>().as_slice() {
                    rows.push(vec![("oid",id(number(oid))),("amprocfamily",id(number(family))),("amproclefttype",id(number(left))),
                        ("amprocrighttype",id(number(right))),("amprocnum",Value::Int4(i32::try_from(number(n)).unwrap_or(0))),
                        ("amproc",text(proc))]);
                }
            }
            for (oid,family,ty,proc) in BLOOM_AMPROCS.into_iter().filter(|_| installed.bloom) {
                rows.push(vec![("oid",id(oid)),("amprocfamily",id(family)),("amproclefttype",id(ty)),
                    ("amprocrighttype",id(ty)),("amprocnum",Value::Int4(1)),("amproc",text(proc))]);
            }
        }
        _ => return None,
    }
    Some(rows)
}

/// pg_operator OIDs of exclusion operators, for conexclop.
pub fn operator_oid(op: &str, ty: Type) -> u32 {
    let (left,right) = if ty.multi() { (4537,4537) } else if ty.family().is_some() { (3831,3831) } else { (ty.oid(),ty.oid()) };
    let left = if left == 1043 { 25 } else { left };
    let right = if right == 1043 { 25 } else { right };
    // Adjacency has no row in the operator list; these are PostgreSQL's OIDs.
    if op == "-|-" && left == 3831 { return 3897; }
    if op == "-|-" && left == 4537 { return 4198; }
    opclasses::OPERATORS.lines().find_map(|l| match l.split('|').collect::<Vec<_>>().as_slice() {
        [oid,name,l,r,_] if *name == op && number(l) == left && number(r) == right => Some(number(oid)),
        _ => None,
    }).unwrap_or(0)
}

/// `WITH (...)` as pg_get_indexdef prints storage parameters.
pub fn reloptions(options: &[(String,String)]) -> String {
    let parts: Vec<_> = options.iter().map(|(k,v)| {
        // A word that SQL reserves is quoted, as any identifier would be.
        let plain = !matches!(v.as_str(),"on" | "true" | "false")
            && v.bytes().next().map_or(false,|c| c.is_ascii_lowercase() || c == b'_')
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
        // A scalar type has a GIN class only with btree_gin installed.
        assert!(default_class(2742,Type::Int4).map(|c| c.oid) == Some(15600 + 7 * 13 + 1));
        let none = Installed { btree_gist: false, citext: false, trgm: false, hstore: false, bloom: false, btree_gin: false };
        assert!(default_in(available(none),2742,Type::Int4).is_none());
        assert!(default_class(2742,Type::Varchar).map(|c| c.name) == Some("varchar_ops"));
        assert!(gin_class(15601) == Some(am::gin::Class::Scalar) && gin_class(15600).is_none());
        assert!(operator_oid("&&",Type::TsRange) == 3888);
        assert!(operator_oid("=",Type::Int4) == 96);
        assert!(reloptions(&[("fastupdate".to_string(),"off".to_string()),("fillfactor".to_string(),"80".to_string())])
            == " WITH (fastupdate=off, fillfactor='80')");
    }
}
