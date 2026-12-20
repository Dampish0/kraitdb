use super::*;

fn invalid(input: &str) -> SqlError {
    SqlError::new("22P02", format!("invalid input syntax for type numeric: \"{}\"", input))
}

fn unsigned(s: &str) -> (bool, &str) {
    match s.strip_prefix('-') {
        Some(t) => (true, t),
        None => (false, s.strip_prefix('+').unwrap_or(s)),
    }
}

// One separator between digits. Radix prefixes also permit an initial separator.
fn scan(s: &str, base: u32, mut separator_ok: bool, mut accept: impl FnMut(u32)) -> bool {
    if s.is_empty() {
        return false;
    }
    for c in s.chars() {
        if c == '_' && separator_ok {
            separator_ok = false;
        } else if let Some(d) = c.to_digit(base) {
            accept(d);
            separator_ok = true;
        } else {
            return false;
        }
    }
    separator_ok
}

// Accumulate 48-51 bits at a time. Even with a carry the product fits u64.
fn append_chunk(groups: &mut Vec<u16>, factor: u64, mut carry: u64) {
    for g in groups.iter_mut() {
        carry += (*g as u64) * factor;
        *g = (carry % 10000) as u16;
        carry /= 10000;
    }
    while carry > 0 {
        groups.push((carry % 10000) as u16);
        carry /= 10000;
    }
}

fn radix(input: &str, neg: bool, s: &str, base: u32) -> Result<Numeric, SqlError> {
    let mut groups = Vec::new();
    let mut factor = 1u64;
    let mut value = 0u64;
    if !scan(s, base, true, |d| {
        if groups.len() <= 32768 {
            factor *= base as u64;
            value = value * base as u64 + d as u64;
            if factor >= (1u64 << 48) {
                append_chunk(&mut groups, factor, value);
                factor = 1;
                value = 0;
            }
        }
    }) {
        return Err(invalid(input));
    }
    append_chunk(&mut groups, factor, value);
    groups.reverse();
    Numeric::finite(neg, groups.len() as i32 - 1, 0, groups).checked()
}

impl Numeric {
    /// Parse numeric_in syntax. Keep only a bounded window after the first
    /// nonzero digit, even when the input contains arbitrarily many zeroes.
    pub fn parse(input: &str) -> Result<Self, SqlError> {
        let s = input.trim_matches(|c: char| matches!(c, ' ' | '\t' | '\n' | '\r' | '\u{b}' | '\u{c}'));
        if s.eq_ignore_ascii_case("nan") {
            return Ok(Self::empty(Nan));
        }
        let (neg, s) = unsigned(s);
        if s.eq_ignore_ascii_case("inf") || s.eq_ignore_ascii_case("infinity") {
            return Ok(Self::empty(if neg { MinusInf } else { PlusInf }));
        }
        if let Some(rest) = s.strip_prefix('0') {
            for (prefix, base) in [('x', 16), ('X', 16), ('b', 2), ('B', 2), ('o', 8), ('O', 8)] {
                if let Some(body) = rest.strip_prefix(prefix) {
                    return radix(input, neg, body, base);
                }
            }
        }
        let mut parts = s.split(|c| c == 'e' || c == 'E');
        let number = parts.next().unwrap_or("");
        let (whole, frac) = number.split_once('.').unwrap_or((number, ""));
        let mut digits = Vec::new();
        let mut seen = 0i64;
        let mut leading = 0i64;
        let mut before = 0i64;
        for part in [whole, frac] {
            if !part.is_empty() && !scan(part, 10, false, |d| {
                seen += 1;
                if digits.is_empty() && d == 0 {
                    leading += 1;
                } else if digits.len() < 147456 {
                    digits.push(d as u16);
                }
            }) {
                return Err(invalid(input));
            }
            if before == 0 && !whole.is_empty() {
                before = seen;
            }
        }
        if seen == 0 || seen > i32::MAX as i64 {
            return Err(invalid(input));
        }
        let mut exponent = 0i64;
        if let Some(exp) = parts.next() {
            let (minus, body) = unsigned(exp);
            if parts.next().is_some() || !scan(body, 10, false, |d| {
                exponent = (exponent * 10 + d as i64).min(1073741824);
            }) {
                return Err(invalid(input));
            }
            if exponent > 1073741823 {
                return Err(overflow());
            }
            if minus {
                exponent = -exponent;
            }
        }
        let scale = (seen - before - exponent).max(0);
        let point = before + exponent - leading;
        if scale > MAX_SCALE as i64 || (!digits.is_empty() && point > 131072) {
            return Err(overflow());
        }
        if digits.is_empty() {
            return Ok(Self::zero(scale as i32));
        }
        let weight = ((point + 16383) / 4 - 4096) as i32;
        let pad = (weight + 1) * 4 - point as i32;
        let mut groups = Vec::new();
        let mut n = pad;
        let mut g = 0;
        for d in digits {
            g = g * 10 + d;
            n += 1;
            if n == 4 {
                groups.push(g);
                g = 0;
                n = 0;
            }
        }
        while n > 0 && n < 4 {
            g *= 10;
            n += 1;
        }
        groups.push(g);
        Ok(Self::finite(neg, weight, scale as i32, groups))
    }

