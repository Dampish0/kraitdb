//! Ranges over ordered SQL values. All construction paths go through
//! the same bound checks, including binary input and subtraction.
use datetime::{Session, Zone};
use sqlbase::SqlError;
use std::cmp::Ordering;
use std::hash::{Hash, Hasher};

mod subtype;
pub use subtype::*;
mod codec;
mod multi;
pub use multi::{Multirange, RangeAgg, IntersectAgg};

#[cfg(test)]
mod fixtures;
#[cfg(test)]
mod tests;

type Res<T> = Result<T, SqlError>;

fn err(code: &'static str, message: &str) -> SqlError {
    SqlError::new(code, message.to_string())
}

fn binary() -> SqlError { err("22P03", "incorrect binary data format") }

/// A primitive SQL type or a wrapper that fixes the datetime kind.
/// Ord supplies comparison. Equal values must have identical keys.
pub trait Subtype: Clone + Ord {
    fn parse_in(s: &str, session: Session) -> Res<Self>;
    fn format(&self, zone: Zone) -> String;
    fn send(&self) -> Vec<u8>;
    fn recv(bytes: &[u8]) -> Res<Self>;
    fn key(&self) -> Vec<u8>;

    /// Convert one finite endpoint, preserving the set of members.
    fn canonical(self, inclusive: bool, _lower: bool) -> Res<(Self, bool)> {
        Ok((self, inclusive))
    }

    fn subtype_diff(&self, _rhs: &Self) -> Res<Option<f64>> { Ok(None) }
}

#[derive(Clone, Debug)]
struct Bound<T> {
    value: Option<T>,
    inc: bool,
}

impl<T: Subtype> Bound<T> {
    fn new(value: Option<T>, inc: bool, lower: bool) -> Res<Self> {
        match value {
            None => Ok(Self { value: None, inc: false }),
            Some(v) => {
                let (v, inc) = v.canonical(inc, lower)?;
                Ok(Self { value: Some(v), inc })
            }
        }
    }

    /// Compare endpoints on the same side. At equal values a closed
    /// lower bound comes first, but a closed upper bound comes last.
    fn cmp(&self, rhs: &Self, lower: bool) -> Ordering {
        match (&self.value, &rhs.value) {
            (Some(a), Some(b)) => a.cmp(b).then_with(|| (self.inc != lower).cmp(&(rhs.inc != lower))),
            _ => (self.value.is_some() == lower).cmp(&(rhs.value.is_some() == lower)),
        }
    }

    fn admits(&self, x: &T, lower: bool) -> bool {
        match &self.value {
            None => true,
            Some(v) if v == x => self.inc,
            Some(v) => (v < x) == lower,
        }
    }

    fn append_key(&self, out: &mut Vec<u8>, lower: bool) {
        if let Some(v) = &self.value {
            out.push(1);
            // Escape the terminator so subtype keys may be prefixes.
            for b in v.key() {
                if b == 0 { out.push(0); out.push(255); }
                else { out.push(b); }
            }
            out.push(0);
            out.push(0);
            out.push((self.inc != lower) as u8);
        } else {
            out.push(if lower { 0 } else { 2 });
        }
    }
}

/// Empty has no endpoints. For a nonempty range, None on an endpoint
/// means unbounded, distinct from a subtype's own infinity value.
#[derive(Clone, Debug)]
pub struct Range<T> {
    empty: bool,
    lo: Bound<T>,
    hi: Bound<T>,
}

impl<T: Subtype> Range<T> {
    pub fn empty() -> Self {
        let open = Bound { value: None, inc: false };
        Self { empty: true, lo: open.clone(), hi: open }
    }

    /// Two-argument constructor, default bounds [).
    pub fn new(lo: Option<T>, hi: Option<T>) -> Res<Self> {
        Self::with_bounds(lo, hi, Some("[)"))
    }

    /// Three-argument constructor. Only the endpoints may be SQL NULL.
    pub fn with_bounds(lo: Option<T>, hi: Option<T>, flags: Option<&str>) -> Res<Self> {
        let flags = flags.ok_or_else(|| err("22000", "range constructor flags argument must not be null"))?;
        if !matches!(flags, "[]" | "[)" | "(]" | "()") {
            return Err(err("42601", "invalid range bound flags"));
        }
        Self::make(lo, hi, flags.starts_with('['), flags.ends_with(']'))
    }

    fn make(lo: Option<T>, hi: Option<T>, li: bool, ui: bool) -> Res<Self> {
        // Test emptiness before incrementing e.g. an exclusive INT_MAX.
        if let (Some(a), Some(b)) = (&lo, &hi) {
            if a > b {
                return Err(err("22000", "range lower bound must be less than or equal to range upper bound"));
            }
            if a == b && !(li && ui) { return Ok(Self::empty()); }
        }
        let lo = Bound::new(lo, li, true)?;
        let hi = Bound::new(hi, ui, false)?;
        if let (Some(a), Some(b)) = (&lo.value, &hi.value) {
            if a > b || (a == b && !(lo.inc && hi.inc)) { return Ok(Self::empty()); }
        }
        Ok(Self { lo, hi, empty: false })
    }

