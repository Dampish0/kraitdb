//! Bounded TLS vectors. Consuming a sub-vector cannot read into its sibling.
use super::*;

pub fn take<'a>(s: &mut &'a [u8], n: usize) -> T<&'a [u8]> {
    let v = s.get(..n).ok_or(DECODE)?;
    *s = s.get(n..).ok_or(DECODE)?;
    Ok(v)
}

pub fn byte(s: &mut &[u8]) -> T<u8> {
    let (&b, rest) = s.split_first().ok_or(DECODE)?;
    *s = rest;
    Ok(b)
}

pub fn word(s: &mut &[u8]) -> T<u16> {
    Ok(u16::from_be_bytes([byte(s)?,byte(s)?]))
}

pub fn vector<'a>(s: &mut &'a [u8], width: u8) -> T<&'a [u8]> {
    let mut n = 0usize;
    for _ in 0..width { n = (n << 8) | byte(s)? as usize; }
    take(s,n)
}

pub fn end(s: &[u8]) -> T<()> {
    if s.is_empty() { Ok(()) } else { Err(DECODE) }
}

pub fn only(mut s: &[u8], width: u8) -> T<&[u8]> {
    let v = vector(&mut s,width)?;
    end(s)?;
    Ok(v)
}

pub fn put(out: &mut Vec<u8>, id: u16) { out.extend_from_slice(&id.to_be_bytes()); }

pub fn wrap(out: &mut Vec<u8>, width: u8, data: &[u8]) -> T<()> {
    if width > 3 || data.len() >= (1usize << (8 * width)) { return Err(INTERNAL); }
    for i in (0..width).rev() { out.push((data.len() >> (8 * i)) as u8); }
    out.extend_from_slice(data);
    Ok(())
}

pub fn message(kind: u8, data: &[u8]) -> T<Vec<u8>> {
    let mut out = vec![kind];
    wrap(&mut out,3,data)?;
    Ok(out)
}

pub fn extension(out: &mut Vec<u8>, id: u16, data: &[u8]) -> T<()> {
    put(out,id);
    wrap(out,2,data)
}

pub type Extensions<'a> = std::collections::BTreeMap<u16,&'a [u8]>;

pub fn extensions(input: &[u8]) -> T<Extensions<'_>> {
    let mut s = only(input,2)?;
    let mut map = Extensions::new();
    while !s.is_empty() {
        let id = word(&mut s)?;
        let value = vector(&mut s,2)?;
        if map.insert(id,value).is_some() || (id == 41 && !s.is_empty()) { return Err(INVALID); }
    }
    Ok(map)
}