    /// Plain decimal output with exactly dscale fractional digits.
    pub fn to_string(&self) -> String {
        match self.kind {
            Nan => return String::from("NaN"),
            PlusInf => return String::from("Infinity"),
            MinusInf => return String::from("-Infinity"),
            _ => {}
        }
        let mut s = String::new();
        if self.negative() {
            s.push('-');
        }
        let top = self.weight.max(0);
        s.push_str(&self.at(top).to_string());
        for i in 1..=top + (self.dscale + 3) / 4 {
            let w = top - i;
            if w == -1 {
                s.push('.');
            }
            let g = self.at(w);
            let mut factor = 1000;
            for k in 0..4 {
                if (w + 1) * 4 - k > -self.dscale {
                    s.push((b'0' + ((g / factor) % 10) as u8) as char);
                }
                factor /= 10;
            }
        }
        s
    }

    fn integer(&self, name: &str, min: i64, max: i64) -> Result<i64, SqlError> {
        if !self.is_finite() {
            let what = if self.is_nan() { "NaN" } else { "infinity" };
            return Err(SqlError::new("0A000", format!("cannot convert {} to {}", what, name)));
        }
        let range = || SqlError::new("22003", format!("{} out of range", name));
        let x = self.quantize(0, true);
        let mut n = 0i64;
        for i in 0..=x.weight {
            let d = x.digit(i as usize) as i64;
            n = n.checked_mul(10000).and_then(|v| v.checked_add(if x.negative() { -d } else { d }))
                .ok_or_else(range)?;
        }
        if n < min || n > max { Err(range()) } else { Ok(n) }
    }

    /// SQL smallint, rounded before range checking.
    pub fn to_i16(&self) -> Result<i16, SqlError> {
        self.integer("smallint", i16::MIN as i64, i16::MAX as i64).map(|v| v as i16)
    }

    /// SQL integer.
    pub fn to_i32(&self) -> Result<i32, SqlError> {
        self.integer("integer", i32::MIN as i64, i32::MAX as i64).map(|v| v as i32)
    }

    /// SQL bigint, including the asymmetric negative endpoint.
    pub fn to_i64(&self) -> Result<i64, SqlError> {
        self.integer("bigint", i64::MIN, i64::MAX)
    }

    /// PostgreSQL casts real via FLT_DIG significant digits.
    pub fn from_f32(f: f32) -> Result<Self, SqlError> {
        Self::parse(&format!("{:.5e}", f)).map(|n| n.trim_scale())
    }

    /// PostgreSQL casts double precision via DBL_DIG significant digits.
    pub fn from_f64(f: f64) -> Result<Self, SqlError> {
        Self::parse(&format!("{:.14e}", f)).map(|n| n.trim_scale())
    }

    fn float_error(&self, name: &str) -> SqlError {
        SqlError::new("22003", format!("\"{}\" is out of range for type {}", self.to_string(), name))
    }

    /// SQL real. Parse directly to avoid double rounding.
    pub fn to_f32(&self) -> Result<f32, SqlError> {
        match self.to_string().parse::<f32>() {
            Ok(f) if !self.is_finite() || (f.is_finite() && (f != 0.0 || self.is_zero())) => Ok(f),
            _ => Err(self.float_error("real")),
        }
    }

    /// SQL double precision, reporting nonzero underflow as well as overflow.
    pub fn to_f64(&self) -> Result<f64, SqlError> {
        match self.to_string().parse::<f64>() {
            Ok(f) if !self.is_finite() || (f.is_finite() && (f != 0.0 || self.is_zero())) => Ok(f),
            _ => Err(self.float_error("double precision")),
        }
    }
}
