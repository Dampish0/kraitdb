//! `money` arithmetic and its casts, as PostgreSQL's `cash.c` has them.
use crate::{codes, round_half_even, ArithmeticOp, Numeric, SqlError, Value};

fn out_of_range() -> SqlError {
    SqlError::new(codes::NUMERIC_VALUE_OUT_OF_RANGE, String::from("money out of range"))
}

fn by_zero() -> SqlError {
    SqlError::new(codes::DIVISION_BY_ZERO, String::from("division by zero"))
}

fn integer(v: &Value) -> Option<i64> {
    match v {
        Value::Int2(n) => Some(i64::from(*n)),
        Value::Int4(n) => Some(i64::from(*n)),
        Value::Int8(n) => Some(*n),
        _ => None,
    }
}

fn float(v: &Value) -> Option<f64> {
    match v {
        Value::Float4(n) => Some(f64::from(*n)),
        Value::Float8(n) => Some(*n),
        _ => integer(v).map(|n| n as f64),
    }
}

/// An amount computed in floating point, rounded to the nearest cent.
fn rounded(x: f64) -> Result<Value, SqlError> {
    let x = round_half_even(x);
    if x.is_nan() || x < -9_223_372_036_854_775_808.0 || x >= 9_223_372_036_854_775_808.0 {
        return Err(out_of_range());
    }
    Ok(Value::Money(x as i64))
}

/// The operators with a `money` operand.
pub fn arithmetic(op: ArithmeticOp, a: &Value, b: &Value) -> Result<Value, SqlError> {
    use ArithmeticOp::*;
    let money = |n: Option<i64>| n.map(Value::Money).ok_or_else(out_of_range);
    match (op, a, b) {
        (Add, Value::Money(x), Value::Money(y)) => money(x.checked_add(*y)),
        (Sub, Value::Money(x), Value::Money(y)) => money(x.checked_sub(*y)),
        (Div, Value::Money(x), Value::Money(y)) => {
            if *y == 0 { return Err(by_zero()); }
            Ok(Value::Float8(*x as f64 / *y as f64))
        }
        (Mul, Value::Money(x), n) | (Mul, n, Value::Money(x)) => match (integer(n), float(n)) {
            (Some(n), _) => money(x.checked_mul(n)),
            (None, Some(f)) => rounded(*x as f64 * f),
            _ => Err(out_of_range()),
        },
        (Div, Value::Money(x), n) => match (integer(n), float(n)) {
            (Some(0), _) => Err(by_zero()),
            (Some(n), _) => money(x.checked_div(n)),
            (None, Some(f)) if f == 0.0 => Err(by_zero()),
            (None, Some(f)) => rounded(*x as f64 / f),
            _ => Err(out_of_range()),
        },
        _ => Err(SqlError::new(codes::UNDEFINED_FUNCTION, format!("operator does not exist: money {} money", op.symbol()))),
    }
}

/// `money` to `numeric`, with two decimals.
pub fn to_numeric(cents: i64) -> Result<Numeric, SqlError> {
    let n = cents.unsigned_abs();
    Numeric::parse(&format!("{}{}.{:02}", if cents < 0 { "-" } else { "" }, n / 100, n % 100))
}

fn too_big() -> SqlError {
    SqlError::new(codes::NUMERIC_VALUE_OUT_OF_RANGE, String::from("bigint out of range"))
}

/// `numeric` to `money`, rounding half away from zero.
pub fn from_numeric(n: &Numeric) -> Result<i64, SqlError> {
    if !n.is_finite() {
        let what = if n.is_nan() { "NaN" } else { "infinity" };
        return Err(SqlError::new("0A000", format!("cannot convert {} to bigint", what)));
    }
    n.mul(&Numeric::from_i64(100))?.to_i64().map_err(|_| too_big())
}

/// An integer number of dollars.
pub fn from_integer(n: i64) -> Result<i64, SqlError> { n.checked_mul(100).ok_or_else(too_big) }
