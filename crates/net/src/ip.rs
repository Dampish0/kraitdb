use super::*;

/// Decimal fields only. IPv6 rejects even a redundant leading zero.
fn decimal(s: &str, strict: bool) -> Option<u8> {
    if s.is_empty() || (strict && s.len() > 1 && s.starts_with('0')) { return None; }
    let mut v = 0u8;
    for c in s.chars() {
        v = v.checked_mul(10)?.checked_add(c.to_digit(10)? as u8)?;
    }
    Some(v)
}

fn dotted(s: &str, embedded: bool) -> Option<(u32, u8)> {
    let mut addr = 0u32;
    let mut n = 0u8;
    for field in s.split('.') {
        if n == 4 { return None; }
        addr = (addr << 8) | decimal(field, embedded)? as u32;
        n += 1;
    }
    Some((addr << (32 - n * 8), n))
}

fn ipv4(s: &str, mask: Option<u8>, kind: Kind) -> Option<Inet> {
    let (addr, n) = if kind == Kind::Inet {
        dotted(s.strip_suffix('.').unwrap_or(s), false)?
    } else if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        if hex.is_empty() || hex.len() > 8 { return None; }
        let mut addr = 0u32;
        for c in hex.chars() { addr = (addr << 4) | c.to_digit(16)?; }
        (addr << (32 - 4 * hex.len()), (hex.len() as u8 + 1) / 2)
    } else {
        dotted(s, false)?
    };
    let bits = if kind == Kind::Inet {
        let b = mask.unwrap_or(32);
        if b / 8 > n { return None; }
        b
    } else {
        // With no mask, cidr infers the network class but retains
        // explicitly supplied octets. 224 alone denotes multicast.
        let class = match addr >> 24 {
            0..=127 => 8,
            128..=191 => 16,
            192..=223 => 24,
            224 if n == 1 => 4,
            224..=239 => 8,
            _ => 32,
        };
        mask.unwrap_or(if class == 4 { 4 } else { class.max(n * 8) })
    };
    Some(Inet { addr: addr as u128, width: 32, bits })
}

/// Decode one side of ::, allowing dotted decimal only at the very end.
fn words(s: &str, last: bool) -> Option<(u128, u8)> {
    let mut addr = 0u128;
    let mut n = 0u8;
    if s.is_empty() { return Some((addr, n)); }
    let mut fields = s.split(':').peekable();
    while let Some(field) = fields.next() {
        if n == 8 || field.is_empty() { return None; }
        if last && fields.peek().is_none() && field.contains('.') && n <= 6 {
            let (tail, _) = dotted(field, true)?;
            return Some(((addr << 32) | tail as u128, n + 2));
        }
        if field.len() > 4 { return None; }
        let mut word = 0u16;
        for c in field.chars() { word = (word << 4) | c.to_digit(16)? as u16; }
        addr = (addr << 16) | word as u128;
        n += 1;
    }
    Some((addr, n))
}

fn ipv6(s: &str, bits: u8) -> Option<Inet> {
    let addr = if let Some((a, b)) = s.split_once("::") {
        let (left, n) = words(a, false)?;
        let (right, m) = words(b, true)?;
        if n + m >= 8 { return None; }
        if n == 0 { right } else { (left << (16 * (8 - n))) | right }
    } else {
        let (v, n) = words(s, true)?;
        if n != 8 { return None; }
        v
    };
    Some(Inet { addr, bits, width: 128 })
}

fn v4_text(addr: u32, count: usize) -> String {
    let mut out = String::new();
    for b in addr.to_be_bytes().iter().take(count) {
        if !out.is_empty() { out.push('.'); }
        out.push_str(&b.to_string());
    }
    out
}

/// Compress the first longest run. abbrev(cidr) works on the significant
/// words only and will also compress a single zero word.
fn v6_text(addr: u128, bits: usize, short: bool) -> String {
    if bits == 0 { return "::".to_string(); }
    let prefix = addr >> 32;
    if bits > 96 && (prefix == 65535 || (prefix == 0 && addr > 65535)) {
        let lead = if prefix == 0 { "::" } else { "::ffff:" };
        return format!("{}{}", lead, v4_text(addr as u32, ((bits - 96 + 7) / 8).max(2)));
    }
    let n = (bits + 15) / 16;
    let word = |i: usize| (addr >> (16 * (7 - i))) as u16;
    let (mut start, mut len, mut run) = (0, 0, 0);
    for i in 0..n {
        run = if word(i) == 0 { run + 1 } else { 0 };
        if run > len {
            len = run;
            start = i + 1 - len;
        }
    }
    if !short && len == 1 { len = 0; }
    let mut out = String::new();
    for i in 0..n {
        if i >= start && i < start + len {
            if i == start { out.push_str("::"); }
        } else {
            if i != 0 && !out.ends_with(':') { out.push(':'); }
            out.push_str(&format!("{:x}", word(i)));
        }
    }
    out
}

impl Inet {
    pub fn parse(kind: Kind, s: &str) -> Res<Self> {
        let error = || invalid(if kind == Kind::Inet { "inet" } else { "cidr" }, s);
        let v6 = s.contains(':');
        let (host, bits) = match s.split_once('/') {
            Some((h, m)) => (h, Some(decimal(m, v6).ok_or_else(error)?)),
            None => (s, None),
        };
        let v = if v6 { ipv6(host, bits.unwrap_or(128)) } else { ipv4(host, bits, kind) };
        let v = v.ok_or_else(error)?;
        if v.bits > v.width { return Err(error()); }
        if kind == Kind::Cidr && v.network() != v {
            return Err(SqlError::new("22P02", format!("invalid cidr value: \"{}\"", s))
                .with_detail("Value has bits set to right of mask.".to_string()));
        }
        Ok(v)
    }

    pub fn host(self) -> String {
        if self.width == 32 { v4_text(self.addr as u32, 4) } else { v6_text(self.addr, 128, false) }
    }

    /// The explicit text cast always includes the mask.
    pub fn text(self) -> String { format!("{}/{}", self.host(), self.bits) }

    pub fn format(self, kind: Kind) -> String {
        if kind == Kind::Cidr { self.network().text() }
        else if self.bits == self.width { self.host() }
        else { self.text() }
    }

    pub fn abbrev(self, kind: Kind) -> String {
        if kind == Kind::Inet { return self.format(kind); }
        let v = self.network();
        let host = if v.width == 32 {
            v4_text(v.addr as u32, ((v.bits as usize + 7) / 8).max(1))
        } else {
            v6_text(v.addr, v.bits as usize, true)
        };
        format!("{}/{}", host, v.bits)
    }
}
