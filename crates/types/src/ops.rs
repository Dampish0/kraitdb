//! Casts, comparisons and arithmetic, with PostgreSQL's results and errors.

use std::cmp::Ordering;

use crate::text::parse_text;
use crate::{codes, Numeric, SqlError, Type, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArithmeticOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
}

impl ArithmeticOp {
    pub fn symbol(self) -> &'static str {
        match self {
            ArithmeticOp::Add => "+",
            ArithmeticOp::Sub => "-",
            ArithmeticOp::Mul => "*",
            ArithmeticOp::Div => "/",
            ArithmeticOp::Mod => "%",
        }
    }
}

fn int4_out_of_range() -> SqlError {
    SqlError::new(codes::NUMERIC_VALUE_OUT_OF_RANGE, String::from("integer out of range"))
}

fn int8_out_of_range() -> SqlError {
    SqlError::new(codes::NUMERIC_VALUE_OUT_OF_RANGE, String::from("bigint out of range"))
}

fn division_by_zero() -> SqlError {
    SqlError::new(codes::DIVISION_BY_ZERO, String::from("division by zero"))
}

fn mismatch(op: &str, a: &Value, b: &Value) -> SqlError {
    SqlError::new(
        codes::UNDEFINED_FUNCTION,
        format!("operator does not exist: {} {} {}", type_of(a).name(), op, type_of(b).name()),
    )
}

/// The type of a non-null value, as seen by error messages.
pub fn type_of(value: &Value) -> Type {
    match value {
        Value::Bpchar(_) => Type::Bpchar,
        Value::Citext(_) => Type::Citext,
        Value::Null | Value::Text(_) | Value::SearchRecord(_) => Type::Text,
        Value::Bool(_) => Type::Bool,
        Value::Int4(_) => Type::Int4,
        Value::Int8(_) => Type::Int8,
        Value::Float8(_) => Type::Float8,
        Value::Number(_) => Type::Numeric,
        Value::Json(_) => Type::Json,
        Value::Jsonb(_) => Type::Jsonb,
        Value::TsVector(_) => Type::TsVector,
        Value::TsQuery(_) => Type::TsQuery,
        Value::Enum(3734, ..) => Type::Regconfig,
        Value::Enum(3769, ..) => Type::Regdictionary,
        Value::JsonPath(_) => Type::JsonPath,
        Value::Enum(id,..) | Value::Record(id,..) => Type::Named(*id),
        Value::Array(t,_) => t.array(),
        Value::Range(t,_) => *t,
        Value::Int2(_) => Type::Int2,
        Value::Float4(_) => Type::Float4,
        Value::Bytea(_) => Type::Bytea,
        Value::Uuid(_) => Type::Uuid,
        Value::Inet(_) => Type::Inet,
        Value::Cidr(_) => Type::Cidr,
        Value::Macaddr(_) => Type::Macaddr,
        Value::Macaddr8(_) => Type::Macaddr8,
        Value::Bit(_) => Type::Bit,
        Value::Varbit(_) => Type::Varbit,
        Value::Hstore(_) => Type::Hstore,
        Value::Ltree(_) => Type::Ltree,
        Value::Lquery(_) => Type::Lquery,
        Value::Ltxtquery(_) => Type::Ltxtquery,
        Value::Money(_) => Type::Money,
        Value::Xml(_) => Type::Xml,
        Value::Geo(g) => Type::of_geo(g.kind()),
        Value::Xid(_) => Type::Xid,
        Value::Tid(..) => Type::Tid,

        Value::Timetz(..) => Type::Timetz,
        Value::Temporal(t) => match t.kind() {
            crate::TimeKind::Date => Type::Date,
            crate::TimeKind::Time => Type::Time,
            crate::TimeKind::Timestamp => Type::Timestamp,
            crate::TimeKind::Timestamptz => Type::Timestamptz,
            crate::TimeKind::Interval => Type::Interval,
        },
    }
}

