use super::*;
use datetime::{Kind, Temporal};
use numeric::Numeric;

fn integer(s: &str, name: &str) -> Res<i64> {
    let bad = || SqlError::new("22P02", format!("invalid input syntax for type {}: \"{}\"", name, s));
    let large = || SqlError::new("22003", format!("value \"{}\" is out of range for type {}", s, name));
    let text = s.trim_matches(codec::space);
    let negative = text.starts_with('-');
    let body = text.strip_prefix('-').or_else(|| text.strip_prefix('+')).unwrap_or(text);
    let (radix, digits) = match body.get(..2) {
        Some("0x") | Some("0X") => (16, body.get(2..).ok_or_else(bad)?),
        Some("0o") | Some("0O") => (8, body.get(2..).ok_or_else(bad)?),
        Some("0b") | Some("0B") => (2, body.get(2..).ok_or_else(bad)?),
        _ => (10, body),
    };
    let mut value = 0i64;
    let mut separator = radix == 10;
    if digits.is_empty() { return Err(bad()); }
    for c in digits.chars() {
        if c == '_' && !separator {
            separator = true;
            continue;
        }
        let d = c.to_digit(radix).ok_or_else(bad)? as i64;
        separator = false;
        value = value.checked_mul(radix as i64)
            .and_then(|v| v.checked_add(if negative { -d } else { d })).ok_or_else(large)?;
    }
    if separator { return Err(bad()); }
    if name == "integer" && i32::try_from(value).is_err() { return Err(large()); }
    Ok(value)
}

impl Subtype for i32 {
    fn parse_in(s: &str, _session: Session) -> Res<Self> { Ok(integer(s, "integer")? as Self) }
    fn format(&self, _zone: Zone) -> String { self.to_string() }
    fn send(&self) -> Vec<u8> { self.to_be_bytes().to_vec() }
    fn recv(bytes: &[u8]) -> Res<Self> {
        let data: [u8; 4] = bytes.try_into().map_err(|_| binary())?;
        Ok(Self::from_be_bytes(data))
    }
    fn key(&self) -> Vec<u8> { (*self ^ Self::MIN).to_be_bytes().to_vec() }
    fn canonical(self, inc: bool, lower: bool) -> Res<(Self, bool)> {
        if inc == lower { return Ok((self, inc)); }
        let next = self.checked_add(1).ok_or_else(|| err("22003", "integer out of range"))?;
        Ok((next, lower))
    }
    fn subtype_diff(&self, rhs: &Self) -> Res<Option<f64>> { Ok(Some(*self as f64 - *rhs as f64)) }
}

impl Subtype for i64 {
    fn parse_in(s: &str, _session: Session) -> Res<Self> { Ok(integer(s, "bigint")? as Self) }
    fn format(&self, _zone: Zone) -> String { self.to_string() }
    fn send(&self) -> Vec<u8> { self.to_be_bytes().to_vec() }
    fn recv(bytes: &[u8]) -> Res<Self> {
        let data: [u8; 8] = bytes.try_into().map_err(|_| binary())?;
        Ok(Self::from_be_bytes(data))
    }
    fn key(&self) -> Vec<u8> { (*self ^ Self::MIN).to_be_bytes().to_vec() }
    fn canonical(self, inc: bool, lower: bool) -> Res<(Self, bool)> {
        if inc == lower { return Ok((self, inc)); }
        let next = self.checked_add(1).ok_or_else(|| err("22003", "bigint out of range"))?;
        Ok((next, lower))
    }
    fn subtype_diff(&self, rhs: &Self) -> Res<Option<f64>> { Ok(Some(*self as f64 - *rhs as f64)) }
}

impl Subtype for Numeric {
    fn parse_in(s: &str, _session: Session) -> Res<Self> { Numeric::parse(s) }
    fn format(&self, _zone: Zone) -> String { self.to_string() }
    fn send(&self) -> Vec<u8> { Numeric::send(self) }
    fn recv(bytes: &[u8]) -> Res<Self> { Numeric::recv(bytes) }
    fn key(&self) -> Vec<u8> { Numeric::key(self) }
    fn subtype_diff(&self, rhs: &Self) -> Res<Option<f64>> { Ok(Some(self.sub(rhs)?.to_f64()?)) }
}

