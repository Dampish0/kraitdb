//! Scalar input for the independent codecs. Accumulate signed values so MIN is representable.
use super::*;

fn invalid(ty: &str, s: &str) -> SqlError {
    SqlError::new("22P02", format!("invalid input syntax for type {}: \"{}\"", ty, s))
}

fn trim(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_ascii_whitespace() || c == '\u{b}')
}

pub fn integer(s: &str, bits: u8) -> Result<i64> {
    let (ty, min, max) = match bits {
        16 => ("smallint", -32768, 32767),
        32 => ("integer", i32::MIN as i64, i32::MAX as i64),
        64 => ("bigint", i64::MIN, i64::MAX),
        _ => return Err(error("22023", "invalid integer width")),
    };
    let range = || SqlError::new("22003", format!("value \"{}\" is out of range for type {}", s, ty));
    let t = trim(s);
    let negative = t.starts_with('-');
    let body = t.strip_prefix('-').or_else(|| t.strip_prefix('+')).unwrap_or(t);
    let (radix, digits) = match body.get(..2) {
        Some("0x" | "0X") => (16, body.get(2..).unwrap_or("")),
        Some("0o" | "0O") => (8, body.get(2..).unwrap_or("")),
        Some("0b" | "0B") => (2, body.get(2..).unwrap_or("")),
        _ => (10, body),
    };
    let mut prev = radix != 10 && !digits.is_empty();
    let mut n = 0i64;
    for c in digits.chars() {
        if c == '_' && prev { prev = false; continue; }
        let d = c.to_digit(radix).ok_or_else(|| invalid(ty, s))? as i64;
        n = n.checked_mul(radix as i64)
            .and_then(|v| v.checked_add(if negative { -d } else { d })).ok_or_else(range)?;
        prev = true;
    }
    if !prev { return Err(invalid(ty, s)); }
    if n < min || n > max { return Err(range()); }
    Ok(n)
}

/// Read the first 64 significant bits and retain a sticky bit for ties at either precision.
fn hex_float(body: &str, single: bool) -> Option<(f64, bool)> {
    let (mant, exp) = match body.split_once('p') {
        Some((m, e)) => {
            let digits = e.strip_prefix('-').or_else(|| e.strip_prefix('+')).unwrap_or(e);
            if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) { return None; }
            (m, e.parse::<i64>().unwrap_or(if e.starts_with('-') { i64::MIN } else { i64::MAX }))
        }
        None => (body, 0),
    };
    let mut dot = false;
    let mut seen = false;
    let mut sticky = false;
    let mut bits = 0u64;
    let mut scale = 0i64;
    for c in mant.chars() {
        if c == '.' && !dot { dot = true; continue; }
        let d = c.to_digit(16)? as u64;
        seen = true;
        if dot { scale = scale.saturating_sub(4); }
        if bits >> 60 == 0 { bits = (bits << 4) | d; }
        else { sticky |= d != 0; scale = scale.saturating_add(4); }
    }
    if !seen { return None; }
    if bits == 0 { return Some((0.0, false)); }
    let top = 63 - bits.leading_zeros();
    let p = scale.saturating_add(exp).saturating_add(top as i64);
    let (bias, frac) = if single { (127i64, 23i64) } else { (1023, 52) };
    // The Alpine reference reports ERANGE only beyond the hex scanner's
    // exponent guard. A rounded infinity below that guard is accepted.
    let leading = p.saturating_sub((top % 4) as i64);
    if p > bias {
        return Some((f64::INFINITY, leading > if single { 177 } else { 1102 }));
    }
    if p < -bias - frac { return Some((0.0, true)); }
    let shift = top as i64 - frac + (1 - bias - p).max(0);
    let mut m = if shift <= 0 { bits << (-shift as u32) } else { bits.checked_shr(shift as u32).unwrap_or(0) };
    if shift > 0 {
        let half = 1u64 << ((shift - 1) as u32);
        if bits & half != 0 && (sticky || bits & (half - 1) != 0 || m & 1 != 0) { m += 1; }
    }
    let raw = (((p + bias - 1).max(0) as u64) << (frac as u32)) + m;
    let value = if single { f32::from_bits(raw as u32) as f64 } else { f64::from_bits(raw) };
    Some((value, value.is_finite()))
}

fn parse_float(s: &str, single: bool) -> Result<f64> {
    let ty = if single { "real" } else { "double precision" };
    let t = trim(s).to_ascii_lowercase();
    let body = t.strip_prefix('-').or_else(|| t.strip_prefix('+')).unwrap_or(&t);
    let neg = t.starts_with('-');
    if body == "nan" || (body.starts_with("nan(") && body.ends_with(')') &&
        body.get(4..body.len().saturating_sub(1)).map_or(false, |v| v.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))) {
        return Ok(f64::NAN);
    }
    if matches!(body, "inf" | "infinity") { return Ok(if neg { f64::NEG_INFINITY } else { f64::INFINITY }); }
    let (x, nonzero) = if let Some(hex) = body.strip_prefix("0x") {
        let (x, nz) = hex_float(hex, single).ok_or_else(|| invalid(ty, s))?;
        (if neg { -x } else { x }, nz)
    } else {
        let nz = body.chars().take_while(|c| *c != 'e').any(|c| matches!(c, '1'..='9'));
        let x = if single { t.parse::<f32>().map(|v| v as f64) } else { t.parse::<f64>() }
            .map_err(|_| invalid(ty, s))?;
        (x, nz)
    };
    if nonzero && (x.is_infinite() || x == 0.0) {
        return Err(SqlError::new("22003", format!("\"{}\" is out of range for type {}", trim(s), ty)));
    }
    Ok(x)
}

