//! `pg_stat_statements` and `CREATE EXTENSION`: query normalization, the
//! in-memory statement table, and the extension catalog record (tag 247).
//!
//! The table is process-wide and not durable: PostgreSQL saves it at shutdown
//! (`pg_stat_statements.save`), rattleDB starts empty. Statements are normalized
//! from their token stream: constants become `$n`, numbered after the highest
//! `$n` already in the text. The query id is a hash of a canonical token
//! stream (comments and spacing ignored), so it is stable across restarts but
//! not equal to PostgreSQL's, which hashes the parse tree.
use sql::lexer::{tokenize, Token, TokenKind};
use std::collections::BTreeMap;
use std::sync::Mutex;

pub const NAME: &str = "pg_stat_statements";
pub const VERSION: &str = "1.11";
/// Extensions CREATE EXTENSION can install: name, version, trusted (a
/// non-superuser with CREATE on the database may install it).
/// A function, as a longer constant table would need constant evaluation.
pub fn available() -> [(&'static str, &'static str, bool, &'static str); 13] {[
    ("bloom", "1.0", false, "bloom access method - signature file based index"),
    ("btree_gin", "1.3", true, "support for indexing common datatypes in GIN"),
    ("btree_gist", "1.7", true, "support for indexing common datatypes in GiST"),
    ("citext", "1.6", true, "data type for case-insensitive character strings"),
    ("fuzzystrmatch", "1.2", true, "determine similarities and distance between strings"),
    (NAME, VERSION, false, "track planning and execution statistics of all SQL statements executed"),
    ("hstore", "1.8", true, "data type for storing sets of (key, value) pairs"),
    ("ltree", "1.3", true, "data type for hierarchical tree-like structures"),
    ("pg_trgm", "1.6", true, "text similarity measurement and index searching based on trigrams"),
    ("pgcrypto", "1.3", true, "cryptographic functions"),
    ("tablefunc", "1.0", true, "functions that manipulate whole tables, including crosstab"),
    ("unaccent", "1.1", true, "text search dictionary that removes accents"),
    ("uuid-ossp", "1.1", true, "generate universally unique identifiers (UUIDs)"),
]}
/// Nesting of parentheses tracked while normalizing; deeper text is kept as is.
const DEPTH: usize = 64;

/// Words after which an operand starts, so a following `-` is a sign.
const OPENERS: &[&str] = &["select", "where", "and", "or", "not", "when", "then", "else", "by", "on", "having", "limit",
    "offset", "in", "between", "values", "set", "return", "returning", "using", "from", "case", "distinct", "is", "like",
    "ilike", "any", "all", "some", "exists", "union", "intersect", "except", "join", "rows", "fetch", "first", "next", "as"];
/// Words that end a GROUP BY / ORDER BY list.
const CLAUSES: &[&str] = &["limit", "offset", "having", "fetch", "for", "union", "intersect", "except", "window", "select",
    "from", "where", "returning", "on", "using", "group", "into", "values", "set"];
/// Words that may follow a bare ordinal in GROUP BY / ORDER BY.
const AFTER_ORDINAL: &[&str] = &["asc", "desc", "nulls", "limit", "offset", "having", "fetch", "for", "union", "intersect",
    "except", "window", "using"];
const QUERIES: &[&str] = &["select", "with", "values", "table", "insert", "update", "delete", "merge"];

/// The normalized form of one statement.
pub struct Normal {
    pub text: String,
    /// Canonical token stream the query id is hashed from.
    pub key: String,
    /// Utility statements are counted only while `track_utility` is on.
    pub utility: bool,
    /// PREPARE itself is not counted; its EXECUTEs are.
    pub skip: bool,
}

fn word(t: &Token) -> Option<&str> {
    match &t.kind { TokenKind::Word { text, quoted: false } => Some(text.as_str()), _ => None }
}

fn is_word(t: Option<&Token>, w: &str) -> bool { t.and_then(word) == Some(w) }

fn operand_end(t: &Token) -> bool {
    match &t.kind {
        TokenKind::Number(_) | TokenKind::String(_) | TokenKind::Param(_) | TokenKind::RParen | TokenKind::RBracket => true,
        TokenKind::Word { text, quoted } => *quoted || !OPENERS.contains(&text.as_str()),
        _ => false,
    }
}

