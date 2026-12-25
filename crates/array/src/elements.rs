//! Primitive adapters for standalone use. Character typmods belong to the caller.
use super::*;

fn invalid(s: &str, ty: &str) -> SqlError {
    SqlError::new("22P02", format!("invalid input syntax for type {}: \"{}\"", ty, s))
}

impl Element for bool {
    const OID: u32 = 16;
    fn input(s: &str) -> Result<Self> {
        match s.trim_matches(codec::space).to_ascii_lowercase().as_str() {
            "t" | "tr" | "tru" | "true" | "1" | "y" | "ye" | "yes" | "on" => Ok(true),
            "f" | "fa" | "fal" | "fals" | "false" | "0" | "n" | "no" | "of" | "off" => Ok(false),
            _ => Err(invalid(s, "boolean")),
        }
    }
    fn output(&self) -> String { String::from(if *self { "t" } else { "f" }) }
    fn send(&self) -> Vec<u8> { vec![*self as u8] }
    fn recv(b: &[u8]) -> Result<Self> {
        match b { [v] => Ok(*v != 0), _ => Err(codec::binary()) }
    }
    fn compare(&self, other: &Self) -> Ordering { self.cmp(other) }
}

fn float_cmp(a: f64, b: f64) -> Ordering {
    a.partial_cmp(&b).unwrap_or_else(|| a.is_nan().cmp(&b.is_nan()))
}

impl Element for i16 {
    const OID: u32 = 21;
    fn input(s: &str) -> Result<Self> { numbers::integer(s, 16).map(|n| n as Self) }
    fn output(&self) -> String { self.to_string() }
    fn send(&self) -> Vec<u8> { self.to_be_bytes().to_vec() }
    fn recv(b: &[u8]) -> Result<Self> {
        Ok(Self::from_be_bytes(b.try_into().map_err(|_| codec::binary())?))
    }
    fn compare(&self, other: &Self) -> Ordering { self.cmp(other) }
}

impl Element for i32 {
    const OID: u32 = 23;
    fn input(s: &str) -> Result<Self> { numbers::integer(s, 32).map(|n| n as Self) }
    fn output(&self) -> String { self.to_string() }
    fn send(&self) -> Vec<u8> { self.to_be_bytes().to_vec() }
    fn recv(b: &[u8]) -> Result<Self> {
        Ok(Self::from_be_bytes(b.try_into().map_err(|_| codec::binary())?))
    }
    fn compare(&self, other: &Self) -> Ordering { self.cmp(other) }
}

impl Element for i64 {
    const OID: u32 = 20;
    fn input(s: &str) -> Result<Self> { numbers::integer(s, 64).map(|n| n as Self) }
    fn output(&self) -> String { self.to_string() }
    fn send(&self) -> Vec<u8> { self.to_be_bytes().to_vec() }
    fn recv(b: &[u8]) -> Result<Self> {
        Ok(Self::from_be_bytes(b.try_into().map_err(|_| codec::binary())?))
    }
    fn compare(&self, other: &Self) -> Ordering { self.cmp(other) }
}

impl Element for f32 {
    const OID: u32 = 700;
    fn input(s: &str) -> Result<Self> { numbers::float4(s) }
    fn output(&self) -> String { numbers::real_out(*self, 1) }
    fn send(&self) -> Vec<u8> { self.to_be_bytes().to_vec() }
    fn recv(b: &[u8]) -> Result<Self> {
        Ok(Self::from_be_bytes(b.try_into().map_err(|_| codec::binary())?))
    }
    fn compare(&self, other: &Self) -> Ordering { float_cmp(*self as f64, *other as f64) }
}

impl Element for f64 {
    const OID: u32 = 701;
    fn input(s: &str) -> Result<Self> { numbers::float8(s) }
    fn output(&self) -> String { numbers::double_out(*self) }
    fn send(&self) -> Vec<u8> { self.to_be_bytes().to_vec() }
    fn recv(b: &[u8]) -> Result<Self> {
        Ok(Self::from_be_bytes(b.try_into().map_err(|_| codec::binary())?))
    }
    fn compare(&self, other: &Self) -> Ordering { float_cmp(*self as f64, *other as f64) }
}

impl Element for String {
    const OID: u32 = 25;
    fn input(s: &str) -> Result<Self> {
        if s.contains('\0') { return Err(error("22021", "invalid byte sequence for encoding \"UTF8\": 0x00")); }
        Ok(s.to_string())
    }
    fn output(&self) -> String { self.clone() }
    fn send(&self) -> Vec<u8> { self.as_bytes().to_vec() }
    fn recv(b: &[u8]) -> Result<Self> {
        Self::input(std::str::from_utf8(b).map_err(|_| error("22021", "invalid byte sequence for encoding \"UTF8\""))?)
    }
    fn compare(&self, other: &Self) -> Ordering { self.cmp(other) }
    fn extra(&self) -> usize { self.len() }
}

/// A `box`'s text, whose arrays separate elements with semicolons.
#[derive(Clone, Debug)]
pub struct Semicolon(pub String);

impl Element for Semicolon {
    const OID: u32 = 603;
    const DELIM: char = ';';
    fn input(s: &str) -> Result<Self> { String::input(s).map(Self) }
    fn output(&self) -> String { self.0.clone() }
    fn send(&self) -> Vec<u8> { self.0.send() }
    fn recv(b: &[u8]) -> Result<Self> { String::recv(b).map(Self) }
    fn compare(&self, other: &Self) -> Ordering { self.0.cmp(&other.0) }
    fn extra(&self) -> usize { self.0.len() }
}

#[derive(Clone, Debug)]
pub struct Varchar(pub String);

impl Element for Varchar {
    const OID: u32 = 1043;
    fn input(s: &str) -> Result<Self> { String::input(s).map(Self) }
    fn output(&self) -> String { self.0.clone() }
    fn send(&self) -> Vec<u8> { self.0.send() }
    fn recv(b: &[u8]) -> Result<Self> { String::recv(b).map(Self) }
    fn compare(&self, other: &Self) -> Ordering {
        self.0.cmp(&other.0)
    }
    fn extra(&self) -> usize { self.0.len() }
}

#[derive(Clone, Debug)]
pub struct Bpchar(pub String);

impl Element for Bpchar {
    const OID: u32 = 1042;
    fn input(s: &str) -> Result<Self> { String::input(s).map(Self) }
    fn output(&self) -> String { self.0.clone() }
    fn send(&self) -> Vec<u8> { self.0.send() }
    fn recv(b: &[u8]) -> Result<Self> { String::recv(b).map(Self) }
    fn compare(&self, other: &Self) -> Ordering {
        self.0.trim_end_matches(' ').cmp(other.0.trim_end_matches(' '))
    }
    fn extra(&self) -> usize { self.0.len() }
}

