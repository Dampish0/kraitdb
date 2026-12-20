//! Evaluating bound expressions against a row, and computing aggregates.

use std::cmp::Ordering;

use types::{arithmetic, cast, codes, compare, negate, Decimal, SqlError, Type, Value};

use crate::bind::{AggFunc, AggSpec, Bound, CmpOp, Func, Kind};
use crate::SERVER_VERSION;

fn overflow() -> SqlError {
    SqlError::new(codes::NUMERIC_VALUE_OUT_OF_RANGE, String::from("value out of range: overflow"))
}

fn as_bool(value: &Value) -> Option<bool> {
    match value {
        Value::Bool(b) => Some(*b),
        _ => None,
    }
}

fn three_valued(value: Option<bool>) -> Value {
    match value {
        Some(b) => Value::Bool(b),
        None => Value::Null,
    }
}

/// Evaluates `b` for one row. `aggregates` holds the finished aggregate values of the query.
pub(crate) fn eval(b: &Bound, row: &[Value], aggregates: &[Value]) -> Result<Value, SqlError> {
    match &b.kind {
        Kind::Const(v) => Ok(v.clone()),
        Kind::NumericLiteral(text) => Decimal::parse(text).map(Value::Numeric),
        Kind::Column(i) => Ok(row.get(*i).cloned().unwrap_or(Value::Null)),
        Kind::Agg(i) => Ok(aggregates.get(*i).cloned().unwrap_or(Value::Null)),
        Kind::Cast { operand, truncate } => {
            let v = eval(operand, row, aggregates)?;
            let v = cast(&v, operand.ty, b.ty)?;
            Ok(match (v, truncate) {
                (Value::Text(s), Some(n)) => Value::Text(s.chars().take(*n).collect()),
                (v, _) => v,
            })
        }
        Kind::Arith(op, l, r) => {
            let lv = eval(l, row, aggregates)?;
            let rv = eval(r, row, aggregates)?;
            arithmetic(*op, &lv, &rv)
        }
        Kind::Pow(l, r) => {
            let lv = eval(l, row, aggregates)?;
            let rv = eval(r, row, aggregates)?;
            match (lv, rv) {
                (Value::Float8(x), Value::Float8(y)) => power(x, y),
                _ => Ok(Value::Null),
            }
        }
        Kind::Neg(operand) => negate(&eval(operand, row, aggregates)?),
        Kind::Cmp(op, l, r) => {
            let lv = eval(l, row, aggregates)?;
            let rv = eval(r, row, aggregates)?;
            Ok(three_valued(compare(&lv, &rv)?.map(|o| match op {
                CmpOp::Eq => o == Ordering::Equal,
                CmpOp::NotEq => o != Ordering::Equal,
                CmpOp::Lt => o == Ordering::Less,
                CmpOp::LtEq => o != Ordering::Greater,
                CmpOp::Gt => o == Ordering::Greater,
                CmpOp::GtEq => o != Ordering::Less,
            })))
        }
        Kind::Distinct { left, right, negated } => {
            let lv = eval(left, row, aggregates)?;
            let rv = eval(right, row, aggregates)?;
            let distinct = match (lv.is_null(), rv.is_null()) {
                (true, true) => false,
                (true, false) | (false, true) => true,
                (false, false) => compare(&lv, &rv)? != Some(Ordering::Equal),
            };
            Ok(Value::Bool(distinct != *negated))
        }
        Kind::Concat(l, r) => {
            let lv = eval(l, row, aggregates)?;
            let rv = eval(r, row, aggregates)?;
            match (lv, rv) {
                (Value::Text(mut a), Value::Text(c)) => {
                    a.push_str(&c);
                    Ok(Value::Text(a))
                }
                _ => Ok(Value::Null),
            }
        }
        Kind::Not(operand) => {
            let v = eval(operand, row, aggregates)?;
            Ok(three_valued(as_bool(&v).map(|x| !x)))
        }
        Kind::And(l, r) => {
            let lv = as_bool(&eval(l, row, aggregates)?);
            if lv == Some(false) {
                return Ok(Value::Bool(false));
            }
            let rv = as_bool(&eval(r, row, aggregates)?);
            Ok(match (lv, rv) {
                (_, Some(false)) => Value::Bool(false),
                (Some(true), Some(true)) => Value::Bool(true),
                _ => Value::Null,
            })
        }
        Kind::Or(l, r) => {
            let lv = as_bool(&eval(l, row, aggregates)?);
            if lv == Some(true) {
                return Ok(Value::Bool(true));
            }
            let rv = as_bool(&eval(r, row, aggregates)?);
            Ok(match (lv, rv) {
                (_, Some(true)) => Value::Bool(true),
                (Some(false), Some(false)) => Value::Bool(false),
                _ => Value::Null,
            })
        }
        Kind::IsNull { operand, negated } => {
            let v = eval(operand, row, aggregates)?;
            Ok(Value::Bool(v.is_null() != *negated))
        }
        Kind::IsBool { operand, value, negated } => {
            let v = as_bool(&eval(operand, row, aggregates)?);
            Ok(Value::Bool((v == *value) != *negated))
        }
        Kind::InList { tests, negated } => {
            let mut saw_null = false;
            for test in tests {
                match as_bool(&eval(test, row, aggregates)?) {
                    Some(true) => return Ok(Value::Bool(!*negated)),
                    Some(false) => {}
                    None => saw_null = true,
                }
            }
            if saw_null {
                Ok(Value::Null)
            } else {
                Ok(Value::Bool(*negated))
            }
        }
        Kind::Like { operand, pattern, escape, negated, case_insensitive } => {
            let v = eval(operand, row, aggregates)?;
            let p = eval(pattern, row, aggregates)?;
            let e = match escape {
                Some(e) => Some(eval(e, row, aggregates)?),
                None => None,
            };
            let (text, pattern) = match (v, p) {
                (Value::Text(t), Value::Text(p)) => (t, p),
                _ => return Ok(Value::Null),
            };
            let escape_char = match e {
                None => Some('\\'),
                Some(Value::Text(s)) => {
                    let mut chars = s.chars();
                    match (chars.next(), chars.next()) {
                        (None, _) => None,
                        (Some(c), None) => Some(c),
                        _ => {
                            return Err(SqlError::new(
                                codes::INVALID_ESCAPE_SEQUENCE,
                                String::from("invalid escape string"),
                            ))
                        }
                    }
                }
                Some(_) => return Ok(Value::Null),
            };
            let matched = if *case_insensitive {
                like(&text.to_ascii_lowercase(), &pattern.to_ascii_lowercase(), escape_char)?
            } else {
                like(&text, &pattern, escape_char)?
            };
            Ok(Value::Bool(matched != *negated))
        }
        Kind::Case { whens, else_result } => {
            for (condition, result) in whens {
                if as_bool(&eval(condition, row, aggregates)?) == Some(true) {
                    return eval(result, row, aggregates);
                }
            }
            match else_result {
                Some(e) => eval(e, row, aggregates),
                None => Ok(Value::Null),
            }
        }
        Kind::Coalesce(args) => {
            for arg in args {
                let v = eval(arg, row, aggregates)?;
                if !v.is_null() {
                    return Ok(v);
                }
            }
            Ok(Value::Null)
        }
        Kind::Extreme { args, greatest } => {
            let mut best = Value::Null;
            for arg in args {
                let v = eval(arg, row, aggregates)?;
                if v.is_null() {
                    continue;
                }
                let better = match compare(&v, &best)? {
                    None => true,
                    Some(o) => (o == Ordering::Greater) == *greatest && o != Ordering::Equal,
                };
                if better {
                    best = v;
                }
            }
            Ok(best)
        }
        Kind::NullIf { test, value } => {
            if as_bool(&eval(test, row, aggregates)?) == Some(true) {
                Ok(Value::Null)
            } else {
                eval(value, row, aggregates)
            }
        }
        Kind::Func(func, args) => {
            let mut values = Vec::new();
            for arg in args {
                values.push(eval(arg, row, aggregates)?);
            }
            function(*func, values)
        }
    }
}

