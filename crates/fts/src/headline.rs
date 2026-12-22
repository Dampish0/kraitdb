//! `ts_headline`: the passage of a document that shows the query best.

use sqlbase::{codes, SqlError};

use crate::config::{lex, Config, Lexed};
use crate::parser::*;
use crate::query::Query;
use crate::rank::{Document, COVER_BUDGET};
use crate::{error, Notice};

/// The options of a headline, with PostgreSQL's defaults.
#[derive(Debug, Clone, PartialEq)]
pub struct Options {
    max_words: i32,
    min_words: i32,
    short_word: i32,
    max_fragments: i32,
    all: bool,
    start: String,
    stop: String,
    delimiter: String,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            max_words: 35,
            min_words: 15,
            short_word: 3,
            max_fragments: 0,
            all: false,
            start: "<b>".to_string(),
            stop: "</b>".to_string(),
            delimiter: " ... ".to_string(),
        }
    }
}

/// Splits `name=value, ...`, where a value may be quoted.
fn pairs(text: &str) -> Result<Vec<(String, String)>, SqlError> {
    let bad = || error(codes::SYNTAX_ERROR, &format!("invalid parameter list format: \"{text}\""));
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut at = 0usize;
    let skip = |mut at: usize, comma: bool| {
        while chars.get(at).is_some_and(|c| c.is_whitespace() || comma && *c == ',') {
            at = at.saturating_add(1);
        }
        at
    };
    loop {
        at = skip(at, true);
        if at >= chars.len() {
            return Ok(out);
        }
        let mut name = String::new();
        while let Some(&c) = chars.get(at).filter(|c| !c.is_whitespace() && **c != '=' && **c != ',') {
            name.push(c);
            at = at.saturating_add(1);
        }
        at = skip(at, false);
        if chars.get(at) != Some(&'=') || name.is_empty() {
            return Err(bad());
        }
        at = skip(at.saturating_add(1), false);
        let mut value = String::new();
        match chars.get(at) {
            Some(&quote) if quote == '"' || quote == '\'' => {
                at = at.saturating_add(1);
                loop {
                    let &c = chars.get(at).ok_or_else(bad)?;
                    at = at.saturating_add(1);
                    if c == quote {
                        if chars.get(at) != Some(&quote) {
                            break;
                        }
                        at = at.saturating_add(1);
                    }
                    value.push(c);
                }
            }
            _ => {
                while let Some(&c) = chars.get(at).filter(|c| !c.is_whitespace() && **c != ',') {
                    value.push(c);
                    at = at.saturating_add(1);
                }
                if value.is_empty() {
                    return Err(bad());
                }
            }
        }
        out.push((name, value));
    }
}

impl Options {
    pub fn parse(text: &str) -> Result<Options, SqlError> {
        let mut options = Options::default();
        let number = |value: &str| {
            value.parse::<i32>().map_err(|_| {
                let message = format!("invalid input syntax for type integer: \"{value}\"");
                error(codes::INVALID_TEXT_REPRESENTATION, &message)
            })
        };
        for (name, value) in pairs(text)? {
            match name.to_ascii_lowercase().as_str() {
                "maxwords" => options.max_words = number(&value)?,
                "minwords" => options.min_words = number(&value)?,
                "shortword" => options.short_word = number(&value)?,
                "maxfragments" => options.max_fragments = number(&value)?,
                "startsel" => options.start = value,
                "stopsel" => options.stop = value,
                "fragmentdelimiter" => options.delimiter = value,
                "highlightall" => {
                    let word = value.to_ascii_lowercase();
                    options.all = matches!(word.as_str(), "1" | "on" | "true" | "t" | "y" | "yes");
                }
                _ => {
                    let message = format!("unrecognized headline parameter: \"{name}\"");
                    return Err(error(codes::INVALID_PARAMETER_VALUE, &message));
                }
            }
        }
        if !options.all {
            let wrong = if options.min_words >= options.max_words {
                Some("MinWords must be less than MaxWords")
            } else if options.min_words <= 0 {
                Some("MinWords must be positive")
            } else if options.short_word < 0 {
                Some("ShortWord must be >= 0")
            } else if options.max_fragments < 0 {
                Some("MaxFragments must be >= 0")
            } else {
                None
            };
            if let Some(message) = wrong {
                return Err(error(codes::INVALID_PARAMETER_VALUE, message));
            }
        }
        Ok(options)
    }
}

/// Tokens that don't count as words of a passage.
fn non_word(kind: u8) -> bool {
    matches!(kind, BLANK | TAG | URL | NUM_HWORD | ASCII_HWORD | HWORD)
}

