//! One scanner for validation, lossless field extraction and normalization.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode { Validate, Extract, Binary }

struct Reader<'a> {
    s: &'a str,
    pos: usize,
    mode: Mode,
}

impl Json {
    /// Validate syntax without forcing escapes into text or numbers into numeric.
    pub fn parse(s: &str) -> Res<Self> {
        let v = read(s, Mode::Validate)?;
        Ok(Self { text: s.to_string(), kind: v.kind() })
    }

    pub(super) fn tree(&self) -> Res<Jsonb> {
        read(&self.text, Mode::Extract)
    }
}

impl Jsonb {
    /// Parse, decode Unicode, check numeric limits and normalize object fields.
    pub fn parse(s: &str) -> Res<Self> {
        read(s, Mode::Binary)
    }
}

fn read(s: &str, mode: Mode) -> Res<Jsonb> {
    let mut r = Reader { s, pos: 0, mode };
    let value = r.value(0)?;
    r.space();
    if r.pos != s.len() { return Err(r.expected("end of input")); }
    Ok(value)
}

fn word(c: u8) -> bool {
    c >= 128 || c.is_ascii_alphanumeric() || c == b'_'
}

impl Reader<'_> {
    fn peek(&self) -> u8 {
        self.s.as_bytes().get(self.pos).copied().unwrap_or(0)
    }

    fn eat(&mut self, c: u8) -> bool {
        if self.peek() != c { return false; }
        self.pos += 1;
        true
    }

    fn space(&mut self) {
        while matches!(self.peek(), b' ' | b'\r' | b'\n' | b'\t') { self.pos += 1; }
    }

    fn part(&self, start: usize) -> &str {
        self.s.get(start..self.pos).unwrap_or_default()
    }

    fn failure(&self, detail: &str) -> SqlError {
        let prefix = self.part(0);
        let line = 1 + prefix.bytes().filter(|b| *b == b'\n').count();
        let mut sample = prefix.rsplit('\n').next().unwrap_or_default();
        let mut omitted = "";
        if sample.len() > 53 {
            let mut start = sample.len() - 50;
            while !sample.is_char_boundary(start) { start += 1; }
            sample = sample.get(start..).unwrap_or_default();
            omitted = "...";
        }
        let end = if self.pos == self.s.len() || matches!(self.peek(), b'\n' | b'\r') {
            ""
        } else { "..." };
        let e = if detail.starts_with("\\u0000") {
            err("22P05", "unsupported Unicode escape sequence")
        } else { err("22P02", "invalid input syntax for type json") };
        e.with_detail(format!("{}\nCONTEXT:  JSON data, line {}: {}{}{}", detail, line, omitted, sample, end))
    }

    fn bad(&self, start: usize) -> SqlError {
        self.failure(&format!("Token \"{}\" is invalid.", self.part(start)))
    }

    // A lexical error takes precedence over a grammar error at the same token.
    fn expected(&mut self, what: &str) -> SqlError {
        let start = self.pos;
        if start == self.s.len() {
            return self.failure("The input string ended unexpectedly.");
        }
        match self.peek() {
            b'"' => if let Err(e) = self.string() { return e; },
            b'[' | b']' | b'{' | b'}' | b':' | b',' => self.pos += 1,
            _ => if let Err(e) = self.atom() { return e; },
        }
        self.failure(&format!("Expected {}, but found \"{}\".", what, self.part(start)))
    }

    fn digits(&mut self) -> bool {
        let start = self.pos;
        while self.peek().is_ascii_digit() { self.pos += 1; }
        self.pos > start
    }

    fn atom(&mut self) -> Res<Value> {
        let start = self.pos;
        if self.peek() == b'-' || self.peek().is_ascii_digit() {
            self.eat(b'-');
            let mut ok = self.eat(b'0') || self.digits();
            if self.eat(b'.') && !self.digits() { ok = false; }
            if self.eat(b'e') || self.eat(b'E') {
                if !self.eat(b'-') { self.eat(b'+'); }
                if !self.digits() { ok = false; }
            }
            if ok && !word(self.peek()) {
                return Ok(Num(if self.mode == Mode::Binary {
                    Numeric::parse(self.part(start))?
                } else { Numeric::from_i64(0) }));
            }
        }
        while word(self.peek()) { self.pos += 1; }
        if self.pos == start && start < self.s.len() { self.pos += 1; }
        match self.part(start) {
            "true" => Ok(Bool(true)),
            "false" => Ok(Bool(false)),
            "null" => Ok(Null),
            _ => Err(self.bad(start)),
        }
    }

    fn hex(&mut self) -> Res<u32> {
        let mut n = 0;
        for _ in 0..4 {
            let c = self.s.get(self.pos..).and_then(|s| s.chars().next());
            if let Some(ch) = c { self.pos += ch.len_utf8(); }
            let d = c.and_then(|ch| ch.to_digit(16)).ok_or_else(||
                self.failure("\"\\u\" must be followed by four hexadecimal digits."))?;
            n = n * 16 + d;
        }
        Ok(n)
    }

    fn string(&mut self) -> Res<String> {
        let start = self.pos;
        self.pos += 1;
        let mut out = String::new();
        let mut high = 0;
        let low_error = "Unicode low surrogate must follow a high surrogate.";
        while self.pos < self.s.len() {
            let from = self.pos;
            if high == 0 {
                while self.peek() >= 32 && !matches!(self.peek(), b'"' | b'\\') {
                    self.pos += 1;
                }
                if self.mode != Mode::Validate { out.push_str(self.part(from)); }
                if self.pos == self.s.len() { break; }
            }
            if high != 0 && !self.s.get(self.pos..).unwrap_or_default().starts_with("\\u") {
                if let Some(c) = self.s.get(self.pos..).and_then(|s| s.chars().next()) {
                    self.pos += c.len_utf8();
                }
                return Err(self.failure(low_error));
            }
            if self.eat(b'"') { return Ok(out); }
            if !self.eat(b'\\') {
                return Err(self.failure(&format!("Character with value 0x{:02x} must be escaped.", self.peek())));
            }
            let Some(ch) = self.s.get(self.pos..).and_then(|s| s.chars().next()) else { break; };
            self.pos += ch.len_utf8();
            let c = match ch {
                '"' | '\\' | '/' => ch,
                'b' => '\x08',
                'f' => '\x0c',
                'n' => '\n',
                'r' => '\r',
                't' => '\t',
                'u' => {
                    let mut n = self.hex()?;
                    if self.mode == Mode::Validate { continue; }
                    if (0xd800..=0xdbff).contains(&n) {
                        if high != 0 {
                            return Err(self.failure("Unicode high surrogate must not follow a high surrogate."));
                        }
                        high = n;
                        continue;
                    }
                    if (0xdc00..=0xdfff).contains(&n) {
                        if high == 0 { return Err(self.failure(low_error)); }
                        n = 65536 + (high - 0xd800) * 1024 + (n - 0xdc00);
                        high = 0;
                    } else if high != 0 { return Err(self.failure(low_error)); }
                    if n == 0 { return Err(self.failure("\\u0000 cannot be converted to text.")); }
                    char::from_u32(n).ok_or_else(|| self.failure(low_error))?
                }
                _ => return Err(self.failure(&format!("Escape sequence \"\\{}\" is invalid.", ch))),
            };
            if self.mode != Mode::Validate { out.push(c); }
        }
        Err(self.bad(start))
    }

    fn value(&mut self, n: usize) -> Res<Jsonb> {
        depth(n)?;
        self.space();
        let start = self.pos;
        let v = match self.peek() {
            b'{' => self.object(n)?,
            b'[' => self.array(n)?,
            b'"' => Str(self.string()?),
            b']' | b'}' | b',' | b':' | 0 => return Err(self.expected("JSON value")),
            _ => self.atom()?,
        };
        Ok(Jsonb { v, span: (start, self.pos) })
    }

    fn array(&mut self, n: usize) -> Res<Value> {
        self.pos += 1;
        self.space();
        let mut a = Vec::new();
        if self.eat(b']') { return Ok(Arr(a)); }
        loop {
            let value = self.value(n + 1)?;
            if self.mode != Mode::Validate { a.push(value); }
            self.space();
            if self.eat(b']') { return Ok(Arr(a)); }
            if !self.eat(b',') { return Err(self.expected("\",\" or \"]\"")); }
        }
    }

    fn object(&mut self, n: usize) -> Res<Value> {
        self.pos += 1;
        self.space();
        let mut o = Vec::new();
        if self.eat(b'}') { return Ok(Obj(o)); }
        let mut want = "string or \"}\"";
        loop {
            self.space();
            if self.peek() != b'"' { return Err(self.expected(want)); }
            let key = self.string()?;
            self.space();
            if !self.eat(b':') { return Err(self.expected("\":\"")); }
            let value = self.value(n + 1)?;
            if self.mode != Mode::Validate { o.push((key, value)); }
            self.space();
            if self.eat(b'}') { break; }
            if !self.eat(b',') { return Err(self.expected("\",\" or \"}\"")); }
            want = "string";
        }
        if self.mode == Mode::Binary { normalize(&mut o); }
        Ok(Obj(o))
    }
}
