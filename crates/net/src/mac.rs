use super::*;

fn space(c: char) -> bool { c.is_ascii_whitespace() || c == '\u{b}' }

/// macaddr uses six hexadecimal conversions. A separator after every
/// octet permits wide fields, while compact groups consume two places.
fn scan(input: &str, sep: char, group: usize) -> Option<(u64, bool)> {
    let mut s = input.trim_matches(space);
    let mut addr = 0u64;
    let mut bad = false;
    for i in 0..6 {
        if i > 0 && i % group == 0 { s = s.strip_prefix(sep)?; }
        s = s.trim_start_matches(space);
        let mut width = if group == 1 { usize::MAX } else { 2 };
        let neg = s.starts_with('-');
        if neg || s.starts_with('+') {
            s = s.get(1..)?;
            width -= 1;
        }
        let prefix = width >= 2 && (s.starts_with("0x") || s.starts_with("0X"));
        if prefix { s = s.get(2..)?; width -= 2; }
        let mut n = 0usize;
        let mut v = 0u32;
        for c in s.chars().take(width) {
            if let Some(d) = c.to_digit(16) {
                v = v.saturating_mul(16).saturating_add(d);
                n += 1;
            } else { break; }
        }
        if n == 0 && !prefix { return None; }
        s = s.get(n..)?;
        bad |= v > 255 || (neg && v != 0);
        addr = (addr << 8) | v as u64;
    }
    if s.is_empty() { Some((addr, bad)) } else { None }
}

impl MacAddr {
    pub fn parse(s: &str) -> Res<Self> {
        for (sep, group) in [(':',1), ('-',1), (':',3), ('-',3), ('.',2), ('-',2), (' ',6)] {
            if let Some((addr, bad)) = scan(s, sep, group) {
                if bad {
                    return Err(SqlError::new("22003", format!("invalid octet value in \"macaddr\" value: \"{}\"", s)));
                }
                return Ok(Self(addr));
            }
        }
        Err(invalid("macaddr", s))
    }

    /// PostgreSQL expands a 48-bit address by inserting ff:fe.
    pub fn expand(self) -> MacAddr8 {
        MacAddr8(((self.0 >> 24) << 40) | (0xfffeu64 << 24) | (self.0 & 0xffffff))
    }
}

impl MacAddr8 {
    /// Consume pairs with an optional, consistent separator. PostgreSQL
    /// stops when fewer than two input bytes remain for the next pair.
    pub fn parse(input: &str) -> Res<Self> {
        let error = || invalid("macaddr8", input);
        let mut s = input.trim_matches(space);
        let mut sep = None;
        let mut bytes = Vec::new();
        while s.len() >= 2 {
            if bytes.len() == 8 { return Err(error()); }
            let mut chars = s.chars();
            let a = chars.next().and_then(|c| c.to_digit(16)).ok_or_else(error)?;
            let b = chars.next().and_then(|c| c.to_digit(16)).ok_or_else(error)?;
            bytes.push((a * 16 + b) as u8);
            s = s.get(2..).ok_or_else(error)?;
            if let Some(c) = s.chars().next() {
                if matches!(c, ':' | '-' | '.') {
                    if sep.is_some() && sep != Some(c) { return Err(error()); }
                    sep = Some(c);
                    s = s.get(1..).ok_or_else(error)?;
                }
            }
        }
        Self::recv(&bytes).map_err(|_| error())
    }

    pub fn macaddr8_set7bit(self) -> Self { Self(self.0 | (2u64 << 56)) }
}

fn display(bytes: &[u8]) -> String {
    let mut out = String::new();
    for b in bytes {
        if !out.is_empty() { out.push(':'); }
        out.push_str(&format!("{:02x}", b));
    }
    out
}

/// 48-bit address in network order. The wire bytes are also the btree key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct MacAddr(u64);

impl MacAddr {
    pub fn recv(bytes: &[u8]) -> Res<Self> {
        if bytes.len() != 6 { return Err(binary()); }
        let mut v = 0u64;
        for b in bytes { v = (v << 8) | *b as u64; }
        Ok(Self(v))
    }

    pub fn send(self) -> Vec<u8> { self.0.to_be_bytes().get(2..).unwrap_or_default().to_vec() }
    pub fn format(self) -> String { display(&self.send()) }
    pub fn key(self) -> Vec<u8> { self.send() }
    pub fn trunc(self) -> Self { Self(self.0 & 0xffffff000000) }
    pub fn bitand(self, rhs: Self) -> Self { Self(self.0 & rhs.0) }
    pub fn bitor(self, rhs: Self) -> Self { Self(self.0 | rhs.0) }
    pub fn complement(self) -> Self { Self(self.0 ^ 0xffffffffffff) }
}

/// 64-bit address in network order. The wire bytes are also the btree key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct MacAddr8(u64);

impl MacAddr8 {
    pub fn recv(bytes: &[u8]) -> Res<Self> {
        if bytes.len() == 6 { return Ok(MacAddr::recv(bytes)?.expand()); }
        if bytes.len() != 8 { return Err(binary()); }
        let mut v = 0u64;
        for b in bytes { v = (v << 8) | *b as u64; }
        Ok(Self(v))
    }

    pub fn send(self) -> Vec<u8> { self.0.to_be_bytes().to_vec() }
    pub fn format(self) -> String { display(&self.send()) }
    pub fn key(self) -> Vec<u8> { self.send() }
    pub fn trunc(self) -> Self { Self(self.0 & 0xffffff0000000000) }
    pub fn bitand(self, rhs: Self) -> Self { Self(self.0 & rhs.0) }
    pub fn bitor(self, rhs: Self) -> Self { Self(self.0 | rhs.0) }
    pub fn complement(self) -> Self { Self(!self.0) }
}