/// Index of the first token that is normalized, or `None` for text kept verbatim.
fn start(tokens: &[Token], executing: bool) -> Option<usize> {
    let first = tokens.first().and_then(word)?;
    if QUERIES.contains(&first) || first == "explain" { return Some(0); }
    if first == "prepare" {
        let at = tokens.iter().position(|t| word(t) == Some("as"))?;
        return if executing { Some(at.saturating_add(1)) } else { Some(usize::MAX) };
    }
    if first == "create" {
        let at = tokens.iter().position(|t| word(t) == Some("as"))?;
        let kinds = tokens.get(..at)?;
        let table = kinds.iter().any(|t| matches!(word(t), Some("table" | "materialized")));
        let view = kinds.iter().any(|t| word(t) == Some("view")) && !kinds.iter().any(|t| word(t) == Some("materialized"));
        let next = tokens.get(at.saturating_add(1)).and_then(word);
        if table && !view && matches!(next, Some("select" | "with" | "values" | "table")) { return Some(0); }
    }
    None
}

/// Normalizes one statement. Text that does not lex is kept verbatim.
pub fn normalize(src: &str, executing: bool) -> Normal {
    let mut body = src.trim();
    loop {
        let t = body.trim_end();
        match t.strip_suffix(';') { Some(r) => body = r, None => { body = t; break; } }
    }
    let mut tokens = match tokenize(body) { Ok(t) => t, Err(_) => return Normal { text: body.to_string(), key: body.to_string(), utility: true, skip: false } };
    if matches!(tokens.last().map(|t| &t.kind), Some(TokenKind::Eof)) { tokens.pop(); }
    let first = tokens.first().and_then(word).unwrap_or("");
    let utility = !QUERIES.contains(&first);
    let from = start(&tokens, executing);
    let skip = first == "prepare" && !executing;
    let deallocate = first == "deallocate" && tokens.len() == 2 && !is_word(tokens.get(1), "all") && tokens.get(1).map_or(false, |t| matches!(t.kind, TokenKind::Word { .. }));
    let mut out = String::new();
    let mut key = String::new();
    let mut last = 0usize;
    let mut next = 0u32;
    for t in &tokens {
        if let TokenKind::Param(p) = &t.kind {
            let n = p.trim_start_matches('$').parse::<u32>().unwrap_or(0);
            next = next.max(n);
        }
    }
    let mut replace = |out: &mut String, key: &mut String, from: usize, to: usize, next: &mut u32| {
        *next = next.saturating_add(1);
        out.push_str(body.get(last..from).unwrap_or_default());
        out.push('$');
        out.push_str(&next.to_string());
        last = to;
        key.push_str("$ ");
    };
    if deallocate {
        if let Some(t) = tokens.get(1) { replace(&mut out, &mut key, t.start, t.end, &mut next); }
        out.push_str(body.get(last..).unwrap_or_default());
        key.insert_str(0, "deallocate ");
        return Normal { text: out, key, utility, skip };
    }
    let from = from.unwrap_or(usize::MAX);
    // (in GROUP/ORDER BY, inside CAST) per open parenthesis.
    let mut stack: Vec<(bool, bool)> = vec![(false, false)];
    // 1: a type name is expected, 2: one was read.
    let mut typing = 0u8;
    let mut i = 0usize;
    while let Some(t) = tokens.get(i) {
        let live = i >= from;
        let mut step = 1usize;
        let mut kept = true;
        match &t.kind {
            TokenKind::LParen => {
                if typing > 0 && live {
                    // A type modifier such as numeric(5,2) is not a constant.
                    let mut depth = 0usize;
                    let mut j = i;
                    while let Some(u) = tokens.get(j) {
                        match u.kind { TokenKind::LParen => depth = depth.saturating_add(1), TokenKind::RParen => { depth = depth.saturating_sub(1); if depth == 0 { break; } } _ => {} }
                        key.push_str(body.get(u.start..u.end).unwrap_or_default());
                        key.push(' ');
                        j = j.saturating_add(1);
                    }
                    key.push_str(") ");
                    step = j.saturating_sub(i).saturating_add(1);
                    typing = 0;
                    kept = false;
                } else if stack.len() < DEPTH {
                    let cast = i > 0 && tokens.get(i.saturating_sub(1)).and_then(word) == Some("cast");
                    stack.push((false, cast));
                }
            }
            TokenKind::RParen => { if stack.len() > 1 { stack.pop(); } typing = 0; }
            TokenKind::DoubleColon => typing = 1,
            TokenKind::Word { text, quoted } => {
                let lower = text.as_str();
                if !quoted && live {
                    if let Some(top) = stack.last_mut() {
                        if lower == "by" { top.0 = true; } else if CLAUSES.contains(&lower) { top.0 = false; }
                        if lower == "as" && top.1 { typing = 1; kept = true; }
                    }
                }
                if typing == 1 && !(lower == "as" && !quoted) { typing = 2; }
                else if typing == 2 && !matches!(lower, "precision" | "varying" | "with" | "without" | "time" | "zone") { typing = 0; }
                let constant = !quoted && live && matches!(lower, "true" | "false" | "null") && !is_word(i.checked_sub(1).and_then(|p| tokens.get(p)), "is")
                    && !(is_word(i.checked_sub(1).and_then(|p| tokens.get(p)), "not") && is_word(i.checked_sub(2).and_then(|p| tokens.get(p)), "is"));
                if constant {
                    replace(&mut out, &mut key, t.start, t.end, &mut next);
                    kept = false;
                }
            }
            TokenKind::Number(_) | TokenKind::String(_) if live => {
                let ordinal = matches!(t.kind, TokenKind::Number(_))
                    && stack.last().map_or(false, |s| s.0)
                    && i.checked_sub(1).and_then(|p| tokens.get(p)).map_or(false, |p| matches!(p.kind, TokenKind::Comma) || word(p) == Some("by"))
                    && tokens.get(i.saturating_add(1)).map_or(true, |n| matches!(n.kind, TokenKind::Comma | TokenKind::RParen | TokenKind::Semicolon)
                        || word(n).map_or(false, |w| AFTER_ORDINAL.contains(&w)));
                if !ordinal {
                    replace(&mut out, &mut key, t.start, t.end, &mut next);
                    kept = false;
                }
                typing = 0;
            }
            TokenKind::Op(o) if live && o == "-" && tokens.get(i.saturating_add(1)).map_or(false, |n| matches!(n.kind, TokenKind::Number(_)))
                && !i.checked_sub(1).and_then(|p| tokens.get(p)).map_or(false, operand_end) => {
                // A sign belongs to the constant that follows it.
                if let Some(n) = tokens.get(i.saturating_add(1)) { replace(&mut out, &mut key, t.start, n.end, &mut next); }
                step = 2;
                kept = false;
                typing = 0;
            }
            _ => { typing = 0; }
        }
        if kept {
            match &t.kind {
                TokenKind::Word { text, quoted: false } => key.push_str(text),
                _ => key.push_str(body.get(t.start..t.end).unwrap_or_default()),
            }
            key.push(' ');
        }
        i = i.saturating_add(step);
    }
    out.push_str(body.get(last..).unwrap_or_default());
    Normal { text: out, key, utility, skip }
}

