//! GIN operator classes as entry sets. A row stores one physical pair per
//! distinct entry; a query asks for all or any of a set of entries.
use super::*;
use builtins::trgm;

const LONGEST: usize = 512;

#[path = "gin_search.rs"]
mod search;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class { JsonbOps, JsonbPathOps, ArrayOps, TrgmOps, TsVector, HstoreOps,
    /// GiST `tsquery_ops`: an entry for each lexeme of a query.
    TsQuery,
    /// btree_gin: one entry per value, ordered as the type's B+tree keys.
    Scalar,
    /// Like `Scalar`, but only `=` narrows: BRIN's bloom classes.
    Equal,
    /// SP-GiST `inet_ops`: `Scalar` whose containment operators read everything.
    Inet,
    /// One marker per value: a class that no probe can narrow.
    Whole }

/// Which rows a qualifying operator can match, before recheck.
#[derive(Clone, Debug, PartialEq)]
pub enum Need {
    /// Rows holding every entry. Never empty.
    All(Vec<Vec<u8>>),
    /// Rows holding at least one entry. Empty matches nothing.
    Any(Vec<Vec<u8>>),
    /// Every indexed (non-NULL) row of the column.
    Full,
    /// Rows holding an entry in a span of every clause. No clause is `Full`.
    Clauses(Vec<Vec<search::Span>>),
}

/// Marker of a row with no other entry: an empty array, an array of only
/// NULLs, or a jsonb document without scalars.
pub const EMPTY: &[u8] = b"Z";

fn bounded(mut entry: Vec<u8>) -> Vec<u8> {
    if entry.len() > LONGEST {
        let h = fnv64(&[&entry]);
        entry = vec![b'H'];
        entry.extend_from_slice(&h.to_be_bytes());
    }
    entry
}

/// The entry of a scalar value: its B+tree key, cut to a bounded length. A
/// prefix keeps the order (never reversing two keys), so spans with
/// inclusive ends still cover every match; the heap recheck does the rest.
fn scalar(v: &Value) -> Res<Vec<u8>> {
    let mut e = canonical(types::type_of(v), v)?;
    e.truncate(LONGEST);
    Ok(e)
}

/// The entries from the operand of `<`, `<=`, `>` or `>=` to that end of the
/// column. Entries start with the B+tree's non-NULL marker, below `[0xff]`.
fn span(below: bool, operand: &Value) -> Res<Need> {
    let e = scalar(operand)?;
    let span = if below { (Vec::new(), e) } else { (e, vec![0xff]) };
    Ok(Need::Clauses(vec![vec![span]]))
}

fn elements(v: &Value) -> Res<Vec<Vec<u8>>> {
    let Value::Array(t, a) = v else { return Err(SqlError::new("42804", "GIN array_ops needs an array".to_string())); };
    let mut out = Vec::new();
    for x in a.unnest().flatten() {
        let mut e = vec![b'E'];
        e.extend_from_slice(&canonical(*t, x)?);
        out.push(bounded(e));
    }
    out.sort();
    out.dedup();
    Ok(out)
}

fn texts(v: &Value) -> Res<Vec<Vec<u8>>> {
    let Value::Array(_, a) = v else { return Err(SqlError::new("42804", "expected text[]".to_string())); };
    let mut out = Vec::new();
    for x in a.unnest().flatten() {
        match x {
            Value::Text(s) => out.push(types::Jsonb::gin_key(s)),
            _ => return Err(SqlError::new("42804", "expected text[]".to_string())),
        }
    }
    out.sort();
    out.dedup();
    Ok(out)
}

/// Distinct sorted entries of a column value. NULL is not indexed.
pub fn entries(class: Class, v: &Value) -> Res<Vec<Vec<u8>>> {
    match (class, v) {
        (_, Value::Null) => Ok(Vec::new()),
        (Class::ArrayOps, _) => {
            let mut e = elements(v)?;
            if e.is_empty() { e.push(EMPTY.to_vec()); }
            Ok(e)
        }
        (Class::TrgmOps, Value::Text(s)) => Ok(trigrams(trgm::set(s))),
        (Class::HstoreOps, Value::Hstore(h)) => Ok(hstore(h)),
        (Class::JsonbOps | Class::JsonbPathOps, Value::Jsonb(j)) => Ok(j.gin_entries(class == Class::JsonbPathOps)),
        (Class::TsVector, Value::TsVector(v)) => Ok(search::entries(v)),
        (Class::TsQuery, Value::TsQuery(q)) => {
            let mut e = search::words(q);
            if e.is_empty() { e.push(EMPTY.to_vec()); }
            Ok(e)
        }
        (Class::Scalar | Class::Equal | Class::Inet, _) => Ok(vec![scalar(v)?]),
        (Class::Whole, _) => Ok(vec![EMPTY.to_vec()]),
        _ => Err(SqlError::new("42804", "GIN key does not match its operator class".to_string())),
    }
}