/// Integer arithmetic on `i64`s. The caller narrows the result for `integer`.
fn integer_op(op: ArithmeticOp, a: i64, b: i64) -> Result<Option<i64>, SqlError> {
    Ok(match op {
        ArithmeticOp::Add => a.checked_add(b),
        ArithmeticOp::Sub => a.checked_sub(b),
        ArithmeticOp::Mul => a.checked_mul(b),
        ArithmeticOp::Div => {
            if b == 0 {
                return Err(division_by_zero());
            }
            a.checked_div(b)
        }
        ArithmeticOp::Mod => {
            if b == 0 {
                return Err(division_by_zero());
            }
            // PostgreSQL gives 0 for MIN % -1, which overflows in two's complement.
            if b == -1 { Some(0) } else { a.checked_rem(b) }
        }
    })
}

fn float_op(op: ArithmeticOp, a: f64, b: f64) -> Result<f64, SqlError> {
    let result = match op {
        ArithmeticOp::Add => a + b,
        ArithmeticOp::Sub => a - b,
        ArithmeticOp::Mul => a * b,
        ArithmeticOp::Div => {
            // As in PostgreSQL, NaN divided by zero is NaN rather than an error.
            if b == 0.0 && !a.is_nan() {
                return Err(division_by_zero());
            }
            a / b
        }
        ArithmeticOp::Mod => {
            return Err(SqlError::new(
                codes::UNDEFINED_FUNCTION,
                String::from("operator does not exist: double precision % double precision"),
            ));
        }
    };
    if result.is_infinite() && a.is_finite() && b.is_finite() {
        return Err(SqlError::new(codes::NUMERIC_VALUE_OUT_OF_RANGE, String::from("value out of range: overflow")));
    }
    let underflow = match op {
        ArithmeticOp::Mul => result == 0.0 && a != 0.0 && b != 0.0,
        ArithmeticOp::Div => result == 0.0 && a != 0.0 && b.is_finite(),
        _ => false,
    };
    if underflow {
        return Err(SqlError::new(codes::NUMERIC_VALUE_OUT_OF_RANGE, String::from("value out of range: underflow")));
    }
    Ok(result)
}

/// Applies an arithmetic operator to two values of the same numeric type. `NULL` gives `NULL`.
pub fn arithmetic(op: ArithmeticOp, a: &Value, b: &Value) -> Result<Value, SqlError> {
    match (a, b) {
        (Value::Null, _) | (_, Value::Null) => Ok(Value::Null),
        (Value::Money(_), _) | (_, Value::Money(_)) => crate::money::arithmetic(op, a, b),
        (Value::Int2(x),Value::Int2(y)) => builtins::numbers::int2(op.symbol(),*x,*y).map(Value::Int2),
        (Value::Float4(x),Value::Float4(y)) => builtins::numbers::real(op.symbol(),*x,*y).map(Value::Float4),
        (Value::Int4(x), Value::Int4(y)) => {
            let result = integer_op(op, *x as i64, *y as i64)?;
            match result {
                Some(n) if n >= i32::MIN as i64 && n <= i32::MAX as i64 => Ok(Value::Int4(n as i32)),
                _ => Err(int4_out_of_range()),
            }
        }
        (Value::Int8(x), Value::Int8(y)) => match integer_op(op, *x, *y)? {
            Some(n) => Ok(Value::Int8(n)),
            None => Err(int8_out_of_range()),
        },
        (Value::Number(x), Value::Number(y)) => match op {
            ArithmeticOp::Add => x.add(y).map(Value::Number),
            ArithmeticOp::Sub => x.sub(y).map(Value::Number),
            ArithmeticOp::Mul => x.mul(y).map(Value::Number),
            ArithmeticOp::Div => x.div(y).map(Value::Number),
            ArithmeticOp::Mod => x.modulo(y).map(Value::Number),
        },
        (Value::Float8(x), Value::Float8(y)) => float_op(op, *x, *y).map(Value::Float8),
        _ => Err(mismatch(op.symbol(), a, b)),
    }
}

