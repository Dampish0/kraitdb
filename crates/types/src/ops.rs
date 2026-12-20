//! Casts, comparisons and arithmetic, with PostgreSQL's results and errors.

use std::cmp::Ordering;

use crate::text::{format_text, parse_text};
use crate::{codes, Decimal, SqlError, Type, Value};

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
fn type_of(value: &Value) -> Type {
    match value {
        Value::Bpchar(_) => Type::Bpchar,
        Value::Null | Value::Text(_) => Type::Text,
        Value::Bool(_) => Type::Bool,
        Value::Int4(_) => Type::Int4,
        Value::Int8(_) => Type::Int8,
        Value::Float8(_) => Type::Float8,
        Value::Numeric(_) => Type::Numeric,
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
        (Value::Numeric(x), Value::Numeric(y)) => match op {
            ArithmeticOp::Add => x.add(y).map(Value::Numeric),
            ArithmeticOp::Sub => x.sub(y).map(Value::Numeric),
            ArithmeticOp::Mul => x.mul(y).map(Value::Numeric),
            ArithmeticOp::Div => x.div(y).map(Value::Numeric),
            ArithmeticOp::Mod => x.modulo(y).map(Value::Numeric),
        },
        (Value::Float8(x), Value::Float8(y)) => float_op(op, *x, *y).map(Value::Float8),
        _ => Err(mismatch(op.symbol(), a, b)),
    }
}

/// Unary minus.
pub fn negate(value: &Value) -> Result<Value, SqlError> {
    match value {
        Value::Null => Ok(Value::Null),
        Value::Int4(n) => n.checked_neg().map(Value::Int4).ok_or_else(int4_out_of_range),
        Value::Int8(n) => n.checked_neg().map(Value::Int8).ok_or_else(int8_out_of_range),
        Value::Numeric(d) => d.neg().map(Value::Numeric),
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
        Value::Int4(n) => Some(*n as f64),
        Value::Int8(n) => Some(*n as f64),
        Value::Numeric(d) => Some(d.to_f64()),
        Value::Float8(f) => Some(*f),
        _ => None,
    }
}

fn as_decimal(value: &Value) -> Option<Decimal> {
    match value {
        Value::Int4(n) => Some(Decimal::from_i64(*n as i64)),
        Value::Int8(n) => Some(Decimal::from_i64(*n)),
        Value::Numeric(d) => Some(*d),
        _ => None,
    }
}

fn as_i64(value: &Value) -> Option<i64> {
    match value {
        Value::Int4(n) => Some(*n as i64),
        Value::Int8(n) => Some(*n),
        _ => None,
    }
}

/// Compares two values. `Ok(None)` if either is `NULL`.
///
/// Text compares by bytes, which is PostgreSQL's order under the "C" collation.
pub fn compare(a: &Value, b: &Value) -> Result<Option<Ordering>, SqlError> {
    let ordering = match (a, b) {
        (Value::Null, _) | (_, Value::Null) => return Ok(None),
        (Value::Bool(x), Value::Bool(y)) => x.cmp(y),
        (Value::Bpchar(x), Value::Bpchar(y)) => x.trim_end_matches(' ').cmp(y.trim_end_matches(' ')),
        (Value::Text(x), Value::Text(y)) => x.as_bytes().cmp(y.as_bytes()),
        (Value::Float8(_), _) | (_, Value::Float8(_)) => match (as_f64(a), as_f64(b)) {
            (Some(x), Some(y)) => compare_floats(x, y),
            _ => return Err(mismatch("=", a, b)),
        },
        (Value::Numeric(_), _) | (_, Value::Numeric(_)) => match (as_decimal(a), as_decimal(b)) {
            (Some(x), Some(y)) => x.compare(&y),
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
    if value.is_null() {
        return Ok(Value::Null);
    }
    if from != to {
        if let Value::Bpchar(s) = value {
            return parse_text(to, s.trim_end_matches(' '));
        }
        if to == Type::Bpchar {
            return Ok(Value::Bpchar(match value {
                Value::Bool(b) => String::from(if *b { "true" } else { "false" }),
                other => format_text(other).unwrap_or_default(),
            }));
        }
    }
    if from == to || (from.is_text() && to.is_text()) {
        return Ok(value.clone());
    }
    if let Value::Text(s) = value {
        return parse_text(to, s);
    }
    if to.is_text() {
        return Ok(Value::Text(match value {
            Value::Bool(b) => String::from(if *b { "true" } else { "false" }),
            other => format_text(other).unwrap_or_default(),
        }));
    }
    match (value, to) {
        (Value::Int4(n), Type::Int8) => Ok(Value::Int8(*n as i64)),
        (Value::Int4(n), Type::Numeric) => Ok(Value::Numeric(Decimal::from_i64(*n as i64))),
        (Value::Int8(n), Type::Numeric) => Ok(Value::Numeric(Decimal::from_i64(*n))),
        (Value::Float8(f), Type::Numeric) => Decimal::from_f64(*f).map(Value::Numeric),
        (Value::Numeric(d), Type::Int4) => match d.to_i64_rounded() {
            Some(n) if n >= i32::MIN as i64 && n <= i32::MAX as i64 => Ok(Value::Int4(n as i32)),
            _ => Err(int4_out_of_range()),
        },
        (Value::Numeric(d), Type::Int8) => d.to_i64_rounded().map(Value::Int8).ok_or_else(int8_out_of_range),
        (Value::Int8(n), Type::Int4) => {
            if *n < i32::MIN as i64 || *n > i32::MAX as i64 {
                Err(int4_out_of_range())
            } else {
                Ok(Value::Int4(*n as i32))
            }
        }
        (Value::Int4(_), Type::Float8) | (Value::Int8(_), Type::Float8) | (Value::Numeric(_), Type::Float8) => {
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
