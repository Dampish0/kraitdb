//! PostgreSQL's text formats: how each type is printed in a result and parsed from a string.

use crate::{codes, Decimal, SqlError, Type, Value};

/// A value's text form, as a `DataRow` carries it, or `None` for `NULL`.
pub fn format_text(value: &Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::Bool(b) => Some(String::from(if *b { "t" } else { "f" })),
        Value::Int4(n) => Some(n.to_string()),
        Value::Int8(n) => Some(n.to_string()),
        Value::Numeric(d) => Some(d.to_string()),
        Value::Float8(f) => Some(format_float8(*f)),
        Value::Text(s) | Value::Bpchar(s) => Some(s.clone()),
    }
}

/// A `double precision` in PostgreSQL's output format: the shortest digits that read back as the
/// same number, in positional notation when the decimal exponent is from -4 to 14, and otherwise
/// in scientific notation with a sign and at least two exponent digits (`1e+100`, `1e-05`).
pub fn format_float8(f: f64) -> String {
    if f.is_nan() {
        return String::from("NaN");
    }
    if f.is_infinite() {
        return String::from(if f > 0.0 { "Infinity" } else { "-Infinity" });
    }
    let mut out = String::new();
    if f.is_sign_negative() {
        out.push('-');
    }
    // `{:e}` gives the shortest digits that round-trip, like `1.2345e-7`.
    let scientific = format!("{:e}", f.abs());
    let (mantissa, exponent_text) = match scientific.split_once('e') {
        Some(parts) => parts,
        None => return scientific,
    };
    let exponent: i32 = match exponent_text.parse() {
        Ok(e) => e,
        Err(_) => return scientific,
    };
    let digits: Vec<char> = mantissa.chars().filter(|c| *c != '.').collect();

    if exponent >= -4 && exponent < 15 {
        if exponent >= 0 {
            let whole = (exponent as usize) + 1;
            for i in 0..whole {
                out.push(if i < digits.len() { digits[i] } else { '0' });
            }
            if digits.len() > whole {
                out.push('.');
                for c in &digits[whole..] {
                    out.push(*c);
                }
            }
        } else {
            out.push_str("0.");
            for _ in 0..((-exponent - 1) as usize) {
                out.push('0');
            }
            for c in &digits {
                out.push(*c);
            }
        }
    } else {
        out.push(digits[0]);
        if digits.len() > 1 {
            out.push('.');
            for c in &digits[1..] {
                out.push(*c);
            }
        }
        out.push('e');
        out.push(if exponent < 0 { '-' } else { '+' });
        let magnitude = exponent.unsigned_abs();
        if magnitude < 10 {
            out.push('0');
        }
        out.push_str(&magnitude.to_string());
    }
    out
}

fn invalid(ty: Type, input: &str) -> SqlError {
    SqlError::new(
        codes::INVALID_TEXT_REPRESENTATION,
        format!("invalid input syntax for type {}: \"{}\"", ty.name(), input),
    )
}

fn out_of_range(ty: Type, input: &str) -> SqlError {
    SqlError::new(
        codes::NUMERIC_VALUE_OUT_OF_RANGE,
        format!("value \"{}\" is out of range for type {}", input, ty.name()),
    )
}

/// PostgreSQL's whitespace for number and boolean input: space, tab, newline, carriage return,
/// vertical tab and form feed.
fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\u{b}' | '\u{c}')
}

/// Parses an integer the way PostgreSQL's `int4in` and `int8in` do: optional surrounding
/// whitespace, an optional sign, and digits: decimal, or hexadecimal, octal or binary after a
/// `0x`, `0o` or `0b` prefix. Single underscores may separate digits, as in `1_000`.
fn parse_integer(input: &str, ty: Type) -> Result<i64, SqlError> {
    let trimmed = input.trim_matches(is_space);
    let (negative, unsigned) = match trimmed.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, trimmed.strip_prefix('+').unwrap_or(trimmed)),
    };
    let prefixed = |lower: &str, upper: &str| unsigned.strip_prefix(lower).or_else(|| unsigned.strip_prefix(upper));
    let (radix, body) = if let Some(rest) = prefixed("0x", "0X") {
        (16, rest)
    } else if let Some(rest) = prefixed("0o", "0O") {
        (8, rest)
    } else if let Some(rest) = prefixed("0b", "0B") {
        (2, rest)
    } else {
        (10, unsigned)
    };
    let chars: Vec<char> = body.chars().collect();
    let mut value: i64 = 0;
    let mut digits = 0usize;
    for (i, c) in chars.iter().enumerate() {
        if *c == '_' {
            // An underscore must be followed by a digit, and a decimal number can't start with one.
            let next_is_digit = chars.get(i + 1).map_or(false, |n| n.is_digit(radix));
            if !next_is_digit || (radix == 10 && i == 0) {
                return Err(invalid(ty, input));
            }
            continue;
        }
        let digit = match c.to_digit(radix) {
            Some(d) => d as i64,
            None => return Err(invalid(ty, input)),
        };
        digits += 1;
        let next = value
            .checked_mul(radix as i64)
            .and_then(|v| if negative { v.checked_sub(digit) } else { v.checked_add(digit) });
        value = match next {
            Some(v) => v,
            None => return Err(out_of_range(ty, input)),
        };
    }
    if digits == 0 {
        return Err(invalid(ty, input));
    }
    Ok(value)
}

