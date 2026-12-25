//! The ltree extension's operators and functions. Its values, their text and
//! binary forms, order and matching are the `ltree` crate's.
use super::*;
use extensions::Routine;
use types::{Array, Ltree, Type};

pub(crate) const NAME: &str = "ltree";
/// The first of its functions' OIDs; the types are 16330 to 16335 and the
/// operator classes are in `syscat`.
pub(crate) const FIRST_OID: u32 = 16340;
/// It ends where users' objects get theirs.
pub(crate) const OIDS: std::ops::Range<u32> = 16330..16384;

/// The operators that are bound as calls; the comparisons are the built-in ones.
pub(crate) const OPERATORS: [&str; 15] = ["@>", "<@", "~", "?", "@", "||", "?@>", "?<@", "?~", "?@", "^@>", "^<@",
    "^~", "^?", "^@"];

type Res<T> = Result<T, SqlError>;

fn error(code: &'static str, message: &str) -> SqlError { SqlError::new(code, message.to_string()) }

/// The names of the types it adds.
pub(crate) const TYPE_NAMES: [&str; 3] = ["ltree", "lquery", "ltxtquery"];
pub(crate) const TYPES: [Type; 3] = [Type::Ltree, Type::Lquery, Type::Ltxtquery];

pub(crate) fn owns(ty: Type) -> bool { TYPES.contains(&ty.element().unwrap_or(ty)) }

/// Built per use, as `extensions::routines` is. A function's place here gives
/// its OID, so new ones go at the end.
pub(crate) fn routines() -> [Routine; 18] {
    use Type::{Int4, Int8, Ltree as L, Text};
    macro_rules! r {
        ($name:expr, $args:expr, $ret:expr) => {
            Routine { ext: NAME, name: $name, args: $args, ret: $ret, volatility: "i" }
        };
    }
    [
        r!("subltree", &[L, Int4, Int4], L),
        r!("subpath", &[L, Int4, Int4], L),
        r!("subpath", &[L, Int4], L),
        r!("index", &[L, L], Int4),
        r!("index", &[L, L, Int4], Int4),
        r!("nlevel", &[L], Int4),
        r!("ltree2text", &[L], Text),
        r!("text2ltree", &[Text], L),
        r!("lca", &[Type::Array(16330)], L),
        r!("lca", &[L, L], L),
        r!("lca", &[L, L, L], L),
        r!("lca", &[L, L, L, L], L),
        r!("lca", &[L, L, L, L, L], L),
        r!("lca", &[L, L, L, L, L, L], L),
        r!("lca", &[L, L, L, L, L, L, L], L),
        r!("lca", &[L, L, L, L, L, L, L, L], L),
        r!("hash_ltree", &[L], Int4),
        r!("hash_ltree_extended", &[L, Int8], Int8),
    ]
}

/// The operand and result types of `symbol` over these, an unknown literal
/// taking the type that PostgreSQL would give it.
pub(crate) fn signature(symbol: &str, l: Type, r: Type) -> Option<([Type; 2], Type)> {
    use Type::{Bool, Ltree as L, Lquery as Q, Ltxtquery as X, Text, Unknown as U, Varchar};
    let (ls, qs, xs) = (L.array(), Q.array(), X.array());
    let is = |t: Type, wanted: Type| t == wanted || t == U;
    if !owns(l) && !owns(r) { return None; }
    let plain = match symbol { "^@>" => "@>", "^<@" => "<@", "^~" => "~", "^?" => "?", "^@" => "@", other => other };
    let found = match plain {
        "@>" | "<@" => {
            if l == L && is(r, L) || l == U && r == L { ([L, L], Bool) }
            else if (l == L || l == U) && r == ls { ([L, ls], Bool) }
            else if l == ls && is(r, L) { ([ls, L], Bool) }
            else { return None; }
        }
        "~" | "@" => {
            let q = if plain == "~" { Q } else { X };
            if l == L && is(r, q) { ([L, q], Bool) }
            else if l == q && is(r, L) || l == U && r == L { ([q, L], Bool) }
            else if l == U && r == q { ([L, q], Bool) }
            else if l == ls && is(r, q) { ([ls, q], Bool) }
            else if (l == q || l == U) && r == ls { ([q, ls], Bool) }
            else { return None; }
        }
        "?" => {
            if l == L && is(r, qs) || l == U && r == qs { ([L, qs], Bool) }
            else if l == qs && is(r, L) || l == U && r == L { ([qs, L], Bool) }
            else if l == ls && is(r, qs) { ([ls, qs], Bool) }
            else if l == qs && r == ls { ([qs, ls], Bool) }
            else { return None; }
        }
        "?@>" | "?<@" if l == ls && is(r, L) => ([ls, L], L),
        "?~" if l == ls && is(r, Q) => ([ls, Q], L),
        "?@" if l == ls && is(r, X) => ([ls, X], L),
        "||" => {
            let text = |t: Type| t == Text || t == Varchar;
            if l == L && is(r, L) || l == U && r == L { ([L, L], L) }
            else if l == L && text(r) { ([L, Text], L) }
            else if text(l) && r == L { ([Text, L], L) }
            else { return None; }
        }
        _ => return None,
    };
    Some(found)
}

fn missing(symbol: &str, l: Type, r: Type, at: usize) -> SqlError {
    SqlError::at("42883", format!("operator does not exist: {} {} {}", l.name(), symbol, r.name()), at)
        .with_hint("No operator matches the given name and argument types. You might need to add explicit type casts.".to_string())
}

/// Binds an operator with an operand of one of these types, or `None` if this
/// is not one.
pub(crate) fn operator(binder: &mut Binder, symbol: &str, l: &Bound, r: &Bound, at: usize) -> Res<Option<Bound>> {
    let (space, symbol) = crate::extension_schemas::operator_parts(symbol);
    if !owns(l.ty) && !owns(r.ty) { return Ok(None); }
    if !binder.engine.map_or(true, |db| db.extension_reached(NAME, space)) { return Ok(None); }
    // Patterns have no equality and no order.
    let pattern = |t: Type| matches!(t.element().unwrap_or(t), Type::Lquery | Type::Ltxtquery);
    if matches!(symbol, "=" | "<>" | "<" | "<=" | ">" | ">=") && (pattern(l.ty) || pattern(r.ty)) {
        return Err(missing(symbol, l.ty, r.ty, at));
    }
    let Some((params, ret)) = signature(symbol, l.ty, r.ty) else {
        // Concatenation and containment of arrays are the built-in ones.
        let arrays = (l.ty.element().is_some() || r.ty.element().is_some())
            && (symbol == "||" || (l.ty == r.ty || l.ty == Type::Unknown || r.ty == Type::Unknown));
        if symbol == "||" || arrays || !OPERATORS.contains(&symbol) { return Ok(None); }
        return Err(missing(symbol, l.ty, r.ty, at));
    };
    let name = format!("{}{}", extensions::PREFIX, symbol);
    scalar::bind(binder, &name, vec![l.clone(), r.clone()], params.to_vec(), ret, at).map(Some)
}

/// The elements of a one-dimensional array without NULLs.
fn elements(a: &Array<Value>) -> Res<Vec<&Value>> {
    if a.shape().len() > 1 { return Err(error("2202E", "array must be one-dimensional")); }
    a.unnest().map(|v| v.as_ref().ok_or_else(|| error("22004", "array must not contain nulls"))).collect()
}

fn paths(a: &Array<Value>) -> Res<Vec<&Ltree>> {
    Ok(elements(a)?.into_iter().filter_map(|v| match v { Value::Ltree(p) => Some(p), _ => None }).collect())
}

/// Whether the path satisfies a pattern of either kind.
fn fits(path: &Ltree, pattern: &Value) -> bool {
    match pattern {
        Value::Lquery(q) => q.matches(path),
        Value::Ltxtquery(q) => q.matches(path),
        _ => false,
    }
}

fn first(db: &Engine, list: &Array<Value>, mut wanted: impl FnMut(&Ltree) -> bool) -> Res<Value> {
    for path in paths(list)? {
        db.check_cancel()?;
        if wanted(path) { return Ok(Value::Ltree(path.clone())); }
    }
    Ok(Value::Null)
}

fn any(db: &Engine, list: &Array<Value>, mut wanted: impl FnMut(&Ltree) -> bool) -> Res<Value> {
    for path in paths(list)? {
        db.check_cancel()?;
        if wanted(path) { return Ok(Value::Bool(true)); }
    }
    Ok(Value::Bool(false))
}

fn common(list: &[&Ltree]) -> Value { types::ltree_lca(list).map_or(Value::Null, Value::Ltree) }

/// Runs one of ltree's functions or operators, or `None` if the call is not
/// one. All of them are strict.
pub(crate) fn apply(db: &Engine, name: &str, a: &[Value]) -> Option<Res<Value>> {
    use Value::{Array as A, Bool as B, Int4 as I, Int8, Ltree as L, Null, Text as T};
    if !a.iter().any(|v| matches!(v, L(_)) || matches!(v, A(t, _) if owns(*t)))
        && !matches!(name, "text2ltree") { return None; }
    if a.iter().any(Value::is_null) { return Some(Ok(Null)); }
    let symbol = match name { "^@>" => "@>", "^<@" => "<@", "^~" => "~", "^?" => "?", "^@" => "@", other => other };
    let value: Res<Value> = match (symbol, a) {
        ("@>", [L(x), L(y)]) | ("<@", [L(y), L(x)]) => Ok(B(x.is_ancestor_of(y))),
        ("@>", [A(_, list), L(y)]) | ("<@", [L(y), A(_, list)]) => any(db, list, |p| p.is_ancestor_of(y)),
        ("<@", [A(_, list), L(y)]) | ("@>", [L(y), A(_, list)]) => any(db, list, |p| y.is_ancestor_of(p)),
        ("~" | "@", [L(p), q]) | ("~" | "@", [q, L(p)]) => Ok(B(fits(p, q))),
        ("~" | "@", [A(Type::Ltree, list), q]) | ("~" | "@", [q, A(Type::Ltree, list)]) => any(db, list, |p| fits(p, q)),
        ("?", [L(p), A(_, queries)]) | ("?", [A(Type::Lquery, queries), L(p)]) =>
            elements(queries).map(|queries| B(queries.iter().any(|q| fits(p, q)))),
        ("?", [A(Type::Ltree, list), A(Type::Lquery, queries)]) | ("?", [A(Type::Lquery, queries), A(Type::Ltree, list)]) =>
            elements(queries).and_then(|queries| any(db, list, |p| queries.iter().any(|q| fits(p, q)))),
        ("?@>", [A(_, list), L(y)]) => first(db, list, |p| p.is_ancestor_of(y)),
        ("?<@", [A(_, list), L(y)]) => first(db, list, |p| y.is_ancestor_of(p)),
        ("?~" | "?@", [A(_, list), q]) => first(db, list, |p| fits(p, q)),
        ("||", [L(x), L(y)]) => x.concat(y).map(L),
        ("||", [L(x), T(y)]) => Ltree::parse(y).and_then(|y| x.concat(&y)).map(L),
        ("||", [T(x), L(y)]) => Ltree::parse(x).and_then(|x| x.concat(y)).map(L),
        ("subltree", [L(p), I(start), I(end)]) => p.subltree(*start, *end).map(L),
        ("subpath", [L(p), I(offset), I(length)]) => p.subpath(*offset, Some(*length)).map(L),
        ("subpath", [L(p), I(offset)]) => p.subpath(*offset, None).map(L),
        ("index", [L(p), L(part)]) => Ok(I(p.index(part, 0))),
        ("index", [L(p), L(part), I(offset)]) => Ok(I(p.index(part, *offset))),
        ("nlevel", [L(p)]) => Ok(I(i32::try_from(p.nlevel()).unwrap_or(i32::MAX))),
        ("ltree2text", [L(p)]) => Ok(T(p.as_str().to_string())),
        ("text2ltree", [T(s)]) => Ltree::parse(s).map(L),
        ("lca", [A(_, list)]) => paths(list).map(|list| common(&list)),
        ("lca", _) => {
            let list: Vec<&Ltree> = a.iter().filter_map(|v| match v { L(p) => Some(p), _ => None }).collect();
            Ok(common(&list))
        }
        ("hash_ltree", [L(p)]) => Ok(I(p.hash32())),
        ("hash_ltree_extended", [L(p), Int8(seed)]) => Ok(Int8(p.hash64(*seed))),
        _ => return None,
    };
    Some(value)
}