/// Unary minus.
pub fn negate(value: &Value) -> Result<Value, SqlError> {
    match value {
        Value::Null => Ok(Value::Null),
        Value::Int2(n) => builtins::numbers::int2("neg",*n,0).map(Value::Int2),
        Value::Float4(f) => Ok(Value::Float4(-*f)),
        Value::Int4(n) => n.checked_neg().map(Value::Int4).ok_or_else(int4_out_of_range),
        Value::Int8(n) => n.checked_neg().map(Value::Int8).ok_or_else(int8_out_of_range),
        Value::Number(d) => Ok(Value::Number(d.neg())),
        Value::Temporal(t) => t.negate().map(Value::Temporal),
        Value::Float8(f) => Ok(Value::Float8(-*f)),
        _ => Err(SqlError::new(
            codes::UNDEFINED_FUNCTION,
            format!("operator does not exist: - {}", type_of(value).name()),
        )),
    }
}

/// PostgreSQL's order for `double precision`: NaN equals NaN and is above every other value.
fn compare_floats(a: f64, b: f64) -> Ordering {
    match (a.is_nan(), b.is_nan()) {
        (true, true) => Ordering::Equal,
        (true, false) => Ordering::Greater,
        (false, true) => Ordering::Less,
        (false, false) => a.partial_cmp(&b).unwrap_or(Ordering::Equal),
    }
}

fn as_f64(value: &Value) -> Option<f64> {
    match value {
        Value::Float4(n) => Some(*n as f64),
        Value::Int2(n) => Some(*n as f64),
        Value::Int4(n) => Some(*n as f64),
        Value::Int8(n) => Some(*n as f64),
        Value::Number(d) => d.to_f64().ok(),
        Value::Float8(f) => Some(*f),
        _ => None,
    }
}

fn as_decimal(value: &Value) -> Option<Numeric> {
    match value {
        Value::Int2(n) => Some(Numeric::from_i64(*n as i64)),
        Value::Int4(n) => Some(Numeric::from_i64(*n as i64)),
        Value::Int8(n) => Some(Numeric::from_i64(*n)),
        Value::Number(d) => Some(d.clone()),
        _ => None,
    }
}

fn as_i64(value: &Value) -> Option<i64> {
    match value {
        Value::Int2(n) => Some(*n as i64),
        Value::Int4(n) => Some(*n as i64),
        Value::Int8(n) => Some(*n),
        _ => None,
    }
}

/// PostgreSQL breaks ties in UTC time by seconds west of Greenwich.
pub fn timetz_key(t: &crate::Temporal, zone: &crate::Zone) -> (i128, i32) {
    let us = i64::from_be_bytes(t.send().try_into().unwrap_or([0;8]));
    (us as i128 - zone.seconds() as i128 * 1000000, -zone.seconds())
}

