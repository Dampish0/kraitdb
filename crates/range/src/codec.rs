use super::*;

pub(super) fn space(c: char) -> bool { c.is_ascii_whitespace() || c == '\u{b}' }

fn malformed(s: &str, detail: &str, multi: bool) -> SqlError {
    let noun = if multi { "multirange" } else { "range" };
    SqlError::new("22P02", format!("malformed {} literal: \"{}\"", noun, s))
        .with_detail(detail.to_string())
}

const END: &str = "Unexpected end of input.";

fn empty_prefix(s: &str) -> bool {
    s.get(..5).map_or(false, |s| s.eq_ignore_ascii_case("empty"))
}

/// Missing and quoted-empty fields are different. Quotes may appear
/// within a token and a doubled quote denotes a literal quote.
fn field(chars: &mut std::iter::Peekable<std::str::Chars<'_>>, s: &str) -> Res<(Option<String>, char)> {
    let mut quoted = false;
    let mut present = false;
    let mut out = String::new();
    while let Some(c) = chars.next() {
        match c {
            ',' | ')' | ']' if !quoted => return Ok((if present { Some(out) } else { None }, c)),
            '\\' => out.push(chars.next().ok_or_else(|| malformed(s, END, false))?),
            '"' if quoted && chars.peek() == Some(&'"') => { chars.next(); out.push('"'); }
            '"' => quoted = !quoted,
            _ => out.push(c),
        }
        present = true;
    }
    Err(malformed(s, END, false))
}

fn quote(s: &str) -> String {
    if !s.is_empty() && !s.chars().any(|c| space(c) || "[](),\"\\".contains(c)) {
        return s.to_string();
    }
    let mut out = String::from("\"");
    for c in s.chars() {
        if c == '"' || c == '\\' { out.push(c); }
        out.push(c);
    }
    out.push('"');
    out
}

/// Consume one length-prefixed payload. No allocation uses an untrusted
/// count, and truncated or negative lengths never advance past the end.
fn take<'a>(input: &mut &'a [u8], n: usize) -> Res<&'a [u8]> {
    let bytes = input.get(..n).ok_or_else(binary)?;
    *input = input.get(n..).ok_or_else(binary)?;
    Ok(bytes)
}

fn length(input: &mut &[u8]) -> Res<usize> {
    let data: [u8; 4] = take(input, 4)?.try_into().map_err(|_| binary())?;
    usize::try_from(i32::from_be_bytes(data)).map_err(|_| binary())
}

fn payload<'a>(input: &mut &'a [u8]) -> Res<&'a [u8]> {
    let n = length(input)?;
    take(input, n)
}

fn put_length(out: &mut Vec<u8>, n: usize) -> Res<()> {
    let n = i32::try_from(n).map_err(|_| err("54000", "range payload too large"))?;
    out.extend_from_slice(&n.to_be_bytes());
    Ok(())
}

impl<T: Subtype> Range<T> {
    pub fn parse(s: &str) -> Res<Self> { Self::parse_in(s, Session::new(Zone::UTC, 0)?) }

    pub fn parse_in(s: &str, session: Session) -> Res<Self> {
        Self::parse_with(s, &|text| T::parse_in(text, session))
    }

    /// Parse with the subtype's input function, for a subtype that only the
    /// database knows.
    pub fn parse_with(s: &str, input: &dyn Fn(&str) -> Res<T>) -> Res<Self> {
        let text = s.trim_matches(space);
        let bad = |msg: &str| malformed(s, msg, false);
        if empty_prefix(text) {
            if text.len() != 5 { return Err(bad("Junk after \"empty\" key word.")); }
            return Ok(Self::empty());
        }
        let mut chars = text.chars().peekable();
        let li = match chars.next() {
            Some('[') => true,
            Some('(') => false,
            _ => return Err(bad("Missing left parenthesis or bracket.")),
        };
        let (lo, comma) = field(&mut chars, s)?;
        if comma != ',' { return Err(bad("Missing comma after lower bound.")); }
        let (hi, end) = field(&mut chars, s)?;
        if end == ',' { return Err(bad("Too many commas.")); }
        if chars.next().is_some() { return Err(bad("Junk after right parenthesis or bracket.")); }
        let parse = |v: Option<String>| match v {
            Some(text) => input(&text).map(Some),
            None => Ok(None),
        };
        Self::make(parse(lo)?, parse(hi)?, li, end == ']')
    }

    pub fn format(&self, zone: Zone) -> String {
        if self.empty { return "empty".to_string(); }
        let show = |v: &T| quote(&v.format(zone));
        format!("{}{},{}{}", if self.lo.inc { '[' } else { '(' },
            self.lower().map(show).unwrap_or_default(), self.upper().map(show).unwrap_or_default(),
            if self.hi.inc { ']' } else { ')' })
    }

