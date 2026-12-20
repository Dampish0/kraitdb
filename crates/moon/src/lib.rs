//! One immutable extent. A stable slot points to an after-image chain.
//! Each dictionary code also has a sparse history of exact sufficient
//! statistics. A dimension filter can change without revisiting the facts.

use std::simd::prelude::*;
use types::SqlError;

type Result<T> = std::result::Result<T, SqlError>;

/// NULL join keys cannot match. A NULL measure contributes to neither
/// COUNT(amount) nor SUM(amount). None in a slot denotes an absent fact.
#[derive(Clone, Copy, PartialEq)]
pub struct Fact {
    pub key: Option<u8>,
    pub amount: Option<i32>,
}

/// Each change replaces the prior image, including inserts and deletes.
/// Equal sequence numbers form one indivisible publication.
#[derive(Clone, Copy)]
pub struct Edit {
    pub seq: u64,
    pub slot: usize,
    pub before: Option<Fact>,
    pub after: Option<Fact>,
}

#[derive(Clone, Copy)]
struct Version {
    seq: u64,
    previous: u32,
    row: Option<Fact>,
}

#[derive(Clone, Copy, PartialEq)]
pub struct State {
    pub count: i64,
    pub sum: i64,
}

const ZERO: State = State { count: 0, sum: 0 };
const EMPTY: u8 = 255;

impl State {
    /// At most 2^32-1 live slots, each contributing at most one int4.
    /// Remove the old contribution before installing the new one.
    fn adjust(&mut self, amount: i32, insert: bool) -> Result<()> {
        let n = if insert { 1i64 } else { -1i64 };
        self.count = self.count.checked_add(n).ok_or_else(invalid)?;
        self.sum = self.sum.checked_add(n * i64::from(amount)).ok_or_else(invalid)?;
        Ok(())
    }

    pub fn sql_sum(&self) -> Option<i64> {
        if self.count == 0 { None } else { Some(self.sum) }
    }
}

struct History {
    base: State,
    changes: Vec<(u64, State)>,
}

impl History {
    /// Upper bound includes every change at the snapshot, even after
    /// repeated writes to one slot in the same commit.
    fn at(&self, seq: u64) -> Result<State> {
        let mut lo = 0;
        let mut hi = self.changes.len();
        let mut state = self.base;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let (s, value) = self.changes.get(mid).ok_or_else(invalid)?;
            if *s > seq {
                hi = mid;
            } else {
                state = *value;
                lo = mid + 1;
            }
        }
        Ok(state)
    }
}

/// Caller supplies a complete ordered stream through high, including
/// knowledge of commits elsewhere. Local before-images cannot certify gaps.
pub struct Extent {
    high: u64,
    base: Vec<Option<Fact>>,
    heads: Vec<u32>,
    versions: Vec<Version>,
    groups: Vec<History>,
}

fn invalid() -> SqlError {
    SqlError::new("22023", "invalid extent, history or snapshot".to_string())
}

fn memory() -> SqlError {
    SqlError::new("53200", "out of memory for extent".to_string())
}

fn reserve<T>(n: usize) -> Result<Vec<T>> {
    let mut v = Vec::new();
    v.try_reserve_exact(n).map_err(|_| memory())?;
    Ok(v)
}

fn key_of(row: Option<Fact>) -> Result<Option<(u8, i32)>> {
    if let Some(r) = row {
        if let Some(k) = r.key {
            if k >= 64 { return Err(invalid()); }
            if let Some(x) = r.amount { return Ok(Some((k, x))); }
        }
    }
    Ok(None)
}

impl Extent {
    pub fn build(base: &[Option<Fact>], edits: &[Edit], high: u64) -> Result<Extent> {
        if base.len() > u32::MAX as usize || edits.len() > u32::MAX as usize {
            return Err(invalid());
        }
        let mut e = Extent {
            high, base: reserve(base.len())?, heads: reserve(base.len())?,
            versions: reserve(edits.len())?, groups: reserve(64)?,
        };
        for _ in 0..64 {
            e.groups.push(History { base: ZERO, changes: Vec::new() });
        }
        for &row in base {
            e.base.push(row);
            e.heads.push(0);
            e.record(0, row, true)?;
        }
        let mut last = 0;
        for edit in edits {
            if edit.seq == 0 || edit.seq < last || edit.seq > high
                || e.point(edit.slot, edit.seq)? != edit.before { return Err(invalid()); }
            e.record(edit.seq, edit.before, false)?;
            e.record(edit.seq, edit.after, true)?;
            let head = e.heads.get_mut(edit.slot).ok_or_else(invalid)?;
            e.versions.push(Version { seq: edit.seq, previous: *head, row: edit.after });
            *head = e.versions.len() as u32;
            last = edit.seq;
        }
        Ok(e)
    }

    fn record(&mut self, seq: u64, row: Option<Fact>, insert: bool) -> Result<()> {
        if let Some((key, x)) = key_of(row)? {
            let h = self.groups.get_mut(key as usize).ok_or_else(invalid)?;
            if seq == 0 { return h.base.adjust(x, insert); }
            let (s, state) = h.changes.last().copied().unwrap_or((0, h.base));
            if s != seq {
                h.changes.try_reserve(1).map_err(|_| memory())?;
                h.changes.push((seq, state));
            }
            h.changes.last_mut().ok_or_else(invalid)?.1.adjust(x, insert)?;
        }
        Ok(())
    }