/// Compares two values. `Ok(None)` if either is `NULL`.
///
/// Text compares by bytes, which is PostgreSQL's order under the "C" collation.
pub fn compare(a: &Value, b: &Value) -> Result<Option<Ordering>, SqlError> {
    let ordering = match (a, b) {
        (Value::Null, _) | (_, Value::Null) => return Ok(None),
        (Value::Timetz(x,z),Value::Timetz(y,w)) => timetz_key(x,z).cmp(&timetz_key(y,w)),
        (Value::Temporal(x), Value::Temporal(y)) => x.cmp(y),
        (Value::Jsonb(x), Value::Jsonb(y)) => x.cmp(y),
        (Value::TsVector(x), Value::TsVector(y)) => x.compare(y),
        (Value::TsQuery(x), Value::TsQuery(y)) => x.compare(y),
        (Value::Enum(a,x,_),Value::Enum(b,y,_)) if a == b => x.cmp(y),
        // An anonymous row compares with a row of any type.
        (Value::Record(a,x,_),Value::Record(b,y,_)) if a == b || *a == 2249 || *b == 2249 => {
            for ((_,l),(_,r)) in x.iter().zip(y) {
                let ord = compare(l,r)?.unwrap_or_else(|| l.is_null().cmp(&r.is_null()));
                if ord != Ordering::Equal { return Ok(Some(ord)); }
            }
            x.len().cmp(&y.len())
        }
        (Value::Array(_,x),Value::Array(_,y)) => x.compare(y),
        (Value::SearchRecord(x),Value::SearchRecord(y)) => {
            for (a,b) in x.iter().zip(y) {
                let order = match (a.is_null(),b.is_null()) {
                    (true,true) => Ordering::Equal,
                    (true,false) => Ordering::Greater,
                    (false,true) => Ordering::Less,
                    (false,false) => compare(a,b)?.unwrap_or(Ordering::Equal),
                };
                if order != Ordering::Equal { return Ok(Some(order)); }
            }
            x.len().cmp(&y.len())
        }
        (Value::Range(t,x),Value::Range(_,y)) => match (x.as_ref(),y.as_ref()) {
            (crate::spans::Span::User(_,_,a),crate::spans::Span::User(_,_,b)) => a.cmp(b),
            _ => x.key(t.multi()).cmp(&y.key(t.multi())),
        },
        (Value::Uuid(x),Value::Uuid(y)) => x.compare(y),
        (Value::Bytea(x),Value::Bytea(y)) => builtins::bytea::compare(x,y),
        (Value::Inet(x) | Value::Cidr(x),Value::Inet(y) | Value::Cidr(y)) => x.cmp(y),
        (Value::Macaddr(x),Value::Macaddr(y)) => x.cmp(y),
        (Value::Macaddr8(x),Value::Macaddr8(y)) => x.cmp(y),
        (Value::Hstore(x),Value::Hstore(y)) => if x == y { Ordering::Equal } else { x.sort_key().cmp(&y.sort_key()) },
        (Value::Ltree(x),Value::Ltree(y)) => x.compare(y),
        (Value::Bit(x) | Value::Varbit(x),Value::Bit(y) | Value::Varbit(y)) => x.compare(y),
        (Value::Money(x),Value::Money(y)) => x.cmp(y),
        // SQL has no comparison of xml values; this only keeps sorting total.
        (Value::Xml(x),Value::Xml(y)) => x.cmp(y),
        (Value::Xid(x),Value::Xid(y)) => x.cmp(y),
        // `xid = integer` compares the integer's 32 bits, as PostgreSQL does.
        (Value::Xid(x),Value::Int4(y)) => x.cmp(&(*y as u32)),
        (Value::Int4(x),Value::Xid(y)) => (*x as u32).cmp(y),
        (Value::Tid(a,b),Value::Tid(c,d)) => (a,b).cmp(&(c,d)),
        (Value::Bool(x), Value::Bool(y)) => x.cmp(y),
        (Value::Bpchar(x), Value::Bpchar(y)) => x.trim_end_matches(' ').cmp(y.trim_end_matches(' ')),
        (Value::Text(x), Value::Text(y)) => x.as_bytes().cmp(y.as_bytes()),
        // The same folding as SQL's lower().
        (Value::Citext(x), Value::Citext(y)) =>
            x.bytes().map(|b| b.to_ascii_lowercase()).cmp(y.bytes().map(|b| b.to_ascii_lowercase())),
        (Value::Float8(_) | Value::Float4(_), _) | (_, Value::Float8(_) | Value::Float4(_)) => match (as_f64(a), as_f64(b)) {
            (Some(x), Some(y)) => compare_floats(x, y),
            _ => return Err(mismatch("=", a, b)),
        },
        (Value::Number(_), _) | (_, Value::Number(_)) => match (as_decimal(a), as_decimal(b)) {
            (Some(x), Some(y)) => x.cmp(&y),
            _ => return Err(mismatch("=", a, b)),
        },
        _ => match (as_i64(a), as_i64(b)) {
            (Some(x), Some(y)) => x.cmp(&y),
            _ => return Err(mismatch("=", a, b)),
        },
    };
    Ok(Some(ordering))
}