fn power(x: f64, y: f64) -> Result<Value, SqlError> {
    if x == 0.0 && y < 0.0 {
        return Err(SqlError::new(
            codes::INVALID_ARGUMENT_FOR_POWER_FUNCTION,
            String::from("zero raised to a negative power is undefined"),
        ));
    }
    if x < 0.0 && y.is_finite() && y.floor() != y {
        return Err(SqlError::new(
            codes::INVALID_ARGUMENT_FOR_POWER_FUNCTION,
            String::from("a negative number raised to a non-integer power yields a complex result"),
        ));
    }
    let result = x.powf(y);
    if result.is_infinite() && x.is_finite() && y.is_finite() {
        return Err(overflow());
    }
    if result == 0.0 && x != 0.0 && x.is_finite() && y.is_finite() {
        return Err(SqlError::new(codes::NUMERIC_VALUE_OUT_OF_RANGE, String::from("value out of range: underflow")));
    }
    Ok(Value::Float8(result))
}

fn function(func: Func, mut values: Vec<Value>) -> Result<Value, SqlError> {
    if func == Func::Version {
        return Ok(Value::Text(format!(
            "PostgreSQL {} on x86_64-pc-linux-gnu, compiled by rattle, 64-bit",
            SERVER_VERSION
        )));
    }
    let v = match values.pop() {
        Some(v) => v,
        None => return Ok(Value::Null),
    };
    match (func, v) {
        (_, Value::Null) => Ok(Value::Null),
        (Func::Lower, Value::Text(s)) => Ok(Value::Text(s.to_ascii_lowercase())),
        (Func::Upper, Value::Text(s)) => Ok(Value::Text(s.to_ascii_uppercase())),
        (Func::Length, Value::Text(s)) => {
            let n = s.chars().count();
            Ok(Value::Int4(i32::try_from(n).unwrap_or(i32::MAX)))
        }
        (Func::Abs, Value::Int4(n)) => n
            .checked_abs()
            .map(Value::Int4)
            .ok_or_else(|| SqlError::new(codes::NUMERIC_VALUE_OUT_OF_RANGE, String::from("integer out of range"))),
        (Func::Abs, Value::Int8(n)) => n
            .checked_abs()
            .map(Value::Int8)
            .ok_or_else(|| SqlError::new(codes::NUMERIC_VALUE_OUT_OF_RANGE, String::from("bigint out of range"))),
        (Func::Abs, Value::Float8(f)) => Ok(Value::Float8(f.abs())),
        (Func::Abs, Value::Numeric(d)) => d.abs().map(Value::Numeric),
        _ => Ok(Value::Null),
    }
}

