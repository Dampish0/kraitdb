//! Byte strings. Escape encoding for encode() leaves ASCII controls except NUL alone.
//! The escape display mode instead octal-escapes everything outside printable ASCII.
use super::*;
use std::cmp::Ordering;

const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn hex(bytes: &[u8]) -> String {
    let mut out = String::new();
    for &b in bytes { out.push_str(&format!("{:02x}", b)); }
    out
}

fn ws(c: char) -> bool { matches!(c, ' ' | '\n' | '\t' | '\r') }

fn unhex(s: &str) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    let mut chars = s.chars();
    let digit = |c: char| c.to_digit(16).ok_or_else(||
        SqlError::new("22023", format!("invalid hexadecimal digit: \"{}\"", c)));
    while let Some(c) = chars.next() {
        if ws(c) { continue; }
        let hi = digit(c)?;
        let lo = digit(chars.next().ok_or_else(|| error("22023", "invalid hexadecimal data: odd number of digits"))?)?;
        data.push((hi * 16 + lo) as u8);
    }
    Ok(data)
}

fn escape(bytes: &[u8], display: bool) -> String {
    let mut out = String::new();
    for &b in bytes {
        if b == b'\\' { out.push_str("\\\\"); }
        else if b == 0 || b >= 128 || (display && !(32..127).contains(&b)) {
            out.push_str(&format!("\\{:03o}", b));
        } else { out.push(b as char); }
    }
    out
}

fn unescape(s: &str) -> Result<Vec<u8>> {
    let bad = || error("22P02", "invalid input syntax for type bytea");
    let mut out = Vec::new();
    let mut bytes = s.bytes();
    while let Some(b) = bytes.next() {
        if b != b'\\' { out.push(b); continue; }
        let first = bytes.next().ok_or_else(bad)?;
        if first == b'\\' { out.push(first); continue; }
        if !(b'0'..=b'3').contains(&first) { return Err(bad()); }
        let mut v = first - b'0';
        for _ in 0..2 {
            let digit = bytes.next().ok_or_else(bad)?;
            if !(b'0'..=b'7').contains(&digit) { return Err(bad()); }
            v = v * 8 + (digit - b'0');
        }
        out.push(v);
    }
    Ok(out)
}

fn base64(bytes: &[u8]) -> String {
    let mut out = String::new();
    for (i, group) in bytes.chunks(3).enumerate() {
        let mut acc = 0u32;
        for &b in group { acc = (acc << 8) | b as u32; }
        acc <<= (3 - group.len()) * 8;
        for j in 0..4 {
            let k = ((acc >> (18 - j * 6)) & 63) as usize;
            out.push(if j > group.len() { '=' } else { ALPHABET.get(k).copied().unwrap_or(0) as char });
        }
        if group.len() == 3 && i % 19 == 18 { out.push('\n'); }
    }
    out
}

fn unbase64(s: &str) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut count = 0;
    let mut pad = 0;
    let mut acc = 0u32;
    for c in s.chars() {
        if ws(c) { continue; }
        acc <<= 6;
        if c == '=' {
            if count < 2 { return Err(error("22023", "unexpected \"=\" while decoding base64 sequence")); }
            if pad == 0 { pad = 4 - count; }
        } else {
            let k = ALPHABET.iter().position(|&b| b as char == c).ok_or_else(||
                SqlError::new("22023", format!("invalid symbol \"{}\" found while decoding base64 sequence", c)))?;
            acc |= k as u32;
        }
        count += 1;
        if count == 4 {
            out.push((acc >> 16) as u8);
            if pad < 2 { out.push((acc >> 8) as u8); }
            if pad == 0 { out.push(acc as u8); }
            count = 0;
            acc = 0;
            pad = 0;
        }
    }
    if count != 0 { return Err(error("22023", "invalid base64 end sequence")); }
    Ok(out)
}

fn unknown(fmt: &str) -> SqlError { SqlError::new("22023", format!("unrecognized encoding: \"{}\"", fmt)) }

pub fn encode(bytes: &[u8], fmt: &str) -> Result<String> {
    let text = match fmt.to_ascii_lowercase().as_str() {
        "hex" => { check(bytes.len().saturating_mul(2))?; hex(bytes) }
        "escape" => escape(bytes, false),
        "base64" => base64(bytes),
        _ => return Err(unknown(fmt)),
    };
    check(text.len())?;
    Ok(text)
}

pub fn decode(s: &str, fmt: &str) -> Result<Vec<u8>> {
    match fmt.to_ascii_lowercase().as_str() {
        "hex" => unhex(s),
        "escape" => unescape(s),
        "base64" => unbase64(s),
        _ => Err(unknown(fmt)),
    }
}

pub fn input(s: &str) -> Result<Vec<u8>> {
    if let Some(body) = s.strip_prefix("\\x") { unhex(body) } else { unescape(s) }
}
pub fn output(b: &[u8], as_hex: bool) -> String {
    if as_hex { format!("\\x{}", hex(b)) } else { escape(b, true) }
}
pub fn send(b: &[u8]) -> Vec<u8> { b.to_vec() }
pub fn recv(b: &[u8]) -> Result<Vec<u8>> { check(b.len())?; Ok(b.to_vec()) }
pub fn compare(a: &[u8], b: &[u8]) -> Ordering { a.cmp(b) }
pub fn length(b: &[u8]) -> i32 { b.len() as i32 }
pub fn octet_length(b: &[u8]) -> i32 { length(b) }
pub fn bit_length(b: &[u8]) -> Result<i32> {
    length(b).checked_mul(8).ok_or_else(|| error("22003", "integer out of range"))
}
pub fn concat(a: &[u8], b: &[u8]) -> Result<Vec<u8>> {
    check(a.len().saturating_add(b.len()))?;
    let mut out = a.to_vec();
    out.extend_from_slice(b);
    Ok(out)
}