// Temporal's key is the signed count with the sign bit inverted.
fn count(v: Temporal) -> f64 { (i128::from_be_bytes(v.key()) ^ i128::MIN) as f64 }

/// Restrict Temporal to Kind::Date before accepting it as a bound.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Date(Temporal);

impl Date {
    pub fn new(v: Temporal) -> Res<Self> {
        if v.kind() != Kind::Date { return Err(err("42804", "wrong range subtype")); }
        Ok(Self(v))
    }
    pub fn value(self) -> Temporal { self.0 }
}

impl Subtype for Date {
    fn parse_in(s: &str, session: Session) -> Res<Self> {
        Self::new(session.parse(Kind::Date, s)?)
    }
    fn format(&self, zone: Zone) -> String { self.0.format(zone) }
    fn send(&self) -> Vec<u8> { self.0.send() }
    fn recv(bytes: &[u8]) -> Res<Self> { Self::new(Temporal::recv(Kind::Date, bytes)?) }
    fn key(&self) -> Vec<u8> { self.0.key().to_vec() }
    fn canonical(self, inc: bool, lower: bool) -> Res<(Self, bool)> {
        if inc == lower || !self.0.isfinite() { return Ok((self, inc)); }
        Ok((Self(self.0.add_days(1)?), lower))
    }
    fn subtype_diff(&self, rhs: &Self) -> Res<Option<f64>> {
        Ok(Some((count(self.0) - count(rhs.0))))
    }
}

/// Restrict Temporal to Kind::Timestamp before accepting it as a bound.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Timestamp(Temporal);

impl Timestamp {
    pub fn new(v: Temporal) -> Res<Self> {
        if v.kind() != Kind::Timestamp { return Err(err("42804", "wrong range subtype")); }
        Ok(Self(v))
    }
    pub fn value(self) -> Temporal { self.0 }
}

impl Subtype for Timestamp {
    fn parse_in(s: &str, session: Session) -> Res<Self> {
        Self::new(session.parse(Kind::Timestamp, s)?)
    }
    fn format(&self, zone: Zone) -> String { self.0.format(zone) }
    fn send(&self) -> Vec<u8> { self.0.send() }
    fn recv(bytes: &[u8]) -> Res<Self> { Self::new(Temporal::recv(Kind::Timestamp, bytes)?) }
    fn key(&self) -> Vec<u8> { self.0.key().to_vec() }
    fn subtype_diff(&self, rhs: &Self) -> Res<Option<f64>> {
        Ok(Some((count(self.0) - count(rhs.0)) / 1_000_000.0))
    }
}

/// Restrict Temporal to Kind::Timestamptz before accepting it as a bound.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Timestamptz(Temporal);

impl Timestamptz {
    pub fn new(v: Temporal) -> Res<Self> {
        if v.kind() != Kind::Timestamptz { return Err(err("42804", "wrong range subtype")); }
        Ok(Self(v))
    }
    pub fn value(self) -> Temporal { self.0 }
}

impl Subtype for Timestamptz {
    fn parse_in(s: &str, session: Session) -> Res<Self> {
        Self::new(session.parse(Kind::Timestamptz, s)?)
    }
    fn format(&self, zone: Zone) -> String { self.0.format(zone) }
    fn send(&self) -> Vec<u8> { self.0.send() }
    fn recv(bytes: &[u8]) -> Res<Self> { Self::new(Temporal::recv(Kind::Timestamptz, bytes)?) }
    fn key(&self) -> Vec<u8> { self.0.key().to_vec() }
    fn subtype_diff(&self, rhs: &Self) -> Res<Option<f64>> {
        Ok(Some((count(self.0) - count(rhs.0)) / 1_000_000.0))
    }
}

pub type Int4Range = Range<i32>;
pub type Int4Multirange = Multirange<i32>;

pub type Int8Range = Range<i64>;
pub type Int8Multirange = Multirange<i64>;

pub type NumRange = Range<Numeric>;
pub type NumMultirange = Multirange<Numeric>;

pub type DateRange = Range<Date>;
pub type DateMultirange = Multirange<Date>;

pub type TsRange = Range<Timestamp>;
pub type TsMultirange = Multirange<Timestamp>;

pub type TstzRange = Range<Timestamptz>;
pub type TstzMultirange = Multirange<Timestamptz>;