/// Rounds to the nearest integer, with ties to even, as C's `rint` does by default.
pub fn round_half_even(f: f64) -> f64 {
    let rounded = f.round();
    if (f - f.trunc()).abs() == 0.5 {
        2.0 * (f / 2.0).round()
    } else {
        rounded
    }
}

fn cannot_cast(from: Type, to: Type) -> SqlError {
    SqlError::new(codes::CANNOT_COERCE, format!("cannot cast type {} to {}", from.name(), to.name()))
}

/// Converts a value of type `from` to type `to`, as an explicit `CAST` does.
pub fn cast(value: &Value, from: Type, to: Type) -> Result<Value, SqlError> {
    cast_in(value, from, to, crate::Clock::new(crate::Zone::UTC, 0)?)
}

pub fn cast_in(value: &Value, from: Type, to: Type, clock: crate::Clock) -> Result<Value, SqlError> {
    if value.is_null() {
        return Ok(Value::Null);
    }
    // xml to a string type gives the text as stored, not as xml_out writes it.
    if let Value::Xml(s) = value {
        match to {
            Type::Text | Type::Varchar => return Ok(Value::Text(s.clone())),
            Type::Bpchar => return Ok(Value::Bpchar(s.clone())),
            Type::Citext => return Ok(Value::Citext(s.clone())),
            _ => {}
        }
    }
    if from != to {
        if let Value::Bpchar(s) = value {
            return crate::parse_in(to, s.trim_end_matches(' '), clock);
        }
        if to == Type::Bpchar {
            return Ok(Value::Bpchar(match value {
                Value::Bool(b) => String::from(if *b { "true" } else { "false" }),
                other => crate::format_in(other, clock.zone).unwrap_or_default(),
            }));
        }
    }
    if from == to || (from.is_text() && to.is_text()) {
        return Ok(match value {
            Value::Citext(s) if to != Type::Citext => Value::Text(s.clone()),
            Value::Text(s) if to == Type::Citext => Value::Citext(s.clone()),
            other => other.clone(),
        });
    }
    if let Value::Text(s) | Value::Citext(s) = value {
        return crate::parse_in(to, s, clock);
    }
    if to == Type::Citext {
        return Ok(Value::Citext(match value {
            Value::Bool(b) => String::from(if *b { "true" } else { "false" }),
            Value::Inet(x) | Value::Cidr(x) => x.text(),
            other => crate::format_in(other, clock.zone).unwrap_or_default(),
        }));
    }
    if to.is_text() {
        return Ok(Value::Text(match value {
            Value::Bool(b) => String::from(if *b { "true" } else { "false" }),
            Value::Inet(x) | Value::Cidr(x) => x.text(),
            other => crate::format_in(other, clock.zone).unwrap_or_default(),
        }));
    }
    match (value, to) {
        (Value::Array(t,a),Type::Array(oid)) => {
            let target = Type::scalar(oid).ok_or_else(|| cannot_cast(from,to))?;
            crate::arrays::map(a,target,|v| cast_in(v,*t,target,clock))
        }
        (Value::Money(c),Type::Numeric) => crate::money::to_numeric(*c).map(Value::Number),
        (Value::Number(n),Type::Money) => crate::money::from_numeric(n).map(Value::Money),
        (Value::Int4(n),Type::Money) => crate::money::from_integer(i64::from(*n)).map(Value::Money),
        (Value::Int8(n),Type::Money) => crate::money::from_integer(*n).map(Value::Money),
        (Value::Geo(g),_) if to.geo().is_some() => crate::geometry::cast(g,to.geo().ok_or_else(|| cannot_cast(from,to))?),
        (Value::Cidr(x),Type::Inet) => Ok(Value::Inet(*x)),
        (Value::Inet(x),Type::Cidr) => Ok(Value::Cidr(x.cidr())),
        (Value::Macaddr8(x),Type::Macaddr) => match x.send().as_slice() {
            [a,b,c,255,254,d,e,f] => net::MacAddr::recv(&[*a,*b,*c,*d,*e,*f]).map(Value::Macaddr),
            _ => Err(SqlError::new("22003","macaddr8 data out of range to convert to macaddr".to_string())),
        },
        (Value::Macaddr(x),Type::Macaddr8) => Ok(Value::Macaddr8(x.expand())),
        (Value::Hstore(h),Type::Json) => json::Json::parse(&h.json(false)).map(Value::Json),
        (Value::Hstore(h),Type::Jsonb) => json::Jsonb::parse(&h.json(false)).map(Value::Jsonb),
        (Value::Array(Type::Text,a),Type::Hstore) => crate::hstore_from_array(a).map(Value::Hstore),
        (Value::Bit(x),Type::Varbit) => Ok(Value::Varbit(x.clone())),
        (Value::Varbit(x),Type::Bit) => Ok(Value::Bit(x.clone())),
        (Value::Bit(x),Type::Int4) => x.to_i32().map(Value::Int4),
        (Value::Bit(x),Type::Int8) => x.to_i64().map(Value::Int8),
        (Value::Int4(n),Type::Bit) => crate::Bits::from_int(i64::from(*n),32).map(Value::Bit),
        (Value::Int8(n),Type::Bit) => crate::Bits::from_int(*n,64).map(Value::Bit),
        (Value::Range(t,v),_) if t.family().map(|f| f.1) == Some(to) => Ok(Value::Range(to,v.clone())),
        (Value::Range(_,v),_) if matches!(v.as_ref(),crate::spans::Span::User(f,false,_) if f.1 == to) => match v.as_ref() {
            crate::spans::Span::User(f,_,m) => Ok(Value::Range(to,Box::new(crate::spans::Span::User(*f,true,m.clone())))),
            _ => Err(cannot_cast(from,to)),
        },
        (_,Type::Int2) if from.is_numeric() => {
            let bad = || SqlError::new("22003","smallint out of range".to_string());
            let i = match value {
                Value::Number(n) => n.to_i64().map_err(|_| bad())?,
                Value::Float4(_) | Value::Float8(_) => {
                    let x = round_half_even(as_f64(value).ok_or_else(bad)?);
                    if !x.is_finite() { return Err(bad()); }
                    x as i64
                }
                _ => as_i64(value).ok_or_else(bad)?,
            };
            i16::try_from(i).map(Value::Int2).map_err(|_| bad())
        }
        (_,Type::Float4) if from.is_numeric() => {
            let f = match value {
                Value::Number(n) => n.to_f64()?,
                _ => as_f64(value).ok_or_else(|| cannot_cast(from,to))?,
            };
            builtins::numbers::narrow(f).map(Value::Float4)
        }
        (Value::Int2(n),_) if to.is_numeric() => cast_in(&Value::Int4(*n as i32),Type::Int4,to,clock),
        (Value::Float4(f),Type::Numeric) => Numeric::parse(&builtins::numbers::real_out(*f,0)).map(Value::Number),
        (Value::Float4(f),_) if to.is_numeric() => cast_in(&Value::Float8(*f as f64),Type::Float8,to,clock),
        (Value::Int4(n), Type::Int8) => Ok(Value::Int8(*n as i64)),
        (Value::Int4(n), Type::Numeric) => Ok(Value::Number(Numeric::from_i64(*n as i64))),
        (Value::Int8(n), Type::Numeric) => Ok(Value::Number(Numeric::from_i64(*n))),
        (Value::Float8(f), Type::Numeric) => Numeric::from_f64(*f).map(Value::Number),
        (Value::Number(d), Type::Int4) => d.to_i32().map(Value::Int4),
        (Value::Number(d), Type::Int8) => d.to_i64().map(Value::Int8),
        (Value::Number(d), Type::Float8) => d.to_f64().map(Value::Float8),
        (Value::Timetz(t,_), Type::Time) => Ok(Value::Temporal(*t)),
        (Value::Temporal(t), Type::Timetz) => Ok(t.cast(crate::TimeKind::Time,clock.zone)?
            .map(|v| Value::Timetz(v,t.timetz_zone(clock))).unwrap_or(Value::Null)),
        (Value::Temporal(t), _) => Ok(t.cast(to.temporal().ok_or_else(|| cannot_cast(from, to))?, clock.zone)?
            .map(Value::Temporal).unwrap_or(Value::Null)),
        // An OID names a configuration or dictionary whether or not one has it.
        (Value::Int2(_) | Value::Int4(_) | Value::Int8(_), Type::Regconfig | Type::Regdictionary) => {
            let oid = as_i64(value).and_then(|n| u32::try_from(n).ok()).ok_or_else(|| cannot_cast(from, to))?;
            Ok(crate::search::reg_value(to, oid))
        }
        (Value::Enum(_, oid, _), Type::Int4) => Ok(Value::Int4(*oid as i32)),
        (Value::Enum(_, oid, _), Type::Int8) => Ok(Value::Int8(i64::from(*oid))),
        (Value::Json(j), Type::Jsonb) => json::Jsonb::parse(j.as_str()).map(Value::Jsonb),
        (Value::Jsonb(j), Type::Json) => json::Json::parse(&j.to_string()).map(Value::Json),
        (Value::Jsonb(j), _) => match j.kind() {
            "null" => Ok(Value::Null),
            "boolean" if to == Type::Bool => parse_text(to, &j.to_string()),
            "number" if to.is_numeric() => cast(&parse_text(Type::Numeric, &j.to_string())?, Type::Numeric, to),
            k => Err(SqlError::new("22023", format!("cannot cast jsonb {} to type {}", k, to.name()))),
        },
        (Value::Int8(n), Type::Int4) => {
            if *n < i32::MIN as i64 || *n > i32::MAX as i64 {
                Err(int4_out_of_range())
            } else {
                Ok(Value::Int4(*n as i32))
            }
        }
        (Value::Int4(_), Type::Float8) | (Value::Int8(_), Type::Float8) => {
            Ok(Value::Float8(as_f64(value).unwrap_or(0.0)))
        }
        (Value::Float8(f), Type::Int4) => {
            let r = round_half_even(*f);
            if r.is_nan() || r < -2147483648.0 || r > 2147483647.0 {
                Err(int4_out_of_range())
            } else {
                Ok(Value::Int4(r as i32))
            }
        }
        (Value::Float8(f), Type::Int8) => {
            let r = round_half_even(*f);
            if r.is_nan() || r < -9223372036854775808.0 || r >= 9223372036854775808.0 {
                Err(int8_out_of_range())
            } else {
                Ok(Value::Int8(r as i64))
            }
        }
        (Value::Int4(n), Type::Bool) => Ok(Value::Bool(*n != 0)),
        (Value::Bool(b), Type::Int4) => Ok(Value::Int4(if *b { 1 } else { 0 })),
        _ => Err(cannot_cast(from, to)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn value_stays_small() {
        // A timetz carries its Zone inline; POSIX rules held by value must not grow every Value.
        let size = std::mem::size_of::<Value>();
        assert!(size <= 80, "size_of::<Value>() = {}", size);
    }

    #[test]
    fn checks_integer_overflow() {
        let max = Value::Int4(i32::MAX);
        let err = arithmetic(ArithmeticOp::Add, &max, &Value::Int4(1));
        assert!(matches!(err, Err(ref e) if e.message == "integer out of range"));
        let big = arithmetic(ArithmeticOp::Mul, &Value::Int8(i64::MAX), &Value::Int8(2));
        assert!(matches!(big, Err(ref e) if e.message == "bigint out of range"));
        assert!(arithmetic(ArithmeticOp::Mod, &Value::Int4(i32::MIN), &Value::Int4(-1)) == Ok(Value::Int4(0)));
        let div = arithmetic(ArithmeticOp::Div, &Value::Int4(i32::MIN), &Value::Int4(-1));
        assert!(matches!(div, Err(ref e) if e.code == codes::NUMERIC_VALUE_OUT_OF_RANGE));
        assert!(arithmetic(ArithmeticOp::Div, &Value::Int4(7), &Value::Int4(-2)) == Ok(Value::Int4(-3)));
        assert!(arithmetic(ArithmeticOp::Mod, &Value::Int4(-7), &Value::Int4(2)) == Ok(Value::Int4(-1)));
        assert!(negate(&Value::Int4(i32::MIN)).is_err());
    }

    #[test]
    fn checks_division_and_floats() {
        let zero = arithmetic(ArithmeticOp::Div, &Value::Int4(1), &Value::Int4(0));
        assert!(matches!(zero, Err(ref e) if e.code == codes::DIVISION_BY_ZERO));
        let fzero = arithmetic(ArithmeticOp::Div, &Value::Float8(1.0), &Value::Float8(0.0));
        assert!(matches!(fzero, Err(ref e) if e.code == codes::DIVISION_BY_ZERO));
        let over = arithmetic(ArithmeticOp::Mul, &Value::Float8(1e308), &Value::Float8(10.0));
        assert!(matches!(over, Err(ref e) if e.message == "value out of range: overflow"));
        assert!(arithmetic(ArithmeticOp::Add, &Value::Null, &Value::Int4(1)) == Ok(Value::Null));
    }

    #[test]
    fn compares_like_postgres() {
        assert!(compare(&Value::Float8(f64::NAN), &Value::Float8(1e300)) == Ok(Some(Ordering::Greater)));
        assert!(compare(&Value::Float8(f64::NAN), &Value::Float8(f64::NAN)) == Ok(Some(Ordering::Equal)));
        assert!(compare(&Value::Int4(3), &Value::Int8(3)) == Ok(Some(Ordering::Equal)));
        assert!(compare(&Value::Int8(2), &Value::Float8(2.5)) == Ok(Some(Ordering::Less)));
        assert!(compare(&Value::Text(String::from("B")), &Value::Text(String::from("a"))) == Ok(Some(Ordering::Less)));
        assert!(compare(&Value::Null, &Value::Int4(1)) == Ok(None));
        assert!(compare(&Value::Int4(1), &Value::Text(String::from("1"))).is_err());
    }

    #[test]
    fn casts_like_postgres() {
        assert!(cast(&Value::Float8(2.5), Type::Float8, Type::Int4) == Ok(Value::Int4(2)));
        assert!(cast(&Value::Float8(3.5), Type::Float8, Type::Int4) == Ok(Value::Int4(4)));
        assert!(cast(&Value::Float8(-2.5), Type::Float8, Type::Int8) == Ok(Value::Int8(-2)));
        assert!(cast(&Value::Float8(1e10), Type::Float8, Type::Int4).is_err());
        assert!(cast(&Value::Int8(1 << 40), Type::Int8, Type::Int4).is_err());
        assert!(cast(&Value::Bool(true), Type::Bool, Type::Text) == Ok(Value::Text(String::from("true"))));
        assert!(cast(&Value::Text(String::from(" 12 ")), Type::Unknown, Type::Int4) == Ok(Value::Int4(12)));
        assert!(cast(&Value::Int4(0), Type::Int4, Type::Bool) == Ok(Value::Bool(false)));
        assert!(cast(&Value::Int8(1), Type::Int8, Type::Bool).is_err());
        assert!(cast(&Value::Float8(1.5), Type::Float8, Type::Text) == Ok(Value::Text(String::from("1.5"))));
    }

    #[test]
    fn padded_strings() {
        let v = Value::Bpchar(String::from("x  "));
        assert!(compare(&v, &Value::Bpchar(String::from("x"))) == Ok(Some(Ordering::Equal)));
        assert!(cast(&v, Type::Bpchar, Type::Text) == Ok(Value::Text(String::from("x"))));
        assert!(crate::bpchar("xyz", 1, false).is_err());
    }
}
