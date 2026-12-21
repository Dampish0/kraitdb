//! LIKE searches fixed-width pieces separated by %. The first possible end
//! of an interior piece leaves the most space for all following pieces.
use crate::{complex, Regex, Result, Work};
use std::collections::HashMap;
use types::SqlError;

fn escape_char(escape: Option<&str>) -> Result<Option<char>> {
    let mut chars = escape.unwrap_or("\\").chars();
    let first = chars.next();
    if chars.next().is_some() {
        return Err(SqlError::new("22025", String::from("invalid escape string")));
    }
    Ok(first)
}

fn dangling() -> SqlError {
    SqlError::new("22025", String::from("LIKE pattern must not end with escape character"))
}

/// Literal characters before the first unescaped wildcard. For ILIKE the
/// planner must also account for folding when choosing an index range.
pub fn like_prefix(pattern: &str, escape: Option<&str>) -> Result<String> {
    let esc = escape_char(escape)?;
    let mut chars = pattern.chars();
    let mut prefix = String::new();
    while let Some(c) = chars.next() {
        if Some(c) == esc { prefix.push(chars.next().ok_or_else(dangling)?); }
        else if c == '_' || c == '%' { break; }
        else { prefix.push(c); }
    }
    Ok(prefix)
}

fn fold(c: char, insensitive: bool) -> char {
    if insensitive { c.to_ascii_lowercase() } else { c }
}

fn fixed<F: FnMut() -> bool>(text: &[char], at: usize, part: &[Option<char>], work: &mut Work<F>)
    -> Result<bool> {
    for (i, item) in part.iter().enumerate() {
        work.tick()?;
        match text.get(at + i) {
            Some(c) if item.is_none() || *item == Some(*c) => {}
            _ => return Ok(false),
        }
    }
    Ok(true)
}

/// KMP avoids rescanning nearly matching literal prefixes after a percent.
fn literal<F: FnMut() -> bool>(text: &[char], at: usize, part: &[Option<char>], work: &mut Work<F>)
    -> Result<Option<usize>> {
    let mut failure = vec![0usize; part.len()];
    let mut matched = 0;
    for i in 1..part.len() {
        work.tick()?;
        while matched > 0 && part.get(matched) != part.get(i) {
            matched = failure.get(matched - 1).copied().unwrap_or(0);
        }
        if part.get(matched) == part.get(i) { matched += 1; }
        if let Some(slot) = failure.get_mut(i) { *slot = matched; }
    }
    matched = 0;
    for i in at..text.len() {
        work.tick()?;
        let c = text.get(i).copied();
        while matched > 0 && part.get(matched) != Some(&c) {
            matched = failure.get(matched - 1).copied().unwrap_or(0);
        }
        if part.get(matched) == Some(&c) { matched += 1; }
        if matched == part.len() { return Ok(Some(i + 1)); }
    }
    Ok(None)
}

/// Shift-And tracks all partial matches of a piece containing internal _.
/// Sparse character masks keep storage linear. Bound the number of machine
/// words per input character independently of the size of the SQL datum.
fn mixed<F: FnMut() -> bool>(text: &[char], at: usize, part: &[Option<char>], work: &mut Work<F>)
    -> Result<Option<usize>> {
    if part.len() > 16384 { return Err(complex()); }
    let words = (part.len() + 63) / 64;
    let mut wild = vec![0u64; words];
    let mut states = vec![0u64; words];
    let mut masks: HashMap<(char, usize), u64> = HashMap::new();
    for (i, item) in part.iter().enumerate() {
        work.tick()?;
        let bit = 1u64 << (i % 64);
        match item {
            Some(c) => {
                let key = (*c, i / 64);
                let old = masks.get(&key).copied().unwrap_or(0);
                masks.insert(key, old | bit);
            }
            None => {
                if let Some(slot) = wild.get_mut(i / 64) { *slot |= bit; }
            }
        }
    }
    let target = 1u64 << (part.len().saturating_sub(1) % 64);
    for i in at..text.len() {
        let c = text.get(i).copied().ok_or_else(complex)?;
        let mut carry = 1;
        for (j, state) in states.iter_mut().enumerate() {
            work.tick()?;
            let mask = masks.get(&(c, j)).copied().unwrap_or(0) | wild.get(j).copied().unwrap_or(0);
            let old = *state;
            *state = ((old << 1) | carry) & mask;
            carry = old >> 63;
        }
        if states.last().copied().unwrap_or(0) & target != 0 { return Ok(Some(i + 1)); }
    }
    Ok(None)
}

fn seek<F: FnMut() -> bool>(text: &[char], at: usize, part: &[Option<char>], work: &mut Work<F>)
    -> Result<Option<usize>> {
    let mut left = 0;
    let mut right = part.len();
    while left < right && part.get(left) == Some(&None) { left += 1; }
    while right > left && part.get(right - 1) == Some(&None) { right -= 1; }
    if at + part.len() > text.len() { return Ok(None); }
    if left == right { return Ok(Some(at + left)); }
    let middle = part.get(left..right).ok_or_else(complex)?;
    let found = if middle.iter().any(|c| c.is_none()) {
        mixed(text, at + left, middle, work)?
    } else {
        literal(text, at + left, middle, work)?
    };
    if let Some(end) = found {
        let last = end + (part.len() - right);
        if last <= text.len() { return Ok(Some(last)); }
    }
    Ok(None)
}

