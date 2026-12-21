//! GIN entry extraction for the jsonb_ops and jsonb_path_ops operator
//! classes. Entries are opaque byte strings. A document and a query are
//! extracted by the same rules, so equal entries mean "may match"; the
//! caller always rechecks the operator on the heap row.
//!
//! jsonb_ops: `K` + text for every object key and for every string that
//! is an array element or a scalar document; `V` + typed scalar for every
//! scalar anywhere. jsonb_path_ops: `P` + a 64-bit hash of the object keys
//! leading to each scalar (array levels are transparent) and the scalar.
//! A document that yields no entry gets the marker `Z`, so a full index
//! scan still sees every non-NULL document.
use super::*;

/// Entries longer than this are replaced by a hash, like PostgreSQL's
/// JGIN_MAXLENGTH truncation; the recheck makes the loss harmless.
const LONGEST: usize = 512;

/// FNV-1a, 64 bits. Stable across builds and platforms.
pub fn fnv64(parts: &[&[u8]]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for p in parts {
        for b in p.iter() {
            h ^= u64::from(*b);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        // Separate parts so ("ab","c") and ("a","bc") differ.
        h ^= 0xff;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

fn bounded(mut entry: Vec<u8>) -> Vec<u8> {
    if entry.len() > LONGEST {
        let kind = entry.first().copied().unwrap_or(0);
        let h = fnv64(&[&entry]);
        entry = vec![b'H', kind];
        entry.extend_from_slice(&h.to_be_bytes());
    }
    entry
}

fn scalar(v: &Value, out: &mut Vec<u8>) {
    match v {
        Null => out.push(b'n'),
        Bool(false) => out.push(b'f'),
        Bool(true) => out.push(b't'),
        Num(n) => { out.push(b'N'); out.extend_from_slice(&n.key()); }
        Str(s) => { out.push(b'S'); out.extend_from_slice(s.as_bytes()); }
        Arr(_) | Obj(_) => {}
    }
}

fn key_entry(s: &str) -> Vec<u8> {
    let mut e = vec![b'K'];
    e.extend_from_slice(s.as_bytes());
    bounded(e)
}

impl Jsonb {
    /// Distinct, sorted entries of this document for one operator class.
    pub fn gin_entries(&self, paths: bool) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        let mut path = Vec::new();
        if paths { self.paths(&mut path, &mut out, 0); } else { self.keys(&mut out, true, 0); }
        out.sort();
        out.dedup();
        if out.is_empty() { out.push(vec![b'Z']); }
        out
    }

    /// Query entries for `@>` (and `=`): every entry the document must
    /// hold. Empty means the query cannot narrow the scan.
    pub fn gin_query(&self, paths: bool) -> Vec<Vec<u8>> {
        let mut e = self.gin_entries(paths);
        if e.len() == 1 && e.first().map_or(false, |x| x.as_slice() == b"Z") { e.clear(); }
        e
    }

    /// The `K` entry `?` looks for.
    pub fn gin_key(key: &str) -> Vec<u8> { key_entry(key) }

    fn keys(&self, out: &mut Vec<Vec<u8>>, element: bool, depth: usize) {
        if depth > LIMIT { return; }
        match &self.v {
            Arr(a) => for v in a { v.keys(out, true, depth + 1); },
            Obj(o) => for (k, v) in o {
                out.push(key_entry(k));
                v.keys(out, false, depth + 1);
            },
            v => {
                if let (Str(s), true) = (v, element) { out.push(key_entry(s)); }
                let mut e = vec![b'V'];
                scalar(v, &mut e);
                out.push(bounded(e));
            }
        }
    }

    fn paths<'a>(&'a self, path: &mut Vec<&'a str>, out: &mut Vec<Vec<u8>>, depth: usize) {
        if depth > LIMIT { return; }
        match &self.v {
            Arr(a) => for v in a { v.paths(path, out, depth + 1); },
            Obj(o) => for (k, v) in o {
                path.push(k.as_str());
                v.paths(path, out, depth + 1);
                path.pop();
            },
            v => {
                let mut leaf = Vec::new();
                scalar(v, &mut leaf);
                let mut parts: Vec<&[u8]> = path.iter().map(|p| p.as_bytes()).collect();
                parts.push(&leaf);
                let mut e = vec![b'P'];
                e.extend_from_slice(&fnv64(&parts).to_be_bytes());
                out.push(e);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(s: &str) -> Jsonb { Jsonb::parse(s).unwrap() }

    fn subset(q: &[Vec<u8>], d: &[Vec<u8>]) -> bool { q.iter().all(|e| d.contains(e)) }

    #[test]
    fn containment_implies_entry_subset() {
        let cases = [
            (r#"{"a":1,"b":{"c":[1,2,"x"]}}"#, r#"{"b":{"c":["x"]}}"#),
            (r#"["foo","bar"]"#, r#""foo""#),
            (r#"[1,[2,3]]"#, r#"[[3]]"#),
            (r#"{"n":1.0}"#, r#"{"n":1}"#),
            (r#"{"a":{}}"#, r#"{}"#),
        ];
        for paths in [false, true] {
            for (d, q) in cases {
                let (d, q) = (doc(d), doc(q));
                assert!(d.contains(&q));
                assert!(subset(&q.gin_query(paths), &d.gin_entries(paths)));
            }
        }
    }

    #[test]
    fn keys_and_markers() {
        let d = doc(r#"{"k":"v","arr":["s"]}"#);
        let e = d.gin_entries(false);
        assert!(e.contains(&Jsonb::gin_key("k")) && e.contains(&Jsonb::gin_key("s")));
        assert!(!e.contains(&Jsonb::gin_key("v")));
        assert!(doc("{}").gin_entries(false) == vec![b"Z".to_vec()]);
        assert!(doc("{}").gin_query(true).is_empty());
        let long = format!(r#"{{"{}":1}}"#, "x".repeat(2000));
        assert!(doc(&long).gin_entries(false).iter().all(|e| e.len() <= LONGEST));
    }
}