/// The tokens of a document and which of them the query names.
struct Words {
    tokens: Vec<Lexed>,
    marked: Vec<bool>,
    short: usize,
}

impl Words {
    fn kind(&self, i: usize) -> u8 {
        self.tokens.get(i).map_or(BLANK, |t| t.token.kind)
    }

    fn marked(&self, i: usize) -> bool {
        self.marked.get(i) == Some(&true)
    }

    fn counts(&self, i: usize) -> usize {
        usize::from(!non_word(self.kind(i)))
    }

    /// Whether a passage had better not end or start at token `i`.
    fn bad_end(&self, i: usize) -> bool {
        let kind = self.kind(i);
        let weak = non_word(kind) || matches!(kind, SCIENTIFIC | VERSION | FLOAT | INT | UINT);
        let short = self.tokens.get(i).is_none_or(|t| t.token.text.len() <= self.short);
        (weak || short) && !self.marked(i)
    }

    /// The words and the query's words from token `from` to token `to`.
    fn count(&self, from: usize, to: usize) -> (usize, usize) {
        (from..=to).fold((0, 0), |(words, marked), i| {
            (words.saturating_add(self.counts(i)), marked.saturating_add(usize::from(self.marked(i))))
        })
    }
}

/// The covers of the query, as the first and last token of each.
fn covers(words: &Words, query: &Query) -> Vec<(usize, usize)> {
    let mut document = Document::new(query);
    let mut tokens = Vec::new();
    let operands: Vec<(&str, bool, usize)> =
        document.operands().map(|(word, _, prefix, n)| (word, prefix, n)).collect();
    for (i, entry) in words.tokens.iter().enumerate() {
        let (Some(position), Some(lexeme)) = (entry.position, &entry.lexeme) else { continue };
        let found: Vec<usize> = operands.iter()
            .filter(|(word, prefix, _)| lexeme == word || *prefix && lexeme.starts_with(word))
            .map(|&(_, _, n)| n)
            .collect();
        if !found.is_empty() {
            document.places.push((position, found));
            tokens.push(i);
        }
    }
    let mut out = Vec::new();
    let mut from = 0usize;
    let mut budget = COVER_BUDGET;
    while let Some((first, last)) = document.cover(from, &mut budget) {
        if let (Some(&p), Some(&q)) = (tokens.get(first), tokens.get(last)) {
            out.push((p, q));
        }
        from = first.saturating_add(1);
    }
    out
}

/// The single best passage: a cover, cut or widened to between `min` and `max` words.
fn passage(words: &Words, covers: &[(usize, usize)], options: &Options) -> (usize, usize) {
    let (min, max) = (options.min_words.max(0) as usize, options.max_words.max(0) as usize);
    let end = words.tokens.len().saturating_sub(1);
    // The best so far: its ends, the query's words in it and whether it ends well.
    let mut best: Option<(usize, usize, usize, bool)> = None;
    for &(p, q) in covers {
        let mut start = p;
        let mut last = p;
        let mut count = 0usize;
        let mut marked = 0usize;
        let mut i = p;
        while i <= q && count < max {
            count = count.saturating_add(words.counts(i));
            marked = marked.saturating_add(usize::from(words.marked(i)));
            last = i;
            i = i.saturating_add(1);
        }
        if count < max {
            // Take what follows, up to a good place to stop.
            let mut i = last;
            while i <= end && count < max {
                if i > q {
                    count = count.saturating_add(words.counts(i));
                    marked = marked.saturating_add(usize::from(words.marked(i)));
                }
                last = i;
                if !words.bad_end(i) && count >= min {
                    break;
                }
                i = i.saturating_add(1);
            }
            if count < min {
                for i in (0..p).rev() {
                    count = count.saturating_add(words.counts(i));
                    marked = marked.saturating_add(usize::from(words.marked(i)));
                    start = i;
                    if !words.bad_end(i) && count >= min {
                        break;
                    }
                }
            }
        } else {
            // The cover is too long: cut back to a good place to stop.
            while last > start && count > min && words.bad_end(last) {
                count = count.saturating_sub(words.counts(last));
                marked = marked.saturating_sub(usize::from(words.marked(last)));
                last = last.saturating_sub(1);
            }
        }
        let good = !words.bad_end(last);
        let better = best.is_none_or(|(_, _, most, well)| {
            good && (marked > most || !well && marked >= most) || !well && marked > most
        });
        if better {
            best = Some((start, last, marked, good));
        }
    }
    if let Some((start, last, _, _)) = best {
        return (start, last);
    }
    let mut count = 0usize;
    let mut last = 0usize;
    for i in 0..words.tokens.len() {
        count = count.saturating_add(words.counts(i));
        last = i;
        if count >= min {
            break;
        }
    }
    (0, last)
}