/// An entry for each key, and for each value or NULL.
fn hstore(h: &types::Hstore) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    for (key, value) in h.pairs() {
        out.push(tagged(b'K', key));
        out.push(match value { Some(v) => tagged(b'V', v), None => tagged(b'N', "") });
    }
    out.sort();
    out.dedup();
    out
}

fn tagged(tag: u8, text: &str) -> Vec<u8> {
    let mut e = vec![tag];
    e.extend_from_slice(text.as_bytes());
    bounded(e)
}

/// The key entries of a `text[]` operand.
fn keys_of(v: &Value) -> Res<Vec<Vec<u8>>> {
    let Value::Array(_, a) = v else { return Err(SqlError::new("42804", "expected text[]".to_string())); };
    let mut out: Vec<_> = a.unnest().flatten()
        .filter_map(|x| match x { Value::Text(s) => Some(tagged(b'K', s)), _ => None }).collect();
    out.sort();
    out.dedup();
    Ok(out)
}

fn trigrams(set: impl IntoIterator<Item = trgm::Trigram>) -> Vec<Vec<u8>> {
    set.into_iter().map(|t| { let mut e = vec![b'T']; e.extend_from_slice(&t); e }).collect()
}

/// The trigrams every string matching a LIKE pattern must have. A word is
/// padded only on a side where the pattern shows that it ends there.
fn like_trigrams(pattern: &str) -> std::collections::BTreeSet<trgm::Trigram> {
    let mut out = std::collections::BTreeSet::new();
    // The letters and digits being collected, and whether a word starts there.
    let mut word = Vec::new();
    let mut starts = true;
    let mut bounded_left = true;
    let mut chars = pattern.chars();
    while let Some(c) = chars.next() {
        let wildcard = c == '%' || c == '_';
        let c = if c == '\\' { chars.next().unwrap_or(' ') } else { c };
        if !wildcard && c.is_ascii_alphanumeric() {
            if word.is_empty() { starts = bounded_left; }
            word.push(c.to_ascii_lowercase() as u8);
            continue;
        }
        collect(&mut out, &word, starts, !wildcard);
        word.clear();
        bounded_left = !wildcard;
    }
    collect(&mut out, &word, starts, true);
    out
}

fn collect(out: &mut std::collections::BTreeSet<trgm::Trigram>, word: &[u8], starts: bool, ends: bool) {
    if word.is_empty() { return; }
    let mut padded = if starts { vec![b' ', b' '] } else { Vec::new() };
    padded.extend_from_slice(word);
    if ends { padded.push(b' '); }
    out.extend(padded.windows(3).filter_map(|w| trgm::Trigram::try_from(w).ok()));
}

/// None if the class cannot serve `column OP q`. A NULL query matches
/// nothing, since every supported operator is strict.
pub fn query(class: Class, op: &str, q: &Value) -> Res<Option<Need>> {
    if q.is_null() { return Ok(Some(Need::Any(Vec::new()))); }
    let all = |e: Vec<Vec<u8>>| if e.is_empty() { Need::Full } else { Need::All(e) };
    Ok(Some(match (class, op, q) {
        (Class::ArrayOps, "&&", _) => Need::Any(elements(q)?),
        (Class::ArrayOps, "@>", _) => all(elements(q)?),
        (Class::ArrayOps, "<@", _) => {
            let mut e = elements(q)?;
            e.push(EMPTY.to_vec());
            Need::Any(e)
        }
        (Class::ArrayOps, "=", _) => {
            let e = elements(q)?;
            if e.is_empty() { Need::Any(vec![EMPTY.to_vec()]) } else { Need::All(e) }
        }
        (Class::TrgmOps, "~~" | "~~*" | "=", Value::Text(s)) => {
            let set = if op == "=" { trgm::set(s) } else { like_trigrams(s) };
            // Without a trigram to ask for, a sequential scan is cheaper.
            if set.is_empty() { return Ok(None); }
            Need::All(trigrams(set))
        }
        // A similar string shares a trigram, whatever the threshold above 0.
        (Class::TrgmOps, "%" | "<%" | "%>" | "<<%" | "%>>", Value::Text(s)) => Need::Any(trigrams(trgm::set(s))),
        (Class::JsonbOps | Class::JsonbPathOps, "@>", Value::Jsonb(j)) => all(j.gin_query(class == Class::JsonbPathOps)),
        (Class::JsonbOps, "?", Value::Text(s)) => Need::All(vec![types::Jsonb::gin_key(s)]),
        (Class::JsonbOps, "?|", _) => Need::Any(texts(q)?),
        (Class::JsonbOps, "?&", _) => all(texts(q)?),
        (Class::HstoreOps, "@>", Value::Hstore(h)) => all(hstore(h)),
        (Class::HstoreOps, "?", Value::Text(s)) => Need::All(vec![tagged(b'K', s)]),
        (Class::HstoreOps, "?|", _) => Need::Any(keys_of(q)?),
        (Class::HstoreOps, "?&", _) => all(keys_of(q)?),
        (Class::TsVector, "@@", Value::TsQuery(q)) => Need::Clauses(search::need(q)),
        // Containment compares the lexemes alone; an empty query holds none.
        (Class::TsQuery, "@>", Value::TsQuery(q)) => all(search::words(q)),
        (Class::TsQuery, "<@", Value::TsQuery(q)) => {
            let mut e = search::words(q);
            e.push(EMPTY.to_vec());
            Need::Any(e)
        }
        (Class::Scalar, "=", _) => Need::All(vec![scalar(q)?]),
        (Class::Scalar, "<" | "<=", _) => span(true, q)?,
        (Class::Scalar, ">" | ">=", _) => span(false, q)?,
        _ => return Ok(None),
    }))
}

