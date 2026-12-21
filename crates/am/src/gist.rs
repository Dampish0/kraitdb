//! GiST range_ops and multirange_ops as a length-bucketed lower bound.
//!
//! A row's range (a multirange's bounding range) is stored as
//! `[class int2, lower]`, lower NULL for minus infinity (NULLs first).
//! Class 0 holds empty values. For integer, date and timestamp subtypes a
//! finite range of width w (upper minus lower in subtype units) gets class
//! `2 + L` where `w < 2^L` (the step of class c is `2^(c-2)`); for numeric
//! it gets the class whose step `10^(c-18)` is the smallest power of ten
//! above w, covering widths below 1e-16 up to 1e48. So a row's lower
//! bound lies within one step below its upper. Any other non-empty range
//! (unbounded or infinite bounds, wider widths) gets class 1. A query
//! becomes at most one lower-bound window per class: overlap with
//! `[a, b]` only needs lower in `[a - step, b]` within a class, which
//! keeps exclusion checks and overlap scans logarithmic instead of linear
//! except for class 1, which is scanned whole.
use super::*;

/// Highest class: L = 64.
pub const CLASSES: i16 = 66;

/// A range of physical keys within one class. `None` is unbounded;
/// `Some(Value::Null)` is minus infinity, so as `hi` it means "only
/// minus infinity" and as `lo` it admits every key.
#[derive(Clone, Debug, PartialEq)]
pub struct Window {
    pub class: i16,
    pub lo: Option<Value>,
    pub hi: Option<Value>,
}

#[derive(Clone, Debug)]
struct Shape {
    empty: bool,
    lower: Option<Value>,
    upper: Option<Value>,
}

fn wrong() -> SqlError { SqlError::new("42804", "GiST key is not a range".to_string()) }

fn shape(v: &Value) -> Res<Shape> {
    let Value::Range(ty, _) = v else { return Err(wrong()); };
    let call = |op| types::spans::call(*ty, op, std::slice::from_ref(v));
    let empty = matches!(call("isempty")?, Value::Bool(true));
    let bound = |op| -> Res<Option<Value>> {
        let b = call(op)?;
        Ok(if b.is_null() { None } else { Some(b) })
    };
    Ok(Shape { empty, lower: if empty { None } else { bound("lower")? }, upper: if empty { None } else { bound("upper")? } })
}

fn ordinal(v: &Value) -> Option<i64> {
    match v {
        Value::Int4(n) => Some(i64::from(*n)),
        Value::Int8(n) => Some(*n),
        Value::Temporal(_) => {
            let b = types::send(v).ok()?;
            match b.as_slice() {
                [a, b, c, d] => Some(i64::from(i32::from_be_bytes([*a, *b, *c, *d]))),
                [a, b, c, d, e, f, g, h] => Some(i64::from_be_bytes([*a, *b, *c, *d, *e, *f, *g, *h])),
                _ => None,
            }
        }
        _ => None,
    }
}

fn from_ordinal(subtype: Type, n: i128) -> Option<Value> {
    match subtype {
        Type::Int4 => i32::try_from(n).ok().map(Value::Int4),
        Type::Int8 => i64::try_from(n).ok().map(Value::Int8),
        Type::Date => types::receive(subtype, &i32::try_from(n).ok()?.to_be_bytes()).ok(),
        Type::Timestamp | Type::Timestamptz => types::receive(subtype, &i64::try_from(n).ok()?.to_be_bytes()).ok(),
        _ => None,
    }
}

/// Class 2's numeric step is 10^NUMERIC_LOW.
const NUMERIC_LOW: i32 = -16;

/// Step of numeric class `class`: 10^(class - 2 + NUMERIC_LOW).
fn numeric_step(class: i16) -> Option<types::Numeric> {
    let e = i32::from(class).checked_sub(2)?.checked_add(NUMERIC_LOW)?;
    types::Numeric::parse(&format!("1e{}", e)).ok()
}

fn numeric_class(a: &types::Numeric, b: &types::Numeric) -> i16 {
    let Ok(w) = b.sub(a) else { return 1; };
    if !w.is_finite() || w.is_nan() { return 1; }
    for class in 2..=CLASSES {
        match numeric_step(class) {
            Some(step) if w < step => return class,
            Some(_) => {}
            None => return 1,
        }
    }
    1
}

fn class_of(s: &Shape) -> i16 {
    if s.empty { return 0; }
    let (Some(lo), Some(hi)) = (&s.lower, &s.upper) else { return 1; };
    if let (Value::Number(a), Value::Number(b)) = (lo, hi) { return numeric_class(a, b); }
    let (Some(a), Some(b)) = (ordinal(lo), ordinal(hi)) else { return 1; };
    let w = i128::from(b) - i128::from(a);
    match u64::try_from(w) {
        Ok(w) if w < (1u64 << 63) => 2 + (64 - w.leading_zeros()) as i16,
        _ => 1,
    }
}

