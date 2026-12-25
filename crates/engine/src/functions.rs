//! Scalar overload selection and evaluation. Convert unknown literals only
//! after choosing a signature so diagnostics use the original argument types.

use super::*;
use bind::{Func, implicit_cast, not_exist_function};
use types::ArithmeticOp;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Builtin {
    Substring, Position, Trim, Ltrim, Rtrim, Replace, Concat, ConcatWs,
    Left, Right, Repeat, Reverse, Initcap, Lpad, Rpad, Split, Md5,
    Round, Trunc, Ceil, Floor, Sqrt, Mod, Sign, Power, Div,
}

pub(super) fn bind(binder: &mut Binder, name: &str, args: Vec<Bound>, at: usize) -> Result<Bound, SqlError> {
    use Builtin::*;
    use Type::*;
    let n = args.len();
    let first = args.first().map_or(Unknown, |a| a.ty);
    let second = args.get(1).map_or(Unknown, |a| a.ty);
    if let (Some(a), "to_json" | "to_jsonb" | "row_to_json" | "array_to_json") = (args.first(), name) {
        if a.ty == Unknown {
            return Err(if name == "row_to_json" && matches!(a.kind, Kind::Const(Value::Text(_))) {
                SqlError::at("0A000", "input of anonymous composite types is not implemented".to_string(), a.pos)
            } else {
                SqlError::new("42804", "could not determine polymorphic type because input has type unknown".to_string())
            });
        }
    }
    if name == "row_to_json" && matches!(first, Named(_)) && !binder.composite(first) {
        return Err(not_exist_function(name, &args, at));
    }
    if matches!(name, "json_populate_record" | "jsonb_populate_record") && matches!(n, 2 | 3) {
        if !binder.composite(first) || first.oid() == 2249 {
            return Err(SqlError::new("42804", format!("first argument of {} must be a row type", name)));
        }
        let json = if name.starts_with("jsonb") { Jsonb } else { Json };
        let params = [Unknown, json, Bool].into_iter().take(n).collect();
        return scalar::bind(binder, name, args, params, first, at);
    }
    if let Some((params,ty)) = scalar::signature(name, &args) {
        return scalar::bind(binder, name, args, params, ty, at);
    }
    let label = if name == "position" { "pg_catalog.position" } else { name };
    let (func, params, result) = match (name, n) {

        ("substring" | "substr", 2) => (Substring, vec![Text, Int4], Text),
        ("substring" | "substr", 3) => (Substring, vec![Text, Int4, Int4], Text),
        ("position" | "strpos", 2) => (Position, vec![Text, Text], Int4),
        ("btrim", 1 | 2) => (Trim, vec![Text; n], Text),
        ("ltrim", 1 | 2) => (Ltrim, vec![Text; n], Text),
        ("rtrim", 1 | 2) => (Rtrim, vec![Text; n], Text),
        ("replace", 3) => (Replace, vec![Text; 3], Text),
        ("concat", _) if n > 0 => (Concat, Vec::new(), Text),
        ("concat_ws", _) if n > 1 => (ConcatWs, vec![Text], Text),
        ("left", 2) => (Left, vec![Text, Int4], Text),
        ("right", 2) => (Right, vec![Text, Int4], Text),
        ("repeat", 2) => (Repeat, vec![Text, Int4], Text),
        ("reverse", 1) => (Reverse, vec![Text], Text),
        ("initcap", 1) => (Initcap, vec![Text], Text),
        ("lpad" | "rpad", 2 | 3) => {
            let mut types = vec![Text, Int4];
            if n == 3 { types.push(Text); }
            (if name == "lpad" { Lpad } else { Rpad }, types, Text)
        }
        ("split_part", 3) => (Split, vec![Text, Text, Int4], Text),
        ("md5", 1) => (Md5, vec![Text], Text),
        ("round" | "trunc", 2) => (if name == "round" { Round } else { Trunc }, vec![Numeric, Int4], Numeric),
        ("round" | "trunc" | "ceil" | "ceiling" | "floor" | "sqrt" | "sign", 1) => {
            if name == "trunc" && first == Unknown {
                return Err(SqlError::at(codes::AMBIGUOUS_FUNCTION, String::from("function trunc(unknown) is not unique"), at));
            }
            let ty = if first == Numeric { Numeric } else { Float8 };
            let func = match name {
                "round" => Round,
                "trunc" => Trunc,
                "floor" => Floor,
                "sqrt" => Sqrt,
                "sign" => Sign,
                _ => Ceil,
            };
            (func, vec![ty], ty)
        }
        ("mod", 2) => {
            let ty = match (first, second) {
                (Unknown, Unknown) => return Err(SqlError::at(codes::AMBIGUOUS_FUNCTION,
                    String::from("function mod(unknown, unknown) is not unique"), at)),
                (Numeric, _) | (_, Numeric) => Numeric,
                (Int8, _) | (_, Int8) => Int8,
                _ => Int4,
            };
            (Mod, vec![ty, ty], ty)
        }
        ("div", 2) => (Div, vec![Numeric, Numeric], Numeric),
        ("power", 2) => {
            let ty = if (first == Numeric || second == Numeric) && first != Float8 && second != Float8 {
                Numeric
            } else { Float8 };
            (Power, vec![ty, ty], ty)
        }
        _ => return Err(not_exist_function(label, &args, at)),
    };
    for (a, &ty) in args.iter().zip(params.iter()) {
        if a.ty != Unknown && a.ty != ty && !implicit_cast(a.ty, ty) {
            return Err(not_exist_function(label, &args, at));
        }
    }
    let mut coerced = Vec::new();
    for (i, a) in args.into_iter().enumerate() {
        coerced.push(match params.get(i) {
            Some(&ty) => binder.coerce_implicit(a, ty)?,
            None => a,
        });
    }
    Ok(Bound::new(Kind::Func(Func::Builtin(func), coerced), result, at))
}

