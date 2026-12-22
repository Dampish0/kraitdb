//! `standard_conforming_strings = off`: a backslash in a plain `'...'` is an
//! escape. The text is rewritten once, on arrival, with `E'...'` in place of
//! such literals. Whatever keeps the text later, such as a view, then means the
//! same under every setting.

use crate::lexer::{tokenize_escaped, TokenKind};
use types::SqlError;

/// A warning about one literal, for `escape_string_warning`.
pub struct Nonstandard {
    pub error: SqlError,
}

/// `src` for a session with the setting off, and what to warn about.
/// Positions in the warnings are those of `src`.
pub fn conforming(src: &str) -> Result<(String, Vec<Nonstandard>), SqlError> {
    let mut out = String::new();
    let mut warnings = Vec::new();
    let mut from = 0usize;
    for token in tokenize_escaped(src)? {
        let text = src.get(token.start..token.end).unwrap_or("");
        if !matches!(token.kind, TokenKind::String(_)) || !text.starts_with('\'') { continue; }
        let Some((_, rest)) = text.split_once('\\') else { continue; };
        let (what, hint) = match rest.chars().next() {
            Some('\\') => ("\\\\", "Use the escape string syntax for backslashes, e.g., E'\\\\'."),
            Some('\'') => ("\\'", "Use '' to write quotes in strings, or use the escape string syntax (E'...')."),
            _ => ("escape", "Use the escape string syntax for escapes, e.g., E'\\r\\n'."),
        };
        warnings.push(Nonstandard {
            error: SqlError::at("22P06", format!("nonstandard use of {} in a string literal", what), token.start).with_hint(hint.to_string()),
        });
        out.push_str(src.get(from..token.start).unwrap_or(""));
        // The space keeps the letter apart from a word right before the quote.
        out.push_str(" E");
        from = token.start;
    }
    out.push_str(src.get(from..).unwrap_or(""));
    Ok((out, warnings))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_literals_with_backslashes_change() {
        let (text, warnings) = match conforming("select'a\\nb', 'c\\'d', E'\\t', 'x', $$\\$$, \"a\\b\"") { Ok(x) => x, Err(_) => (String::new(), Vec::new()) };
        assert!(text == "select E'a\\nb',  E'c\\'d', E'\\t', 'x', $$\\$$, \"a\\b\"");
        assert!(warnings.len() == 2);
        assert!(conforming("select U&'d\\0061t'").is_err());
    }
}