/// Class and lower bound of a non-NULL range or multirange.
pub fn key(v: &Value) -> Res<(i16, Value)> {
    let s = shape(v)?;
    Ok((class_of(&s), s.lower.clone().unwrap_or(Value::Null)))
}

/// Subtype of a range or multirange column.
pub fn subtype(ty: Type) -> Option<Type> { ty.family().map(|f| f.2) }

pub fn range_type(ty: Type) -> bool { ty.family().is_some() }

pub fn spec(prefix: &[Type], range: Option<Type>) -> Vec<btree::Column> {
    let mut cols: Vec<_> = prefix.iter().map(|t| btree::Column::new(*t, false)).collect();
    if let Some(sub) = range.and_then(subtype) {
        cols.push(btree::Column::new(Type::Int2, false));
        cols.push(btree::Column { ty: sub, desc: false, nulls_first: true });
    }
    cols
}

/// Lower bound minus the class step, or unbounded.
fn below(subtype: Type, v: &Option<Value>, class: i16) -> Option<Value> {
    if class < 2 { return None; }
    if let Some(Value::Number(n)) = v {
        let lo = n.sub(&numeric_step(class)?).ok()?;
        return if lo.is_finite() { Some(Value::Number(lo)) } else { None };
    }
    let n = ordinal(v.as_ref()?)?;
    let shift = u32::try_from(class - 2).ok()?;
    let step = 1i128.checked_shl(shift)?;
    from_ordinal(subtype, i128::from(n) - step)
}

fn minus_infinity(v: &Option<Value>) -> Option<Value> { Some(v.clone().unwrap_or(Value::Null)) }

/// Windows for `column OP q`, or None if the operator is not served.
/// `column` is the indexed range or multirange type; `q` is a range,
/// multirange or (for `@>`) an element. Empty vector: nothing matches.
pub fn windows(op: &str, column: Type, q: &Value) -> Res<Option<Vec<Window>>> {
    let Some(sub) = subtype(column) else { return Ok(None); };
    if q.is_null() { return Ok(Some(Vec::new())); }
    let element = !matches!(q, Value::Range(..));
    let s = if element {
        if op != "@>" { return Ok(None); }
        Shape { empty: false, lower: Some(q.clone()), upper: Some(q.clone()) }
    } else { shape(q)? };
    let mut out = Vec::new();
    let all = |out: &mut Vec<Window>, lo: &dyn Fn(i16) -> Option<Option<Value>>, hi: Option<Value>| {
        for class in 1..=CLASSES {
            if let Some(lo) = lo(class) { out.push(Window { class, lo, hi: hi.clone() }); }
        }
    };
    let ql = s.lower.clone();
    let qu = s.upper.clone();
    match op {
        "&&" | "@>" if element || op == "&&" => {
            if s.empty { return Ok(Some(out)); }
            all(&mut out, &|c| Some(below(sub, &ql, c)), qu.clone());
        }
        "@>" => {
            if s.empty {
                for class in 0..=CLASSES { out.push(Window { class, lo: None, hi: None }); }
                return Ok(Some(out));
            }
            // The row's upper must reach qu; an unbounded qu needs class 1.
            all(&mut out, &|c| if qu.is_none() && c > 1 { None } else { Some(below(sub, &qu, c)) }, minus_infinity(&ql));
        }
        "<@" => {
            out.push(Window { class: 0, lo: None, hi: None });
            if s.empty { return Ok(Some(out)); }
            all(&mut out, &|_| Some(ql.clone()), qu.clone());
        }
        "=" => {
            let class = class_of(&s);
            let at = minus_infinity(&ql);
            out.push(Window { class, lo: if class == 0 { None } else { at.clone() }, hi: if class == 0 { None } else { at } });
        }
        "<<" => {
            if s.empty { return Ok(Some(out)); }
            all(&mut out, &|_| Some(None), minus_infinity(&ql));
        }
        ">>" => {
            if s.empty || qu.is_none() { return Ok(Some(out)); }
            all(&mut out, &|_| Some(qu.clone()), None);
        }
        "&<" => {
            if s.empty { return Ok(Some(out)); }
            all(&mut out, &|_| Some(None), qu.clone());
        }
        "&>" => {
            if s.empty { return Ok(Some(out)); }
            all(&mut out, &|_| Some(ql.clone()), None);
        }
        "-|-" => {
            if s.empty { return Ok(Some(out)); }
            if ql.is_some() { all(&mut out, &|c| Some(below(sub, &ql, c)), ql.clone()); }
            if qu.is_some() { all(&mut out, &|_| Some(qu.clone()), qu.clone()); }
        }
        _ => return Ok(None),
    }
    Ok(Some(out))
}

