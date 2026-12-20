use super::*;

/// Sorted, nonempty, nonoverlapping and nonadjacent components.
/// There is exactly one representation of the empty set.
#[derive(Clone, Debug)]
pub struct Multirange<T> {
    pub(super) parts: Vec<Range<T>>,
}

impl<T: Subtype> Multirange<T> {
    pub fn new(mut ranges: Vec<Range<T>>) -> Self {
        ranges.retain(|r| !r.isempty());
        ranges.sort_by(|a, b| a.cmp(b));
        let mut parts: Vec<Range<T>> = Vec::new();
        for r in ranges {
            if let Some(last) = parts.last_mut() {
                if last.overlaps(&r) || last.adjacent(&r) {
                    *last = last.range_merge(&r);
                    continue;
                }
            }
            parts.push(r);
        }
        Self { parts }
    }

    pub fn unnest(&self) -> impl Iterator<Item = &Range<T>> { self.parts.iter() }
    pub fn isempty(&self) -> bool { self.parts.is_empty() }
    pub fn lower(&self) -> Option<&T> { self.parts.first()?.lower() }
    pub fn upper(&self) -> Option<&T> { self.parts.last()?.upper() }
    pub fn lower_inc(&self) -> bool { self.parts.first().map_or(false, |r| r.lower_inc()) }
    pub fn upper_inc(&self) -> bool { self.parts.last().map_or(false, |r| r.upper_inc()) }
    pub fn lower_inf(&self) -> bool { self.parts.first().map_or(false, |r| r.lower_inf()) }
    pub fn upper_inf(&self) -> bool { self.parts.last().map_or(false, |r| r.upper_inf()) }

    pub fn range_merge(&self) -> Range<T> {
        match (self.parts.first(), self.parts.last()) {
            (Some(a), Some(b)) => a.range_merge(b),
            _ => Range::empty(),
        }
    }

    pub fn contains_elem(&self, x: &T) -> bool {
        self.parts.iter().any(|r| r.contains_elem(x))
    }

    pub fn contains(&self, rhs: &Self) -> bool {
        let mut left = self.parts.iter().peekable();
        for b in &rhs.parts {
            while left.peek().map_or(false, |a| a.left_of(b)) { left.next(); }
            if !left.peek().map_or(false, |a| a.contains(b)) { return false; }
        }
        true
    }

    pub fn left_of(&self, rhs: &Self) -> bool { self.range_merge().left_of(&rhs.range_merge()) }
    pub fn overleft(&self, rhs: &Self) -> bool { self.range_merge().overleft(&rhs.range_merge()) }
    pub fn overright(&self, rhs: &Self) -> bool { self.range_merge().overright(&rhs.range_merge()) }

    /// The SQL adjacency operator ignores interior gaps.
    pub fn adjacent(&self, rhs: &Self) -> bool { self.range_merge().adjacent(&rhs.range_merge()) }

    pub fn overlaps(&self, rhs: &Self) -> bool {
        let mut left = self.parts.iter().peekable();
        for b in &rhs.parts {
            while left.peek().map_or(false, |a| a.left_of(b)) { left.next(); }
            if left.peek().map_or(false, |a| a.overlaps(b)) { return true; }
        }
        false
    }

    pub fn union(&self, rhs: &Self) -> Self {
        let mut parts = self.parts.clone();
        parts.extend(rhs.parts.iter().cloned());
        Self::new(parts)
    }

    /// Advance the earlier end, retaining the other for the next pair.
    pub fn intersection(&self, rhs: &Self) -> Self {
        let mut parts = Vec::new();
        let mut left = self.parts.iter().peekable();
        let mut right = rhs.parts.iter().peekable();
        while let (Some(a), Some(b)) = (left.peek(), right.peek()) {
            let r = a.intersection(b);
            if !r.isempty() { parts.push(r); }
            if a.overleft(b) { left.next(); } else { right.next(); }
        }
        Self { parts }
    }

    pub fn difference(&self, rhs: &Self) -> Res<Self> {
        let mut parts = Vec::new();
        let mut right = rhs.parts.iter().peekable();
        for a in &self.parts {
            let mut rest = a.clone();
            while let Some(b) = right.peek() {
                if rest.isempty() || rest.left_of(b) { break; }
                if b.left_of(&rest) { right.next(); continue; }
                let (prefix, suffix) = rest.split(b)?;
                if !prefix.isempty() { parts.push(prefix); }
                rest = suffix;
                if !rest.isempty() { right.next(); }
            }
            if !rest.isempty() { parts.push(rest); }
        }
        Ok(Self { parts })
    }

    /// Each component key starts with 1. The zero terminator sorts a
    /// proper prefix before a longer list with identical initial ranges.
    pub fn key(&self) -> Vec<u8> {
        let mut bytes = Vec::new();
        for r in &self.parts { bytes.extend(r.key()); }
        bytes.push(0);
        bytes
    }
}

impl<T: Subtype> Ord for Multirange<T> {
    fn cmp(&self, rhs: &Self) -> Ordering { self.parts.as_slice().cmp(rhs.parts.as_slice()) }
}
impl<T: Subtype> PartialOrd for Multirange<T> {
    fn partial_cmp(&self, rhs: &Self) -> Option<Ordering> { Some(self.cmp(rhs)) }
}
impl<T: Subtype> PartialEq for Multirange<T> {
    fn eq(&self, rhs: &Self) -> bool { self.parts == rhs.parts }
}
impl<T: Subtype> Eq for Multirange<T> {}
impl<T: Subtype> Hash for Multirange<T> {
    fn hash<H: Hasher>(&self, state: &mut H) { self.key().as_slice().hash(state); }
}

/// range_agg. Sort only once. Skip NULL rows at the call site so an
/// empty input yields NULL and a non-NULL empty value yields {}.
pub struct RangeAgg<T>(Option<Vec<Range<T>>>);

impl<T: Subtype> RangeAgg<T> {
    pub fn new() -> Self { Self(None) }
    pub fn add(&mut self, r: &Range<T>) {
        self.0.get_or_insert_with(Vec::new).push(r.clone());
    }
    pub fn add_multi(&mut self, m: &Multirange<T>) {
        self.0.get_or_insert_with(Vec::new).extend(m.parts.iter().cloned());
    }
    pub fn finish(self) -> Option<Multirange<T>> { self.0.map(Multirange::new) }
}

/// range_intersect_agg preserves the argument type and skips SQL NULLs.
pub struct IntersectAgg<V>(Option<V>);

impl<V> IntersectAgg<V> {
    pub fn new() -> Self { Self(None) }
    pub fn finish(self) -> Option<V> { self.0 }
}

impl<T: Subtype> IntersectAgg<Range<T>> {
    pub fn add(&mut self, r: &Range<T>) {
        self.0 = Some(match &self.0 { None => r.clone(), Some(a) => a.intersection(r) });
    }
}

impl<T: Subtype> IntersectAgg<Multirange<T>> {
    pub fn add_multi(&mut self, m: &Multirange<T>) {
        self.0 = Some(match &self.0 { None => m.clone(), Some(a) => a.intersection(m) });
    }
}