fn too_long() -> SqlError {
    SqlError::new("54000", String::from("requested length too large"))
}

/// PostgreSQL text values must fit in a varlena with a four-byte header.
fn check_size(size: Option<usize>) -> Result<(), SqlError> {
    if size.map_or(true, |n| n > 1_073_741_819) { return Err(too_long()); }
    Ok(())
}

fn append(out: &mut String, s: &str) -> Result<(), SqlError> {
    check_size(out.len().checked_add(s.len()))?;
    out.push_str(s);
    Ok(())
}

fn concat(values: &[Value], with_separator: bool, settings: &Settings) -> Result<Value, SqlError> {
    let mut iter = values.iter();
    let sep = if with_separator {
        match iter.next() {
            Some(Value::Text(s)) => s.as_str(),
            _ => return Ok(Value::Null),
        }
    } else { "" };
    let mut out = String::new();
    let mut first = true;
    for v in iter {
        if let Some(s) = settings.format(v) {
            if !first { append(&mut out, sep)?; }
            append(&mut out, &s)?;
            first = false;
        }
    }
    Ok(Value::Text(out))
}

/// SQL positions start at 1. Starting before the string consumes part of
/// the requested length. Widen both operands before adding them.
fn substring(s: &str, start: i32, length: Option<i32>) -> Result<String, SqlError> {
    let from = i64::from(start) - 1;
    let skip = from.max(0);
    let take = match length {
        None => usize::MAX,
        Some(n) if n < 0 => return Err(SqlError::new("22011", String::from("negative substring length not allowed"))),
        Some(n) => (from + i64::from(n) - skip).max(0) as usize,
    };
    Ok(s.chars().skip(skip as usize).take(take).collect())
}

fn split(s: &str, sep: &str, field: i32) -> Result<String, SqlError> {
    if field == 0 {
        return Err(SqlError::new(codes::INVALID_PARAMETER_VALUE, String::from("field position must not be zero")));
    }
    if sep.is_empty() { return Ok(String::from(if field == 1 || field == -1 { s } else { "" })); }
    let index = if field > 0 {
        (field - 1) as usize
    } else {
        // Count left-to-right even when the delimiter can overlap itself.
        match s.split(sep).count().checked_sub(field.unsigned_abs() as usize) {
            Some(i) => i,
            None => return Ok(String::new()),
        }
    };
    Ok(String::from(s.split(sep).nth(index).unwrap_or("")))
}

fn pad(s: &str, length: i32, fill: &str, left: bool) -> Result<String, SqlError> {
    let n = length.max(0) as usize;
    let text: String = s.chars().take(n).collect();
    if fill.is_empty() { return Ok(text); }
    let count = n.saturating_sub(text.chars().count());
    let width = fill.chars().count();
    let cycles = count / width;
    let extra: String = fill.chars().take(count % width).collect();
    check_size(fill.len().checked_mul(cycles).and_then(|v| v.checked_add(extra.len())).and_then(|v| v.checked_add(text.len())))?;
    let padding = fill.repeat(cycles);
    Ok(if left { format!("{}{}{}", padding, extra, text) } else { format!("{}{}{}", text, padding, extra) })
}

fn initcap(s: &str) -> String {
    let mut start = true;
    s.chars().map(|c| {
        let out = if start { c.to_ascii_uppercase() } else { c.to_ascii_lowercase() };
        start = !c.is_ascii_alphanumeric();
        out
    }).collect()
}

