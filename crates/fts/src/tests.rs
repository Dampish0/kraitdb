use crate::{Query, Vector};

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

#[test]
fn english_stems_match_postgresql() {
    let mut wrong = Vec::new();
    for entry in crate::fixtures::STEMS.iter().flat_map(|part| part.split_whitespace()) {
        let (word, expected) = match (entry.strip_suffix('!'), entry.split_once(':')) {
            (Some(word), _) => (word, None),
            (None, Some((word, stem))) => (word, Some(stem)),
            (None, None) => (entry, Some(entry)),
        };
        let found = crate::config::Dictionary::EnglishStem.lexize(word);
        if found.as_deref() != expected {
            wrong.push(format!("{word}: {found:?}, not {expected:?}"));
        }
    }
    assert!(wrong.is_empty(), "{} stems differ: {:?}", wrong.len(), wrong.iter().take(40).collect::<Vec<_>>());
}
