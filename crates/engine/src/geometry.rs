//! Which operators and functions the geometric types have, and binding them.
use super::*;

/// The types in the signatures below: P point, S lseg, H path, B box,
/// Y polygon, L line, C circle, and the results b boolean, f double
/// precision and i integer.
fn coded(code: u8) -> Type {
    match code {
        b'P' => Type::Point,
        b'S' => Type::Lseg,
        b'H' => Type::Path,
        b'B' => Type::Rect,
        b'Y' => Type::Polygon,
        b'L' => Type::Line,
        b'C' => Type::Circle,
        b'b' => Type::Bool,
        b'f' => Type::Float8,
        b'i' => Type::Int4,
        _ => Type::Unknown,
    }
}

/// The types of a signature, the result last.
fn types(signature: &str) -> Vec<Type> { signature.bytes().map(coded).collect() }

const INFIX: &[(&str, &str)] = &[
    ("#", "SSP"), ("#", "BBB"), ("#", "LLP"),
    ("##", "PSP"), ("##", "PBP"), ("##", "PLP"), ("##", "SSP"),
    ("##", "SBP"), ("##", "LSP"),
    ("&&", "BBb"), ("&&", "YYb"), ("&&", "CCb"),
    ("&<", "BBb"), ("&<", "YYb"), ("&<", "CCb"),
    ("&<|", "BBb"), ("&<|", "YYb"), ("&<|", "CCb"),
    ("&>", "BBb"), ("&>", "YYb"), ("&>", "CCb"),
    ("*", "PPP"), ("*", "HPH"), ("*", "BPB"), ("*", "CPC"),
    ("+", "PPP"), ("+", "HPH"), ("+", "HHH"), ("+", "BPB"), ("+", "CPC"),
    ("-", "PPP"), ("-", "HPH"), ("-", "BPB"), ("-", "CPC"),
    ("/", "PPP"), ("/", "HPH"), ("/", "BPB"), ("/", "CPC"),
    ("<", "SSb"), ("<", "HHb"), ("<", "BBb"), ("<", "CCb"),
    ("<=", "SSb"), ("<=", "HHb"), ("<=", "BBb"), ("<=", "CCb"),
    (">", "SSb"), (">", "HHb"), (">", "BBb"), (">", "CCb"),
    (">=", "SSb"), (">=", "HHb"), (">=", "BBb"), (">=", "CCb"),
    ("=", "SSb"), ("=", "HHb"), ("=", "BBb"), ("=", "LLb"), ("=", "CCb"),
    ("<>", "PPb"), ("<>", "SSb"), ("<>", "CCb"),
    ("<->", "PPf"), ("<->", "PSf"), ("<->", "PHf"), ("<->", "PBf"), ("<->", "PYf"),
    ("<->", "PLf"), ("<->", "PCf"), ("<->", "SPf"), ("<->", "SSf"), ("<->", "SBf"),
    ("<->", "SLf"), ("<->", "HPf"), ("<->", "HHf"), ("<->", "BPf"), ("<->", "BSf"),
    ("<->", "BBf"), ("<->", "YPf"), ("<->", "YYf"), ("<->", "YCf"), ("<->", "LPf"),
    ("<->", "LSf"), ("<->", "LLf"), ("<->", "CPf"), ("<->", "CYf"), ("<->", "CCf"),
    ("<<", "PPb"), ("<<", "BBb"), ("<<", "YYb"), ("<<", "CCb"),
    (">>", "PPb"), (">>", "BBb"), (">>", "YYb"), (">>", "CCb"),
    ("<<|", "PPb"), ("<<|", "BBb"), ("<<|", "YYb"), ("<<|", "CCb"),
    ("|>>", "PPb"), ("|>>", "BBb"), ("|>>", "YYb"), ("|>>", "CCb"),
    ("|&>", "BBb"), ("|&>", "YYb"), ("|&>", "CCb"),
    ("<@", "PSb"), ("<@", "PHb"), ("<@", "PBb"), ("<@", "PYb"), ("<@", "PLb"),
    ("<@", "PCb"), ("<@", "SBb"), ("<@", "SLb"), ("<@", "BBb"), ("<@", "YYb"),
    ("<@", "CCb"),
    ("@>", "HPb"), ("@>", "BPb"), ("@>", "BBb"), ("@>", "YPb"), ("@>", "YYb"),
    ("@>", "CPb"), ("@>", "CCb"),
    ("<^", "PPb"), ("<^", "BBb"), (">^", "PPb"), (">^", "BBb"),
    ("?#", "SSb"), ("?#", "SBb"), ("?#", "SLb"), ("?#", "HHb"), ("?#", "BBb"),
    ("?#", "LBb"), ("?#", "LLb"),
    ("?-", "PPb"), ("?|", "PPb"),
    ("?-|", "SSb"), ("?-|", "LLb"), ("?||", "SSb"), ("?||", "LLb"),
    ("~=", "PPb"), ("~=", "BBb"), ("~=", "YYb"), ("~=", "CCb"),
];