/// Physical key: scalar prefix values, then class and lower bound.
pub fn physical(prefix: &[Value], range: Option<&Value>) -> Res<Option<Vec<Value>>> {
    let mut key = prefix.to_vec();
    if let Some(r) = range {
        if r.is_null() { return Ok(None); }
        let (class, lower) = key_of(r)?;
        key.push(Value::Int2(class));
        key.push(lower);
    }
    Ok(Some(key))
}

fn key_of(v: &Value) -> Res<(i16, Value)> { key(v) }

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(ty: Type, s: &str) -> Value { types::spans::parse(ty, s, types::Clock::new(types::Zone::UTC, 0).unwrap()).unwrap() }

    fn r(s: &str) -> Value { parse(Type::Int4Range, s) }

    fn admits(w: &[Window], v: &Value) -> bool {
        let (class, lower) = key(v).unwrap();
        let cmp = |a: &Value, b: &Value| types::compare(a, b).unwrap().unwrap();
        w.iter().any(|x| x.class == class &&
            x.lo.as_ref().map_or(true, |lo| lo.is_null() || !lower.is_null() && cmp(&lower, lo) != std::cmp::Ordering::Less) &&
            x.hi.as_ref().map_or(true, |hi| if lower.is_null() { true } else { !hi.is_null() && cmp(&lower, hi) != std::cmp::Ordering::Greater }))
    }

    #[test]
    fn classes() {
        assert!(key(&r("empty")).unwrap().0 == 0);
        assert!(key(&r("(,5)")).unwrap() == (1, Value::Null));
        assert!(key(&r("[1,2)")).unwrap() == (3, Value::Int4(1)));
        assert!(key(&r("[1,5)")).unwrap().0 == 5);
    }

    /// Every row that satisfies `row OP query` lies in a window.
    fn supersets(ty: Type, rows: &[&str], queries: &[&str]) {
        let ops = ["&&", "@>", "<@", "=", "<<", ">>", "&<", "&>", "-|-"];
        for q in queries {
            for op in ops {
                let qv = parse(ty, q);
                let w = windows(op, ty, &qv).unwrap().unwrap();
                for row in rows {
                    let rv = parse(ty, row);
                    let truth = types::spans::call(ty, op, &[rv.clone(), qv.clone()]);
                    let truth = match op { "=" => Ok(Value::Bool(rv == qv)), "<@" => types::spans::call(ty, "@>", &[qv.clone(), rv.clone()]),
                        ">>" => types::spans::call(ty, "<<", &[qv.clone(), rv.clone()]), _ => truth };
                    if truth.unwrap() == Value::Bool(true) { assert!(admits(&w, &rv)); }
                }
            }
        }
    }

    #[test]
    fn windows_are_supersets() {
        let rows = ["empty", "[1,2)", "[1,100)", "[50,60)", "(,3)", "[7,)", "(,)", "[3,4)", "[10,20)", "[-5,0)"];
        let queries = ["empty", "[3,8)", "[0,1)", "(,2)", "[55,)", "[1,100)", "[2,3)", "[60,70)"];
        supersets(Type::Int4Range, &rows, &queries);
        // int8 bounds near overflow.
        let big = ["[-9223372036854775808,-9223372036854775800)", "[9223372036854775800,9223372036854775806)",
            "[-9223372036854775808,9223372036854775806)", "[0,9223372036854775806)", "[-9223372036854775000,0)", "empty", "(,)"];
        supersets(Type::Int8Range, &big, &big);
        // numeric: fractional, huge, tiny and unbounded widths.
        let nums = ["[0.5,0.75)", "[1.25,1.250000000000000001]", "[-1e30,1e30)", "[3,4)", "(,2.5)", "[2.5,)", "empty",
            "[100.001,100.002)", "[-0.3,0.3]", "[1e50,1e51)", "[1,1]"];
        supersets(Type::NumRange, &nums, &nums);
        // timestamps with infinite bounds.
        let ts = ["[2020-01-01,2020-01-02)", "[-infinity,2020-01-01)", "[2020-06-01,infinity)", "[-infinity,infinity]",
            "(,2019-01-01)", "[2019-12-31 23:59:59,2020-01-01 00:00:01)", "empty"];
        supersets(Type::TsRange, &ts, &ts);
        let dates = ["[2020-01-01,2020-01-05)", "[-infinity,2020-01-03)", "[2020-01-04,infinity)", "empty", "(,)"];
        supersets(Type::DateRange, &dates, &dates);
        assert!(key(&parse(Type::NumRange, "[0.5,0.75)")).unwrap().0 == 2 + 16);
        assert!(key(&parse(Type::NumRange, "[3,4)")).unwrap().0 == 2 + 17);
        assert!(key(&parse(Type::NumRange, "[2.5,)")).unwrap().0 == 1);
        let w = windows("@>", Type::Int4Range, &Value::Int4(5)).unwrap().unwrap();
        assert!(admits(&w, &r("[1,100)")) && admits(&w, &r("(,)")) && admits(&w, &r("[5,6)")));
    }
}
