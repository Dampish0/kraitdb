//! The hstore extension's operators, functions and subscripts. Its value and
//! text and binary forms are `types::Hstore`; the functions' signatures are in
//! `extensions::routines`.
use super::*;
use types::{Array, Hstore, Type};
use bind::Kind;

/// The operators a bound call may be named after.
pub(crate) const OPERATORS: [&str; 7] = ["->", "?", "?|", "?&", "@>", "<@", "#="];
/// The ones that are also other types' symbols.
const SHARED: [&str; 2] = ["||", "-"];

type Res<T> = Result<T, SqlError>;

fn error(code: &'static str, message: &str) -> SqlError { SqlError::new(code, message.to_string()) }

fn texts() -> Type { Type::Array(25) }

fn call(binder: &mut Binder, name: &str, args: Vec<Bound>, params: Vec<Type>, ret: Type, at: usize) -> Res<Option<Bound>> {
    scalar::bind(binder, &format!("#x:{}", name), args, params, ret, at).map(Some)
}

/// `record #= hstore`, with the record's type beside it for a NULL record.
fn populating(binder: &mut Binder, mut args: Vec<Bound>, ty: Type, at: usize) -> Res<Option<Bound>> {
    args.push(Bound::new(Kind::Const(Value::Int4(ty.oid() as i32)), Type::Int4, at));
    call(binder, "#=", args, vec![ty, Type::Hstore, Type::Int4], ty, at)
}

/// Binds an operator with an hstore operand, or `None` if this is not one.
pub(crate) fn operator(binder: &mut Binder, symbol: &str, l: &Bound, r: &Bound, at: usize) -> Res<Option<Bound>> {
    use Type::{Bool, Hstore as H, Text, Unknown as U};
    let (space, symbol) = crate::extension_schemas::operator_parts(symbol);
    if (l.ty == H || r.ty == H) && !binder.engine.map_or(true, |db| db.extension_reached("hstore", space)) {
        return Ok(None);
    }
    if symbol == "#=" && binder.composite(l.ty) && matches!(r.ty, H | U) {
        let ty = l.ty;
        return populating(binder, vec![l.clone(), r.clone()], ty, at);
    }
    if l.ty != H && r.ty != H { return Ok(None); }
    let both = matches!(l.ty, H | U) && matches!(r.ty, H | U);
    let text = l.ty == H && (r.ty.is_text() || r.ty == U);
    let list = l.ty == H && (r.ty.element().is_some_and(Type::is_text) || r.ty == U);
    let (params, ret) = match symbol {
        "->" if l.ty == H && r.ty != U && list => (vec![H, texts()], texts()),
        "->" if text => (vec![H, Text], Text),
        "?" if text => (vec![H, Text], Bool),
        "?|" | "?&" if list => (vec![H, texts()], Bool),
        "@>" | "<@" if both => (vec![H, H], Bool),
        "||" if both => (vec![H, H], H),
        "-" if both => (vec![H, H], H),
        "-" if text => (vec![H, Text], H),
        "-" if list => (vec![H, texts()], H),
        "#<#" | "#<=#" | "#>#" | "#>=#" if both => {
            let op = match symbol {
                "#<#" => bind::CmpOp::Lt,
                "#<=#" => bind::CmpOp::LtEq,
                "#>#" => bind::CmpOp::Gt,
                _ => bind::CmpOp::GtEq,
            };
            return binder.compare(op, symbol, l.clone(), r.clone(), at).map(Some);
        }
        // PostgreSQL orders hstore only through its own operators.
        "<" | "<=" | ">" | ">=" => return Err(SqlError::at("42883",
            format!("operator does not exist: {} {} {}", l.ty.name(), symbol, r.ty.name()), at)
            .with_hint("No operator matches the given name and argument types. You might need to add explicit type casts.".to_string())),
        _ => return Ok(None),
    };
    call(binder, symbol, vec![l.clone(), r.clone()], params, ret, at)
}

/// The prefix operators `%%` and `%#`.
pub(crate) fn prefix(binder: &mut Binder, symbol: &str, operand: Bound, at: usize) -> Res<Bound> {
    let name = if symbol == "%%" { "hstore_to_array" } else { "hstore_to_matrix" };
    scalar::bind(binder, &format!("#x:{}", name), vec![operand], vec![Type::Hstore], texts(), at)
}

/// The functions whose argument is any composite type, which a routine's
/// signature cannot say: `hstore(record)` and `populate_record`.
pub(crate) fn record_call(binder: &mut Binder, name: &str, args: &mut Vec<Bound>, at: usize) -> Res<Option<Bound>> {
    let composite = args.first().is_some_and(|a| binder.composite(a.ty));
    match (name, args.len()) {
        ("hstore", 1) if composite => {
            let ty = args.first().map_or(Type::Unknown, |a| a.ty);
            let args = std::mem::take(args);
            call(binder, "hstore", args, vec![ty], Type::Hstore, at)
        }
        ("populate_record", 2) if composite && args.get(1).is_some_and(|a| matches!(a.ty, Type::Hstore | Type::Unknown)) => {
            let ty = args.first().map_or(Type::Unknown, |a| a.ty);
            let args = std::mem::take(args);
            populating(binder, args, ty, at)
        }
        _ => Ok(None),
    }
}

/// `h['k']`, to read (`#geti`) or to assign (`#seti`), or `None` if the base
/// is not an hstore.
pub(crate) fn subscript(binder: &mut Binder, name: &str, args: &[Bound], at: usize) -> Res<Option<Bound>> {
    let set = name.starts_with("#set");
    if !(set || name.starts_with("#get")) || args.first().map(|a| a.ty) != Some(Type::Hstore) { return Ok(None); }
    let kind = name.get(4..).unwrap_or("");
    if kind != "i" { return Err(SqlError::new("0A000", "hstore allows only one subscript".to_string())); }
    if args.get(1).is_some_and(|a| !(a.ty.is_text() || a.ty == Type::Unknown)) {
        return Err(SqlError::new("42804", "hstore subscript must have type text".to_string()));
    }
    let args = args.to_vec();
    if set {
        scalar::bind(binder, "#ext#seti", args, vec![Type::Hstore, Type::Text, Type::Text], Type::Hstore, at).map(Some)
    } else {
        call(binder, "->", args, vec![Type::Hstore, Type::Text], Type::Text, at)
    }
}

/// The new value of `SET h['k'] = v`.
pub(crate) fn assign(args: &[Value]) -> Res<Value> {
    let [old, key, value] = args else { return Err(scalar::bad()); };
    let Value::Text(key) = key else { return Err(error("22004", "hstore subscript in assignment must not be null")); };
    let new = Hstore::new(vec![(key.clone(), types::format_text(value))]);
    Ok(Value::Hstore(match old { Value::Hstore(h) => h.concat(&new), _ => new }))
}

fn array(dims: Vec<usize>, items: Vec<Option<String>>) -> Res<Value> {
    let large = || error("54000", "array size exceeds the maximum allowed");
    let mut sizes = Vec::new();
    if !items.is_empty() {
        for n in dims { sizes.push((i32::try_from(n).map_err(|_| large())?, 1)); }
    }
    let items = items.into_iter().map(|s| s.map(Value::Text)).collect();
    Ok(Value::Array(Type::Text, Box::new(Array::new(sizes, items)?)))
}

fn text(v: Option<&str>) -> Value { v.map_or(Value::Null, |s| Value::Text(s.to_string())) }

/// The strings of a `text[]`, NULL elements as `None`.
fn strings(a: &Array<Value>) -> Vec<Option<String>> {
    a.unnest().map(|v| v.as_ref().and_then(types::format_text)).collect()
}

fn present(a: &Array<Value>) -> BTreeSet<String> { strings(a).into_iter().flatten().collect() }

fn matrix(h: &Hstore, shaped: bool) -> Res<Value> {
    let items = h.pairs().iter().flat_map(|p| [Some(p.0.clone()), p.1.clone()]).collect();
    let dims = if shaped { vec![h.len(), 2] } else { vec![h.len().saturating_mul(2)] };
    array(dims, items)
}

/// `->` with a list of keys: their values in the list's shape.
fn slice_array(h: &Hstore, keys: &Array<Value>) -> Res<Value> {
    let items: Vec<_> = strings(keys).into_iter()
        .map(|k| k.and_then(|k| h.get(&k).map(str::to_string)).map(Value::Text)).collect();
    Ok(Value::Array(Type::Text, Box::new(Array::new(keys.shape().to_vec(), items)?)))
}

/// `hstore(keys, values)`.
fn zipped(keys: &Array<Value>, values: &Value) -> Res<Value> {
    if keys.shape().len() > 1 { return Err(error("2202E", "wrong number of array subscripts")); }
    let values = match values {
        Value::Array(_, a) => {
            if a.shape().len() > 1 { return Err(error("2202E", "wrong number of array subscripts")); }
            if a.shape() != keys.shape() { return Err(error("2202E", "arrays must have same bounds")); }
            strings(a)
        }
        _ => Vec::new(),
    };
    let mut pairs = Vec::new();
    for (i, key) in strings(keys).into_iter().enumerate() {
        let key = key.ok_or_else(|| error("22004", "null value not allowed for hstore key"))?;
        pairs.push((key, values.get(i).cloned().flatten()));
    }
    Ok(Value::Hstore(Hstore::new(pairs)))
}

impl Engine {
    /// `hstore(record)`: a pair for each field.
    fn record_hstore(&self, oid: u32, fields: &[(Type, Value)], names: &types::FieldNames) -> Value {
        let declared = if oid == 2249 { None } else { self.row_fields(oid) };
        let pairs = fields.iter().enumerate().map(|(i, (_, v))| {
            let name = declared.as_ref().and_then(|f| f.get(i)).map(|f| f.0.clone())
                .or_else(|| names.as_ref().and_then(|n| n.get(i)).cloned())
                .unwrap_or_else(|| format!("f{}", i.saturating_add(1)));
            (name, types::format_in(v, self.settings.zone))
        }).collect();
        Value::Hstore(Hstore::new(pairs))
    }
}

/// `record #= hstore`: the fields that have a key take its value, read as
/// their type's input.
fn populate(db: &Engine, record: &Value, h: &Value, declared: u32) -> Res<Value> {
    let Value::Hstore(h) = h else { return Ok(record.clone()); };
    let (oid, base, names) = match record {
        Value::Record(oid, base, names) => (*oid, Some(base.as_slice()), names.clone()),
        _ => (declared, None, Default::default()),
    };
    let fields = db.row_columns(oid).filter(|_| oid != 2249)
        .ok_or_else(|| error("0A000", "rattleDB populates only a named composite type"))?;
    let row = db.populate_row(&json::Json::parse(&h.json(false))?, &fields, base)?;
    let row = fields.iter().zip(row).map(|(f, v)| (f.ty, v)).collect();
    Ok(Value::Record(oid, row, names))
}

/// Runs one of hstore's functions or operators, or `None` if the call is not
/// one. Those of an hstore argument alone are strict; `extensions::apply`
/// answers NULL for them.
pub(crate) fn apply(db: &Engine, name: &str, a: &[Value]) -> Option<Res<Value>> {
    use Value::{Array as A, Bool as B, Hstore as H, Null, Record, Text as T};
    Some(match (name, a) {
        ("#=", [record, h, Value::Int4(oid)]) => populate(db, record, h, *oid as u32),
        ("hstore", [Record(oid, fields, names)]) => Ok(db.record_hstore(*oid, fields, names)),
        ("hstore", [T(key), value]) => Ok(H(Hstore::new(vec![(key.clone(), types::format_text(value))]))),
        ("hstore", [A(_, keys), values]) => zipped(keys, values),
        ("hstore", [A(_, items)]) => types::hstore_from_array(items).map(H),
        ("->" | "fetchval", [H(h), T(key)]) => Ok(text(h.get(key))),
        ("->" | "slice_array", [H(h), A(_, keys)]) => slice_array(h, keys),
        ("slice", [H(h), A(_, keys)]) => {
            let keys = present(keys);
            Ok(H(h.filtered(|p| keys.contains(&p.0))))
        }
        ("?" | "exist", [H(h), T(key)]) => Ok(B(h.exists(key))),
        ("defined", [H(h), T(key)]) => Ok(B(h.defined(key))),
        ("?|" | "exists_any", [H(h), A(_, keys)]) => Ok(B(present(keys).iter().any(|k| h.exists(k)))),
        ("?&" | "exists_all", [H(h), A(_, keys)]) => Ok(B(present(keys).iter().all(|k| h.exists(k)))),
        ("@>" | "hs_contains", [H(x), H(y)]) => Ok(B(x.contains(y))),
        ("<@" | "hs_contained", [H(x), H(y)]) => Ok(B(y.contains(x))),
        ("||" | "hs_concat", [H(x), H(y)]) => Ok(H(x.concat(y))),
        ("-" | "delete", [H(h), T(key)]) => Ok(H(h.filtered(|p| p.0 != *key))),
        ("-" | "delete", [H(h), A(_, keys)]) => {
            let keys = present(keys);
            Ok(H(h.filtered(|p| !keys.contains(&p.0))))
        }
        ("-" | "delete", [H(h), H(other)]) => Ok(H(h.filtered(|p| other.lookup(&p.0) != Some(&p.1)))),
        ("akeys", [H(h)]) => array(vec![h.len()], h.pairs().iter().map(|p| Some(p.0.clone())).collect()),
        ("avals", [H(h)]) => array(vec![h.len()], h.pairs().iter().map(|p| p.1.clone()).collect()),
        ("hstore_to_array", [H(h)]) => matrix(h, false),
        ("hstore_to_matrix", [H(h)]) => matrix(h, true),
        ("hstore_to_json", [H(h)]) => json::Json::parse(&h.json(false)).map(Value::Json),
        ("hstore_to_json_loose", [H(h)]) => json::Json::parse(&h.json(true)).map(Value::Json),
        ("hstore_to_jsonb", [H(h)]) => json::Jsonb::parse(&h.json(false)).map(Value::Jsonb),
        ("hstore_to_jsonb_loose", [H(h)]) => json::Jsonb::parse(&h.json(true)).map(Value::Jsonb),
        ("hstore", [Null, _] | [_]) if a.first() == Some(&Null) => Ok(Null),
        _ => return None,
    })
}

/// The set-returning functions, which `srf` binds.
pub(crate) const SETS: [&str; 3] = ["skeys", "svals", "each"];

/// The rows of `skeys`, `svals` or `each`.
pub(crate) fn rows(name: &str, h: &Hstore) -> Vec<Vec<Value>> {
    h.pairs().iter().map(|(k, v)| {
        let value = text(v.as_deref());
        match name {
            "skeys" => vec![Value::Text(k.clone())],
            "svals" => vec![value],
            _ => vec![Value::Text(k.clone()), value],
        }
    }).collect()
}
