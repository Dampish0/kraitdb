//! PostgreSQL's text formats: how each type is printed in a result and parsed from a string.

use crate::{Clock, Intervals, Order, Style, Zone, format_float8, codes, Numeric, SqlError, Type, Value};

/// A value's text form, as a `DataRow` carries it, or `None` for `NULL`.
pub fn format_text(value: &Value) -> Option<String> {
    format_in(value, Zone::UTC)
}

/// The text of a value inside JSON, which ignores DateStyle.
pub fn format_json(value: &Value, zone: Zone) -> Option<String> {
    match value {
        Value::Temporal(t) => Some(t.xsd(zone)),
        // Its cast to json, which to_json takes.
        Value::Hstore(h) => Some(h.json(false)),
        _ => format_in(value,zone),
    }
}

/// The most bytes that a value's text can have, as in PostgreSQL.
pub const MAX_TEXT: usize = 0x3fff_ffff;

/// 54000 for a text longer than a value may be.
pub fn within(bytes: usize) -> Result<(), SqlError> {
    if bytes <= MAX_TEXT { return Ok(()); }
    Err(SqlError::new("54000", "out of memory".to_string())
        .with_detail(format!("A text can't be longer than {} bytes.", MAX_TEXT)))
}

/// Refuse a function's result that is too long, so that calls inside calls
/// can't grow it any further.
pub fn sized(value: Value) -> Result<Value, SqlError> {
    match &value {
        Value::Text(s) => within(s.len())?,
        Value::Json(j) => within(j.as_str().len())?,
        Value::Bytea(b) => within(b.len())?,
        Value::Xml(s) => within(s.len())?,
        _ => {}
    }
    Ok(value)
}

/// Refuse a row or array whose text would be too long, before it is made:
/// every level of rows in rows doubles the quotes of those inside it.
pub fn printable(value: &Value) -> Result<(), SqlError> { within(extent(value).0) }

/// About how long a value's text is, how many characters in it a row or array
/// around it would double, and whether that would put it in quotes. Numbers
/// and times count as nothing: only what can grow with the nesting matters.
fn extent(value: &Value) -> (usize, usize, bool) {
    let mut total = (2usize, 0usize, true);
    let mut add = |v: &Value| {
        let (bytes, doubled, quoted) = extent(v);
        total.0 = total.0.saturating_add(bytes).saturating_add(doubled);
        total.1 = total.1.saturating_add(doubled.saturating_mul(2));
        // Commas, and quotes around what needs them.
        if quoted {
            total.0 = total.0.saturating_add(3);
            total.1 = total.1.saturating_add(2);
        }
    };
    let plain = |s: &str| (s.len(), s.bytes().filter(|b| matches!(b, b'"' | b'\\')).count(),
        s.is_empty() || s.eq_ignore_ascii_case("null")
            || s.bytes().any(|b| matches!(b, b'"' | b'\\' | b'(' | b')' | b'{' | b'}' | b',' | b' ' | 9..=13)));
    match value {
        Value::Text(s) | Value::Bpchar(s) | Value::Citext(s) | Value::Enum(_,_,s) => return plain(s),
        Value::Json(j) => return plain(j.as_str()),
        Value::Bytea(b) => return (b.len().saturating_mul(2), 1, true),
        Value::Jsonb(_) | Value::Hstore(_) | Value::Ltree(_) | Value::Lquery(_) | Value::Ltxtquery(_) | Value::TsVector(_) | Value::TsQuery(_)
            | Value::JsonPath(_) | Value::Range(..) | Value::Xml(_) =>
            return format_text(value).map_or((0, 0, false), |s| plain(&s)),
        Value::Temporal(_) | Value::Timetz(..) | Value::Geo(_) | Value::Tid(..) => return (0, 0, true),
        Value::Record(_,fields,_) => { for (_,v) in fields { add(v); } }
        Value::SearchRecord(fields) => { for v in fields.iter() { add(v); } }
        Value::Array(_,a) => { for v in a.unnest().flatten() { add(v); } }
        _ => return (0, 0, false),
    }
    total
}