    /// One-based offsets decrease strictly. Zero means use the base.
    pub fn point(&self, slot: usize, seq: u64) -> Result<Option<Fact>> {
        if seq > self.high { return Err(invalid()); }
        let mut head = *self.heads.get(slot).ok_or_else(invalid)?;
        while head != 0 {
            let v = self.versions.get((head - 1) as usize).ok_or_else(invalid)?;
            if v.seq <= seq { return Ok(v.row); }
            head = v.previous;
        }
        self.base.get(slot).copied().ok_or_else(invalid)
    }

    /// The selected dimension keys are unique and disjoint. A semijoin
    /// or an inner join against a proven unique key has this property.
    pub fn aggregate(&self, mut keys: u64, seq: u64) -> Result<State> {
        if seq > self.high { return Err(invalid()); }
        let mut out = ZERO;
        while keys != 0 {
            let key = keys.trailing_zeros() as usize;
            let state = self.groups.get(key).ok_or_else(invalid)?.at(seq)?;
            out.count = out.count.checked_add(state.count).ok_or_else(invalid)?;
            out.sum = out.sum.checked_add(state.sum).ok_or_else(invalid)?;
            keys &= keys - 1;
        }
        Ok(out)
    }

    /// Logical entries, excluding spare capacity and container headers.
    pub fn entries(&self) -> usize {
        self.groups.iter().fold(0usize, |n, h| n.saturating_add(h.changes.len()))
    }
}

/// Contiguous columns at one snapshot. This gives the scan a competitive
/// control, with no visibility checks, tree walking or decoding in the loop.
pub struct Flat {
    codes: Vec<u8>,
    amounts: Vec<i32>,
}

impl Flat {
    pub fn materialize(extent: &Extent, seq: u64) -> Result<Flat> {
        if seq > extent.high { return Err(invalid()); }
        let n = extent.base.len();
        let mut codes = reserve(n)?;
        let mut amounts = reserve(n)?;
        for slot in 0..n {
            let (key, value) = key_of(extent.point(slot, seq)?)?.unwrap_or((EMPTY, 0));
            codes.push(key);
            amounts.push(value);
        }
        Ok(Flat { codes, amounts })
    }

    pub fn scan(&self, keys: u64) -> State {
        let mut out = ZERO;
        for (&key, &value) in self.codes.iter().zip(self.amounts.iter()) {
            if key < 64 && (keys >> key) & 1 != 0 {
                out.count += 1;
                out.sum += i64::from(value);
            }
        }
        out
    }

    /// COUNT(amount) for one key. Pad the final vector with a code that
    /// cannot match. The population count is bounded by the slot count.
    pub fn count(&self, key: u8) -> i64 {
        if key >= 64 { return 0; }
        let target = Simd::<u8, 32>::splat(key);
        let mut n = 0i64;
        for chunk in self.codes.chunks(32) {
            let v = Simd::<u8, 32>::load_or(chunk, Simd::splat(EMPTY));
            n += i64::from(v.simd_eq(target).to_bitmask().count_ones());
        }
        n
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fact(k: u8, x: i32) -> Option<Fact> {
        Some(Fact { key: Some(k), amount: Some(x) })
    }

    fn compare() -> Result<()> {
        let a = fact(0, i32::MIN);
        let b = fact(63, i32::MAX);
        let null = Some(Fact { key: Some(0), amount: None });
        let mut rows = vec![a; 67];
        let edits = [
            Edit { seq: 1, slot: 32, before: a, after: b },
            Edit { seq: 1, slot: 32, before: b, after: null },
            Edit { seq: 1, slot: 66, before: a, after: None },
            Edit { seq: 3, slot: 66, before: None, after: b },
            Edit { seq: 4, slot: 1, before: a, after: Some(Fact { key: None, amount: Some(1) }) },
        ];
        let e = Extent::build(&rows, &edits, 5)?;
        for s in 0..=5 {
            for edit in &edits {
                if edit.seq == s { *rows.get_mut(edit.slot).ok_or_else(invalid)? = edit.after; }
            }
            for (slot, &row) in rows.iter().enumerate() { assert!(e.point(slot, s)? == row); }
            let flat = Flat::materialize(&e, s)?;
            for k in 0..64 {
                let state = e.aggregate(1u64 << k, s)?;
                assert!(flat.count(k) == state.count);
                assert!(flat.scan(1u64 << k) == state);
            }
            assert!(flat.scan(u64::MAX) == e.aggregate(u64::MAX, s)?);
        }
        assert!(e.aggregate(1u64 << 63, 1)?.sql_sum() == None);
        assert!(e.aggregate(1u64 << 63, 3)?.sql_sum() == Some(i64::from(i32::MAX)));
        assert!(e.point(0, 6).is_err() && e.aggregate(0, 6).is_err());
        Ok(())
    }

    #[test]
    fn visibility_and_reduction_match_replay() {
        assert!(compare().is_ok());
    }

    #[test]
    fn reject_invalid_history() {
        let a = fact(0, 1);
        let edit = Edit { seq: 2, slot: 0, before: a, after: None };
        assert!(Extent::build(&[None], &[edit], 2).is_err());
        assert!(Extent::build(&[a], &[edit], 1).is_err());
        assert!(Extent::build(&[a], &[edit, Edit { seq: 1, slot: 0, before: None, after: a }], 2).is_err());
        assert!(Extent::build(&[fact(64, 1)], &[], 0).is_err());
        assert!(Extent::build(&[], &[edit], 2).is_err());
    }
}