/// LIKE (false) or ILIKE (true). None selects backslash and Some("") disables escaping.
pub fn like<F: FnMut() -> bool>(text: &str, pattern: &str, escape: Option<&str>,
    insensitive: bool, cancel: F) -> Result<bool> {
    let esc = escape_char(escape)?;
    let mut work = Work { cancel, until_check: 0, budget: 0 };
    work.tick()?;
    let mut subject = Vec::new();
    for c in text.chars() { work.tick()?; subject.push(fold(c, insensitive)); }
    let mut chars = pattern.chars();
    let mut at = 0;
    let mut anchored = true;
    loop {
        let mut part = Vec::new();
        let mut bad = false;
        let mut more = false;
        while let Some(c) = chars.next() {
            work.tick()?;
            if Some(c) == esc {
                if let Some(x) = chars.next() { part.push(Some(fold(x, insensitive))); }
                else { bad = true; break; }
            } else if c == '%' { more = true; break; }
            else if c == '_' { part.push(None); }
            else { part.push(Some(fold(c, insensitive))); }
        }
        if anchored {
            if !fixed(&subject, at, &part, &mut work)? { return Ok(false); }
            at += part.len();
        } else if !more && !bad {
            if at + part.len() > subject.len() { return Ok(false); }
            return fixed(&subject, subject.len() - part.len(), &part, &mut work);
        } else {
            let prev = at;
            at = match seek(&subject, at, &part, &mut work)? {
                Some(end) => end,
                None => return Ok(false),
            };
            if bad && prev < subject.len() && part.iter().all(|c| c.is_none()) {
                return Err(dangling());
            }
        }
        if bad { return if at < subject.len() { Err(dangling()) } else { Ok(false) }; }
        if !more { return Ok(at == subject.len()); }
        anchored = false;
    }
}

/// Translate SQL SIMILAR TO into an anchored ARE. The two optional escape-quote
/// separators give the outer pieces shortest and the middle piece longest preference.
pub fn similar_to_escape(pattern: &str, escape: Option<&str>) -> Result<String> {
    let esc = escape_char(escape)?;
    let mut chars = pattern.chars();
    let mut out = String::from("^(?:");
    let mut brackets = 0usize;
    let mut initial = false;
    let mut quotes = 0;
    while let Some(c) = chars.next() {
        if Some(c) == esc {
            if let Some(x) = chars.next() {
                if brackets == 0 && x == '"' {
                    quotes += 1;
                    match quotes {
                        1 => out.push_str("){1,1}?("),
                        2 => out.push_str("){1,1}(?:"),
                        _ => return Err(SqlError::new("2200C", String::from(
                            "SQL regular expression may not contain more than two escape-double-quote separators"))),
                    }
                } else { out.push('\\'); out.push(x); }
            }
            initial = false;
        } else if c == '[' {
            brackets += 1;
            initial = true;
            out.push(c);
        } else if brackets > 0 {
            if c == ']' && !initial { brackets -= 1; }
            if c == '\\' { out.push('\\'); }
            initial = initial && c == '^';
            out.push(c);
        } else {
            match c {
                '%' => out.push_str(".*"),
                '_' => out.push('.'),
                '(' => out.push_str("(?:"),
                '\\' | '.' | '^' | '$' => { out.push('\\'); out.push(c); }
                _ => out.push(c),
            }
        }
    }
    out.push_str(")$");
    Ok(out)
}

/// SQL SIMILAR TO with the same escape convention as LIKE.
pub fn similar_to<F: FnMut() -> bool>(text: &str, pattern: &str, escape: Option<&str>, cancel: F)
    -> Result<bool> {
    Regex::compile(&similar_to_escape(pattern, escape)?, "")?.on(text, cancel)?.regexp_like()
}

/// SQL substring(text similar pattern escape escape).
pub fn substring_similar<F: FnMut() -> bool>(text: &str, pattern: &str, escape: Option<&str>, cancel: F)
    -> Result<Option<String>> {
    Regex::compile(&similar_to_escape(pattern, escape)?, "")?.on(text, cancel)?.substring()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn like_patterns() {
        let cases: [(&str, &str, bool); 12] = [
            ("abc", "abc", true),
            ("abc", "a%", true),
            ("abc", "%c", true),
            ("abc", "%b%", true),
            ("abc", "a_c", true),
            ("abc", "a_", false),
            ("abc", "", false),
            ("", "%", true),
            ("aaab", "%ab", true),
            ("mississippi", "%iss%ppi", true),
            ("a%c", "a\\%c", true),
            ("abc", "a\\%c", false),
        ];
        for (text, pattern, expected) in cases {
            assert!(like(text, pattern, None, false, || false) == Ok(expected));
        }
        // PostgreSQL raises the escape error only if input remains.
        assert!(like("a", "a\\", None, false, || false) == Ok(false));
        assert!(like("ab", "a\\", None, false, || false).is_err());
    }
}
