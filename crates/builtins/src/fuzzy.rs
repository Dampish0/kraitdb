//! fuzzystrmatch's edit distance, Soundex and Metaphone, written from the
//! published algorithms and checked against PostgreSQL 17's answers.
use sqlbase::SqlError;

/// The longest argument `levenshtein` and `metaphone` take, in characters.
pub const MAX: usize = 255;

fn long(what: &str) -> SqlError {
    SqlError::new("22023", format!("{} exceeds the maximum length of {} bytes", what, MAX))
}

/// The cheapest way from `source` to `target` with the given costs. With a
/// bound that isn't negative, a distance over it comes back as `bound + 1`.
pub fn levenshtein(source: &str, target: &str, insert: i32, delete: i32, substitute: i32, bound: Option<i32>)
    -> Result<i32, SqlError> {
    let s: Vec<char> = source.chars().collect();
    let t: Vec<char> = target.chars().collect();
    let range = || SqlError::new("22003", "integer out of range".to_string());
    let times = |n: usize, cost: i32| i32::try_from(n).ok().and_then(|n| n.checked_mul(cost)).ok_or_else(range);
    let distance = if s.is_empty() {
        times(t.len(), insert)?
    } else if t.is_empty() {
        times(s.len(), delete)?
    } else {
        if s.len() > MAX || t.len() > MAX { return Err(SqlError::new("22023",
            format!("levenshtein argument exceeds maximum length of {} characters", MAX))); }
        // One row of the table at a time: the cost of turning the first `i`
        // characters of `source` into each prefix of `target`.
        let mut row = Vec::with_capacity(t.len().saturating_add(1));
        for j in 0..=t.len() { row.push(times(j, insert)?); }
        for (i, a) in s.iter().enumerate() {
            let mut diagonal = row.first().copied().unwrap_or(0);
            let mut left = times(i.saturating_add(1), delete)?;
            if let Some(first) = row.first_mut() { *first = left; }
            for (b, cell) in t.iter().zip(row.iter_mut().skip(1)) {
                let change = diagonal.saturating_add(if a == b { 0 } else { substitute });
                diagonal = *cell;
                left = change.min(left.saturating_add(insert)).min(diagonal.saturating_add(delete));
                *cell = left;
            }
        }
        row.last().copied().unwrap_or(0)
    };
    Ok(match bound {
        Some(max) if max >= 0 && distance > max => max.saturating_add(1),
        _ => distance,
    })
}

/// The Soundex digit of a letter; `0` for vowels and the letters that
/// carry no sound of their own.
fn soundex_code(c: char) -> char {
    match c.to_ascii_uppercase() {
        'B' | 'F' | 'P' | 'V' => '1',
        'C' | 'G' | 'J' | 'K' | 'Q' | 'S' | 'X' | 'Z' => '2',
        'D' | 'T' => '3',
        'L' => '4',
        'M' | 'N' => '5',
        'R' => '6',
        // Anything but a letter stands for itself, as in PostgreSQL.
        c if !c.is_ascii_alphabetic() => c,
        _ => '0',
    }
}

/// Four characters for how a word sounds, or nothing for a string without
/// letters. A letter repeats a digit unless the character before it has the
/// same one.
pub fn soundex(text: &str) -> String {
    let mut chars = text.chars().skip_while(|c| !c.is_ascii_alphabetic());
    let Some(first) = chars.next() else { return String::new() };
    let mut out = String::from(first.to_ascii_uppercase());
    let mut previous = first;
    for c in chars {
        if out.len() >= 4 { break; }
        if c.is_ascii_alphabetic() {
            let code = soundex_code(c);
            if code != '0' && code != soundex_code(previous) { out.push(code); }
        }
        previous = c;
    }
    while out.len() < 4 { out.push('0'); }
    out
}

/// How many of the four Soundex characters agree.
pub fn difference(a: &str, b: &str) -> i32 {
    let (a, b) = (soundex(a), soundex(b));
    let same = a.chars().zip(b.chars()).filter(|(x, y)| x == y).count();
    // Two strings without letters agree on nothing that differs.
    if a.is_empty() && b.is_empty() { 4 } else { i32::try_from(same).unwrap_or(0) }
}

fn vowel(c: char) -> bool { matches!(c, 'A' | 'E' | 'I' | 'O' | 'U') }
/// The vowels that soften a preceding C or G.
fn softens(c: char) -> bool { matches!(c, 'E' | 'I' | 'Y') }

