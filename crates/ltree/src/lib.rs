//! The ltree extension's values: label paths (`ltree`), patterns over them
//! (`lquery`) and boolean searches of their labels (`ltxtquery`), with
//! PostgreSQL's input rules, printing, order and matching. No SQL, types of
//! the engine or storage are known here.
use sqlbase::SqlError;

mod path;
mod query;
mod search;
#[cfg(test)]
mod tests;

pub use path::{lca, Ltree};
pub use query::Lquery;
pub use search::Ltxtquery;

pub type Result<T> = std::result::Result<T, SqlError>;

/// Characters in one label.
const MAX_LABEL: usize = 1000;
/// Labels in a path, levels in a pattern and variants in a level.
const MAX_LEVELS: usize = 65535;

fn error(code: &'static str, message: &str) -> SqlError { SqlError::new(code, message.to_string()) }

fn label_char(c: char) -> bool { c.is_ascii_alphanumeric() || c == '_' || c == '-' }

fn label_too_long(length: usize, at: usize) -> SqlError {
    error("42622", "label string is too long").with_detail(format!(
        "Label length is {}, must be at most {}, at character {}.", length, MAX_LABEL, at))
}

/// The `@`, `*` and `%` after a word of a query.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
struct Flags {
    /// `@`: ignore case.
    fold: bool,
    /// `*`: the word is a prefix.
    prefix: bool,
    /// `%`: match words separated by underscores.
    words: bool,
}

impl Flags {
    /// Whether `c` is a modifier; it is remembered if so.
    fn read(&mut self, c: char) -> bool {
        match c {
            '@' => self.fold = true,
            '*' => self.prefix = true,
            '%' => self.words = true,
            _ => return false,
        }
        true
    }

    fn print(&self, out: &mut String) {
        if self.words { out.push('%'); }
        if self.fold { out.push('@'); }
        if self.prefix { out.push('*'); }
    }

    fn same(&self, label: &[u8], pattern: &[u8]) -> bool {
        let head = if self.prefix { label.get(..pattern.len()) } else { Some(label) };
        head.is_some_and(|head| if self.fold { head.eq_ignore_ascii_case(pattern) } else { head == pattern })
    }

    /// Whether a label of a path satisfies this word of a query.
    fn matches(&self, label: &str, pattern: &str) -> bool {
        if !self.words { return self.same(label.as_bytes(), pattern.as_bytes()); }
        pattern.split('_').filter(|w| !w.is_empty()).all(|wanted| {
            label.split('_').filter(|w| !w.is_empty()).any(|word| self.same(word.as_bytes(), wanted.as_bytes()))
        })
    }
}

/// The text of a value's binary form: a version byte of 1, then the text.
fn versioned<'a>(bytes: &'a [u8], name: &str) -> Result<&'a str> {
    let Some((version, text)) = bytes.split_first() else {
        return Err(error("08P01", "insufficient data left in message"));
    };
    if *version != 1 {
        return Err(SqlError::new("XX000", format!("unsupported {} version number {}", name, version)));
    }
    std::str::from_utf8(text).map_err(|_| error("22021", "invalid byte sequence for encoding \"UTF8\""))
}

fn version_one(text: &str) -> Vec<u8> {
    let mut out = vec![1u8];
    out.extend_from_slice(text.as_bytes());
    out
}