/// A value's text form for a session with this zone and its output styles.
pub fn format_in(value: &Value, zone: Zone) -> Option<String> {
    match value {
        Value::Timetz(t,z) => Some(format!("{}{}",t.format(*z),z.text())),
        Value::Temporal(t) => Some(t.format(zone)),
        Value::Json(j) => Some(j.as_str().to_string()),
        Value::Xml(s) => Some(xml::output(s)),
        Value::Jsonb(j) => Some(j.to_string()),
        Value::TsVector(v) => Some(v.format()),
        Value::TsQuery(v) => Some(v.format()),
        Value::JsonPath(p) => Some(p.to_string()),
        Value::Enum(_,_,s) => Some(s.clone()),
        Value::Record(_,fields,_) => {
            let mut parts = Vec::new();
            for (_,v) in fields {
                let mut s = String::new();
                if let Some(value) = format_in(v,zone) {
                    if value.is_empty() || value.chars().any(|c| c.is_ascii_whitespace() || matches!(c,','|'('|')'|'"'|'\\')) {
                        s.push('"');
                        for c in value.chars() {
                            if c == '"' || c == '\\' { s.push(c); }
                            s.push(c);
                        }
                        s.push('"');
                    } else { s = value; }
                }
                parts.push(s);
            }
            Some(format!("({})",parts.join(",")))
        }
        Value::Array(element,a) => Some(crate::arrays::output(*element,a,zone)),
        Value::SearchRecord(fields) => {
            let mut out = String::new();
            out.push('(');
            for (i,field) in fields.iter().enumerate() {
                if i > 0 { out.push(','); }
                if let Some(v) = format_in(field,zone) {
                    let quote = v.is_empty() || v.chars().any(|c| c.is_ascii_whitespace()
                        || matches!(c,','|'('|')'|'"'|'\\'));
                    if quote { out.push('"'); }
                    for c in v.chars() {
                        if matches!(c,'"'|'\\') { out.push(c); }
                        out.push(c);
                    }
                    if quote { out.push('"'); }
                }
            }
            out.push(')');
            Some(out)
        }
        Value::Int2(v) => Some(v.to_string()),
        Value::Float4(v) => Some(builtins::numbers::real_out(*v,zone.style().digits.into())),
        Value::Bytea(v) => Some(builtins::bytea::output(v,!zone.style().escape)),
        Value::Uuid(v) => Some(v.output()),
        Value::Inet(v) => Some(v.format(net::Kind::Inet)),
        Value::Cidr(v) => Some(v.format(net::Kind::Cidr)),
        Value::Macaddr(v) => Some(v.format()),
        Value::Macaddr8(v) => Some(v.format()),
        Value::Bit(v) | Value::Varbit(v) => Some(v.format()),
        Value::Hstore(v) => Some(v.format()),
        Value::Ltree(v) => Some(v.as_str().to_string()),
        Value::Lquery(v) => Some(v.format()),
        Value::Ltxtquery(v) => Some(v.format()),
        Value::Money(v) => Some(builtins::money::format(*v)),
        Value::Geo(g) => Some(g.format(zone.style().digits.into())),
        Value::Xid(v) => Some(v.to_string()),
        Value::Tid(block,line) => Some(format!("({},{})",block,line)),
        Value::Range(t,v) => Some(v.format(t.multi(),zone)),
        Value::Null => None,
        Value::Bool(b) => Some(String::from(if *b { "t" } else { "f" })),
        Value::Int4(n) => Some(n.to_string()),
        Value::Int8(n) => Some(n.to_string()),
        Value::Number(d) => Some(d.to_string()),
        Value::Float8(f) => Some(builtins::numbers::double_out(*f,zone.style().digits.into())),
        Value::Text(s) | Value::Bpchar(s) | Value::Citext(s) => Some(s.clone()),
    }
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
    parse_in(ty, input, Clock::new(Zone::UTC, 0)?)
}

/// The value of a literal that every session reads the same way: under any
/// DateStyle, IntervalStyle, TimeZone and clock. `None` if they differ.
pub fn settled(ty: Type, input: &str) -> Result<Option<Value>, SqlError> {
    let base = Style::DEFAULT;
    let first = parse_in(ty, input, Clock::new(Zone::UTC, 0)?);
    let mut same = first.is_ok();
    let mut valid = same;
    for (order,intervals,offset,now) in [(Order::Dmy,Intervals::Standard,3600,100_000_000_000_000),
                                         (Order::Ymd,Intervals::Postgres,-7200,300_000_000_000_000)] {
        // One of them reads xml as a document.
        let zone = Zone::east(offset)?.styled(Style { order,intervals,xml_document: offset < 0,..base });
        let other = parse_in(ty, input, Clock::new(zone, now)?);
        valid |= other.is_ok();
        same &= matches!((&first,&other),(Ok(a),Ok(b)) if a == b);
    }
    match first {
        Err(e) if !valid => Err(e),
        Ok(v) if same => Ok(Some(v)),
        _ => Ok(None),
    }
}

/// PostgreSQL's `xidin`: any 32-bit number, a negative one wrapping around.
fn parse_xid(input: &str) -> Result<Value, SqlError> {
    let n: i64 = input.trim().parse().map_err(|_| invalid(Type::Xid,input))?;
    if n < i64::from(i32::MIN) || n > i64::from(u32::MAX) {
        return Err(out_of_range(Type::Xid,input));
    }
    Ok(Value::Xid(n as u32))
}

/// PostgreSQL's `tidin`: `(block,line)`, ignoring what surrounds the parentheses.
fn parse_tid(input: &str) -> Option<Value> {
    let (_,rest) = input.split_once('(')?;
    let (block,rest) = rest.split_once(',')?;
    let (line,_) = rest.split_once(')')?;
    Some(Value::Tid(block.trim_start().parse().ok()?,line.trim_start().parse().ok()?))
}

/// An interval literal of a type with fields or a precision: the fields say
/// what a number without a unit counts, and the rest is cut off.
pub fn parse_interval_of(input: &str, typmod: i32) -> Result<Value, SqlError> {
    let value = datetime::parse_interval(input, &datetime::interval_fields(typmod))?;
    datetime::temporal_modify(&value, typmod).map(Value::Temporal)
}