pub fn hash(key: &str) -> i64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in key.bytes() { h ^= u64::from(b); h = h.wrapping_mul(0x0100_0000_01b3); }
    h as i64
}

/// Longest query text kept for one statement.
const TEXT_LIMIT: usize = 16 * 1024;
/// Most query-text bytes held by the whole table.
const TOTAL_LIMIT: usize = 32 * 1024 * 1024;

/// One statement's totals.
#[derive(Clone, Default)]
pub struct Entry {
    pub text: String,
    pub calls: i64,
    pub rows: i64,
    pub total: f64,
    pub min: f64,
    pub max: f64,
    pub mean: f64,
    pub m2: f64,
    pub since: i64,
    pub minmax_since: i64,
}

#[derive(Default)]
struct Inner {
    /// Keyed by (query id, user, database), as PostgreSQL keys by userid, dbid and queryid.
    entries: BTreeMap<(i64, u32, u32), Entry>,
    dealloc: i64,
    reset: i64,
}

/// The shared statement table.
#[derive(Default)]
pub struct Book(Mutex<Inner>);

impl Book {
    fn with<R>(&self, f: impl FnOnce(&mut Inner) -> R) -> Option<R> {
        self.0.lock().ok().map(|mut g| f(&mut g))
    }

    pub fn record(&self, user: u32, database: u32, id: i64, text: &str, rows: i64, ms: f64, now: i64, max: usize) {
        self.with(|g| {
            let k = (id, user, database);
            if !g.entries.contains_key(&k) && g.entries.len() >= max.max(1) {
                // Like PostgreSQL: drop the 5% least-called entries.
                let mut order: Vec<((i64, u32, u32), i64)> = g.entries.iter().map(|(k, e)| (*k, e.calls)).collect();
                order.sort_by_key(|o| o.1);
                let n = (order.len() / 20).max(1);
                for (k, _) in order.into_iter().take(n) { g.entries.remove(&k); g.dealloc = g.dealloc.saturating_add(1); }
            }
            // Bound the held text like PostgreSQL bounds its query-text file: one text is
            // cut at TEXT_LIMIT bytes and the table as a whole holds at most TOTAL_LIMIT.
            let mut keep = text.len().min(TEXT_LIMIT);
            while keep > 0 && !text.is_char_boundary(keep) { keep -= 1; }
            let held: usize = g.entries.values().map(|e| e.text.len()).sum();
            if !g.entries.contains_key(&k) && held.saturating_add(keep) > TOTAL_LIMIT {
                let mut order: Vec<((i64, u32, u32), i64)> = g.entries.iter().map(|(k, e)| (*k, e.calls)).collect();
                order.sort_by_key(|o| o.1);
                let n = (order.len() / 20).max(1);
                for (k, _) in order.into_iter().take(n) { g.entries.remove(&k); g.dealloc = g.dealloc.saturating_add(1); }
            }
            let e = g.entries.entry(k).or_insert_with(|| Entry { text: text.get(..keep).unwrap_or("").to_string(), since: now, minmax_since: now, ..Entry::default() });
            e.calls = e.calls.saturating_add(1);
            e.rows = e.rows.saturating_add(rows);
            e.total += ms;
            if e.calls == 1 { e.min = ms; e.max = ms; } else { e.min = e.min.min(ms); e.max = e.max.max(ms); }
            let delta = ms - e.mean;
            e.mean += delta / e.calls as f64;
            e.m2 += delta * (ms - e.mean);
        });
    }