pub fn spec() -> Vec<btree::Column> {
    vec![btree::Column::new(Type::Int2, false), btree::Column::new(Type::Bytea, false)]
}

/// Physical keys of one key column (`column` is its position).
pub fn keys(class: Class, column: usize, v: &Value) -> Res<Vec<Vec<Value>>> {
    let n = i16::try_from(column).map_err(|_| SqlError::new("54011", "too many index columns".to_string()))?;
    Ok(entries(class, v)?.into_iter().map(|e| vec![Value::Int2(n), Value::Bytea(e)]).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use types::Array;

    fn ints(v: &[Option<i32>]) -> Value {
        let a = Array::new(vec![(v.len() as i32, 1)], v.iter().map(|x| x.map(Value::Int4)).collect()).unwrap();
        Value::Array(Type::Int4, Box::new(a))
    }

    #[test]
    fn arrays() {
        let row = entries(Class::ArrayOps, &ints(&[Some(1), Some(2), Some(2), None])).unwrap();
        assert!(row.len() == 2);
        assert!(entries(Class::ArrayOps, &ints(&[None])).unwrap() == vec![EMPTY.to_vec()]);
        assert!(entries(Class::ArrayOps, &Value::Null).unwrap().is_empty());
        assert!(query(Class::ArrayOps, "@>", &ints(&[])).unwrap() == Some(Need::Full));
        assert!(query(Class::ArrayOps, "&&", &ints(&[])).unwrap() == Some(Need::Any(Vec::new())));
        let Some(Need::Any(e)) = query(Class::ArrayOps, "<@", &ints(&[Some(1)])).unwrap() else { panic!() };
        assert!(e.len() == 2 && e.contains(&EMPTY.to_vec()));
        assert!(query(Class::ArrayOps, "?", &ints(&[])).unwrap().is_none());
    }

    #[test]
    fn scalars() {
        let one = |v: i32| entries(Class::Scalar, &Value::Int4(v)).unwrap();
        assert!(one(-1) < one(0) && one(0) < one(256));
        assert!(entries(Class::Scalar, &Value::Null).unwrap().is_empty());
        let text = |s: &str| entries(Class::Scalar, &Value::Text(s.to_string())).unwrap().remove(0);
        assert!(text("a") < text("ab") && text("ab") < text("b"));
        let long = "x".repeat(2 * LONGEST);
        assert!(text(&long).len() == LONGEST && text(&long) >= text("x"));
        let Some(Need::Clauses(c)) = query(Class::Scalar, ">", &Value::Int4(0)).unwrap() else { panic!() };
        let (lo, hi) = c[0][0].clone();
        assert!(lo == one(0)[0] && one(i32::MAX)[0] < hi);
    }

    #[test]
    fn like_patterns() {
        let t = |s: &str| like_trigrams(s).into_iter().map(|t| String::from_utf8_lossy(&t).into_owned()).collect::<Vec<_>>();
        assert!(t("%abcd%") == ["abc", "bcd"]);
        assert!(t("ab%") == ["  a", " ab"]);
        assert!(t("%ab cd") == ["  c", " cd", "ab ", "cd "]);
        assert!(t("%a_b%").is_empty());
    }

    #[test]
    fn jsonb() {
        let d = Value::Jsonb(types::Jsonb::parse(r#"{"a":[1,"b"]}"#).unwrap());
        let row = entries(Class::JsonbOps, &d).unwrap();
        let Some(Need::All(q)) = query(Class::JsonbOps, "?", &Value::Text("a".to_string())).unwrap() else { panic!() };
        assert!(q.iter().all(|e| row.contains(e)));
        assert!(query(Class::JsonbPathOps, "?", &Value::Text("a".to_string())).unwrap().is_none());
    }
}