fn index(b: &[u8], i: i64, bit: bool) -> Result<usize> {
    let n = (b.len() as i64).saturating_mul(if bit { 8 } else { 1 });
    if i < 0 || i >= n {
        return Err(SqlError::new("2202E", format!("index {} out of valid range, 0..{}", i, n - 1)));
    }
    Ok(if bit { (i / 8) as usize } else { i as usize })
}

pub fn get_byte(b: &[u8], i: i32) -> Result<i32> {
    let k = index(b, i as i64, false)?;
    Ok(b.get(k).copied().unwrap_or(0) as i32)
}

pub fn set_byte(b: &[u8], i: i32, x: i32) -> Result<Vec<u8>> {
    let k = index(b, i as i64, false)?;
    let mut out = b.to_vec();
    if let Some(v) = out.get_mut(k) { *v = x as u8; }
    Ok(out)
}

pub fn get_bit(b: &[u8], i: i64) -> Result<i32> {
    let k = index(b, i, true)?;
    Ok(((b.get(k).copied().unwrap_or(0) >> (i % 8)) & 1) as i32)
}

pub fn set_bit(b: &[u8], i: i64, x: i32) -> Result<Vec<u8>> {
    let k = index(b, i, true)?;
    if x != 0 && x != 1 { return Err(error("22023", "new bit must be 0 or 1")); }
    let mask = 1u8 << (i % 8);
    let mut out = b.to_vec();
    if let Some(v) = out.get_mut(k) { *v = if x == 1 { *v | mask } else { *v & !mask }; }
    Ok(out)
}

pub fn substring(b: &[u8], start: i32, len: Option<i32>) -> Result<Vec<u8>> {
    let pos = start as i64 - 1;
    let end = match len {
        Some(n) if n < 0 => return Err(substring_error()),
        Some(n) => (pos + n as i64).max(0) as usize,
        None => b.len(),
    };
    Ok(b.get(pos.max(0) as usize..end.min(b.len())).unwrap_or(&[]).to_vec())
}

pub fn overlay(b: &[u8], new: &[u8], start: i32, len: Option<i32>) -> Result<Vec<u8>> {
    let (a,z) = overlay_bounds(start, len.unwrap_or(length(new)))?;
    let prefix = b.get(..a).unwrap_or(b);
    let suffix = b.get(z..).unwrap_or(&[]);
    concat(&concat(prefix, new)?, suffix)
}

pub fn position(b: &[u8], part: &[u8]) -> i32 {
    if part.is_empty() { return 1; }
    b.windows(part.len()).position(|v| v == part).map_or(0, |i| (i + 1) as i32)
}

pub fn trim(mut b: &[u8], set: &[u8], left: bool, right: bool) -> Vec<u8> {
    if left {
        while let Some((x, rest)) = b.split_first() {
            if !set.contains(x) { break; }
            b = rest;
        }
    }
    if right {
        while let Some((x, rest)) = b.split_last() {
            if !set.contains(x) { break; }
            b = rest;
        }
    }
    b.to_vec()
}

fn encoding(name: &str) -> Result<()> {
    match name.to_ascii_uppercase().replace("-", "").replace("_", "").as_str() {
        "UTF8" | "UNICODE" | "SQLASCII" => Ok(()),
        _ => Err(SqlError::new("22023", format!("invalid encoding name \"{}\"", name))),
    }
}

pub fn convert_to(s: &str, name: &str) -> Result<Vec<u8>> {
    encoding(name)?;
    if s.contains('\0') { return Err(bad_utf8(&[0])); }
    Ok(s.as_bytes().to_vec())
}

fn bad_utf8(b: &[u8]) -> SqlError {
    let n = match b.first().copied() {
        Some(0xc0..=0xdf) => 2,
        Some(0xe0..=0xef) => 3,
        Some(0xf0..=0xf7) => 4,
        _ => 1,
    };
    let mut msg = String::from("invalid byte sequence for encoding \"UTF8\":");
    for &v in b.iter().take(n) {
        if v == 0 && !msg.ends_with(':') { break; }
        msg.push_str(&format!(" 0x{:02x}", v));
    }
    SqlError::new("22021", msg)
}

pub fn convert_from(b: &[u8], name: &str) -> Result<String> {
    encoding(name)?;
    let nul = b.iter().position(|&v| v == 0);
    if nul.is_some() && name.to_ascii_uppercase().replace("_", "").replace("-", "") == "SQLASCII" {
        return Err(error("22021", "invalid byte sequence for encoding \"SQL_ASCII\": 0x00"));
    }
    match std::str::from_utf8(b) {
        Err(e) if nul.map_or(true, |i| i > e.valid_up_to()) =>
            Err(bad_utf8(b.get(e.valid_up_to()..).unwrap_or(&[]))),
        Ok(s) if nul.is_none() => Ok(s.to_string()),
        _ => Err(bad_utf8(&[0])),
    }
}