/// The prefix operators.
const PREFIX: &[(&str, &str)] = &[
    ("#", "Hi"), ("#", "Yi"), ("?-", "Sb"), ("?-", "Lb"), ("?|", "Sb"), ("?|", "Lb"),
    ("@-@", "Sf"), ("@-@", "Hf"),
    ("@@", "SP"), ("@@", "BP"), ("@@", "YP"), ("@@", "CP"),
];

/// The functions of one or two geometric arguments.
const FUNCTIONS: &[(&str, &str)] = &[
    ("area", "Bf"), ("area", "Cf"), ("area", "Hf"),
    ("bound_box", "BBB"),
    ("box", "CB"), ("box", "PB"), ("box", "PPB"), ("box", "YB"),
    ("center", "BP"), ("center", "CP"),
    ("circle", "BC"), ("circle", "YC"),
    ("diagonal", "BS"), ("diameter", "Cf"), ("height", "Bf"),
    ("isclosed", "Hb"), ("isopen", "Hb"),
    ("ishorizontal", "Lb"), ("ishorizontal", "Sb"), ("ishorizontal", "PPb"),
    ("isvertical", "Lb"), ("isvertical", "Sb"), ("isvertical", "PPb"),
    ("isparallel", "LLb"), ("isparallel", "SSb"),
    ("isperp", "LLb"), ("isperp", "SSb"),
    ("length", "Sf"), ("length", "Hf"),
    ("line", "PPL"), ("lseg", "BS"), ("lseg", "PPS"),
    ("npoints", "Hi"), ("npoints", "Yi"),
    ("path", "YH"), ("pclose", "HH"), ("popen", "HH"),
    ("point", "BP"), ("point", "CP"), ("point", "SP"), ("point", "YP"),
    ("polygon", "BY"), ("polygon", "CY"), ("polygon", "HY"),
    ("radius", "Cf"), ("slope", "PPf"), ("width", "Bf"),
];

/// The context in which PostgreSQL casts one geometric type to another:
/// `true` for assignment as well as explicitly.
pub(crate) fn cast(from: Type, to: Type) -> Option<bool> {
    use Type::{Circle as C, Lseg as S, Path as H, Point as P, Polygon as Y, Rect as B};
    from.geo()?;
    let assigns = match (from, to) {
        (P, B) | (H, Y) | (B, Y) | (Y, H) => true,
        (S, P) | (B, P) | (B, S) | (B, C) | (Y, P) | (Y, B) | (Y, C) | (C, P) | (C, B) | (C, Y) => false,
        _ => return None,
    };
    Some(assigns)
}

fn unique<T: Copy>(mut found: impl Iterator<Item = T>) -> Option<Option<T>> {
    let first = found.next()?;
    Some(if found.next().is_none() { Some(first) } else { None })
}

/// The two operand types and the result of `symbol`, if one side is
/// geometric. An unknown literal is of the other side's type if there is
/// such an operator, else of the only type that fits.
fn resolve(symbol: &str, l: Type, r: Type, at: usize) -> Result<Option<(Type, Type, Type)>, SqlError> {
    let (a, b) = (l.geo(), r.geo());
    if a.is_none() && b.is_none() { return Ok(None); }
    if (a.is_none() && l != Type::Unknown) || (b.is_none() && r != Type::Unknown) { return Ok(None); }
    let fits = |o: &(&str, &str)| {
        let mut sides = o.1.bytes().map(coded);
        let x = sides.next();
        let y = sides.next();
        o.0 == symbol && (a.is_none() || x == Some(l)) && (b.is_none() || y == Some(r))
    };
    // An unknown side first takes the other's type.
    let (x, y) = (if a.is_some() { l } else { r }, if b.is_some() { r } else { l });
    let exact = INFIX.iter().find(|o| o.0 == symbol && types(o.1).get(..2) == Some(&[x, y]));
    let found = match exact {
        Some(o) => o,
        None => match unique(INFIX.iter().filter(|o| fits(o))) {
            Some(Some(o)) => o,
            Some(None) => return Err(SqlError::at(codes::AMBIGUOUS_FUNCTION,
                format!("operator is not unique: {} {} {}", l.name(), symbol, r.name()), at)),
            None => return Ok(None),
        },
    };
    Ok(match types(found.1).as_slice() {
        [x, y, out] => Some((*x, *y, *out)),
        _ => None,
    })
}