    pub fn lower(&self) -> Option<&T> { self.lo.value.as_ref() }
    pub fn upper(&self) -> Option<&T> { self.hi.value.as_ref() }
    pub fn isempty(&self) -> bool { self.empty }
    pub fn lower_inc(&self) -> bool { self.lo.inc }
    pub fn upper_inc(&self) -> bool { self.hi.inc }
    pub fn lower_inf(&self) -> bool { !self.empty && self.lower().is_none() }
    pub fn upper_inf(&self) -> bool { !self.empty && self.upper().is_none() }

    pub fn contains_elem(&self, x: &T) -> bool {
        !self.empty && self.lo.admits(x, true) && self.hi.admits(x, false)
    }

    pub fn contains(&self, rhs: &Self) -> bool {
        rhs.empty || (!self.empty && self.lo.cmp(&rhs.lo, true) != Ordering::Greater
            && self.hi.cmp(&rhs.hi, false) != Ordering::Less)
    }

    pub fn left_of(&self, rhs: &Self) -> bool {
        match (self.upper(), rhs.lower()) {
            (Some(a), Some(b)) => a < b || (a == b && !(self.hi.inc && rhs.lo.inc)),
            _ => false,
        }
    }

    pub fn overlaps(&self, rhs: &Self) -> bool {
        !self.empty && !rhs.empty && !self.left_of(rhs) && !rhs.left_of(self)
    }

    /// &< compares the upper endpoints, &> compares the lower ones.
    pub fn overleft(&self, rhs: &Self) -> bool {
        !self.empty && !rhs.empty && self.hi.cmp(&rhs.hi, false) != Ordering::Greater
    }

    pub fn overright(&self, rhs: &Self) -> bool {
        !self.empty && !rhs.empty && self.lo.cmp(&rhs.lo, true) != Ordering::Less
    }

    fn touches(&self, rhs: &Self) -> bool {
        self.upper().is_some() && self.upper() == rhs.lower() && self.hi.inc != rhs.lo.inc
    }

    pub fn adjacent(&self, rhs: &Self) -> bool { self.touches(rhs) || rhs.touches(self) }

    pub fn range_merge(&self, rhs: &Self) -> Self {
        if self.empty { return rhs.clone(); }
        if rhs.empty { return self.clone(); }
        let lo = if self.overright(rhs) { &rhs.lo } else { &self.lo };
        let hi = if self.overleft(rhs) { &rhs.hi } else { &self.hi };
        Self { lo: lo.clone(), hi: hi.clone(), empty: false }
    }

    pub fn union(&self, rhs: &Self) -> Res<Self> {
        if self.empty || rhs.empty || self.overlaps(rhs) || self.adjacent(rhs) {
            return Ok(self.range_merge(rhs));
        }
        Err(err("22000", "result of range union would not be contiguous"))
    }

    pub fn intersection(&self, rhs: &Self) -> Self {
        if !self.overlaps(rhs) { return Self::empty(); }
        let lo = if self.overright(rhs) { &self.lo } else { &rhs.lo };
        let hi = if self.overleft(rhs) { &self.hi } else { &rhs.hi };
        Self { lo: lo.clone(), hi: hi.clone(), empty: false }
    }

    /// Return the two possible remainders separately for multirange subtraction.
    fn split(&self, rhs: &Self) -> Res<(Self, Self)> {
        let mut left = Self::empty();
        let mut right = Self::empty();
        if !self.overright(rhs) {
            left = Self::make(self.lo.value.clone(), rhs.lo.value.clone(), self.lo.inc, !rhs.lo.inc)?;
        }
        if !self.overleft(rhs) {
            right = Self::make(rhs.hi.value.clone(), self.hi.value.clone(), !rhs.hi.inc, self.hi.inc)?;
        }
        Ok((left, right))
    }

    pub fn difference(&self, rhs: &Self) -> Res<Self> {
        if !self.overlaps(rhs) { return Ok(self.clone()); }
        let (a, b) = self.split(rhs)?;
        if a.empty { return Ok(b); }
        if b.empty { return Ok(a); }
        Err(err("22000", "result of range difference would not be contiguous"))
    }

    pub fn multirange(&self) -> Multirange<T> { Multirange::new(vec![self.clone()]) }

    pub fn key(&self) -> Vec<u8> {
        if self.empty { return vec![0]; }
        let mut out = vec![1];
        self.lo.append_key(&mut out, true);
        self.hi.append_key(&mut out, false);
        out
    }
}

impl<T: Subtype> Ord for Range<T> {
    fn cmp(&self, rhs: &Self) -> Ordering {
        rhs.empty.cmp(&self.empty)
            .then_with(|| self.lo.cmp(&rhs.lo, true))
            .then_with(|| self.hi.cmp(&rhs.hi, false))
    }
}
impl<T: Subtype> PartialOrd for Range<T> {
    fn partial_cmp(&self, rhs: &Self) -> Option<Ordering> { Some(self.cmp(rhs)) }
}
impl<T: Subtype> PartialEq for Range<T> {
    fn eq(&self, rhs: &Self) -> bool { self.cmp(rhs) == Ordering::Equal }
}
impl<T: Subtype> Eq for Range<T> {}
impl<T: Subtype> Hash for Range<T> {
    fn hash<H: Hasher>(&self, state: &mut H) { self.key().as_slice().hash(state); }
}
