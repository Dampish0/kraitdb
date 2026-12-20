//! Array SQL operations. Null elements participate differently in search and containment.
use super::*;

fn same<T: Element>(a: Option<&T>, b: Option<&T>) -> bool {
    match (a, b) {
        (Some(x), Some(y)) => x.compare(y) == Ordering::Equal,
        (None, None) => true,
        _ => false,
    }
}

/// Pass a strict comparison. Even a NULL left operand has a definite answer on an empty array.
pub fn quantify<T, U>(left: Option<&U>, array: Option<&Array<T>>, all: bool,
                      op: impl Fn(&U, &T) -> bool) -> Option<bool> {
    let mut result = Some(all);
    for v in &array?.data {
        match (left, v) {
            (Some(x), Some(y)) => if op(x, y) != all { return Some(!all); },
            _ => result = None,
        }
    }
    result
}

impl<T: Element> Array<T> {
    fn has(&self, x: &T) -> bool {
        self.data.iter().flatten().any(|v| v.compare(x) == Ordering::Equal)
    }
    pub fn contains(&self, rhs: &Self) -> bool {
        rhs.data.iter().all(|v| v.as_ref().map_or(false, |x| self.has(x)))
    }
    pub fn contained_by(&self, rhs: &Self) -> bool { rhs.contains(self) }
    pub fn overlaps(&self, rhs: &Self) -> bool {
        rhs.data.iter().flatten().any(|x| self.has(x))
    }

    fn index(&self, subs: &[i32]) -> Option<usize> {
        if subs.len() != self.dims.len() || subs.is_empty() { return None; }
        let mut i = 0usize;
        for (&s, &(len, lo)) in subs.iter().zip(self.dims.iter()) {
            let k = s.checked_sub(lo)?;
            if k < 0 || k >= len { return None; }
            i = i.checked_mul(len as usize)?.checked_add(k as usize)?;
        }
        Some(i)
    }

    pub fn get(&self, subs: &[i32]) -> Option<&T> {
        self.data.get(self.index(subs)?)?.as_ref()
    }

    /// Missing trailing dimensions are selected in full. PostgreSQL rebases every axis to one.
    pub fn slice(&self, ranges: &[(Option<i32>, Option<i32>)]) -> Self {
        if ranges.len() > self.dims.len() || self.data.is_empty() { return Self::empty(); }
        let mut dims = Vec::new();
        let mut starts = Vec::new();
        for (i, &(len, lo)) in self.dims.iter().enumerate() {
            let hi = lo + (len - 1);
            let (a, b) = ranges.get(i).copied().unwrap_or((None, None));
            let start = lo.max(a.unwrap_or(lo));
            let end = hi.min(b.unwrap_or(hi));
            if start > end { return Self::empty(); }
            starts.push(start - lo);
            dims.push((end - start + 1, 1));
        }
        let mut data = Vec::new();
        for (i, v) in self.data.iter().enumerate() {
            let mut k = i as i32;
            let mut keep = true;
            for ((&(len, _), &start), &(take, _)) in self.dims.iter().zip(starts.iter()).zip(dims.iter()).rev() {
                let j = k % len;
                k /= len;
                if j < start || j - start >= take { keep = false; break; }
            }
            if keep { data.push(v.clone()); }
        }
        Self { dims, data }
    }

    pub fn assign(&self, subs: &[i32], x: Option<T>) -> Result<Self> {
        if subs.is_empty() || subs.len() > 6 { return Err(wrong()); }
        if self.data.is_empty() {
            return Self::new(subs.iter().map(|&s| (1, s)).collect(), vec![x]);
        }
        if subs.len() != self.dims.len() { return Err(wrong()); }
        if let Some(i) = self.index(subs) {
            let mut data = self.data.clone();
            *data.get_mut(i).ok_or_else(wrong)? = x;
            return Self::new(self.dims.clone(), data);
        }
        if let [s] = subs {
            let old = self.lower(1).ok_or_else(wrong)?;
            let lo = old.min(*s);
            let hi = self.upper(1).ok_or_else(wrong)?.max(*s);
            let len = hi.checked_sub(lo).and_then(|n| n.checked_add(1)).ok_or_else(size)?;
            let dims = vec![(len, lo)];
            let n = count::<T>(&dims)?;
            let mut data = vec![None; n];
            for (slot, v) in data.iter_mut().skip((old - lo) as usize).zip(self.data.iter()) {
                *slot = v.clone();
            }
            *data.get_mut((*s - lo) as usize).ok_or_else(wrong)? = x;
            return Self::new(dims, data);
        }
        Err(error("2202E", "array subscript out of range"))
    }

