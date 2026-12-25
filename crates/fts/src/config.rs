//! The built-in configurations and dictionaries, and `to_tsvector`.

use crate::parser::{self, Token};
use crate::{french, stem};
use crate::vector::{pack, Builder, Vector};
use crate::{Notice, MAX_POSITION, MAX_WORD};

/// The most lexemes that one call of `to_tsvector` collects.
const MAX_LEXEMES: usize = 1_000_000;

/// The longest word in bytes that a stemmer looks at.
const MAX_STEMMED: usize = 1000;

/// The most dictionaries that a token type is mapped to.
pub const MAX_CHAIN: usize = 4;

/// Token types are numbered from 1 to 23.
const KINDS: usize = 24;

/// The dictionaries that a token type goes through, in order.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Chain {
    len: usize,
    list: [Dictionary; MAX_CHAIN],
}

impl Chain {
    pub const EMPTY: Chain = Chain { len: 0, list: [Dictionary::Simple; MAX_CHAIN] };

    /// `None` if there are more than [`MAX_CHAIN`].
    pub fn of(dictionaries: &[Dictionary]) -> Option<Chain> {
        if dictionaries.len() > MAX_CHAIN {
            return None;
        }
        let mut chain = Chain::EMPTY;
        for (slot, &d) in chain.list.iter_mut().zip(dictionaries) {
            *slot = d;
        }
        chain.len = dictionaries.len();
        Some(chain)
    }

    pub fn dictionaries(&self) -> impl Iterator<Item = Dictionary> + '_ {
        self.list.iter().copied().take(self.len)
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

/// What a configuration made by `CREATE TEXT SEARCH CONFIGURATION` maps.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Table {
    pub oid: u32,
    chains: [Chain; KINDS],
}

impl Table {
    pub fn new(oid: u32) -> Table {
        Table { oid, chains: [Chain::EMPTY; KINDS] }
    }

