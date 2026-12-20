//! Array literals and protocol values share the checked constructor.
use super::*;

pub(super) fn space(c: char) -> bool { c.is_ascii_whitespace() || c == '\u{b}' }

struct Parser<'a, T> {
    raw: &'a str,
    chars: std::iter::Peekable<std::str::Chars<'a>>,
    data: Vec<Option<T>>,
    budget: usize,
}

impl<T: Element> Parser<'_, T> {
    fn bad(&self) -> SqlError {
        SqlError::new("22P02", format!("malformed array literal: \"{}\"", self.raw))
    }

    fn unexpected_end(&self) -> SqlError {
        self.bad().with_detail("Unexpected end of input.".to_string())
    }

    fn skip(&mut self) {
        while self.chars.peek().map_or(false, |c| space(*c)) { self.chars.next(); }
    }

    fn eat(&mut self, c: char) -> bool {
        if self.chars.peek() != Some(&c) { return false; }
        self.chars.next();
        true
    }

    fn number(&mut self) -> Result<i32> {
        let neg = self.eat('-');
        if !neg { self.eat('+'); }
        let mut n = 0i32;
        let mut seen = false;
        while let Some(d) = self.chars.peek().and_then(|c| c.to_digit(10)) {
            seen = true;
            self.chars.next();
            n = n.checked_mul(10).and_then(|v| v.checked_add(if neg { -(d as i32) } else { d as i32 }))
                .ok_or_else(|| error("54000", "array bound is out of integer range"))?;
        }
        if !seen { return Err(self.bad()); }
        Ok(n)
    }

    fn bounds(&mut self) -> Result<Vec<Dim>> {
        self.skip();
        let mut dims = Vec::new();
        while self.eat('[') {
            if dims.len() >= 6 { return Err(depth()); }
            let n = self.number()?;
            let (lo, hi) = if self.eat(':') { (n, self.number()?) } else { (1, n) };
            if !self.eat(']') { return Err(self.bad()); }
            if hi < lo { return Err(error("2202E", "upper bound cannot be less than lower bound")); }
            if hi == i32::MAX { return Err(error("54000", "array upper bound is too large: 2147483647")); }
            let len = hi.checked_sub(lo).and_then(|v| v.checked_add(1)).ok_or_else(size)?;
            dims.push((len, lo));
            self.skip();
        }
        if !dims.is_empty() && !self.eat('=') { return Err(self.bad()); }
        self.skip();
        Ok(dims)
    }

    /// Keep internal spaces and escaped trailing spaces. A single escape disables NULL recognition.
    fn atom(&mut self) -> Result<Option<T>> {
        let quoted = self.eat('"');
        let mut escaped = false;
        let mut s = String::new();
        let mut end = 0;
        loop {
            let c = self.chars.peek().copied().ok_or_else(|| self.unexpected_end())?;
            if !quoted && (c == T::DELIM || c == '}') { break; }
            self.chars.next();
            if c == '\\' {
                escaped = true;
                s.push(self.chars.next().ok_or_else(|| self.unexpected_end())?);
            } else if quoted && c == '"' {
                return T::input(&s).map(Some);
            } else if !quoted && matches!(c, '{' | '"') {
                return Err(self.bad());
            } else {
                s.push(c);
                if space(c) { continue; }
            }
            end = s.len();
        }
        if end == 0 { return Err(self.bad()); }
        let text = s.get(..end).ok_or_else(|| self.bad())?;
        if !escaped && text.eq_ignore_ascii_case("NULL") { Ok(None) } else { T::input(text).map(Some) }
    }

    fn level(&mut self, nesting: usize) -> Result<Vec<Dim>> {
        if nesting >= 6 { return Err(depth()); }
        if !self.eat('{') { return Err(self.bad()); }
        self.skip();
        if self.eat('}') { return Ok(vec![(0, 1)]); }
        let mut shape = Vec::new();
        let mut len = 0i32;
        loop {
            self.skip();
            let child = if self.chars.peek() == Some(&'{') {
                self.level(nesting + 1)?
            } else {
                let v = self.atom()?;
                self.budget = self.budget.checked_sub(storage(&v).max(8)).ok_or_else(size)?;
                self.data.push(v);
                Vec::new()
            };
            if len > 0 && child != shape {
                return Err(self.bad().with_detail(String::from(
                    "Multidimensional arrays must have sub-arrays with matching dimensions.")));
            }
            shape = child;
            len = len.checked_add(1).ok_or_else(size)?;
            self.skip();
            if self.eat('}') { break; }
            if self.chars.peek().is_none() { return Err(self.unexpected_end()); }
            if !self.eat(T::DELIM) { return Err(self.bad()); }
        }
        shape.insert(0, (len, 1));
        Ok(shape)
    }
}

pub(super) fn binary() -> SqlError { error("22P03", "invalid binary representation for array") }

