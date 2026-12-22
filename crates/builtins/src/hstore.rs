//! The hstore extension's value: a set of text keys, each with a text value or
//! NULL. Pairs are kept in PostgreSQL's order, shorter keys first and then by
//! bytes, which is the order every function returns them in.
use super::*;
use std::cmp::Ordering;

pub type Pair = (String, Option<String>);

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Hstore(Vec<Pair>);

fn order(a: &str, b: &str) -> Ordering {
    a.len().cmp(&b.len()).then_with(|| a.as_bytes().cmp(b.as_bytes()))
}

fn eof() -> SqlError { error("42601", "syntax error in hstore: unexpected end of string") }

fn syntax(input: &str, at: usize) -> SqlError {
    let near: String = input.get(at..).unwrap_or("").chars().take(1).collect();
    SqlError::new("42601", format!("syntax error in hstore, near \"{}\" at position {}", near, at))
}

fn space(c: char) -> bool { matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0b' | '\x0c') }

/// PostgreSQL's `hstore_in`, one token at a time.
struct Reader<'a> {
    input: &'a str,
    at: usize,
}

impl Reader<'_> {
    fn peek(&self) -> Option<char> { self.input.get(self.at..).and_then(|s| s.chars().next()) }

    fn next(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.at = self.at.saturating_add(c.len_utf8());
        Some(c)
    }

    fn skip(&mut self) {
        while self.peek().is_some_and(space) { self.next(); }
    }

    /// A quoted or bare word, and whether it was quoted. `None` at the end. A
    /// bare key ends before `=`, a bare value before a comma.
    fn word(&mut self, value: bool) -> Result<Option<(String, bool)>> {
        self.skip();
        let mut out = String::new();
        match self.peek() {
            None => return Ok(None),
            Some('=') if !value => return Err(syntax(self.input, self.at)),
            Some('"') => {
                self.next();
                loop {
                    match self.next() {
                        Some('"') => return Ok(Some((out, true))),
                        Some('\\') => out.push(self.next().ok_or_else(eof)?),
                        Some(c) => out.push(c),
                        None => return Err(eof()),
                    }
                }
            }
            _ => {}
        }
        while let Some(c) = self.peek() {
            if space(c) || c == '=' && !value || c == ',' && value { break; }
            self.next();
            if c == '\\' { out.push(self.next().ok_or_else(eof)?); } else { out.push(c); }
        }
        Ok(Some((out, false)))
    }

    fn expect(&mut self, wanted: char) -> Result<()> {
        match self.peek() {
            Some(c) if c == wanted => { self.next(); Ok(()) }
            Some(_) => Err(syntax(self.input, self.at)),
            None => Err(eof()),
        }
    }
}

fn quoted(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        if c == '"' || c == '\\' { out.push('\\'); }
        out.push(c);
    }
    out.push('"');
}