pub fn xml_value(input: &str, document: bool) -> Result<String, SqlError> {
    let mode = if document { xml::Mode::Document } else { xml::Mode::Content };
    match xml::check(input, mode) {
        Ok(_) => Ok(input.to_string()),
        Err(e) => {
            let (code, what) = if document { ("2200M", "invalid XML document") } else { ("2200N", "invalid XML content") };
            let header = if e.reason.starts_with("malformed declaration") { ": invalid XML declaration" } else { "" };
            Err(SqlError::new(code, format!("{}{}", what, header)).with_detail(format!("line {}: {}", e.line, e.reason)))
        }
    }
}

pub fn parse_in(ty: Type, input: &str, clock: Clock) -> Result<Value, SqlError> {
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
        Type::Timetz => {
            let (t, z) = clock.parse_timetz(input)?;
            let z = match z { Some(z) => z, None => t.timetz_zone(clock) };
            Ok(Value::Timetz(t,z))
        }
        Type::Json => json::Json::parse(input).map(Value::Json),
        Type::Jsonb => json::Jsonb::parse(input).map(Value::Jsonb),
        Type::JsonPath => json::JsonPath::parse(input).map(Value::JsonPath),
        Type::Array(_) => crate::arrays::parse(ty,input,clock),
        Type::Xid => parse_xid(input),
        Type::Tid => parse_tid(input).ok_or_else(|| invalid(ty,input)),
        Type::Int2 => builtins::numbers::smallint(input).map(Value::Int2),
        Type::Float4 => builtins::numbers::float4(input).map(Value::Float4),
        Type::Bytea => builtins::bytea::input(input).map(Value::Bytea),
        Type::Uuid => crate::Uuid::input(input).map(Value::Uuid),
        Type::Inet => net::Inet::parse(net::Kind::Inet,input).map(Value::Inet),
        Type::Cidr => net::Inet::parse(net::Kind::Cidr,input).map(Value::Cidr),
        Type::Macaddr => net::MacAddr::parse(input).map(Value::Macaddr),
        Type::Macaddr8 => net::MacAddr8::parse(input).map(Value::Macaddr8),
        Type::Bit => crate::Bits::parse(input).map(Value::Bit),
        Type::Varbit => crate::Bits::parse(input).map(Value::Varbit),
        Type::Hstore => crate::Hstore::parse(input).map(Value::Hstore),
        Type::Ltree => crate::Ltree::parse(input).map(Value::Ltree),
        Type::Lquery => crate::Lquery::parse(input).map(|q| Value::Lquery(Box::new(q))),
        Type::Ltxtquery => crate::Ltxtquery::parse(input).map(|q| Value::Ltxtquery(Box::new(q))),
        _ if ty.geo().is_some() => builtins::geo::parse(ty.geo().ok_or_else(|| invalid(ty,input))?,input).map(|g| Value::Geo(Box::new(g))),
        _ if ty.family().is_some() => crate::spans::parse(ty,input,clock),
        Type::Money => builtins::money::parse(input).map(Value::Money),
        Type::Xml => xml_value(input, clock.zone.style().xml_document).map(Value::Xml),
        Type::Numeric => Numeric::parse(input).map(Value::Number),
        Type::Date | Type::Time | Type::Timestamp | Type::Timestamptz | Type::Interval =>
            clock.parse(ty.temporal().ok_or_else(|| invalid(ty,input))?,input).map(Value::Temporal),
        Type::Float8 => builtins::numbers::float8(input).map(Value::Float8),
        Type::Bpchar => Ok(Value::Bpchar(String::from(input))),
        Type::Citext => Ok(Value::Citext(String::from(input))),
        Type::TsVector => fts::Vector::parse(input).map(|v| Value::TsVector(Box::new(v))),
        Type::TsQuery => fts::Query::parse(input).map(|v| Value::TsQuery(Box::new(v))),
        Type::Regconfig | Type::Regdictionary => crate::search::reg_parse(ty, input),
        Type::Named(_) | Type::Text | Type::Varchar | Type::Unknown => Ok(Value::Text(String::from(input))),
        _ => Err(invalid(ty,input)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn float(f: f64) -> String {
        format_float8(f)
    }

    #[test]
    fn rows_in_rows_have_a_longest_text() {
        let row = |v| Value::Record(2249, vec![(Type::Text, v)], None);
        for text in ["a b", "ab", "", "a\"b", "a,b", "null"] {
            let mut v = row(Value::Text(text.to_string()));
            for _ in 0..12 { v = row(v); }
            // The estimate is never short of the real text, nor far from it.
            let real = format_text(&v).map_or(0, |s| s.len());
            let (bytes, _, _) = extent(&v);
            assert!(bytes >= real && bytes <= real.saturating_mul(3));
            assert!(printable(&v).is_ok());
            for _ in 0..20 { v = row(v); }
            assert!(printable(&v).map_err(|e| e.code) == Err("54000"));
        }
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