    pub fn send(&self) -> Res<Vec<u8>> {
        if self.empty { return Ok(vec![1]); }
        let flags = (self.lo.inc as u8) * 2 | (self.hi.inc as u8) * 4
            | (self.lower_inf() as u8) * 8 | (self.upper_inf() as u8) * 16;
        let mut out = vec![flags];
        for v in [self.lower(), self.upper()].iter().flatten() {
            let bytes = v.send();
            put_length(&mut out, bytes.len())?;
            out.extend(bytes);
        }
        Ok(out)
    }

    pub fn recv(bytes: &[u8]) -> Res<Self> { Self::recv_with(bytes, &|data| T::recv(data)) }

    pub fn recv_with(bytes: &[u8], input: &dyn Fn(&[u8]) -> Res<T>) -> Res<Self> {
        let (&flags, mut rest) = bytes.split_first().ok_or_else(binary)?;
        if flags == 1 && rest.is_empty() { return Ok(Self::empty()); }
        if flags & !30 != 0 || flags & 10 == 10 || flags & 20 == 20 { return Err(binary()); }
        let lo = if flags & 8 == 0 { Some(input(payload(&mut rest)?)?) } else { None };
        let hi = if flags & 16 == 0 { Some(input(payload(&mut rest)?)?) } else { None };
        if !rest.is_empty() { return Err(binary()); }
        Self::make(lo, hi, flags & 2 != 0, flags & 4 != 0)
    }
}

/// Find a component boundary without decoding its escapes twice.
fn component(s: &str, whole: &str) -> Res<usize> {
    if empty_prefix(s) { return Ok(5); }
    if !s.starts_with('[') && !s.starts_with('(') {
        return Err(malformed(whole, "Expected range start.", true));
    }
    let mut escaped = false;
    let mut quoted = false;
    for (i, c) in s.char_indices() {
        if escaped { escaped = false; continue; }
        match c {
            '\\' => escaped = true,
            '"' => quoted = !quoted,
            ')' | ']' if !quoted => return Ok(i + 1),
            _ => {}
        }
    }
    Err(malformed(whole, END, true))
}

impl<T: Subtype> Multirange<T> {
    pub fn parse(s: &str) -> Res<Self> { Self::parse_in(s, Session::new(Zone::UTC, 0)?) }

    pub fn parse_in(s: &str, session: Session) -> Res<Self> {
        Self::parse_with(s, &|text| T::parse_in(text, session))
    }

    pub fn parse_with(s: &str, input: &dyn Fn(&str) -> Res<T>) -> Res<Self> {
        let bad = |msg: &str| malformed(s, msg, true);
        let mut rest = s.trim_matches(space).strip_prefix('{')
            .ok_or_else(|| bad("Missing left brace."))?.trim_start_matches(space);
        let mut parts = Vec::new();
        if !rest.starts_with('}') {
            loop {
                if rest.is_empty() { return Err(bad(END)); }
                let n = component(rest, s)?;
                parts.push(Range::parse_with(rest.get(..n).ok_or_else(|| bad(END))?, input)?);
                rest = rest.get(n..).ok_or_else(|| bad(END))?.trim_start_matches(space);
                if rest.starts_with('}') { break; }
                if rest.is_empty() { return Err(bad(END)); }
                rest = rest.strip_prefix(',').ok_or_else(|| bad("Expected comma or end of multirange."))?
                    .trim_start_matches(space);
            }
        }
        if rest != "}" { return Err(bad("Junk after closing right brace.")); }
        Ok(Self::new(parts))
    }

    pub fn format(&self, zone: Zone) -> String {
        let mut out = String::from("{");
        for (i, r) in self.parts.iter().enumerate() {
            if i != 0 { out.push(','); }
            out.push_str(&r.format(zone));
        }
        out.push('}');
        out
    }

    pub fn send(&self) -> Res<Vec<u8>> {
        let mut out = Vec::new();
        put_length(&mut out, self.parts.len())?;
        for r in &self.parts {
            let bytes = r.send()?;
            put_length(&mut out, bytes.len())?;
            out.extend(bytes);
        }
        Ok(out)
    }

    pub fn recv(bytes: &[u8]) -> Res<Self> { Self::recv_with(bytes, &|data| T::recv(data)) }

    pub fn recv_with(mut bytes: &[u8], input: &dyn Fn(&[u8]) -> Res<T>) -> Res<Self> {
        let n = length(&mut bytes)?;
        if n > bytes.len() / 5 { return Err(binary()); }
        let mut parts = Vec::new();
        for _ in 0..n { parts.push(Range::recv_with(payload(&mut bytes)?, input)?); }
        if !bytes.is_empty() { return Err(binary()); }
        Ok(Self::new(parts))
    }
}