    /// Assign a rectangular slice in row-major order. Only a vector
    /// can grow. Unspecified trailing dimensions span their full axes.
    pub fn assign_slice(&self, ranges: &[(Option<i32>,Option<i32>)], source: &Self) -> Result<Self> {
        let outside = || error("2202E","array subscript out of range");
        let empty = self.data.is_empty();
        let rank = if empty { ranges.len() } else { self.dims.len() };
        if rank > 6 || ranges.len() > rank { return Err(wrong()); }
        let mut dims = Vec::new();
        let mut region = Vec::new();
        for i in 0..rank {
            let axis = i as i32 + 1;
            let (start,end) = ranges.get(i).copied().unwrap_or((None,None));
            let lo = start.or(self.lower(axis)).ok_or_else(outside)?;
            let hi = end.or(self.upper(axis)).ok_or_else(outside)?;
            if hi < lo { return Err(outside()); }
            let old = self.lower(axis).unwrap_or(lo);
            let last = self.upper(axis).unwrap_or(hi);
            if rank > 1 && (lo < old || hi > last) { return Err(outside()); }
            let base = lo.min(old);
            let len = hi.max(last).checked_sub(base).and_then(|n| n.checked_add(1)).ok_or_else(size)?;
            dims.push((len,base));
            region.push((lo,hi));
        }
        let n = count::<T>(&dims)?;
        let mut out = Vec::new();
        let mut input = source.unnest();
        for i in 0..n {
            let mut k = i;
            let mut inside = true;
            let mut subs = Vec::new();
            for (&(len,base),&(lo,hi)) in dims.iter().zip(&region).rev() {
                let sub = base + (k % len as usize) as i32;
                k /= len as usize;
                inside &= sub >= lo && sub <= hi;
                subs.push(sub);
            }
            subs.reverse();
            out.push(if inside {
                input.next().ok_or_else(|| error("2202E","source array too small"))?.clone()
            } else { self.get(&subs).cloned() });
        }
        Self::new(dims,out)
    }

    fn push(&self, x: Option<T>, first: bool) -> Result<Self> {
        if self.dims.len() > 1 {
            return Err(error("22000", "argument must be empty or one-dimensional array"));
        }
        // PostgreSQL prepends at lo - 1, then restores lo. The restored upper bound
        // can equal INT_MAX even though ordinary construction forbids that bound.
        let lo = self.lower(1).unwrap_or(1);
        let len = self.cardinality() + 1;
        let base = if first {
            lo.checked_sub(1).ok_or_else(|| error("22003", "integer out of range"))?
        } else { lo };
        if lo.checked_add(len - 1).is_none() { return Err(error("22003", "integer out of range")); }
        let dims = vec![(len, base)];
        count::<T>(&dims)?;
        let mut data = self.data.clone();
        if first { data.insert(0, x); } else { data.push(x); }
        let mut value = Self::new(dims, data)?;
        if let Some(d) = value.dims.first_mut() { d.1 = lo; }
        Ok(value)
    }

    pub fn append(&self, x: Option<T>) -> Result<Self> { self.push(x, false) }
    pub fn prepend(&self, x: Option<T>) -> Result<Self> { self.push(x, true) }

    pub fn cat(&self, rhs: &Self) -> Result<Self> {
        if self.data.is_empty() { return Ok(rhs.clone()); }
        if rhs.data.is_empty() { return Ok(self.clone()); }
        let bad = || error("2202E", "cannot concatenate incompatible arrays");
        let (a, b) = (&self.dims, &rhs.dims);
        let (mut dims, extra) = if a.len() == b.len() {
            if a.get(1..) != b.get(1..) { return Err(bad()); }
            (a.clone(), rhs.length(1).ok_or_else(bad)?)
        } else {
            let (small, big) = if a.len() < b.len() { (a, b) } else { (b, a) };
            if big.get(1..) != Some(small.as_slice()) { return Err(bad()); }
            (big.clone(), 1)
        };
        let head = dims.first_mut().ok_or_else(bad)?;
        head.0 = head.0.checked_add(extra).ok_or_else(size)?;
        count::<T>(&dims)?;
        let mut data = self.data.clone();
        data.extend_from_slice(&rhs.data);
        Self::new(dims, data)
    }

    fn searchable(&self) -> Result<()> {
        if self.dims.len() > 1 {
            return Err(error("0A000", "searching for elements in multidimensional arrays is not supported"));
        }
        Ok(())
    }

    pub fn position(&self, x: Option<&T>, start: Option<i32>) -> Result<Option<i32>> {
        self.searchable()?;
        for (s, v) in self.generate_subscripts(1, false).zip(self.data.iter()) {
            if s >= start.unwrap_or(i32::MIN) && same(x, v.as_ref()) { return Ok(Some(s)); }
        }
        Ok(None)
    }

