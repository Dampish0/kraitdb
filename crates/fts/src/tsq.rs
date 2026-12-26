//! `to_tsquery`, `plainto_tsquery`, `phraseto_tsquery` and `websearch_to_tsquery`.

use sqlbase::SqlError;

use crate::config::{lex, Config};
use crate::query::{parse_with, Item, Query, MAX_ITEMS};
use crate::Notice;

/// Turns the text of one operand into its lexemes joined by `joiner`, with a place kept for each
/// stop word so that phrase distances count it.
fn words(
    config: Config,
    text: &str,
    weight: u8,
    prefix: bool,
    joiner: &Item,
    out: &mut Vec<Item>,
    notices: &mut Vec<Notice>,
) {
    let mut count = 0usize;
    let mut previous = 0u32;
    let mut push = |item: Item, out: &mut Vec<Item>| {
        out.push(item);
        if count > 0 {
            out.push(joiner.clone());
        }
        count = count.saturating_add(1);
    };
    for entry in lex(config, text, 0, notices) {
        let (Some(position), Some(word)) = (entry.position, entry.lexeme) else { continue };
        if out.len() > MAX_ITEMS {
            break;
        }
        while previous.saturating_add(1) < position {
            push(Item::Stop, out);
            previous = previous.saturating_add(1);
        }
        previous = position;
        push(Item::Val { word, weight, prefix }, out);
    }
    if previous == 0 {
        out.push(Item::Stop);
    }
}

/// Removes the stop words and says so if nothing is left, as PostgreSQL does.
fn finish(text: &str, items: Vec<Item>, notices: &mut Vec<Notice>) -> Query {
    let empty = items.is_empty();
    let query = Query::clean(items);
    if empty {
        notices.push(Notice {
            message: format!("text-search query doesn't contain lexemes: \"{text}\""),
            detail: None,
        });
    } else if query.is_empty() {
        notices.push(Notice {
            message: "text-search query contains only stop words or doesn't contain lexemes, ignored"
                .to_string(),
            detail: None,
        });
    }
    query
}

/// `to_tsquery`: `tsquery` syntax whose words go through the configuration.
pub fn to_tsquery(config: Config, text: &str, notices: &mut Vec<Notice>) -> Result<Query, SqlError> {
    let mut extra = Vec::new();
    let items = parse_with(text, &mut |operand, out| {
        words(config, &operand.word, operand.weight, operand.prefix, &Item::Phrase(1), out, &mut extra);
    })?;
    notices.append(&mut extra);
    Ok(finish(text, items, notices))
}

fn whole(config: Config, text: &str, joiner: Item, notices: &mut Vec<Notice>) -> Query {
    let mut items = Vec::new();
    if !text.is_empty() {
        words(config, text, 0, false, &joiner, &mut items, notices);
    }
    finish(text, items, notices)
}

/// `plainto_tsquery`: all the words of the text.
pub fn plain(config: Config, text: &str, notices: &mut Vec<Notice>) -> Query {
    whole(config, text, Item::And, notices)
}

/// `phraseto_tsquery`: the words of the text as a phrase.
pub fn phrase(config: Config, text: &str, notices: &mut Vec<Notice>) -> Query {
    whole(config, text, Item::Phrase(1), notices)
}

/// The characters that separate words in a web search without meaning anything.
fn operator(c: char) -> bool {
    matches!(c, '!' | '&' | '|' | '(' | ')' | '<')
}

/// Whether the word `or` at `at` is the operator: it stands alone and something follows.
fn is_or(chars: &[char], at: usize) -> bool {
    let letter = |i: usize, c: char| chars.get(i).is_some_and(|d| d.eq_ignore_ascii_case(&c));
    let after = at.saturating_add(2);
    letter(at, 'o') && letter(at.saturating_add(1), 'r')
        && chars.get(after).is_some_and(|c| !c.is_alphanumeric() && *c != '-' && *c != '_')
        && chars.iter().skip(after).any(|c| !c.is_whitespace())
}

/// `websearch_to_tsquery`: words, `"phrases"`, `or` and `-`, which never fails.
pub fn web(config: Config, text: &str, notices: &mut Vec<Notice>) -> Query {
    let chars: Vec<char> = text.chars().collect();
    // The alternatives already finished, and the terms of the one being read.
    let mut alternatives: Vec<Item> = Vec::new();
    let mut terms: Vec<Item> = Vec::new();
    let mut negations = 0usize;
    let mut want_operand = true;
    let mut pending = false;
    let mut at = 0usize;
    let mut add = |mut term: Vec<Item>, negations: usize, terms: &mut Vec<Item>| {
        term.extend(std::iter::repeat_n(Item::Not, negations.min(64)));
        let join = !terms.is_empty();
        terms.append(&mut term);
        if join {
            terms.push(Item::And);
        }
    };
    let end_alternative = |alternatives: &mut Vec<Item>, terms: &mut Vec<Item>| {
        let join = !alternatives.is_empty();
        alternatives.append(terms);
        if join {
            alternatives.push(Item::Or);
        }
    };
    while let Some(&c) = chars.get(at) {
        if alternatives.len().saturating_add(terms.len()) > MAX_ITEMS {
            break;
        }
        if c.is_whitespace() || operator(c) {
            at = at.saturating_add(1);
            continue;
        }
        if !want_operand {
            if is_or(&chars, at) {
                end_alternative(&mut alternatives, &mut terms);
                pending = true;
                at = at.saturating_add(2);
            }
            want_operand = true;
            continue;
        }
        if c == '-' {
            negations = negations.saturating_add(1);
            pending = true;
            at = at.saturating_add(1);
            continue;
        }
        let quoted = c == '"';
        let start = if quoted { at.saturating_add(1) } else { at };
        let mut end = start;
        // A colon ends a word, but one that starts it belongs to it.
        while chars.get(end).is_some_and(|&d| d != '"'
            && (quoted || !d.is_whitespace() && !operator(d) && (d != ':' || end == start)))
        {
            end = end.saturating_add(1);
        }
        let word: String = chars.iter().take(end).skip(start).collect();
        at = if quoted && chars.get(end).is_some() { end.saturating_add(1) } else { end };
        if word.is_empty() {
            continue;
        }
        let mut term = Vec::new();
        words(config, &word, 0, false, &Item::Phrase(1), &mut term, notices);
        add(term, negations, &mut terms);
        negations = 0;
        pending = false;
        want_operand = false;
    }
    // An operator without its operand leaves a place that cleaning removes.
    if pending {
        add(vec![Item::Stop], negations, &mut terms);
    }
    if !terms.is_empty() {
        end_alternative(&mut alternatives, &mut terms);
    }
    finish(text, alternatives, notices)
}