/// Lawrence Philips' Metaphone: the consonant sounds of an English word, at
/// most `length` of them.
pub fn metaphone(text: &str, length: i32) -> Result<String, SqlError> {
    if text.chars().count() > MAX { return Err(long("argument")); }
    if i64::from(length) > MAX as i64 { return Err(long("output")); }
    if length <= 0 { return Err(SqlError::new("2200F", "output cannot be empty string".to_string())); }
    let length = usize::try_from(length).unwrap_or(0);
    let word: Vec<char> = text.chars().map(|c| c.to_ascii_uppercase()).collect();
    // Past either end reads as no letter.
    let at = |i: usize| word.get(i).copied().unwrap_or('\0');
    let back = |i: usize, n: usize| i.checked_sub(n).map_or('\0', at);
    let mut out = String::new();
    let mut i = word.iter().position(char::is_ascii_alphabetic).unwrap_or(word.len());
    let next = at(i.saturating_add(1));
    let (start, used) = match at(i) {
        'A' if next == 'E' => (Some('E'), 2),
        'A' => (Some('A'), 1),
        'G' | 'K' | 'P' if next == 'N' => (Some('N'), 2),
        'W' if next == 'R' => (Some('R'), 2),
        'W' if next == 'H' => (Some('H'), 2),
        'W' if vowel(next) => (Some('W'), 2),
        'X' => (Some('S'), 1),
        c @ ('E' | 'I' | 'O' | 'U') => (Some(c), 1),
        _ => (None, 0),
    };
    out.extend(start);
    i = i.saturating_add(used);
    while i < word.len() && out.len() < length {
        let c = at(i);
        let (next, after, previous) = (at(i.saturating_add(1)), at(i.saturating_add(2)), back(i, 1));
        let mut skip = 0;
        if c.is_ascii_alphabetic() && !(c == previous && c != 'C') {
            match c {
                'B' if previous != 'M' => out.push('B'),
                'C' if softens(next) => {
                    if next == 'I' && after == 'A' { out.push('X'); }
                    else if previous != 'S' { out.push('S'); }
                }
                'C' if next == 'H' => {
                    out.push(if after == 'R' || previous == 'S' { 'K' } else { 'X' });
                    skip = 1;
                }
                'C' | 'Q' => out.push('K'),
                'D' if next == 'G' && softens(after) => { out.push('J'); skip = 1; }
                'D' => out.push('T'),
                'G' if next == 'H' => {
                    // "-gh-" is F, except where an earlier letter silences it.
                    if !(matches!(back(i, 3), 'B' | 'D' | 'H') || back(i, 4) == 'H') { out.push('F'); skip = 1; }
                }
                'G' if next == 'N' => {
                    let silent = !after.is_ascii_alphabetic() || after == 'E' && at(i.saturating_add(3)) == 'D';
                    if !silent { out.push('K'); }
                }
                'G' => out.push(if softens(next) { 'J' } else { 'K' }),
                'H' if vowel(next) && !matches!(previous, 'C' | 'G' | 'P' | 'S' | 'T') => out.push('H'),
                'K' if previous != 'C' => out.push('K'),
                'P' => out.push(if next == 'H' { 'F' } else { 'P' }),
                'S' if next == 'I' && matches!(after, 'O' | 'A') => out.push('X'),
                'S' if next == 'C' && after == 'H' && at(i.saturating_add(3)) == 'W' => { out.push('X'); skip = 2; }
                'S' if next == 'H' => { out.push('X'); skip = 1; }
                'S' => out.push('S'),
                'T' if next == 'I' && matches!(after, 'O' | 'A') => out.push('X'),
                'T' if next == 'H' => { out.push('0'); skip = 1; }
                'T' => out.push('T'),
                'V' => out.push('F'),
                'W' | 'Y' if vowel(next) => out.push(c),
                'X' => { out.push('K'); out.push('S'); }
                'Z' => out.push('S'),
                'F' | 'J' | 'L' | 'M' | 'N' | 'R' => out.push(c),
                _ => {}
            }
        }
        i = i.saturating_add(1).saturating_add(skip);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distances_and_codes() {
        assert!(levenshtein("GUMBO", "GAMBOL", 1, 1, 1, None).ok() == Some(2));
        assert!(levenshtein("extensive", "exhaustive", 1, 1, 1, Some(2)).ok() == Some(3));
        assert!(levenshtein("", "abc", 2, 1, 1, None).ok() == Some(6));
        assert!(soundex("Anne") == "A500");
        assert!(soundex("Tymczak") == "T522");
        assert!(difference("Anne", "Ann") == 4);
        assert!(metaphone("GUMBO", 4).ok() == Some("KM".to_string()));
    }
}
