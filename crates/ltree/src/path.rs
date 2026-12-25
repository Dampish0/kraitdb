//! A label path, and the functions that cut, join and compare paths.
use super::*;
use builtins::hash::{lookup3, lookup3_seeded};
use std::cmp::Ordering;

/// Labels joined by dots, already checked. The empty string has no labels.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct Ltree(String);

fn too_many(count: usize) -> SqlError {
    SqlError::new("54000", format!("number of ltree labels ({}) exceeds the maximum allowed ({})", count, MAX_LEVELS))
}

fn syntax(at: usize) -> SqlError { SqlError::new("42601", format!("ltree syntax error at character {}", at)) }

fn positions() -> SqlError { error("22023", "invalid positions") }

impl Ltree {
    pub fn parse(input: &str) -> Result<Ltree> {
        if input.is_empty() { return Ok(Ltree::default()); }
        let count = input.bytes().filter(|b| *b == b'.').count().saturating_add(1);
        if count > MAX_LEVELS { return Err(too_many(count)); }
        let mut length = 0usize;
        let mut at = 0usize;
        for c in input.chars() {
            at = at.saturating_add(1);
            if label_char(c) {
                length = length.saturating_add(1);
            } else if c == '.' && length > 0 {
                if length > MAX_LABEL { return Err(label_too_long(length, at)); }
                length = 0;
            } else {
                return Err(syntax(at));
            }
        }
        if length == 0 {
            return Err(error("42601", "ltree syntax error").with_detail("Unexpected end of input.".to_string()));
        }
        if length > MAX_LABEL { return Err(label_too_long(length, at.saturating_add(1))); }
        Ok(Ltree(input.to_string()))
    }

    pub fn as_str(&self) -> &str { &self.0 }

    pub fn labels(&self) -> impl Iterator<Item = &str> { self.0.split('.').filter(|l| !l.is_empty()) }

    pub fn nlevel(&self) -> usize { self.labels().count() }

    /// Label by label, each by its bytes; a path sorts before what extends it.
    pub fn compare(&self, other: &Ltree) -> Ordering { self.labels().cmp(other.labels()) }

    /// Bytes that sort as the paths do.
    /// No key is the start of another: a zero ends it.
    pub fn sort_key(&self) -> Vec<u8> {
        self.0.bytes().map(|b| if b == b'.' { 1 } else { b }).chain(std::iter::once(0)).collect()
    }

    /// Whether `self` is `other` or one of its ancestors.
    pub fn is_ancestor_of(&self, other: &Ltree) -> bool {
        let mut theirs = other.labels();
        self.labels().all(|l| theirs.next() == Some(l))
    }

    /// The labels from `start` to before `end`, both already within reach.
    fn slice(&self, start: usize, end: usize) -> Ltree {
        let labels: Vec<&str> = self.labels().skip(start).take(end.saturating_sub(start)).collect();
        Ltree(labels.join("."))
    }

    /// `subltree(path, start, end)`.
    pub fn subltree(&self, start: i32, end: i32) -> Result<Ltree> {
        let count = self.nlevel();
        let start = usize::try_from(start).map_err(|_| positions())?;
        let end = usize::try_from(end).map_err(|_| positions())?;
        if start >= count || start > end { return Err(positions()); }
        Ok(self.slice(start, end.min(count)))
    }

    /// `subpath(path, offset [, length])`: a negative offset counts from the
    /// end, a negative length leaves that many labels off the end.
    pub fn subpath(&self, offset: i32, length: Option<i32>) -> Result<Ltree> {
        let count = i32::try_from(self.nlevel()).unwrap_or(i32::MAX);
        let len = length.unwrap_or(0);
        let mut start = offset;
        let mut end = start.wrapping_add(len);
        for _ in 0..2 {
            if start < 0 {
                start = count.wrapping_add(start);
                end = start.wrapping_add(len);
            }
        }
        if len < 0 {
            end = count.wrapping_add(len);
        } else if len == 0 {
            end = if length.is_some() { start } else { i32::MAX };
        }
        self.subltree(start, end)
    }

    /// `index(path, part [, offset])`: where `part` first occurs, or -1.
    pub fn index(&self, part: &Ltree, offset: i32) -> i32 {
        let mine: Vec<&str> = self.labels().collect();
        let theirs: Vec<&str> = part.labels().collect();
        if mine.is_empty() || theirs.is_empty() { return -1; }
        let from = if offset >= 0 {
            usize::try_from(offset).unwrap_or(usize::MAX)
        } else {
            mine.len().saturating_sub(usize::try_from(offset.unsigned_abs()).unwrap_or(usize::MAX))
        };
        // The search of Knuth, Morris and Pratt: linear, whatever the labels.
        let mut fail: Vec<usize> = vec![0];
        let mut k = 0usize;
        for label in theirs.iter().skip(1) {
            while k > 0 && theirs.get(k) != Some(label) {
                k = k.checked_sub(1).and_then(|i| fail.get(i)).copied().unwrap_or(0);
            }
            if theirs.get(k) == Some(label) { k = k.saturating_add(1); }
            fail.push(k);
        }
        let mut matched = 0usize;
        for (at, label) in mine.iter().enumerate().skip(from) {
            while matched > 0 && theirs.get(matched) != Some(label) {
                matched = matched.checked_sub(1).and_then(|i| fail.get(i)).copied().unwrap_or(0);
            }
            if theirs.get(matched) == Some(label) { matched = matched.saturating_add(1); }
            if matched == theirs.len() {
                return i32::try_from(at.saturating_add(1).saturating_sub(matched)).unwrap_or(-1);
            }
        }
        -1
    }

    /// `||`.
    pub fn concat(&self, other: &Ltree) -> Result<Ltree> {
        let count = self.nlevel().saturating_add(other.nlevel());
        if count > MAX_LEVELS { return Err(too_many(count)); }
        if self.0.is_empty() { return Ok(other.clone()); }
        if other.0.is_empty() { return Ok(self.clone()); }
        Ok(Ltree(format!("{}.{}", self.0, other.0)))
    }

    /// `hash_ltree`.
    pub fn hash32(&self) -> i32 {
        self.labels().fold(1u32, |h, l| h.wrapping_mul(31).wrapping_add(lookup3(l.as_bytes()))) as i32
    }

    /// `hash_ltree_extended`.
    pub fn hash64(&self, seed: i64) -> i64 {
        self.labels().fold(1u64, |h, l| h.wrapping_mul(31).wrapping_add(lookup3_seeded(l.as_bytes(), seed as u64))) as i64
    }

    pub fn send(&self) -> Vec<u8> { version_one(&self.0) }

    pub fn recv(bytes: &[u8]) -> Result<Ltree> { Ltree::parse(versioned(bytes, "ltree")?) }
}

/// The longest proper ancestor that all paths share. There is none when there
/// are no paths or one of them is empty.
pub fn lca(paths: &[&Ltree]) -> Option<Ltree> {
    let first = paths.first()?;
    let mut shared = first.nlevel().checked_sub(1)?;
    for path in paths {
        let above = path.nlevel().checked_sub(1)?;
        let same = first.labels().zip(path.labels()).take_while(|(a, b)| a == b).count();
        shared = shared.min(above).min(same);
    }
    Some(first.slice(0, shared))
}