pub fn float4(s: &str) -> Result<f32> { parse_float(s, true).map(|x| x as f32) }
pub fn float8(s: &str) -> Result<f64> { parse_float(s, false) }

/// PostgreSQL uses fixed notation down to 1e-4. The upper cutoff depends on precision.
fn render(scientific: String, cutoff: i32) -> String {
    let (m, e) = match scientific.split_once('e') {
        Some(parts) => parts,
        None => return scientific,
    };
    let e = e.parse::<i32>().unwrap_or(0);
    let m = if m.contains('.') { m.trim_end_matches('0').trim_end_matches('.') } else { m };
    if e < -4 || e >= cutoff {
        return format!("{}e{}{:02}", m, if e < 0 { '-' } else { '+' }, e.unsigned_abs());
    }
    let mut out = String::new();
    if m.starts_with('-') { out.push('-'); }
    let digits = m.trim_start_matches('-').replace(".", "");
    if e < 0 {
        out.push_str("0.");
        out.push_str(&"0".repeat((-e-1) as usize));
        out.push_str(&digits);
    } else {
        let n = e as usize + 1;
        out.push_str(digits.get(..n).unwrap_or(&digits));
        if digits.len() > n {
            out.push('.');
            out.push_str(digits.get(n..).unwrap_or(""));
        } else { out.push_str(&"0".repeat(n - digits.len())); }
    }
    out
}

/// extra_float_digits above 0 asks for the shortest text that reads back
/// exactly; otherwise it is added to the type's usual precision.
pub fn real_out(x: f32, extra: i32) -> String {
    if !x.is_finite() { return double_out(x as f64,1); }
    if extra > 0 { return render(format!("{:e}", x), 6); }
    let n = (6 + extra).max(1);
    render(format!("{:.*e}", n as usize - 1, x), n)
}

pub fn double_out(x: f64, extra: i32) -> String {
    if x.is_nan() { return String::from("NaN"); }
    if x.is_infinite() { return String::from(if x < 0.0 { "-Infinity" } else { "Infinity" }); }
    if extra > 0 { return render(format!("{:e}", x), 15); }
    let n = (15 + extra).max(1);
    render(format!("{:.*e}", n as usize - 1, x), n)
}

/// An int2 operand is promoted before arithmetic with wider operands.
pub fn smallint(s: &str) -> Result<i16> { integer(s, 16).map(|n| n as i16) }
pub fn int2_out(x: i16) -> String { x.to_string() }

pub fn int2(op: &str, a: i16, b: i16) -> Result<i16> {
    match op {
        "+" => a.checked_add(b),
        "-" => a.checked_sub(b),
        "*" => a.checked_mul(b),
        "/" | "%" if b == 0 => return Err(error("22012", "division by zero")),
        "/" => a.checked_div(b),
        "%" if b == -1 => Some(0),
        "%" => a.checked_rem(b),
        "abs" => a.checked_abs(),
        "neg" => a.checked_neg(),
        _ => return Err(error("42883", "unknown smallint operation")),
    }.ok_or_else(|| error("22003", "smallint out of range"))
}

/// int2 shifts go through a C int. On the reference CPU these mask the count by 31.
pub fn bitwise(bits: u8, op: &str, a: i64, b: i64) -> Result<i64> {
    let a = match bits {
        16 => a as i16 as i64,
        32 => a as i32 as i64,
        64 => a,
        _ => return Err(error("22023", "invalid integer width")),
    };
    let count = (b as u32) & if bits == 64 { 63 } else { 31 };
    let n = match op {
        "&" => a & b,
        "|" => a | b,
        "#" => a ^ b,
        "~" => !a,
        "<<" => a.wrapping_shl(count),
        ">>" => a >> count,
        _ => return Err(error("42883", "unknown bitwise operation")),
    };
    Ok(match bits { 16 => n as i16 as i64, 32 => n as i32 as i64, _ => n })
}

fn checked(x: f32, finite: bool, nonzero: bool) -> Result<f32> {
    if finite && x.is_infinite() { return Err(error("22003", "value out of range: overflow")); }
    if nonzero && x == 0.0 { return Err(error("22003", "value out of range: underflow")); }
    Ok(x)
}

pub fn narrow(x: f64) -> Result<f32> { checked(x as f32, x.is_finite(), x != 0.0) }
pub fn widen(x: f32) -> f64 { x as f64 }

pub fn real(op: &str, a: f32, b: f32) -> Result<f32> {
    let (x, nonzero) = match op {
        "+" => (a + b, false),
        "-" => (a - b, false),
        "*" => (a * b, a != 0.0 && b != 0.0),
        "/" if b == 0.0 && !a.is_nan() => return Err(error("22012", "division by zero")),
        "/" => (a / b, a != 0.0 && !b.is_infinite()),
        _ => return Err(error("42883", "unknown real operation")),
    };
    checked(x, a.is_finite() && b.is_finite(), nonzero)
}
