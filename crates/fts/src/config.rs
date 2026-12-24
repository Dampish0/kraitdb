//! The built-in configurations and dictionaries, and `to_tsvector`.

use crate::parser::{self, Token};
use crate::{french, stem};
use crate::vector::{pack, Builder, Vector};
use crate::{Notice, MAX_POSITION, MAX_WORD};

/// The most lexemes that one call of `to_tsvector` collects.
const MAX_LEXEMES: usize = 1_000_000;

/// The longest word in bytes that a stemmer looks at.
const MAX_STEMMED: usize = 1000;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Config {
    Simple,
    English,
    French,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Dictionary {
    Simple,
    EnglishStem,
    FrenchStem,
}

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
        }
    }

    /// PostgreSQL 17's OID.
    pub fn oid(self) -> u32 {
        match self {
            Dictionary::Simple => 3765,
            Dictionary::EnglishStem => 13273,
            Dictionary::FrenchStem => 13277,
        }
    }

    pub fn named(name: &str) -> Option<Dictionary> {
        Dictionary::ALL.into_iter().find(|d| d.name() == name)
    }

    pub fn of_oid(oid: u32) -> Option<Dictionary> {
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
        }
    }

    pub fn oid(self) -> u32 {
        match self {
            Config::Simple => 3748,
            Config::English => 13274,
            Config::French => 13278,
        }
    }

    pub fn named(name: &str) -> Option<Config> {
        Config::ALL.into_iter().find(|c| c.name() == name)
    }

    pub fn of_oid(oid: u32) -> Option<Config> {
        Config::ALL.into_iter().find(|c| c.oid() == oid)
    }

    /// The dictionary for a token type, or `None` if tokens of that type aren't indexed.
    pub fn dictionary(self, kind: u8) -> Option<Dictionary> {
        use parser::*;
        match kind {
            BLANK | TAG | PROTOCOL | ENTITY => None,
            ASCII_WORD | WORD | WORD_PART | ASCII_PART | ASCII_HWORD | HWORD => Some(match self {
                Config::Simple => Dictionary::Simple,
                Config::English => Dictionary::EnglishStem,
                Config::French => Dictionary::FrenchStem,
            }),
            1..=23 => Some(Dictionary::Simple),
            _ => None,
        }
    }
}

/// A token of a document with what the configuration makes of it.
pub struct Lexed {
    pub token: Token,
    /// The word position, which tokens without a dictionary don't have.
    pub position: Option<u32>,
    /// `None` for stop words and tokens that aren't indexed.
    pub lexeme: Option<String>,
}

/// Runs the parser and the dictionaries over a document. Positions start after `start`.
pub fn lex(config: Config, document: &str, start: u32, notices: &mut Vec<Notice>) -> Vec<Lexed> {
    let mut position = start;
    let mut out = Vec::new();
    for token in parser::parse(document) {
        let mut entry = Lexed { token, position: None, lexeme: None };
        if let Some(dictionary) = config.dictionary(entry.token.kind) {
            if entry.token.text.len() > MAX_WORD {
                notices.push(Notice {
                    message: "word is too long to be indexed".to_string(),
                    detail: Some("Words longer than 2047 characters are ignored.".to_string()),
                });
            } else {
                position = position.saturating_add(1);
                entry.position = Some(position);
                entry.lexeme = dictionary.lexize(&entry.token.text);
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
