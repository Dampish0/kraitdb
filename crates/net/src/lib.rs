//! PostgreSQL Internet and link-layer addresses. The SQL type determines
//! whether to preserve host bits or require a network on input.
use sqlbase::SqlError;
use std::cmp::Ordering;

mod ip;
mod mac;
pub use mac::{MacAddr, MacAddr8};

#[cfg(test)]
mod fixtures;
#[cfg(test)]
mod tests;

type Res<T> = Result<T, SqlError>;

fn invalid(name: &str, s: &str) -> SqlError {
    SqlError::new("22P02", format!("invalid input syntax for type {}: \"{}\"", name, s))
}

fn binary() -> SqlError {
    SqlError::new("22P03", "incorrect binary data format".to_string())
}

fn overflow() -> SqlError {
    SqlError::new("22003", "result is out of range".to_string())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind { Inet, Cidr }

/// IPv4 occupies the low 32 bits. The type tag is deliberately absent:
/// cidr implicitly converts to inet for comparison and arithmetic.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Inet {
    addr: u128,
    bits: u8,
    width: u8,
}

impl Inet {
    pub fn family(self) -> i32 { if self.width == 32 { 4 } else { 6 } }
    pub fn masklen(self) -> i32 { self.bits as i32 }
    pub fn inet_same_family(self, rhs: Self) -> bool { self.width == rhs.width }

    fn max_addr(self) -> u128 { if self.width == 32 { u32::MAX as u128 } else { u128::MAX } }

    fn mask(self, bits: u8) -> u128 {
        if bits == 0 { 0 } else { self.max_addr() << (self.width - bits) & self.max_addr() }
    }

    /// The cidr(inet) cast and network() clear the same bits.
    pub fn network(self) -> Self { Self { addr: self.addr & self.mask(self.bits), ..self } }
    pub fn cidr(self) -> Self { self.network() }

    pub fn netmask(self) -> Self {
        Self { addr: self.mask(self.bits), bits: self.width, ..self }
    }

    pub fn hostmask(self) -> Self { self.netmask().complement() }

    pub fn broadcast(self) -> Self { Self { addr: self.addr | self.hostmask().addr, ..self } }

    pub fn set_masklen(self, bits: i32, kind: Kind) -> Res<Self> {
        if bits < -1 || bits > self.width as i32 {
            return Err(SqlError::new("22023", format!("invalid mask length: {}", bits)));
        }
        let v = Self { bits: if bits == -1 { self.width } else { bits as u8 }, ..self };
        Ok(if kind == Kind::Cidr { v.network() } else { v })
    }

    /// A shared prefix compares before any longer prefix extending it.
    /// Zero padding the network makes its integer order equivalent to
    /// comparing the common bits, with mask length breaking ties.
    fn order(self) -> (u8, u128, u8, u128) {
        (self.width, self.network().addr, self.bits, self.addr)
    }

    /// Ascending unsigned-byte key, including family and host tie-breaks.
    pub fn key(self) -> Vec<u8> {
        let mut bytes = vec![self.width];
        bytes.extend(self.network().octets());
        bytes.push(self.bits);
        bytes.extend(self.octets());
        bytes
    }

    fn octets(self) -> Vec<u8> {
        if self.width == 32 { (self.addr as u32).to_be_bytes().to_vec() }
        else { self.addr.to_be_bytes().to_vec() }
    }

    /// The family byte is PostgreSQL's portable PGSQL_AF_INET or INET6.
    pub fn send(self, kind: Kind) -> Vec<u8> {
        let v = if kind == Kind::Cidr { self.network() } else { self };
        let mut out = vec![if v.width == 32 { 2 } else { 3 }, v.bits, (kind == Kind::Cidr) as u8, v.width / 8];
        out.extend(v.octets());
        out
    }

    /// The destination SQL type controls host-bit validation. Like
    /// PostgreSQL, allow an inet payload for a cidr parameter and vice versa.
    pub fn recv(kind: Kind, bytes: &[u8]) -> Res<Self> {
        let mut parts = bytes.iter().copied();
        let width = match parts.next() {
            Some(2) => 32,
            Some(3) => 128,
            _ => return Err(binary()),
        };
        let bits = parts.next().ok_or_else(binary)?;
        if bits > width || !matches!(parts.next(), Some(0) | Some(1))
            || parts.next() != Some(width / 8) || bytes.len() != 4 + width as usize / 8 {
            return Err(binary());
        }
        let mut addr = 0u128;
        for b in parts { addr = (addr << 8) | b as u128; }
        let v = Self { width, bits, addr };
        if kind == Kind::Cidr && v.network() != v { return Err(binary()); }
        Ok(v)
    }

    pub fn overlaps(self, rhs: Self) -> bool {
        self.inet_same_family(rhs) && (self.addr ^ rhs.addr) & self.mask(self.bits.min(rhs.bits)) == 0
    }

    /// << or <<=, with the arguments reversed for >> or >>=.
    pub fn subnet(self, rhs: Self, inclusive: bool) -> bool {
        (self.bits > rhs.bits || (inclusive && self.bits == rhs.bits)) && self.overlaps(rhs)
    }

    fn require_family(self, rhs: Self, op: &str) -> Res<()> {
        if self.inet_same_family(rhs) { return Ok(()); }
        Err(SqlError::new("22023", format!("cannot {} inet values of different sizes", op)))
    }

    /// The common prefix cannot be longer than either input mask.
    pub fn inet_merge(self, rhs: Self) -> Res<Self> {
        if !self.inet_same_family(rhs) {
            return Err(SqlError::new("22023", "cannot merge addresses from different families".to_string()));
        }
        let mut bits = self.bits.min(rhs.bits);
        while bits > 0 && (self.addr ^ rhs.addr) & self.mask(bits) != 0 { bits -= 1; }
        Ok(Self { bits, ..self }.network())
    }

    pub fn complement(self) -> Self { Self { addr: self.addr ^ self.max_addr(), ..self } }

    pub fn bitand(self, rhs: Self) -> Res<Self> {
        self.require_family(rhs, "AND")?;
        Ok(Self { addr: self.addr & rhs.addr, bits: self.bits.max(rhs.bits), ..self })
    }

    pub fn bitor(self, rhs: Self) -> Res<Self> {
        self.require_family(rhs, "OR")?;
        Ok(Self { addr: self.addr | rhs.addr, bits: self.bits.max(rhs.bits), ..self })
    }

    pub fn add(self, n: i64) -> Res<Self> {
        let delta = n.unsigned_abs() as u128;
        let addr = if n < 0 { self.addr.checked_sub(delta) } else { self.addr.checked_add(delta) };
        let addr = addr.ok_or_else(overflow)?;
        if addr > self.max_addr() { return Err(overflow()); }
        Ok(Self { addr, ..self })
    }

    /// PostgreSQL negates the offset in int8 width, even for INT64_MIN.
    pub fn sub(self, n: i64) -> Res<Self> { self.add(n.wrapping_neg()) }

    pub fn distance(self, rhs: Self) -> Res<i64> {
        self.require_family(rhs, "subtract")?;
        // PostgreSQL forms a two's-complement 128-bit difference and
        // rejects it unless the upper bits sign-extend the int8 result.
        let delta = self.addr.wrapping_sub(rhs.addr) as i128;
        i64::try_from(delta).map_err(|_| overflow())
    }
}

impl Ord for Inet {
    fn cmp(&self, rhs: &Self) -> Ordering { self.order().cmp(&rhs.order()) }
}
impl PartialOrd for Inet {
    fn partial_cmp(&self, rhs: &Self) -> Option<Ordering> { Some(self.cmp(rhs)) }
}
