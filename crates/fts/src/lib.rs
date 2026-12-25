//! PostgreSQL's full-text search: `tsvector`, `tsquery`, the default parser, the `simple`,
//! `english` and `french` configurations, ranking and headlines.
//!
//! The crate knows nothing about SQL values or the engine. Everything here sees client text or
//! stored bytes, so it is total.

pub mod config;
pub mod french;
pub mod headline;
pub mod matching;
pub mod parser;
pub mod query;
pub mod rank;
pub mod stem;
pub mod tree;
pub mod tsq;
pub mod vector;

#[cfg(test)]
mod fixtures;
#[cfg(test)]
mod tests;

pub use config::{Chain, Config, Dictionary};
pub use query::{Item, Query};
pub use vector::{Vector, Word};

use sqlbase::SqlError;

/// Messages that a function raises besides its result, such as "word is too long to be indexed".
#[derive(Debug, Clone, PartialEq)]
pub struct Notice {
    pub message: String,
    pub detail: Option<String>,
}

/// The longest lexeme in bytes, as PostgreSQL has it.
pub const MAX_WORD: usize = 2047;

/// The highest position that a lexeme can have; later ones are clamped to it.
pub const MAX_POSITION: u32 = 16383;

pub(crate) fn error(code: &'static str, message: &str) -> SqlError {
    SqlError::new(code, message.to_string())
}

/// Writes `word` in quotes, with quotes and backslashes doubled.
pub(crate) fn quote(out: &mut String, word: &str) {
    out.push('\'');
    for c in word.chars() {
        if c == '\'' || c == '\\' {
            out.push(c);
        }
        out.push(c);
    }
    out.push('\'');
}

/// Reads one lexeme of `tsvector` or `tsquery` text input starting at `from`, which isn't a space.
/// Returns the word and where it ends, or `None` if the quoting is wrong or the word is empty.
pub(crate) fn read_word(chars: &[char], from: usize, in_query: bool) -> Option<(String, usize)> {
    let mut at = from;
    let mut word = String::new();
    let quoted = chars.get(at) == Some(&'\'');
    if quoted {
        at = at.saturating_add(1);
    }
    loop {
        let next = chars.get(at).copied();
        match next {
            None => {
                if quoted {
                    return None;
                }
                break;
            }
            Some('\\') => {
                let escaped = chars.get(at.saturating_add(1)).copied()?;
                word.push(escaped);
                at = at.saturating_add(2);
            }
            Some('\'') if quoted => {
                if chars.get(at.saturating_add(1)) == Some(&'\'') {
                    word.push('\'');
                    at = at.saturating_add(2);
                } else {
                    at = at.saturating_add(1);
                    break;
                }
            }
            Some(c) => {
                if !quoted {
                    if c.is_ascii_whitespace() || c == ':' && !word.is_empty() {
                        break;
                    }
                    if in_query && !word.is_empty() && matches!(c, '!' | '&' | '|' | '(' | ')' | '<') {
                        break;
                    }
                }
                word.push(c);
                at = at.saturating_add(1);
            }
        }
    }
    if word.is_empty() {
        return None;
    }
    Some((word, at))
}