    /// Rows, deallocation count and last reset time.
    pub fn snapshot(&self) -> (Vec<((i64, u32, u32), Entry)>, i64, i64) {
        self.with(|g| (g.entries.iter().map(|(k, e)| (*k, e.clone())).collect(), g.dealloc, g.reset)).unwrap_or_default()
    }

    pub fn clear(&self, user: u32, database: u32, query: i64, minmax: bool, now: i64) {
        self.with(|g| {
            if user == 0 && database == 0 && query == 0 && !minmax {
                g.entries.clear();
                g.dealloc = 0;
                g.reset = now;
                return;
            }
            let hit: Vec<(i64, u32, u32)> = g.entries.keys()
                .filter(|k| (user == 0 || k.1 == user) && (database == 0 || k.2 == database) && (query == 0 || k.0 == query)).cloned().collect();
            for k in hit {
                if minmax {
                    if let Some(e) = g.entries.get_mut(&k) { e.min = e.mean; e.max = e.mean; e.minmax_since = now; }
                } else {
                    g.entries.remove(&k);
                }
            }
            if user == 0 && database == 0 && query == 0 { g.reset = now; }
        });
    }
}

pub fn rows_of(tag: &str) -> i64 {
    let mut words = tag.split_whitespace();
    match words.next() {
        Some("SELECT" | "INSERT" | "UPDATE" | "DELETE" | "MERGE" | "COPY" | "FETCH" | "MOVE") => tag.split_whitespace().last().and_then(|n| n.parse().ok()).unwrap_or(0),
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(s: &str) -> String { normalize(s, false).text }

    #[test]
    fn constants_become_parameters() {
        assert!(text("SELECT 1, 'a', NULL, true") == "SELECT $1, $2, $3, $4");
        assert!(text("select a from t where id = $2 and b = 5;") == "select a from t where id = $2 and b = $3");
        assert!(text("SELECT -5, - 5, 1 - 5, a - 1") == "SELECT $1, $2, $3 - $4, a - $5");
    }

    #[test]
    fn ordinals_and_types_are_kept() {
        assert!(text("SELECT a FROM t ORDER BY 1 LIMIT 5") == "SELECT a FROM t ORDER BY 1 LIMIT $1");
        assert!(text("SELECT 1::numeric(5,2)") == "SELECT $1::numeric(5,2)");
        assert!(text("SELECT x IS NULL, y IS NOT NULL") == "SELECT x IS NULL, y IS NOT NULL");
    }

    #[test]
    fn utility_statements_are_verbatim() {
        assert!(text("SET work_mem = '8MB'") == "SET work_mem = '8MB'");
        assert!(text("CREATE INDEX i ON t (a) WHERE a > 5") == "CREATE INDEX i ON t (a) WHERE a > 5");
        assert!(text("CREATE TABLE x AS SELECT 1") == "CREATE TABLE x AS SELECT $1");
        assert!(text("EXPLAIN SELECT * FROM t WHERE id = 5") == "EXPLAIN SELECT * FROM t WHERE id = $1");
    }

    #[test]
    fn query_ids_ignore_spacing_and_comments() {
        let a = normalize("SELECT  1 -- x", false);
        let b = normalize("select 2", false);
        assert!(a.key.to_lowercase() == b.key.to_lowercase());
        assert!(hash("a") != hash("b"));
    }
}
