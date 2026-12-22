//! The btree key range of `column LIKE 'prefix%'`. Text keys are ordered by
//! their bytes, so the rows that start with a prefix are contiguous. The range
//! is a superset of the matches: the LIKE term stays in the filter.
use super::*;
use index::Index;

pub(super) struct Range {
    /// Position of the LIKE term among the WHERE conjuncts.
    pub term: usize,
    /// The literal characters before the first wildcard.
    pub lower: String,
    /// The first string after all with that prefix; None if there is none or
    /// the pattern has no wildcard.
    pub upper: Option<String>,
    /// The pattern has no wildcard: an equality.
    pub exact: bool,
    /// Position of the index key.
    key: usize,
}

/// The literal start of a pattern with the default escape, and whether the
/// pattern is nothing else.
fn prefix(pattern: &str) -> (String, bool) {
    let mut out = String::new();
    let mut chars = pattern.chars();
    while let Some(c) = chars.next() {
        match c {
            '%' | '_' => return (out,false),
            '\\' => match chars.next() {
                Some(c) => out.push(c),
                None => return (out,false),
            },
            c => out.push(c),
        }
    }
    (out,true)
}

/// The least string greater than every string that starts with `prefix`.
fn following(prefix: &str) -> Option<String> {
    let mut out = prefix.to_string();
    while let Some(last) = out.pop() {
        let next = u32::from(last).checked_add(1).and_then(|n| char::from_u32(if n == 0xd800 { 0xe000 } else { n }));
        if let Some(next) = next {
            out.push(next);
            return Some(out);
        }
    }
    None
}

/// The column or expression a LIKE operand stands for: bpchar is cast to text.
fn operand(b: &Bound) -> &Bound {
    match &b.kind {
        Kind::Cast { operand, truncate: None } if operand.ty == Type::Bpchar && b.ty == Type::Text => operand,
        _ => b,
    }
}

/// The range for key `key` of `index`, of type `ty`, from WHERE term `term`.
pub(super) fn range(engine: &Execution, index: &Index, key: usize, ty: Type, term: usize, b: &Bound) -> Option<Range> {
    let Kind::Like { operand: o, pattern, escape: None, negated: false, case_insensitive: false } = &b.kind else { return None; };
    if !matches!(ty,Type::Text | Type::Varchar | Type::Bpchar) || !index.matches(key,operand(o)) { return None; }
    let Some(Value::Text(pattern)) = access::literal(engine,pattern,Type::Text) else { return None; };
    let (lower,exact) = prefix(&pattern);
    if lower.is_empty() && !exact { return None; }
    let upper = if exact { None } else { following(&lower) };
    Some(Range { term, lower, upper, exact, key })
}

impl Range {
    pub fn value(&self, ty: Type, s: &str) -> Value {
        if ty == Type::Bpchar { Value::Bpchar(s.to_string()) } else { Value::Text(s.to_string()) }
    }

    /// The Index Cond parts that EXPLAIN shows for the range.
    pub fn conditions(&self, db: &Engine, table: &Table, index: &Index, b: &Bound) -> Vec<String> {
        let Kind::Like { operand: o, .. } = &b.kind else { return Vec::new(); };
        let column = operand(o);
        let pattern = index.extra.classes.get(&self.key).map_or(false,|&c| syscat::methods::pattern_class(c));
        let shown = |op: &str, s: &str| {
            let literal = Bound::new(Kind::Const(Value::Text(s.to_string())),Type::Text,b.pos);
            let mut literal = explain::expression(db,table,&literal,sql::MAX_HEIGHT);
            if column.ty == Type::Bpchar {
                if let Some(quoted) = literal.strip_suffix("::text") { literal = format!("{}::bpchar",quoted); }
            }
            format!("({} {} {})",explain::expression(db,table,column,sql::MAX_HEIGHT),op,literal)
        };
        if self.exact { return vec![shown("=",&self.lower)]; }
        let (from,to) = if pattern { ("~>=~","~<~") } else { (">=","<") };
        let mut out = vec![shown(from,&self.lower)];
        out.extend(self.upper.as_ref().map(|u| shown(to,u)));
        out
    }
}
