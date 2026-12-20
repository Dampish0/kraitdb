//! UUID values are in network order, so the wire bytes also form the btree key.
use super::*;
use std::io::Read;
use std::cmp::Ordering;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Uuid([u8; 16]);

impl Uuid {
    pub fn input(s: &str) -> Result<Self> {
        let bad = || SqlError::new("22P02", format!("invalid input syntax for type uuid: \"{}\"", s));
        let body = if let Some(t) = s.strip_prefix('{') { t.strip_suffix('}').ok_or_else(bad)? } else { s };
        let mut it = body.chars().peekable();
        let mut out = [0u8; 16];
        for (i, b) in out.iter_mut().enumerate() {
            if i != 0 && i % 2 == 0 && it.peek() == Some(&'-') { it.next(); }
            for _ in 0..2 {
                let v = it.next().and_then(|c| c.to_digit(16)).ok_or_else(bad)?;
                *b = (*b << 4) | v as u8;
            }
        }
        if it.next().is_some() { return Err(bad()); }
        Ok(Self(out))
    }

    pub fn output(&self) -> String {
        let mut out = String::new();
        for (i, b) in self.0.iter().enumerate() {
            if matches!(i, 4 | 6 | 8 | 10) { out.push('-'); }
            out.push_str(&format!("{:02x}", b));
        }
        out
    }

    pub fn compare(&self, rhs: &Self) -> Ordering { self.0.iter().cmp(rhs.0.iter()) }
    pub fn key(&self) -> [u8; 16] { self.0 }
    pub fn send(&self) -> [u8; 16] { self.0 }
    pub fn recv(b: &[u8]) -> Result<Self> {
        Ok(Self(b.try_into().map_err(|_| error("22P03", "invalid binary representation for uuid"))?))
    }

    pub fn extract_version(&self) -> Option<i16> {
        if self.0.get(8)? & 0xc0 == 0x80 { Some((self.0.get(6)? >> 4) as i16) } else { None }
    }

    /// The reference extracts timestamps only from RFC variant v1 values.
    /// Return microseconds relative to the Unix epoch, dropping the 100ns remainder.
    pub fn extract_timestamp(&self) -> Option<i64> {
        if self.extract_version()? != 1 { return None; }
        let mut ticks = 0i64;
        for i in [6,7,4,5,0,1,2,3] {
            ticks = (ticks << 8) | *self.0.get(i)? as i64;
        }
        Some((ticks & 0x0fff_ffff_ffff_ffff) / 10 - 12_219_292_800_000_000)
    }
}

pub trait Entropy {
    fn fill(&mut self, b: &mut [u8]) -> Result<()>;
}

pub struct Urandom;

impl Entropy for Urandom {
    fn fill(&mut self, b: &mut [u8]) -> Result<()> {
        std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(b))
            .map_err(|_| error("XX000", "could not generate random values"))
    }
}

pub fn random_with(source: &mut impl Entropy) -> Result<Uuid> {
    let mut b = [0u8; 16];
    source.fill(&mut b)?;
    if let Some(v) = b.get_mut(6) { *v = (*v & 15) | 0x40; }
    if let Some(v) = b.get_mut(8) { *v = (*v & 63) | 0x80; }
    Ok(Uuid(b))
}

pub fn gen_random_uuid() -> Result<Uuid> { random_with(&mut Urandom) }