fn parse_float8(input: &str) -> Result<f64, SqlError> {
    let trimmed = input.trim_matches(is_space);
    let lower = trimmed.to_ascii_lowercase();
    let special = match lower.as_str() {
        "nan" => Some(f64::NAN),
        "infinity" | "+infinity" | "inf" | "+inf" => Some(f64::INFINITY),
        "-infinity" | "-inf" => Some(f64::NEG_INFINITY),
        _ => None,
    };
    if let Some(f) = special {
        return Ok(f);
    }
    // Rust's parser also takes words like "infinity", which were handled above, so anything else
    // with a letter other than an exponent's `e` is invalid.
    let valid_chars = trimmed.chars().all(|c| c.is_ascii_digit() || matches!(c, '.' | 'e' | 'E' | '+' | '-'));
    if trimmed.is_empty() || !valid_chars {
        return Err(invalid(Type::Float8, input));
    }
    match trimmed.parse::<f64>() {
        Ok(f) if f.is_infinite() => Err(SqlError::new(
            codes::NUMERIC_VALUE_OUT_OF_RANGE,
            format!("\"{}\" is out of range for type double precision", input),
        )),
        // Like `strtod`, Rust gives 0 when a number is too small for a double; PostgreSQL
        // rejects that (but takes subnormal results).
        Ok(f) if f == 0.0 && nonzero_mantissa(trimmed) => Err(SqlError::new(
            codes::NUMERIC_VALUE_OUT_OF_RANGE,
            format!("\"{}\" is out of range for type double precision", input),
        )),
        Ok(f) => Ok(f),
        Err(_) => Err(invalid(Type::Float8, input)),
    }
}

/// Whether the digits before a number's exponent include one other than 0.
fn nonzero_mantissa(number: &str) -> bool {
    number
        .chars()
        .take_while(|c| *c != 'e' && *c != 'E')
        .any(|c| c.is_ascii_digit() && c != '0')
}

/// Parses a boolean the way PostgreSQL's `boolin` does: `true`, `yes`, `on`, `1` and their
/// opposites, in any case, or any unique prefix of the words, with surrounding whitespace.
fn parse_bool(input: &str) -> Result<bool, SqlError> {
    let word = input.trim_matches(is_space).to_ascii_lowercase();
    if word.is_empty() {
        return Err(invalid(Type::Bool, input));
    }
    let result = match word.as_str() {
        "1" => Some(true),
        "0" => Some(false),
        // "o" alone is ambiguous between "on" and "off".
        "o" => None,
        _ if "true".starts_with(word.as_str()) || "yes".starts_with(word.as_str()) => Some(true),
        _ if "false".starts_with(word.as_str()) || "no".starts_with(word.as_str()) => Some(false),
        "on" => Some(true),
        _ if word.len() >= 2 && "off".starts_with(word.as_str()) => Some(false),
        _ => None,
    };
    result.ok_or_else(|| invalid(Type::Bool, input))
}

