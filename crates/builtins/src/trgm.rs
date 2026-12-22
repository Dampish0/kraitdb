//! pg_trgm's trigrams and similarities, from its documentation and observed
//! behaviour. A word is a run of ASCII letters and digits (the server's "C"
//! character type), lowercased, with two blanks before it and one after.
use std::collections::{BTreeMap, BTreeSet};
use sqlbase::SqlError;

pub type Trigram = [u8; 3];

/// Asked between steps, so that long strings can be cancelled.
pub type Cancel<'a> = &'a dyn Fn() -> Result<(), SqlError>;

/// The words of `text`, lowercased.
pub fn words(text: &str) -> impl Iterator<Item = Vec<u8>> + '_ {
    text.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty())
        .map(|w| w.bytes().map(|b| b.to_ascii_lowercase()).collect())
}

/// A word's trigrams in order, repeats included.
pub fn of_word(word: &[u8]) -> Vec<Trigram> {
    let mut padded = vec![b' ', b' '];
    padded.extend_from_slice(word);
    padded.push(b' ');
    padded.windows(3).filter_map(|w| w.try_into().ok()).collect()
}

/// The trigrams of a whole string.
pub fn set(text: &str) -> BTreeSet<Trigram> {
    words(text).flat_map(|w| of_word(&w)).collect()
}

fn ratio(common: usize, union: usize) -> f32 {
    if union == 0 { 0.0 } else { common as f32 / union as f32 }
}

/// The trigrams two strings share, over all that either has.
pub fn similarity(a: &str, b: &str) -> f32 {
    let (a, b) = (set(a), set(b));
    let common = a.intersection(&b).count();
    ratio(common, a.len().saturating_add(b.len()).saturating_sub(common))
}

/// The best similarity between `a` and any stretch of `b`'s trigrams, taken
/// in the order they occur. With `strict` a stretch holds whole words.
pub fn word_similarity(a: &str, b: &str, strict: bool, cancel: Cancel) -> Result<f32, SqlError> {
    let wanted = set(a);
    if wanted.is_empty() { return Ok(0.0); }
    let mut sequence = Vec::new();
    // Where a stretch may begin and end.
    let mut starts = Vec::new();
    let mut ends = Vec::new();
    for word in words(b) {
        let trigrams = of_word(&word);
        for (k, t) in trigrams.iter().enumerate() {
            let matching = wanted.contains(t);
            starts.push(if strict { k == 0 } else { matching });
            ends.push(if strict { k.saturating_add(1) == trigrams.len() } else { matching });
            sequence.push(*t);
        }
    }
    let mut best = 0.0f32;
    let mut steps = 0usize;
    for start in starts.iter().enumerate().filter(|s| *s.1).map(|s| s.0) {
        let mut seen: BTreeMap<Trigram, ()> = BTreeMap::new();
        let (mut common, mut other) = (0usize, 0usize);
        for (t, &end) in sequence.iter().zip(&ends).skip(start) {
            steps = steps.wrapping_add(1);
            if steps % 4096 == 0 { cancel()?; }
            if seen.insert(*t, ()).is_none() {
                if wanted.contains(t) { common = common.saturating_add(1); }
                else { other = other.saturating_add(1); }
            }
            // No longer stretch can do better than every wanted trigram
            // among the others already seen.
            if ratio(wanted.len(), wanted.len().saturating_add(other)) <= best { break; }
            if end {
                let score = ratio(common, wanted.len().saturating_add(other));
                if score > best { best = score; }
            }
        }
        if best >= 1.0 { break; }
    }
    Ok(best)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn similarities() {
        let never = || Ok(());
        assert!(set("Hello, World").len() == 12);
        assert!(similarity("word", "two words") == 4.0 / 11.0);
        assert!(word_similarity("word", "two words", false, &never).ok() == Some(0.8));
        assert!(word_similarity("word", "two words", true, &never).ok() == Some(4.0 / 7.0));
    }
}
