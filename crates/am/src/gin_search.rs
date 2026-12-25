//! GIN `tsvector_ops`: an entry for each lexeme of a vector, and what a `tsquery` asks of them.
//!
//! A query's need is kept as a conjunction of clauses, each satisfied by any of its spans. That
//! is weaker than the query itself where it has to be, which is safe: every row is rechecked.

use super::*;
use types::fts::{Item, Query, Vector};

/// An inclusive range of entries: one entry, or all that begin with a prefix.
pub type Span = (Vec<u8>, Vec<u8>);

type Clauses = Vec<Vec<Span>>;

/// The most clauses, and spans in one clause, that a query is turned into.
const MOST: usize = 32;

fn entry(word: &str) -> Vec<u8> {
    let mut entry = vec![b'L'];
    entry.extend_from_slice(word.as_bytes());
    bounded(entry)
}

pub(crate) fn entries(v: &Vector) -> Vec<Vec<u8>> {
    let mut out: Vec<Vec<u8>> = v.words.iter().map(|w| entry(&w.text)).collect();
    out.sort();
    out.dedup();
    if out.is_empty() {
        out.push(EMPTY.to_vec());
    }
    out
}

/// The entries of the lexemes that a query names.
pub(crate) fn words(q: &Query) -> Vec<Vec<u8>> {
    let mut out: Vec<Vec<u8>> = q.items.iter().filter_map(|item| match item {
        Item::Val { word, .. } => Some(entry(word)),
        _ => None,
    }).collect();
    out.sort();
    out.dedup();
    out
}

/// The clause one operand of a query asks for.
fn operand(word: &str, prefix: bool) -> Vec<Span> {
    if !prefix {
        let e = entry(word);
        return vec![(e.clone(), e)];
    }
    let mut low = vec![b'L'];
    low.extend_from_slice(word.as_bytes());
    low.truncate(LONGEST);
    // No UTF-8 string holds the byte 255.
    let mut high = low.clone();
    high.push(255);
    // Long lexemes are stored hashed, so any of them could begin with the prefix.
    vec![(low, high), (vec![b'H'], vec![b'H', 255, 255, 255, 255, 255, 255, 255, 255, 255])]
}

/// Either side's rows: each clause of one joined with each of the other.
fn either(left: Clauses, right: Clauses) -> Clauses {
    let mut out = Vec::new();
    for a in &left {
        for b in &right {
            if out.len() < MOST && a.len().saturating_add(b.len()) <= MOST {
                let mut clause = a.clone();
                clause.extend_from_slice(b);
                out.push(clause);
            }
        }
    }
    out
}

/// What the rows that match `q` hold. No clause at all means that the index can't narrow them, and
/// an empty clause that there are none.
pub(crate) fn need(q: &Query) -> Clauses {
    if q.is_empty() {
        return vec![Vec::new()];
    }
    let mut stack: Vec<Clauses> = Vec::new();
    for item in &q.items {
        let clauses = match item {
            Item::Val { word, prefix, .. } => vec![operand(word, *prefix)],
            // What doesn't hold a lexeme can't be asked of an index of the lexemes held.
            Item::Not => {
                stack.pop();
                Vec::new()
            }
            Item::And | Item::Phrase(_) => {
                let (right, left) = (stack.pop().unwrap_or_default(), stack.pop().unwrap_or_default());
                let mut both = left;
                both.extend(right.into_iter().take(MOST.saturating_sub(both.len())));
                both
            }
            Item::Or => {
                let (right, left) = (stack.pop().unwrap_or_default(), stack.pop().unwrap_or_default());
                either(left, right)
            }
            Item::Stop => Vec::new(),
        };
        stack.push(clauses);
    }
    stack.pop().unwrap_or_default()
}