/// One element of a `LIKE` pattern.
#[derive(Clone, Copy, PartialEq)]
enum Token {
    Char(char),
    /// `_`: any one character.
    One,
    /// `%`: any run of characters.
    Many,
}

fn tokenize(pattern: &str, escape: Option<char>) -> Result<Vec<Token>, SqlError> {
    let mut tokens = Vec::new();
    let mut chars = pattern.chars();
    while let Some(c) = chars.next() {
        if Some(c) == escape {
            match chars.next() {
                Some(next) => tokens.push(Token::Char(next)),
                None => {
                    return Err(SqlError::new(
                        codes::INVALID_ESCAPE_SEQUENCE,
                        String::from("LIKE pattern must not end with escape character"),
                    ))
                }
            }
        } else if c == '%' {
            tokens.push(Token::Many);
        } else if c == '_' {
            tokens.push(Token::One);
        } else {
            tokens.push(Token::Char(c));
        }
    }
    Ok(tokens)
}

/// Whether `text` matches the `LIKE` pattern. Wildcard matching with one backtrack point, which
/// is enough for `%` and `_` and takes time proportional to the product of the lengths at worst.
pub(crate) fn like(text: &str, pattern: &str, escape: Option<char>) -> Result<bool, SqlError> {
    let tokens = tokenize(pattern, escape)?;
    let text: Vec<char> = text.chars().collect();
    let mut t = 0usize;
    let mut p = 0usize;
    // The last `%` seen and the text position it was matched up to.
    let mut star: Option<(usize, usize)> = None;
    while t < text.len() {
        match tokens.get(p) {
            Some(Token::Many) => {
                star = Some((p, t));
                p += 1;
                continue;
            }
            Some(Token::One) => {
                t += 1;
                p += 1;
                continue;
            }
            Some(Token::Char(c)) if text.get(t) == Some(c) => {
                t += 1;
                p += 1;
                continue;
            }
            _ => {}
        }
        match star {
            Some((sp, st)) => {
                let next = st + 1;
                star = Some((sp, next));
                p = sp + 1;
                t = next;
            }
            None => return Ok(false),
        }
    }
    while tokens.get(p) == Some(&Token::Many) {
        p += 1;
    }
    Ok(p == tokens.len())
}