fn take<'a>(input: &mut &'a [u8], n: usize) -> Result<&'a [u8]> {
    let part = input.get(..n).ok_or_else(binary)?;
    *input = input.get(n..).ok_or_else(binary)?;
    Ok(part)
}

fn word(input: &mut &[u8]) -> Result<i32> {
    Ok(i32::from_be_bytes(take(input, 4)?.try_into().map_err(|_| binary())?))
}

impl<T: Element> Array<T> {
    pub fn input(raw: &str) -> Result<Self> {
        let mut p = Parser { raw, chars: raw.chars().peekable(), data: Vec::new(), budget: MAX };
        let bounds = p.bounds()?;
        let shape = p.level(0)?;
        p.skip();
        if p.chars.next().is_some() { return Err(p.bad()); }
        if bounds.is_empty() { return Self::new(shape, p.data); }
        if !bounds.iter().map(|d| d.0).eq(shape.iter().map(|d| d.0)) {
            return Err(p.bad().with_detail(String::from("Specified array dimensions do not match array contents.")));
        }
        Self::new(bounds, p.data)
    }

    pub fn output(&self) -> String {
        if self.data.is_empty() { return String::from("{}"); }
        let mut out = String::new();
        if self.dims.iter().any(|d| d.1 != 1) {
            if let Some(s) = self.dims() { out.push_str(&s); out.push('='); }
        }
        let mut items = self.unnest();
        write_level::<T>(&mut out, &self.dims, &mut items);
        out
    }

    pub fn send(&self) -> Result<Vec<u8>> {
        self.send_with(T::OID, |x| Ok(x.send()))
    }

    /// The SQL engine resolves a scalar OID at bind time.
    pub fn send_with(&self, oid: u32, encode: impl Fn(&T) -> Result<Vec<u8>>) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        out.extend_from_slice(&(self.dims.len() as i32).to_be_bytes());
        out.extend_from_slice(&(self.data.iter().any(Option::is_none) as i32).to_be_bytes());
        out.extend_from_slice(&oid.to_be_bytes());
        for &(len, lo) in &self.dims {
            out.extend_from_slice(&len.to_be_bytes());
            out.extend_from_slice(&lo.to_be_bytes());
        }
        for item in &self.data {
            if out.len() > MAX - 4 { return Err(size()); }
            if let Some(x) = item {
                let bytes = encode(x)?;
                if bytes.len() > MAX - 4 - out.len() { return Err(size()); }
                out.extend_from_slice(&(bytes.len() as i32).to_be_bytes());
                out.extend_from_slice(&bytes);
            } else { out.extend_from_slice(&(-1i32).to_be_bytes()); }
        }
        Ok(out)
    }

    /// Validate dimensions and minimum payload before allocating any element storage.
    pub fn recv(input: &[u8]) -> Result<Self> {
        Self::recv_with(input, T::OID, T::recv)
    }

    pub fn recv_with(mut input: &[u8], oid: u32, decode: impl Fn(&[u8]) -> Result<T>) -> Result<Self> {
        if input.len() > MAX { return Err(size()); }
        let rank = word(&mut input)?;
        if rank > 6 { return Err(depth()); }
        if rank < 0 || !matches!(word(&mut input)?, 0 | 1) || word(&mut input)? as u32 != oid {
            return Err(binary());
        }
        let mut dims = Vec::new();
        for _ in 0..rank { dims.push((word(&mut input)?, word(&mut input)?)); }
        let n = count::<T>(&dims)?;
        if n > input.len() / 4 { return Err(binary()); }
        let mut data = Vec::new();
        let mut budget = MAX;
        for _ in 0..n {
            let len = word(&mut input)?;
            let v = match len {
                -1 => None,
                v if v < 0 => return Err(binary()),
                _ => Some(decode(take(&mut input, len as usize)?)?),
            };
            budget = budget.checked_sub(storage(&v)).ok_or_else(size)?;
            data.push(v);
        }
        if !input.is_empty() { return Err(binary()); }
        Self::new(dims, data)
    }
}

/// Shape is private and has at most six levels.
fn write_level<T: Element>(out: &mut String, dims: &[Dim], items: &mut std::slice::Iter<'_, Option<T>>) {
    if let Some((&(len, _), rest)) = dims.split_first() {
        out.push('{');
        for i in 0..len {
            if i != 0 { out.push(T::DELIM); }
            write_level(out, rest, items);
        }
        out.push('}');
    } else if let Some(Some(v)) = items.next() {
        let s = v.output();
        if !T::quote(&s) { out.push_str(&s); return; }
        out.push('"');
        for c in s.chars() {
            if matches!(c, '"' | '\\') { out.push('\\'); }
            out.push(c);
        }
        out.push('"');
    } else { out.push_str("NULL"); }
}
