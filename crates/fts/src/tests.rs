use crate::{Dictionary, Query, Vector};

#[test]
fn vector_prints_sorted_with_weights() {
    let vector = Vector::parse("b:3 'a':1,3A x\\ y");
    assert!(vector.is_ok_and(|v| v.format() == "'a':1,3A 'b':3 'x y'"));
}

#[test]
fn query_keeps_only_the_parentheses_it_needs() {
    let query = Query::parse("a & (b | !c) <-> d:*AB");
    assert!(query.is_ok_and(|q| q.format() == "'a' & ( 'b' | !'c' ) <-> 'd':*AB"));
}

/// The recorded stems that `dictionary` gets wrong: `word` is its own stem, `word:stem` isn't, `word!` is dropped.
fn wrong_stems(dictionary: Dictionary, parts: &[&str]) -> Vec<String> {
    let mut wrong = Vec::new();
    for entry in parts.iter().flat_map(|part| part.split_whitespace()) {
        let (word, expected) = match (entry.strip_suffix('!'), entry.split_once(':')) {
            (Some(word), _) => (word, None),
            (None, Some((word, stem))) => (word, Some(stem)),
            (None, None) => (entry, Some(entry)),
        };
        let found = dictionary.lexize(word);
        if found.as_deref() != expected {
            wrong.push(format!("{word}: {found:?}, not {expected:?}"));
        }
    }
    wrong
}

#[test]
fn english_stems_match_postgresql() {
    let wrong = wrong_stems(Dictionary::EnglishStem, &crate::fixtures::STEMS);
    assert!(wrong.is_empty(), "{} stems differ: {:?}", wrong.len(), wrong.iter().take(40).collect::<Vec<_>>());
}

#[test]
fn french_stems_match_postgresql() {
    let wrong = wrong_stems(Dictionary::FrenchStem, &crate::fixtures::FRENCH);
    assert!(wrong.is_empty(), "{} stems differ: {:?}", wrong.len(), wrong.iter().take(40).collect::<Vec<_>>());
}

#[test]
fn very_long_words_are_not_stemmed() {
    for (dictionary, word) in [(Dictionary::EnglishStem, "running"), (Dictionary::FrenchStem, "abeille")] {
        let short = word.repeat(100);
        let long = word.repeat(150);
        assert!(dictionary.lexize(&short).is_some_and(|stem| stem.len() < short.len()));
        assert!(dictionary.lexize(&long) == Some(long));
    }
}