    pub fn positions(&self, x: Option<&T>) -> Result<Array<i32>> {
        self.searchable()?;
        let mut data = Vec::new();
        for (s, v) in self.generate_subscripts(1, false).zip(self.data.iter()) {
            if same(x, v.as_ref()) { data.push(Some(s)); }
        }
        Array::new(vec![(data.len() as i32, 1)], data)
    }

    pub fn remove(&self, x: Option<&T>) -> Result<Self> {
        if self.dims.len() > 1 {
            return Err(error("0A000", "removing elements from multidimensional arrays is not supported"));
        }
        let data: Vec<Option<T>> = self.data.iter().filter(|v| !same(x, v.as_ref())).cloned().collect();
        Self::new(vec![(data.len() as i32, self.lower(1).unwrap_or(1))], data)
    }

    pub fn replace(&self, x: Option<&T>, y: Option<T>) -> Result<Self> {
        let mut budget = MAX;
        let mut data = Vec::new();
        for v in &self.data {
            let value = if same(x, v.as_ref()) { &y } else { v };
            budget = budget.checked_sub(storage(value)).ok_or_else(size)?;
            data.push(value.clone());
        }
        Self::new(self.dims.clone(), data)
    }

    pub fn trim(&self, n: i32) -> Result<Self> {
        let len = self.length(1).unwrap_or(0);
        if n < 0 || n > len {
            return Err(SqlError::new("2202E", format!("number of elements to trim must be between 0 and {}", len)));
        }
        if n == len { return Ok(Self::empty()); }
        Ok(self.slice(&[(None, self.upper(1).and_then(|hi| hi.checked_sub(n)))]))
    }

    pub fn to_string_sep(&self, sep: &str, null: Option<&str>) -> Result<String> {
        let mut out = String::new();
        let mut first = true;
        for v in &self.data {
            let s = match v {
                Some(x) => x.output(),
                None => if let Some(t) = null { t.to_string() } else { continue; },
            };
            let join = if first { "" } else { sep };
            if out.len().saturating_add(join.len()).saturating_add(s.len()) > MAX - 4 { return Err(size()); }
            out.push_str(join);
            out.push_str(&s);
            first = false;
        }
        Ok(out)
    }
}

pub fn string_to_array(s: &str, sep: Option<&str>, null: Option<&str>) -> Result<Array<String>> {
    let mut agg = ArrayAgg::new();
    if !s.is_empty() {
        let mut add = |t: &str| agg.push(if Some(t) == null { None } else { Some(t.to_string()) });
        match sep {
            None => for c in s.chars() { add(&c.to_string())?; },
            Some("") => add(s)?,
            Some(d) => for t in s.split(d) { add(t)?; },
        }
    }
    Ok(agg.finish().unwrap_or_else(Array::empty))
}

/// Append to one flat buffer. Empty groups yield SQL NULL for both overloads.
pub struct ArrayAgg<T> {
    value: Array<T>,
    budget: usize,
}

impl<T: Element> ArrayAgg<T> {
    pub fn new() -> Self { Self { value: Array::empty(), budget: MAX } }

    pub fn push(&mut self, x: Option<T>) -> Result<()> {
        if self.value.dims.len() > 1 { return Err(wrong()); }
        self.budget = self.budget.checked_sub(storage(&x).max(8)).ok_or_else(size)?;
        self.value.data.push(x);
        self.value.dims = vec![(self.value.cardinality(), 1)];
        Ok(())
    }

    pub fn push_array(&mut self, row: Option<&Array<T>>) -> Result<()> {
        let a = row.ok_or_else(|| error("22004", "cannot accumulate null arrays"))?;
        if a.data.is_empty() { return Err(error("2202E", "cannot accumulate empty arrays")); }
        if a.dims.len() >= 6 { return Err(depth()); }
        if !self.value.dims.is_empty() && self.value.dims.get(1..) != Some(a.shape()) {
            return Err(error("2202E", "cannot accumulate arrays of different dimensionality"));
        }
        let mut budget = self.budget;
        for v in &a.data { budget = budget.checked_sub(storage(v).max(8)).ok_or_else(size)?; }
        self.budget = budget;
        if self.value.dims.is_empty() {
            self.value.dims.push((0, 1));
            self.value.dims.extend_from_slice(a.shape());
        }
        self.value.dims.first_mut().ok_or_else(wrong)?.0 += 1;
        self.value.data.extend_from_slice(&a.data);
        Ok(())
    }

    pub fn finish(self) -> Option<Array<T>> {
        if self.value.data.is_empty() { None } else { Some(self.value) }
    }
}