/// Parses a string into a value of the type, as PostgreSQL's input functions do.
pub fn parse_text(ty: Type, input: &str) -> Result<Value, SqlError> {
    match ty {
        Type::Bool => parse_bool(input).map(Value::Bool),
        Type::Int4 => {
            let n = parse_integer(input, Type::Int4)?;
            if n < i32::MIN as i64 || n > i32::MAX as i64 {
                return Err(out_of_range(Type::Int4, input));
            }
            Ok(Value::Int4(n as i32))
        }
        Type::Int8 => parse_integer(input, Type::Int8).map(Value::Int8),
        Type::Numeric => Decimal::parse(input).map(Value::Numeric),
        Type::Float8 => parse_float8(input).map(Value::Float8),
        Type::Bpchar => Ok(Value::Bpchar(String::from(input))),
        Type::Text | Type::Varchar | Type::Unknown => Ok(Value::Text(String::from(input))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn float(f: f64) -> String {
        format_float8(f)
    }

    #[test]
    fn formats_floats_like_postgres() {
        assert!(float(1.5) == "1.5");
        assert!(float(0.1) == "0.1");
        assert!(float(100.0) == "100");
        assert!(float(1e100) == "1e+100");
        assert!(float(1e-7) == "1e-07");
        assert!(float(0.0001) == "0.0001");
        assert!(float(0.00001) == "1e-05");
        assert!(float(1e14) == "100000000000000");
        assert!(float(1e15) == "1e+15");
        assert!(float(123456789012345680.0) == "1.2345678901234568e+17");
        assert!(float(-2.5) == "-2.5");
        assert!(float(-0.0) == "-0");
        assert!(float(0.0) == "0");
        assert!(float(f64::INFINITY) == "Infinity");
        assert!(float(f64::NEG_INFINITY) == "-Infinity");
        assert!(float(f64::NAN) == "NaN");
        assert!(float(1.0 / 3.0) == "0.3333333333333333");
    }

    #[test]
    fn parses_integers_like_postgres() {
        assert!(parse_text(Type::Int4, " 42 ") == Ok(Value::Int4(42)));
        assert!(parse_text(Type::Int4, "-2147483648") == Ok(Value::Int4(i32::MIN)));
        assert!(parse_text(Type::Int4, "+7") == Ok(Value::Int4(7)));
        assert!(parse_text(Type::Int8, "-9223372036854775808") == Ok(Value::Int8(i64::MIN)));
        assert!(parse_text(Type::Int4, "0x1A") == Ok(Value::Int4(26)));
        assert!(parse_text(Type::Int4, "-0o17") == Ok(Value::Int4(-15)));
        assert!(parse_text(Type::Int4, "0b101") == Ok(Value::Int4(5)));
        assert!(parse_text(Type::Int4, "1_000") == Ok(Value::Int4(1000)));
        assert!(parse_text(Type::Int4, "0x_1") == Ok(Value::Int4(1)));
        for bad in ["_1", "1_", "1__0", "0x", "0b2", ""] {
            assert!(parse_text(Type::Int4, bad).is_err());
        }
        assert!(parse_text(Type::Float8, "1e-400").is_err());
        assert!(parse_text(Type::Float8, "0e-400") == Ok(Value::Float8(0.0)));
        let too_big = parse_text(Type::Int4, "2147483648");
        assert!(matches!(too_big, Err(ref e) if e.code == codes::NUMERIC_VALUE_OUT_OF_RANGE));
        let bad = parse_text(Type::Int4, "1.5");
        assert!(matches!(bad, Err(ref e) if e.code == codes::INVALID_TEXT_REPRESENTATION
            && e.message == "invalid input syntax for type integer: \"1.5\""));
        assert!(parse_text(Type::Int4, "").is_err());
        assert!(parse_text(Type::Int4, "-").is_err());
        assert!(parse_text(Type::Int8, "99999999999999999999").is_err());
    }

    #[test]
    fn parses_floats_and_booleans() {
        assert!(parse_text(Type::Float8, " 1.5e3 ") == Ok(Value::Float8(1500.0)));
        assert!(parse_text(Type::Float8, "-Infinity") == Ok(Value::Float8(f64::NEG_INFINITY)));
        assert!(parse_text(Type::Float8, "abc").is_err());
        assert!(parse_text(Type::Float8, "1e400").is_err());
        assert!(parse_text(Type::Bool, "t") == Ok(Value::Bool(true)));
        assert!(parse_text(Type::Bool, " YES ") == Ok(Value::Bool(true)));
        assert!(parse_text(Type::Bool, "of") == Ok(Value::Bool(false)));
        assert!(parse_text(Type::Bool, "0") == Ok(Value::Bool(false)));
        assert!(parse_text(Type::Bool, "o").is_err());
        assert!(parse_text(Type::Bool, "maybe").is_err());
    }

    #[test]
    fn formats_values() {
        assert!(format_text(&Value::Null) == None);
        assert!(format_text(&Value::Bool(true)) == Some(String::from("t")));
        assert!(format_text(&Value::Int8(-5)) == Some(String::from("-5")));
        assert!(format_text(&Value::Text(String::from("hé"))) == Some(String::from("hé")));
    }
}