pub(crate) fn operator(b: &mut Binder, symbol: &str, l: &Bound, r: &Bound, at: usize)
    -> Result<Option<Bound>, SqlError> {
    let Some((x, y, out)) = resolve(symbol, l.ty, r.ty, at)? else {
        if l.ty.geo().is_none() && r.ty.geo().is_none() { return Ok(None); }
        let known = |t: Type| t.geo().is_some() || t == Type::Unknown;
        if !known(l.ty) || !known(r.ty) { return Ok(None); }
        return Err(SqlError::at("42883",
            format!("operator does not exist: {} {} {}", l.ty.name(), symbol, r.ty.name()), at)
            .with_hint("No operator matches the given name and argument types. You might need to add explicit type casts.".to_string()));
    };
    let l = b.coerce_implicit(l.clone(), x)?;
    let r = b.coerce_implicit(r.clone(), y)?;
    Ok(Some(Bound::new(Kind::Call(format!("#geo{}", symbol), vec![l, r]), out, at)))
}

/// A prefix operator on a geometric operand.
pub(crate) fn prefix(symbol: &str, operand: Bound, at: usize) -> Result<Bound, SqlError> {
    let found = PREFIX.iter().find(|o| o.0 == symbol && types(o.1).first() == Some(&operand.ty)).ok_or_else(|| SqlError::at("42883",
        format!("operator does not exist: {} {}", symbol, operand.ty.name()), at)
        .with_hint("No operator matches the given name and argument type. You might need to add an explicit type cast.".to_string()))?;
    let result = types(found.1).last().copied().unwrap_or(Type::Unknown);
    Ok(Bound::new(Kind::Call(format!("#geo{}", symbol), vec![operand]), result, at))
}

/// `p[0]` of a point, a segment, a box or a line.
pub(crate) fn subscript(name: &str, args: &[Bound], at: usize) -> Option<Result<Bound, SqlError>> {
    let [value, index] = args else { return None; };
    if name != "#geti" { return None; }
    value.ty.geo()?;
    let ty = match value.ty {
        Type::Point | Type::Line => Type::Float8,
        Type::Lseg | Type::Rect => Type::Point,
        kind => return Some(Err(SqlError::at("42804",
            format!("cannot subscript type {} because it does not support subscripting", kind.name()), at))),
    };
    Some(Ok(Bound::new(Kind::Call("#geo[]".to_string(), vec![value.clone(), index.clone()]), ty, at)))
}

pub(crate) fn signature(name: &str, args: &[Bound]) -> Option<(Vec<Type>, Type)> {
    let given: Vec<Type> = args.iter().map(|a| a.ty).collect();
    // The constructors from numbers.
    let number = |t: &Type| t.is_numeric() || *t == Type::Unknown;
    match (name, given.as_slice()) {
        ("point", [x, y]) if number(x) && number(y) => return Some((vec![Type::Float8; 2], Type::Point)),
        ("circle", [Type::Point, r]) if number(r) => return Some((vec![Type::Point, Type::Float8], Type::Circle)),
        ("polygon", [n, Type::Circle]) if matches!(n, Type::Int2 | Type::Int4 | Type::Unknown) =>
            return Some((vec![Type::Int4, Type::Circle], Type::Polygon)),
        _ => {}
    }
    if given.iter().all(|t| t.geo().is_none()) { return None; }
    FUNCTIONS.iter().filter(|f| f.0 == name).find_map(|f| {
        let mut wanted = types(f.1);
        let result = wanted.pop()?;
        let fits = wanted.len() == given.len()
            && wanted.iter().zip(&given).all(|(w, t)| *t == Type::Unknown || t == w);
        fits.then(|| (wanted, result))
    })
}

/// Whether a call with these values is one of ours.
pub(crate) fn takes(name: &str, args: &[Value]) -> bool {
    let name = name.strip_prefix("#ext").unwrap_or(name);
    name.starts_with("#geo") || args.iter().any(|a| matches!(a, Value::Geo(_)))
        && FUNCTIONS.iter().any(|f| f.0 == name) || name == "point" && matches!(args, [Value::Float8(_), Value::Float8(_)])
}

pub(crate) fn apply(name: &str, args: &[Value]) -> Result<Value, SqlError> {
    let name = name.strip_prefix("#ext").unwrap_or(name);
    if name == "#geo[]" {
        return Ok(match args {
            [Value::Geo(g), Value::Int4(i)] => types::geometry::value(builtins::geo::subscript(g, i64::from(*i))),
            _ => Value::Null,
        });
    }
    types::geometry::call(name.strip_prefix("#geo").unwrap_or(name), args)
}

/// Whether values of `ty` can't be told equal: the geometric types have no
/// equality, so nothing may group them or drop their duplicates.
pub(crate) fn equality(ty: Type, at: usize) -> Result<(), SqlError> {
    if ty.geo().is_none() && ty.element().and_then(Type::geo).is_none() { return Ok(()); }
    Err(SqlError::at("42883", format!("could not identify an equality operator for type {}", ty.name()), at))
}
