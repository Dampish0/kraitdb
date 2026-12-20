//! Convert both SQL prefix bounds to one half-open physical interval.

use types::{SqlError, Value};
use crate::{corrupt, encode, internal, key, Bound, Btree, Direction, Tid};
use crate::node::Meta;

/// Strictly after every extension of prefix. None denotes positive infinity.
fn after(mut prefix: Vec<u8>) -> Option<Vec<u8>> {
    while let Some(last) = prefix.pop() {
        if last < 255 {
            prefix.push(last + 1);
            return Some(prefix);
        }
    }
    None
}

impl Btree {
    /// Return all TIDs in ascending physical order, including invisible versions.
    pub fn lookup(&self, values: &[Value]) -> Result<Vec<Tid>, SqlError> {
        let _lock = self.structure.read().map_err(|_| internal())?;
        self.matches(&self.meta()?, values)
    }

    pub(crate) fn matches(&self, meta: &Meta, values: &[Value]) -> Result<Vec<Tid>, SqlError> {
        let key = self.spec.key(values)?;
        let mut result = Vec::new();
        self.scan(meta, &key, after(key.clone()).as_deref(), Direction::Forward, |_, tid| {
            result.push(tid);
            Ok(true)
        })?;
        Ok(result)
    }

    /// Visit encoded logical keys and TIDs in index order. Return false to stop.
    /// No pin is held during a visit. Do not reenter this index from the callback.
    pub fn range<F>(&self, lower: Bound<'_>, upper: Bound<'_>, direction: Direction, visit: F)
        -> Result<(), SqlError>
    where F: FnMut(&[u8], Tid) -> Result<bool, SqlError> {
        let _lock = self.structure.read().map_err(|_| internal())?;
        self.range_isolated(lower, upper, direction, visit)
    }

    /// The caller holds the store writer reservation throughout this scan.
    /// No structural writer can race, and a subquery can read this tree again.
    pub fn range_isolated<F>(&self, lower: Bound<'_>, upper: Bound<'_>, direction: Direction, visit: F)
        -> Result<(), SqlError>
    where F: FnMut(&[u8], Tid) -> Result<bool, SqlError> {
        let cols = &self.spec.columns;
        let lo = match lower {
            Bound::Unbounded => Vec::new(),
            Bound::Included(v) => encode(cols, v)?,
            Bound::Excluded(v) => match after(encode(cols, v)?) {
                Some(k) => k,
                None => return Ok(()),
            }
        };
        let hi = match upper {
            Bound::Unbounded => None,
            Bound::Included(v) => after(encode(cols, v)?),
            Bound::Excluded(v) => Some(encode(cols, v)?),
        };
        self.scan(&self.meta()?, &lo, hi.as_deref(), direction, visit)
    }

    fn scan<F>(&self, meta: &Meta, lo: &[u8], hi: Option<&[u8]>, direction: Direction, mut visit: F)
        -> Result<(), SqlError>
    where F: FnMut(&[u8], Tid) -> Result<bool, SqlError> {
        if meta.root == 0 || hi.map_or(false, |end| end <= lo) {
            return Ok(());
        }
        let rev = direction == Direction::Backward;
        let probe = if rev { hi } else { Some(lo) };
        let (mut n, guard, mut leaf) = self.descend(meta, probe, rev)?;
        drop(guard);
        let limit = self.pool.files().num_pages(self.rel)?;
        for _ in 0..limit {
            for i in 0..leaf.items.len() {
                let slot = if rev { leaf.items.len() - 1 - i } else { i };
                let k = leaf.items.get(slot).ok_or_else(corrupt)?.key.as_slice();
                if k < lo {
                    if rev { return Ok(()); }
                } else if hi.map_or(false, |end| k >= end) {
                    if !rev { return Ok(()); }
                } else {
                    let (key, tid) = key::unpack(k)?;
                    if !visit(key, tid)? {
                        return Ok(());
                    }
                }
            }
            let next = if rev { leaf.left } else { leaf.right };
            if next == 0 {
                return Ok(());
            }
            leaf = self.read(meta, next)?;
            if leaf.level != 0 || (if rev { leaf.right } else { leaf.left }) != n {
                return Err(corrupt());
            }
            n = next;
        }
        Err(corrupt())
    }
}