fn json_string(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\x08' => out.push_str("\\b"),
            '\x0c' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c < ' ' => out.push_str(&format!("\\u{:04x}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Whether the whole of `s` is a number as JSON spells one.
fn number(s: &str) -> bool {
    fn digits(s: &[u8]) -> Option<&[u8]> {
        let n = s.iter().take_while(|b| b.is_ascii_digit()).count();
        if n == 0 { None } else { s.get(n..) }
    }
    let s = s.as_bytes();
    let s = s.strip_prefix(b"-").unwrap_or(s);
    let rest = if let Some(rest) = s.strip_prefix(b"0") { Some(rest) } else { digits(s) };
    let rest = rest.and_then(|r| match r.strip_prefix(b".") { Some(r) => digits(r), None => Some(r) });
    let rest = rest.and_then(|r| match r {
        [b'e' | b'E', r @ ..] => digits(r.strip_prefix(b"+").or_else(|| r.strip_prefix(b"-")).unwrap_or(r)),
        _ => Some(r),
    });
    rest.is_some_and(<[u8]>::is_empty)
}

fn corrupt() -> SqlError { error("08P01", "insufficient data left in message") }

fn word(input: &mut &[u8]) -> Result<i32> {
    let all: &[u8] = input;
    let head = all.get(..4).ok_or_else(corrupt)?;
    let number = head.iter().fold(0u32, |n, &b| (n << 8) | u32::from(b));
    *input = all.get(4..).ok_or_else(corrupt)?;
    Ok(number as i32)
}

fn string(input: &mut &[u8], len: usize) -> Result<String> {
    let bytes = input.get(..len).ok_or_else(corrupt)?;
    *input = input.get(len..).ok_or_else(corrupt)?;
    if bytes.contains(&0) { return Err(error("22021", "invalid byte sequence for encoding \"UTF8\": 0x00")); }
    String::from_utf8(bytes.to_vec()).map_err(|_| error("22021", "invalid byte sequence for encoding \"UTF8\""))
}

impl Hstore {
    /// Sorts the pairs. Of repeated keys the first one stays.
    pub fn new(mut pairs: Vec<Pair>) -> Hstore {
        pairs.sort_by(|a, b| order(&a.0, &b.0));
        pairs.dedup_by(|later, first| later.0 == first.0);
        Hstore(pairs)
    }

    pub fn pairs(&self) -> &[Pair] { &self.0 }

    pub fn into_pairs(self) -> Vec<Pair> { self.0 }

    pub fn len(&self) -> usize { self.0.len() }

    pub fn is_empty(&self) -> bool { self.0.is_empty() }

    /// The bytes of its keys and values.
    pub fn size(&self) -> usize {
        self.0.iter().map(|p| p.0.len().saturating_add(p.1.as_ref().map_or(0, String::len))).fold(0, usize::saturating_add)
    }

    pub fn parse(input: &str) -> Result<Hstore> {
        let mut reader = Reader { input, at: 0 };
        let mut pairs = Vec::new();
        while let Some((key, _)) = reader.word(false)? {
            reader.skip();
            reader.expect('=')?;
            reader.expect('>')?;
            let (value, was_quoted) = reader.word(true)?.ok_or_else(eof)?;
            let null = !was_quoted && value.eq_ignore_ascii_case("null");
            pairs.push((key, (!null).then_some(value)));
            reader.skip();
            if reader.peek().is_none() { break; }
            reader.expect(',')?;
        }
        Ok(Hstore::new(pairs))
    }

    pub fn format(&self) -> String {
        let mut out = String::new();
        for (i, (key, value)) in self.0.iter().enumerate() {
            if i != 0 { out.push_str(", "); }
            quoted(&mut out, key);
            out.push_str("=>");
            match value {
                Some(v) => quoted(&mut out, v),
                None => out.push_str("NULL"),
            }
        }
        out
    }

    /// `hstore_to_json`: every value a string. The loose form leaves a value
    /// that reads as a JSON number unquoted, and takes `t` and `f` as booleans.
    pub fn json(&self, loose: bool) -> String {
        let mut out = String::from("{");
        for (i, (key, value)) in self.0.iter().enumerate() {
            if i != 0 { out.push_str(", "); }
            json_string(&mut out, key);
            out.push_str(": ");
            match value {
                None => out.push_str("null"),
                Some(v) if loose && number(v) => out.push_str(v),
                Some(v) if loose && (v == "t" || v == "f") => out.push_str(if v == "t" { "true" } else { "false" }),
                Some(v) => json_string(&mut out, v),
            }
        }
        out.push('}');
        out
    }

    /// The count of pairs, then each key and value behind its length; -1 is NULL.
    pub fn send(&self) -> Vec<u8> {
        let mut out = (self.0.len() as u32).to_be_bytes().to_vec();
        for (key, value) in &self.0 {
            out.extend_from_slice(&(key.len() as u32).to_be_bytes());
            out.extend_from_slice(key.as_bytes());
            match value {
                Some(v) => {
                    out.extend_from_slice(&(v.len() as u32).to_be_bytes());
                    out.extend_from_slice(v.as_bytes());
                }
                None => out.extend_from_slice(&(-1i32).to_be_bytes()),
            }
        }
        out
    }

    pub fn recv(bytes: &[u8]) -> Result<Hstore> {
        let mut input = bytes;
        let count = word(&mut input)?;
        // Each pair takes at least two lengths, which bounds the count.
        let count = usize::try_from(count).ok().filter(|&n| n <= input.len() / 8)
            .ok_or_else(|| SqlError::new("54000", format!("number of pairs ({}) exceeds the maximum allowed", count)))?;
        let mut pairs = Vec::new();
        for _ in 0..count {
            let n = usize::try_from(word(&mut input)?)
                .map_err(|_| error("22004", "null value not allowed for hstore key"))?;
            let key = string(&mut input, n)?;
            let value = match usize::try_from(word(&mut input)?) {
                Ok(n) => Some(string(&mut input, n)?),
                Err(_) => None,
            };
            pairs.push((key, value));
        }
        if !input.is_empty() { return Err(error("22P03", "incorrect binary data format")); }
        Ok(Hstore::new(pairs))
    }

    fn find(&self, key: &str) -> Option<&Pair> {
        let at = self.0.binary_search_by(|p| order(&p.0, key)).ok()?;
        self.0.get(at)
    }

    pub fn exists(&self, key: &str) -> bool { self.find(key).is_some() }

    pub fn defined(&self, key: &str) -> bool { self.find(key).is_some_and(|p| p.1.is_some()) }

    /// `->`: the key's value, or `None` where it is absent or NULL.
    pub fn get(&self, key: &str) -> Option<&str> { self.find(key)?.1.as_deref() }

    pub fn lookup(&self, key: &str) -> Option<&Option<String>> { self.find(key).map(|p| &p.1) }

    /// `||`: the right side's value wins for a key both have.
    pub fn concat(&self, other: &Hstore) -> Hstore {
        Hstore::new(other.0.iter().chain(&self.0).cloned().collect())
    }

    pub fn filtered(&self, keep: impl Fn(&Pair) -> bool) -> Hstore {
        Hstore(self.0.iter().filter(|p| keep(p)).cloned().collect())
    }

    /// Whether every pair of `other` is here.
    pub fn contains(&self, other: &Hstore) -> bool {
        other.0.iter().all(|p| self.lookup(&p.0) == Some(&p.1))
    }

    /// Bytes that order as PostgreSQL's `hstore_cmp` does: an empty one first,
    /// then the keys and values run together, the count, and the lengths.
    pub fn sort_key(&self) -> Vec<u8> {
        let mut out = vec![u8::from(!self.0.is_empty())];
        for (key, value) in &self.0 {
            for &b in key.as_bytes().iter().chain(value.iter().flat_map(|v| v.as_bytes())) {
                out.push(b);
                if b == 0 { out.push(255); }
            }
        }
        out.extend_from_slice(&[0, 0]);
        out.extend_from_slice(&(self.0.len() as u32).to_be_bytes());
        // PostgreSQL compares its entry words as they lie in memory.
        let mut end = 0u32;
        for (i, (key, value)) in self.0.iter().enumerate() {
            end = end.wrapping_add(key.len() as u32) & 0x3fff_ffff;
            let first = if i == 0 { 0x8000_0000 } else { 0 };
            out.extend_from_slice(&(end | first).to_le_bytes());
            let null = if value.is_none() { 0x4000_0000 } else { 0 };
            end = end.wrapping_add(value.as_ref().map_or(0, |v| v.len() as u32)) & 0x3fff_ffff;
            out.extend_from_slice(&(end | null).to_le_bytes());
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(s: &str) -> String {
        Hstore::parse(s).map(|h| h.format()).unwrap_or_else(|e| e.message)
    }

    #[test]
    fn reads_and_writes() {
        assert!(text("b=>2, a => NULL, cc=>\"NULL\"") == "\"a\"=>NULL, \"b\"=>\"2\", \"cc\"=>\"NULL\"");
        assert!(text("a=>1,a=>2") == "\"a\"=>\"1\"");
        assert!(text("") == "");
        assert!(text("a") == "syntax error in hstore: unexpected end of string");
    }

    #[test]
    fn rejects_bad_binary() {
        let good = Hstore::parse("a=>1, b=>NULL").map(|h| h.send()).unwrap_or_default();
        assert!(Hstore::recv(&good).map(|h| h.len()) == Ok(2));
        for n in 0..good.len() {
            assert!(Hstore::recv(good.get(..n).unwrap_or_default()).is_err());
        }
        assert!(Hstore::recv(&[127, 255, 255, 255]).is_err());
        assert!(Hstore::recv(&[0, 0, 0, 1, 255, 255, 255, 255, 0, 0, 0, 0]).is_err());
    }
}