/// The running state of one aggregate.
pub(crate) enum AggState {
    Count(i64),
    SumInt(Option<i64>),
    SumDecimal(Option<Decimal>),
    SumFloat(Option<f64>),
    Extreme(Value),
}

impl AggState {
    pub fn new(spec: &AggSpec) -> AggState {
        match spec.func {
            AggFunc::CountStar | AggFunc::Count => AggState::Count(0),
            AggFunc::Sum => match spec.ty {
                Type::Int8 => AggState::SumInt(None),
                Type::Float8 => AggState::SumFloat(None),
                _ => AggState::SumDecimal(None),
            },
            AggFunc::Min | AggFunc::Max => AggState::Extreme(Value::Null),
        }
    }

    /// Adds one row's value of the aggregate's argument (`Null` for `count(*)`).
    pub fn add(&mut self, func: AggFunc, value: Value) -> Result<(), SqlError> {
        if func == AggFunc::CountStar {
            if let AggState::Count(n) = self {
                *n = n.saturating_add(1);
            }
            return Ok(());
        }
        if value.is_null() {
            return Ok(());
        }
        match self {
            AggState::Count(n) => *n = n.saturating_add(1),
            AggState::SumInt(sum) => {
                let x = match value {
                    Value::Int4(x) => x as i64,
                    Value::Int8(x) => x,
                    _ => return Ok(()),
                };
                let next = match sum {
                    None => Some(x),
                    Some(s) => match s.checked_add(x) {
                        Some(n) => Some(n),
                        None => {
                            return Err(SqlError::new(
                                codes::NUMERIC_VALUE_OUT_OF_RANGE,
                                String::from("bigint out of range"),
                            ))
                        }
                    },
                };
                *sum = next;
            }
            AggState::SumDecimal(sum) => {
                let x = match value {
                    Value::Int4(x) => Decimal::from_i64(x as i64),
                    Value::Int8(x) => Decimal::from_i64(x),
                    Value::Numeric(d) => d,
                    _ => return Ok(()),
                };
                let next = match sum {
                    None => x,
                    Some(s) => s.add(&x)?,
                };
                *sum = Some(next);
            }
            AggState::SumFloat(sum) => {
                let x = match value {
                    Value::Float8(x) => x,
                    _ => return Ok(()),
                };
                let next = match sum {
                    None => x,
                    Some(s) => {
                        let r = *s + x;
                        if r.is_infinite() && s.is_finite() && x.is_finite() {
                            return Err(overflow());
                        }
                        r
                    }
                };
                *sum = Some(next);
            }
            AggState::Extreme(best) => {
                let greatest = func == AggFunc::Max;
                let better = match compare(&value, best)? {
                    None => true,
                    Some(o) => o != Ordering::Equal && (o == Ordering::Greater) == greatest,
                };
                if better {
                    *best = value;
                }
            }
        }
        Ok(())
    }

    pub fn finish(self) -> Value {
        match self {
            AggState::Count(n) => Value::Int8(n),
            AggState::SumInt(s) => s.map(Value::Int8).unwrap_or(Value::Null),
            AggState::SumDecimal(s) => s.map(Value::Numeric).unwrap_or(Value::Null),
            AggState::SumFloat(s) => s.map(Value::Float8).unwrap_or(Value::Null),
            AggState::Extreme(v) => v,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn like_patterns() {
        let cases: [(&str, &str, bool); 12] = [
            ("abc", "abc", true),
            ("abc", "a%", true),
            ("abc", "%c", true),
            ("abc", "%b%", true),
            ("abc", "a_c", true),
            ("abc", "a_", false),
            ("abc", "", false),
            ("", "%", true),
            ("aaab", "%ab", true),
            ("mississippi", "%iss%ppi", true),
            ("a%c", "a\\%c", true),
            ("abc", "a\\%c", false),
        ];
        for (text, pattern, expected) in cases {
            assert!(like(text, pattern, Some('\\')) == Ok(expected));
        }
        assert!(like("a", "a\\", Some('\\')).is_err());
    }
}
