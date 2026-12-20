//! Payloads shared by the wire protocol and the length-delimited row codec.
use super::*;

fn invalid() -> SqlError {
    SqlError::new("22P03", "incorrect binary data format".to_string())
}

pub fn send(v: &Value) -> Result<Vec<u8>, SqlError> {
    Ok(match v {
        Value::Number(x) => x.send(),
        Value::Temporal(x) => x.send(),
        Value::Timetz(x,z) => {
            let mut out = x.send();
            out.extend_from_slice(&(-z.seconds()).to_be_bytes());
            out
        }
        Value::Json(x) => x.as_str().as_bytes().to_vec(),
        Value::Jsonb(x) => x.send(),
        Value::JsonPath(x) => {
            let mut out = vec![1];
            out.extend_from_slice(x.to_string().as_bytes());
            out
        }
        Value::TextArray(a) => {
            let mut out = Vec::new();
            for n in [i32::from(!a.is_empty()), i32::from(a.iter().any(Option::is_none)), 25] {
                out.extend_from_slice(&n.to_be_bytes());
            }
            if !a.is_empty() {
                out.extend_from_slice(&i32::try_from(a.len()).map_err(|_| invalid())?.to_be_bytes());
                out.extend_from_slice(&1i32.to_be_bytes());
            }
            for item in a {
                if let Some(s) = item {
                    out.extend_from_slice(&i32::try_from(s.len()).map_err(|_| invalid())?.to_be_bytes());
                    out.extend_from_slice(s.as_bytes());
                } else {
                    out.extend_from_slice(&(-1i32).to_be_bytes());
                }
            }
            out
        }
        _ => return Err(invalid()),
    })
}

fn utf8(bytes: &[u8]) -> Result<&str, SqlError> {
    if bytes.contains(&0) { return Err(invalid()); }
    std::str::from_utf8(bytes).map_err(|_| invalid())
}

pub fn receive(ty: Type, bytes: &[u8]) -> Result<Value, SqlError> {
    match ty {
        Type::Numeric => Numeric::recv(bytes).map(Value::Number),
        Type::Timetz => {
            let t = Temporal::recv(TimeKind::Time,bytes.get(..8).ok_or_else(invalid)?)?;
            let off = i32::from_be_bytes(bytes.get(8..).ok_or_else(invalid)?.try_into().map_err(|_| invalid())?);
            Ok(Value::Timetz(t,Zone::east(off.checked_neg().ok_or_else(invalid)?)?))
        }
        Type::Json => Json::parse(utf8(bytes)?).map(Value::Json),
        Type::Jsonb => Jsonb::recv(bytes).map(Value::Jsonb),
        Type::JsonPath if bytes.first() == Some(&1) =>
            JsonPath::parse(utf8(bytes.get(1..).ok_or_else(invalid)?)?).map(Value::JsonPath),
        Type::TextArray => array_recv(bytes),
        _ => Temporal::recv(ty.temporal().ok_or_else(invalid)?, bytes).map(Value::Temporal),
    }
}

fn word(bytes: &mut &[u8]) -> Result<i32, SqlError> {
    let n = bytes.get(..4).ok_or_else(invalid)?;
    *bytes = bytes.get(4..).ok_or_else(invalid)?;
    Ok(i32::from_be_bytes(n.try_into().map_err(|_| invalid())?))
}

fn array_recv(mut b: &[u8]) -> Result<Value, SqlError> {
    let dims = word(&mut b)?;
    if !matches!(word(&mut b)?, 0 | 1) || word(&mut b)? != 25 { return Err(invalid()); }
    let count = match dims {
        0 => 0,
        1 => {
            let n = word(&mut b)?;
            if n < 0 || word(&mut b)? != 1 { return Err(invalid()); }
            n
        }
        _ => return Err(invalid()),
    };
    let mut a = Vec::new();
    for _ in 0..count {
        let n = word(&mut b)?;
        if n == -1 { a.push(None); continue; }
        let len = usize::try_from(n).map_err(|_| invalid())?;
        a.push(Some(utf8(b.get(..len).ok_or_else(invalid)?)?.to_string()));
        b = b.get(len..).ok_or_else(invalid)?;
    }
    if !b.is_empty() { return Err(invalid()); }
    Ok(Value::TextArray(a))
}

pub(crate) fn array_output(a: &[Option<String>]) -> String {
    let mut out = String::from("{");
    for (i, item) in a.iter().enumerate() {
        if i > 0 { out.push(','); }
        if let Some(s) = item {
            let quote = s.is_empty() || s.eq_ignore_ascii_case("null")
                || s.chars().any(|c| c.is_ascii_whitespace() || "{},\"\\".contains(c));
            if quote { out.push('"'); }
            for c in s.chars() {
                if c == '\\' || c == '"' { out.push('\\'); }
                out.push(c);
            }
            if quote { out.push('"'); }
        } else { out.push_str("NULL"); }
    }
    out.push('}');
    out
}

/// One-dimensional text arrays. Quoted NULL and empty strings are data.
pub(crate) fn array_input(input: &str) -> Result<Value, SqlError> {
    let bad = || SqlError::new("22P02", format!("malformed array literal: \"{}\"", input));
    let body = input.trim().strip_prefix('{').and_then(|s| s.strip_suffix('}')).ok_or_else(bad)?;
    let mut a = Vec::new();
    if body.trim().is_empty() { return Ok(Value::TextArray(a)); }
    let mut chars = body.chars().peekable();
    loop {
        while chars.peek().map_or(false, |c| c.is_ascii_whitespace()) { chars.next(); }
        let quoted = chars.peek() == Some(&'"');
        if quoted { chars.next(); }
        let mut s = String::new();
        loop {
            match chars.peek().copied() {
                Some('\\') => { chars.next(); s.push(chars.next().ok_or_else(bad)?); }
                Some('"') if quoted => { chars.next(); break; }
                None | Some(',') if !quoted => break,
                Some('{' | '}' | '"') if !quoted => return Err(bad()),
                Some(c) => { chars.next(); s.push(c); }
                None => return Err(bad()),
            }
        }
        if !quoted { s = s.trim_end().to_string(); }
        if s.is_empty() && !quoted { return Err(bad()); }
        a.push(if !quoted && s.eq_ignore_ascii_case("NULL") { None } else { Some(s) });
        while chars.peek().map_or(false, |c| c.is_ascii_whitespace()) { chars.next(); }
        match chars.next() { Some(',') => {}, None => break, _ => return Err(bad()) }
    }
    Ok(Value::TextArray(a))
}