/// Up to `max_fragments` passages of at most `max_words` words, in document order.
fn fragments(words: &Words, covers: &[(usize, usize)], options: &Options) -> Vec<(usize, usize)> {
    let max = options.max_words.max(1) as usize;
    let end = words.tokens.len().saturating_sub(1);
    // Cuts long covers into pieces that start and end at words of the query.
    let mut pieces: Vec<(usize, usize, usize, usize)> = Vec::new();
    for &(p, q) in covers {
        let mut start = p;
        while start <= q && pieces.len() < 10_000 {
            while start <= q && !words.marked(start) {
                start = start.saturating_add(1);
            }
            if start > q {
                break;
            }
            let mut last = start;
            let mut count = 0usize;
            let mut i = start;
            while i <= q && count < max {
                count = count.saturating_add(words.counts(i));
                if words.marked(i) {
                    last = i;
                }
                i = i.saturating_add(1);
            }
            let (length, marked) = words.count(start, last);
            pieces.push((start, last, marked, length));
            start = i;
        }
    }
    let mut chosen: Vec<(usize, usize)> = Vec::new();
    while chosen.len() < options.max_fragments.max(0) as usize {
        let free = |p: usize, q: usize| chosen.iter().all(|&(a, b)| q < a || p > b);
        let best = pieces.iter().filter(|(p, q, _, _)| free(*p, *q))
            .min_by_key(|(_, _, marked, length)| (usize::MAX.saturating_sub(*marked), *length));
        let Some(&(mut p, mut q, _, mut count)) = best else { break };
        // Widen evenly towards both sides, without running into another passage.
        let spare = max.saturating_sub(count);
        let mut before = 0usize;
        let mut at = p;
        while at > 0 && before < spare / 2 && free(at.saturating_sub(1), q) {
            at = at.saturating_sub(1);
            before = before.saturating_add(words.counts(at));
            count = count.saturating_add(words.counts(at));
        }
        p = at;
        // The start is settled before the end is widened, which then has the words it gave up.
        while p < q && words.bad_end(p) {
            count = count.saturating_sub(words.counts(p));
            p = p.saturating_add(1);
        }
        let mut at = q;
        while at < end && count < max && free(p, at.saturating_add(1)) {
            at = at.saturating_add(1);
            count = count.saturating_add(words.counts(at));
        }
        q = at;
        while q > p && words.bad_end(q) {
            q = q.saturating_sub(1);
        }
        chosen.push((p, q));
    }
    chosen.sort_unstable();
    chosen
}

/// Writes tokens `from..=to` with the query's words marked.
fn write(out: &mut String, words: &Words, from: usize, to: usize, options: &Options) {
    for (i, entry) in words.tokens.iter().enumerate().take(to.saturating_add(1)).skip(from) {
        match entry.token.kind {
            URL | NUM_HWORD | ASCII_HWORD | HWORD => {}
            TAG if !options.all => out.push(' '),
            _ if words.marked(i) => {
                out.push_str(&options.start);
                out.push_str(&entry.token.text);
                out.push_str(&options.stop);
            }
            _ => out.push_str(&entry.token.text),
        }
    }
}

/// `ts_headline` of one string.
pub fn headline(
    config: Config,
    document: &str,
    query: &Query,
    options: &Options,
    notices: &mut Vec<Notice>,
) -> String {
    let tokens = lex(config, document, 0, notices);
    let named = query.words();
    let prefixes: Vec<&str> = query.items.iter().filter_map(|item| match item {
        crate::query::Item::Val { word, prefix: true, .. } => Some(word.as_str()),
        _ => None,
    }).collect();
    let marked = tokens.iter().map(|t| t.lexeme.as_deref().is_some_and(|lexeme| {
        named.binary_search(&lexeme).is_ok() || prefixes.iter().any(|p| lexeme.starts_with(p))
    })).collect();
    let words = Words { tokens, marked, short: options.short_word.max(0) as usize };
    let mut out = String::new();
    if words.tokens.is_empty() {
        return out;
    }
    if options.all {
        write(&mut out, &words, 0, words.tokens.len().saturating_sub(1), options);
        return out;
    }
    let covers = covers(&words, query);
    if options.max_fragments > 0 {
        let chosen = fragments(&words, &covers, options);
        if !chosen.is_empty() {
            for (n, (from, to)) in chosen.into_iter().enumerate() {
                if n > 0 {
                    out.push_str(&options.delimiter);
                }
                write(&mut out, &words, from, to, options);
            }
            return out;
        }
    }
    let (from, to) = passage(&words, &covers, options);
    write(&mut out, &words, from, to, options);
    out
}