pub(super) fn apply(func: Builtin, args: &[Value], settings: &Settings) -> Result<Value, SqlError> {
    use Builtin::*;
    if matches!(func, Concat | ConcatWs) { return concat(args, func == ConcatWs, settings); }
    if args.iter().any(Value::is_null) { return Ok(Value::Null); }
    let s = match args.first() {
        Some(Value::Text(text)) => text.as_str(),
        _ => return math(func, args),
    };
    let text = |i: usize, default: &'static str| match args.get(i) {
        Some(Value::Text(t)) => t.as_str(),
        _ => default,
    };
    let int = |i: usize| match args.get(i) { Some(Value::Int4(n)) => Some(*n), _ => None };
    let n = int(1).unwrap_or(0);
    let value = match func {
        Substring => substring(s, n, int(2))?,
        Position => {
            let index = s.find(text(1, "")).and_then(|i| s.get(..i)).map_or(0, |p| p.chars().count().saturating_add(1));
            return Ok(Value::Int4(i32::try_from(index).unwrap_or(i32::MAX)));
        }
        Trim | Ltrim | Rtrim => {
            let set = text(1, " ");
            let t = if func != Rtrim { s.trim_start_matches(|c: char| set.contains(c)) } else { s };
            String::from(if func != Ltrim { t.trim_end_matches(|c: char| set.contains(c)) } else { t })
        }
        Replace => {
            let old = text(1, "");
            let new = text(2, "");
            if old.is_empty() { return Ok(Value::Text(String::from(s))); }
            if new.len() > old.len() {
                check_size((new.len() - old.len()).checked_mul(s.matches(old).count()).and_then(|v| v.checked_add(s.len())))?;
            }
            s.replace(old, new)
        }
        Left | Right => {
            let len = s.chars().count();
            let count = if n < 0 {
                len.saturating_sub(n.unsigned_abs() as usize)
            } else { (n as usize).min(len) };
            if func == Left { s.chars().take(count).collect() }
            else if n == i32::MIN { String::from(s) }
            else { s.chars().skip(len - count).collect() }
        }
        Repeat => {
            let count = n.max(0) as usize;
            check_size(s.len().checked_mul(count))?;
            if s.is_empty() { String::new() } else { s.repeat(count) }
        }
        Reverse => s.chars().rev().collect(),
        Initcap => initcap(s),
        Lpad | Rpad => pad(s, n, text(2, " "), func == Lpad)?,
        Split => split(s, text(1, ""), int(2).unwrap_or(0))?,
        Md5 => builtins::hash::md5(s.as_bytes()),
        _ => return Err(SqlError::new(codes::INTERNAL_ERROR, String::from("invalid text function"))),
    };
    Ok(Value::Text(value))
}

fn math(func: Builtin, args: &[Value]) -> Result<Value, SqlError> {
    use Builtin::*;
    let bad = || SqlError::new(codes::INTERNAL_ERROR, String::from("invalid numeric function"));
    let first = args.first().ok_or_else(bad)?;
    let second = args.get(1);
    if func == Mod {
        return types::arithmetic(ArithmeticOp::Mod, first, second.ok_or_else(bad)?);
    }
    match first {
        Value::Float8(x) => {
            let result = match func {
                Round => types::round_half_even(*x),
                Trunc => x.trunc(),
                Floor => x.floor(),
                Ceil => x.ceil(),
                Sign => if *x > 0.0 { 1.0 } else if *x < 0.0 { -1.0 } else { 0.0 },
                Sqrt if *x < 0.0 => return Err(SqlError::new(codes::INVALID_ARGUMENT_FOR_POWER_FUNCTION,
                    String::from("cannot take square root of a negative number"))),
                Sqrt => x.sqrt(),
                Power => match second {
                    Some(Value::Float8(y)) => return eval::power(*x, *y),
                    _ => return Err(bad()),
                },
                _ => return Err(bad()),
            };
            Ok(Value::Float8(result))
        }
        Value::Number(x) => {
            let places = match second { Some(Value::Int4(p)) => *p, _ => 0 };
            let d = match func {
                Round => x.round(places)?,
                Trunc => x.trunc(places),
                Sign => x.sign(),
                Floor => x.floor()?,
                Ceil => x.ceil()?,
                Sqrt => x.sqrt()?,
                Div | Power => match second {
                    Some(Value::Number(y)) if func == Div => x.div_trunc(y)?,
                    Some(Value::Number(y)) => x.power(y)?,
                    _ => return Err(bad()),
                },
                _ => return Err(bad()),
            };
            Ok(Value::Number(d))
        }
        _ => Err(bad()),
    }
}