    /// Ignores a token type that the parser doesn't have.
    pub fn set(&mut self, kind: u8, chain: Chain) {
        if let Some(slot) = self.chains.get_mut(usize::from(kind)) {
            *slot = chain;
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Config {
    Simple,
    English,
    French,
    Custom(Table),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Dictionary {
    Simple,
    EnglishStem,
    FrenchStem,
    /// The `unaccent` extension's filtering dictionary.
    Unaccent,
}

/// The OID of `unaccent`'s dictionary, which PostgreSQL assigns on installation.
pub const UNACCENT_OID: u32 = 16300;

/// Lower case as the reference's C locale has it: only ASCII letters change.
fn lower(word: &str) -> String {
    word.to_ascii_lowercase()
}

impl Dictionary {
    pub const ALL: [Dictionary; 3] = [Dictionary::Simple, Dictionary::EnglishStem, Dictionary::FrenchStem];

    pub fn name(self) -> &'static str {
        match self {
            Dictionary::Simple => "simple",
            Dictionary::EnglishStem => "english_stem",
            Dictionary::FrenchStem => "french_stem",
            Dictionary::Unaccent => "unaccent",
        }
    }

    /// PostgreSQL 17's OID.
    pub fn oid(self) -> u32 {
        match self {
            Dictionary::Simple => 3765,
            Dictionary::EnglishStem => 13273,
            Dictionary::FrenchStem => 13277,
            Dictionary::Unaccent => UNACCENT_OID,
        }
    }

    pub fn named(name: &str) -> Option<Dictionary> {
        Dictionary::ALL.into_iter().find(|d| d.name() == name)
    }

    pub fn of_oid(oid: u32) -> Option<Dictionary> {
        if oid == UNACCENT_OID {
            return Some(Dictionary::Unaccent);
        }
        Dictionary::ALL.into_iter().find(|d| d.oid() == oid)
    }

    /// The lexeme that a word stands for, or `None` for a stop word.
    pub fn lexize(self, word: &str) -> Option<String> {
        let word = lower(word);
        match self {
            Dictionary::Simple => Some(word),
            // As in PostgreSQL, such a word is no word of any language.
            _ if word.len() > MAX_STEMMED => Some(word),
            Dictionary::EnglishStem if stem::is_stop_word(&word) => None,
            Dictionary::EnglishStem => Some(stem::stem(&word)),
            Dictionary::FrenchStem if french::is_stop_word(&word) => None,
            Dictionary::FrenchStem => Some(french::stem(&word)),
            // A filter, which `lex` applies itself.
            Dictionary::Unaccent => None,
        }
    }
}

impl Config {
    pub const ALL: [Config; 3] = [Config::Simple, Config::English, Config::French];

    pub fn name(self) -> &'static str {
        match self {
            Config::Simple => "simple",
            Config::English => "english",
            Config::French => "french",
            // Its name is a catalog's business.
            Config::Custom(_) => "",
        }
    }

    pub fn oid(self) -> u32 {
        match self {
            Config::Simple => 3748,
            Config::English => 13274,
            Config::French => 13278,
            Config::Custom(table) => table.oid,
        }
    }

    pub fn named(name: &str) -> Option<Config> {
        Config::ALL.into_iter().find(|c| c.name() == name)
    }

    pub fn of_oid(oid: u32) -> Option<Config> {
        Config::ALL.into_iter().find(|c| c.oid() == oid)
    }

    /// The dictionaries for a token type; none if tokens of that type aren't indexed.
    pub fn chain(&self, kind: u8) -> Chain {
        use parser::*;
        let one = |d| Chain { len: 1, list: [d; MAX_CHAIN] };
        if let Config::Custom(table) = self {
            return table.chains.get(usize::from(kind)).copied().unwrap_or(Chain::EMPTY);
        }
        match kind {
            BLANK | TAG | PROTOCOL | ENTITY => Chain::EMPTY,
            ASCII_WORD | WORD | WORD_PART | ASCII_PART | ASCII_HWORD | HWORD => one(match self {
                Config::English => Dictionary::EnglishStem,
                Config::French => Dictionary::FrenchStem,
                _ => Dictionary::Simple,
            }),
            1..=23 => one(Dictionary::Simple),
            _ => Chain::EMPTY,
        }
    }
}

/// A token of a document with what the configuration makes of it.
pub struct Lexed {
    pub token: Token,
    /// The word position, which tokens that no dictionary takes don't have.
    pub position: Option<u32>,
    /// `None` for stop words and tokens that aren't indexed.
    pub lexeme: Option<String>,
    /// The dictionary that took the token.
    pub dictionary: Option<Dictionary>,
}

/// The word as `unaccent` writes it, or `None` if it has nothing to remove.
pub fn unaccented(word: &str) -> Option<String> {
    if !word.chars().any(|c| builtins::unaccent::replacement(c).is_some()) {
        return None;
    }
    let mut out = String::new();
    for c in word.chars() {
        match builtins::unaccent::replacement(c) {
            Some(to) => out.push_str(to),
            None => out.push(c),
        }
    }
    Some(out)
}

/// The dictionary that takes a word, and the lexeme that it gives. A filter only changes the word
/// for the dictionaries after it, so a word that just filters see is taken by none.
fn take(chain: Chain, word: &str) -> Option<(Dictionary, Option<String>)> {
    let mut changed: Option<String> = None;
    for dictionary in chain.dictionaries() {
        let current = changed.as_deref().unwrap_or(word);
        if dictionary == Dictionary::Unaccent {
            if let Some(next) = unaccented(current) {
                changed = Some(next);
            }
        } else {
            return Some((dictionary, dictionary.lexize(current)));
        }
    }
    None
}

/// Runs the parser and the dictionaries over a document. Positions start after `start`.
pub fn lex(config: Config, document: &str, start: u32, notices: &mut Vec<Notice>) -> Vec<Lexed> {
    let mut position = start;
    let mut out = Vec::new();
    for token in parser::parse(document) {
        let mut entry = Lexed { token, position: None, lexeme: None, dictionary: None };
        let chain = config.chain(entry.token.kind);
        if !chain.is_empty() {
            if entry.token.text.len() > MAX_WORD {
                notices.push(Notice {
                    message: "word is too long to be indexed".to_string(),
                    detail: Some("Words longer than 2047 characters are ignored.".to_string()),
                });
            } else if let Some((dictionary, lexeme)) = take(chain, &entry.token.text) {
                position = position.saturating_add(1);
                entry.position = Some(position);
                entry.lexeme = lexeme;
                entry.dictionary = Some(dictionary);
            }
        }
        out.push(entry);
    }
    out
}

/// `to_tsvector` of one or more strings; a gap of one position separates the strings of a `json`
/// document.
pub fn to_tsvector(config: Config, strings: &[&str], notices: &mut Vec<Notice>) -> Vector {
    build(config, strings, 1, notices)
}

/// The vector of a trigger's text columns, whose positions run on from one to the next.
pub fn columns_to_tsvector(config: Config, strings: &[&str], notices: &mut Vec<Notice>) -> Vector {
    build(config, strings, 0, notices)
}

fn build(config: Config, strings: &[&str], gap: u32, notices: &mut Vec<Notice>) -> Vector {
    let mut builder = Builder::default();
    let mut position = 0u32;
    let mut count = 0usize;
    for text in strings {
        let mut last = position;
        let mut any = false;
        for entry in lex(config, text, position, notices) {
            let Some(at) = entry.position else { continue };
            last = at;
            let Some(lexeme) = entry.lexeme else { continue };
            any = true;
            count = count.saturating_add(1);
            if count <= MAX_LEXEMES {
                builder.add(lexeme, Some(pack(at.min(MAX_POSITION), 0)));
            }
        }
        position = if any { last.saturating_add(gap) } else { last };
    }
    let mut vector = builder.finish();
    // A vector made from a document keeps one position fewer than a literal does.
    vector.limit_positions(255);
    vector
}
