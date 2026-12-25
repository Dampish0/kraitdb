//! Row-major PostgreSQL arrays. All constructors check the shape before it becomes observable.
use std::cmp::Ordering;
use sqlbase::SqlError;

mod codec;
mod elements;
mod ops;
pub use elements::{Bpchar, Semicolon, Varchar};
pub use ops::{ArrayAgg, string_to_array, quantify};

#[cfg(test)]
mod tests;

pub type Result<T> = std::result::Result<T, SqlError>;
pub type Dim = (i32, i32); // length, lower bound (wire order)
const MAX: usize = 1_073_741_823;

fn error(code: &'static str, message: &str) -> SqlError {
    SqlError::new(code, message.to_string())
}

fn size() -> SqlError {
    error("54000", "array size exceeds the maximum allowed (134217727)")
}

fn depth() -> SqlError {
    error("54000", "number of array dimensions exceeds the maximum allowed (6)")
}

fn wrong() -> SqlError {
    error("2202E", "wrong number of array subscripts")
}

/// Engine adapters supply type-specific I/O, comparison and extra storage per value.
pub trait Element: Clone {
    const OID: u32;
    const DELIM: char = ',';
    fn input(s: &str) -> Result<Self>;
    fn output(&self) -> String;
    fn send(&self) -> Vec<u8>;
    fn recv(bytes: &[u8]) -> Result<Self>;
    fn compare(&self, other: &Self) -> Ordering;
    fn extra(&self) -> usize { 0 }
    fn quote(s: &str) -> bool {
        s.is_empty() || s.eq_ignore_ascii_case("null") ||
            s.chars().any(|c| c == Self::DELIM || codec::space(c) || matches!(c, '{' | '}' | '"' | '\\'))
    }
}

#[derive(Clone, Debug)]
pub struct Array<T> {
    dims: Vec<Dim>,
    data: Vec<Option<T>>,
}

fn count<T>(dims: &[Dim]) -> Result<usize> {
    if dims.len() > 6 { return Err(depth()); }
    let mut n: usize = if dims.is_empty() { 0 } else { 1 };
    for &(len, lo) in dims {
        if len < 0 { return Err(size()); }
        n = n.checked_mul(len as usize).ok_or_else(size)?;
        if n > MAX / 8 { return Err(size()); }
        if lo.checked_add(len).is_none() {
            return Err(SqlError::new("54000", format!("array lower bound is too large: {}", lo)));
        }
    }
    if n > MAX / std::mem::size_of::<Option<T>>().max(1) { return Err(size()); }
    Ok(n)
}

fn storage<T: Element>(x: &Option<T>) -> usize {
    std::mem::size_of::<Option<T>>().saturating_add(x.as_ref().map_or(0, |v| v.extra()))
}

impl<T: Element> Array<T> {
    pub fn empty() -> Self { Self { dims: Vec::new(), data: Vec::new() } }

    pub fn new(dims: Vec<Dim>, data: Vec<Option<T>>) -> Result<Self> {
        if count::<T>(&dims)? != data.len() { return Err(wrong()); }
        if data.is_empty() { return Ok(Self::empty()); }
        let mut budget = MAX;
        for v in &data { budget = budget.checked_sub(storage(v)).ok_or_else(size)?; }
        Ok(Self { dims, data })
    }

    pub fn fill(x: Option<T>, dims: &[Dim]) -> Result<Self> {
        if dims.len() > 6 {
            return Err(SqlError::new("54000", format!(
                "number of array dimensions ({}) exceeds the maximum allowed (6)", dims.len())));
        }
        let n = count::<T>(dims)?;
        if n == 0 { return Ok(Self::empty()); }
        if n > MAX / storage(&x).max(1) { return Err(size()); }
        Self::new(dims.to_vec(), vec![x; n])
    }

    pub fn shape(&self) -> &[Dim] { &self.dims }
    pub fn unnest(&self) -> std::slice::Iter<'_, Option<T>> { self.data.iter() }
    pub fn cardinality(&self) -> i32 { self.data.len() as i32 }
    pub fn ndims(&self) -> Option<i32> {
        if self.dims.is_empty() { None } else { Some(self.dims.len() as i32) }
    }
    pub fn length(&self, d: i32) -> Option<i32> {
        self.dims.get(d.checked_sub(1)? as usize).map(|p| p.0)
    }
    pub fn lower(&self, d: i32) -> Option<i32> {
        self.dims.get(d.checked_sub(1)? as usize).map(|p| p.1)
    }
    pub fn upper(&self, d: i32) -> Option<i32> {
        self.lower(d)?.checked_add(self.length(d)?.checked_sub(1)?)
    }
    pub fn dims(&self) -> Option<String> {
        self.ndims()?;
        let mut out = String::new();
        for &(len, lo) in &self.dims { out.push_str(&format!("[{}:{}]", lo, lo + (len - 1))); }
        Some(out)
    }

    pub fn generate_subscripts(&self, d: i32, reverse: bool) -> impl Iterator<Item = i32> {
        let lo = self.lower(d).unwrap_or(1);
        let len = self.length(d).unwrap_or(0);
        (0..len).map(move |i| lo + if reverse { len - 1 - i } else { i })
    }

    pub fn compare(&self, other: &Self) -> Ordering {
        for (a, b) in self.data.iter().zip(other.data.iter()) {
            let ord = match (a, b) {
                (Some(x), Some(y)) => x.compare(y),
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                _ => Ordering::Equal,
            };
            if ord != Ordering::Equal { return ord; }
        }
        self.data.len().cmp(&other.data.len())
            .then(self.dims.len().cmp(&other.dims.len()))
            .then(self.dims.iter().map(|p| p.0).cmp(other.dims.iter().map(|p| p.0)))
            .then(self.dims.iter().map(|p| p.1).cmp(other.dims.iter().map(|p| p.1)))
    }

    /// The end marker precedes any item. Within an item, even a zero byte follows its terminator.
    pub fn key(&self, encode: impl Fn(&T) -> Vec<u8>) -> Vec<u8> {
        let mut out = Vec::new();
        for item in &self.data {
            if let Some(x) = item {
                out.push(1);
                for b in encode(x) { out.push(1); out.push(b); }
                out.push(0);
            } else { out.push(2); }
        }
        out.push(0);
        out.push(self.dims.len() as u8);
        for &(len, _) in &self.dims { out.extend_from_slice(&len.to_be_bytes()); }
        for &(_, lo) in &self.dims { out.extend_from_slice(&((lo as u32) ^ 0x80000000).to_be_bytes()); }
        out
    }
}

impl<T: Element> PartialEq for Array<T> {
    fn eq(&self, other: &Self) -> bool { self.compare(other) == Ordering::Equal }
}
impl<T: Element> PartialOrd for Array<T> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> { Some(self.compare(other)) }
}
mod numbers;
#[cfg(test)]
mod fixtures;
