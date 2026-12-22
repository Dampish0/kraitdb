//! `tsvector`: sorted, unique lexemes, each with the positions where it occurs and their weights.

use std::collections::BTreeMap;

use sqlbase::{codes, SqlError};

use crate::{error, quote, read_word, MAX_POSITION, MAX_WORD};

/// The most positions that one lexeme keeps.
const MAX_POSITIONS: usize = 256;

/// The most lexemes that one vector holds, which bounds what a row or an index has to take.
const MAX_WORDS: usize = 131_072;

/// The weight D, C, B or A as 0 to 3.
pub fn weight_of(position: u16) -> u8 {
    (position >> 14) as u8
}

/// The word position, without the weight.
pub fn place_of(position: u16) -> u16 {
    position & 0x3fff
}

/// Packs a position and a weight.
pub fn pack(place: u32, weight: u8) -> u16 {
    ((weight as u16 & 3) << 14) | (place.min(MAX_POSITION) as u16)
}

/// The weight that a letter names.
pub fn weight_letter(letter: char) -> Option<u8> {
    match letter {
        'A' | 'a' => Some(3),
        'B' | 'b' => Some(2),
        'C' | 'c' => Some(1),
        'D' | 'd' => Some(0),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Word {
    pub text: String,
    /// Packed positions in ascending order; empty for a stripped lexeme.
    pub positions: Vec<u16>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Vector {
    /// In byte order, each text once.
    pub words: Vec<Word>,
}

/// Collects lexemes in any order and makes a `Vector` of them.
#[derive(Default)]
pub struct Builder {
    words: BTreeMap<String, Vec<u16>>,
}

impl Builder {
    pub fn add(&mut self, word: String, position: Option<u16>) {
        let positions = self.words.entry(word).or_default();
        if let Some(position) = position {
            positions.push(position);
        }
    }

    pub fn finish(self) -> Vector {
        let mut words = Vec::new();
        for (text, positions) in self.words {
            words.push(Word { text, positions: normalize(positions) });
        }
        Vector { words }
    }
}

/// Sorts positions, keeps the heaviest weight of each place, and applies PostgreSQL's limits.
fn normalize(mut positions: Vec<u16>) -> Vec<u16> {
    positions.sort_by_key(|p| (place_of(*p), 3u8.saturating_sub(weight_of(*p))));
    let mut out: Vec<u16> = Vec::new();
    for position in positions {
        if let Some(last) = out.last() {
            if place_of(*last) == place_of(position) {
                continue;
            }
        }
        if out.len() >= MAX_POSITIONS {
            break;
        }
        out.push(position);
    }
    out
}

impl Vector {
    /// Parses the text form, such as `'a':1,3A b`.
    pub fn parse(input: &str) -> Result<Vector, SqlError> {
        let syntax = || error(codes::SYNTAX_ERROR, &format!("syntax error in tsvector: \"{input}\""));
        let chars: Vec<char> = input.chars().collect();
        let mut builder = Builder::default();
        let mut at = 0usize;
        loop {
            while chars.get(at).is_some_and(|c| c.is_ascii_whitespace()) {
                at = at.saturating_add(1);
            }
            if at >= chars.len() {
                break;
            }
            let (word, end) = read_word(&chars, at, false).ok_or_else(syntax)?;
            if word.len() > MAX_WORD {
                let message = format!("word is too long ({} bytes, max {MAX_WORD} bytes)", word.len());
                return Err(error(codes::PROGRAM_LIMIT_EXCEEDED, &message));
            }
            at = end;
            if chars.get(at) == Some(&':') {
                at = at.saturating_add(1);
                loop {
                    let mut place = 0u32;
                    let mut digits = false;
                    while let Some(digit) = chars.get(at).and_then(|c| c.to_digit(10)) {
                        place = place.saturating_mul(10).saturating_add(digit);
                        digits = true;
                        at = at.saturating_add(1);
                    }
                    if !digits {
                        return Err(syntax());
                    }
                    if place == 0 {
                        let message = format!("wrong position info in tsvector: \"{input}\"");
                        return Err(error(codes::SYNTAX_ERROR, &message));
                    }
                    let mut weight = 0u8;
                    if let Some(&c) = chars.get(at) {
                        let letter = if c == '*' { Some(3) } else { weight_letter(c) };
                        if let Some(letter) = letter {
                            weight = letter;
                            at = at.saturating_add(1);
                        }
                    }
                    builder.add(word.clone(), Some(pack(place, weight)));
                    match chars.get(at) {
                        Some(',') => at = at.saturating_add(1),
                        Some(c) if c.is_ascii_whitespace() => break,
                        None => break,
                        _ => return Err(syntax()),
                    }
                }
            } else {
                builder.add(word, None);
            }
            if builder.words.len() > MAX_WORDS {
                return Err(error(codes::PROGRAM_LIMIT_EXCEEDED, "string is too long for tsvector"));
            }
        }
        Ok(builder.finish())
    }

    /// The text form, as PostgreSQL prints it.
    pub fn format(&self) -> String {
        let mut out = String::new();
        for (i, word) in self.words.iter().enumerate() {
            if i > 0 {
                out.push(' ');
            }
            quote(&mut out, &word.text);
            for (j, position) in word.positions.iter().enumerate() {
                out.push(if j == 0 { ':' } else { ',' });
                out.push_str(&place_of(*position).to_string());
                match weight_of(*position) {
                    3 => out.push('A'),
                    2 => out.push('B'),
                    1 => out.push('C'),
                    _ => {}
                }
            }
        }
        out
    }

    /// PostgreSQL's binary form: the count, then each lexeme with its positions.
    pub fn send(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&(self.words.len() as u32).to_be_bytes());
        for word in &self.words {
            out.extend_from_slice(word.text.as_bytes());
            out.push(0);
            out.extend_from_slice(&(word.positions.len() as u16).to_be_bytes());
            for position in &word.positions {
                out.extend_from_slice(&position.to_be_bytes());
            }
        }
        out
    }

    pub fn receive(bytes: &[u8]) -> Result<Vector, SqlError> {
        let bad = || error(codes::INVALID_PARAMETER_VALUE, "invalid tsvector data");
        let mut reader = Reader { bytes, at: 0 };
        let count = reader.u32().ok_or_else(bad)?;
        if count as usize > MAX_WORDS {
            return Err(bad());
        }
        let mut builder = Builder::default();
        for _ in 0..count {
            let text = reader.string().ok_or_else(bad)?;
            if text.len() > MAX_WORD || text.is_empty() {
                return Err(bad());
            }
            let positions = reader.u16().ok_or_else(bad)?;
            if positions == 0 {
                builder.add(text, None);
            } else {
                for _ in 0..positions {
                    let position = reader.u16().ok_or_else(bad)?;
                    builder.add(text.clone(), Some(position));
                }
            }
        }
        if reader.at != bytes.len() {
            return Err(bad());
        }
        Ok(builder.finish())
    }

    /// The lexeme with exactly this text.
    pub fn find(&self, text: &str) -> Option<&Word> {
        let at = self.words.binary_search_by(|w| w.text.as_str().cmp(text)).ok()?;
        self.words.get(at)
    }

    /// The lexemes that start with `prefix`.
    pub fn starting_with<'a>(&'a self, prefix: &'a str) -> impl Iterator<Item = &'a Word> {
        let from = self.words.partition_point(|w| w.text.as_str() < prefix);
        self.words.iter().skip(from).take_while(move |w| w.text.starts_with(prefix))
    }

    /// The highest position in use.
    fn last_place(&self) -> u32 {
        let mut last = 0u32;
        for word in &self.words {
            if let Some(&position) = word.positions.last() {
                last = last.max(u32::from(place_of(position)));
            }
        }
        last
    }

    /// `a || b`: the positions of `b` follow the last one of `a`.
    pub fn concat(&self, other: &Vector) -> Vector {
        let shift = self.last_place();
        let mut builder = Builder::default();
        for word in &self.words {
            builder.add(word.text.clone(), None);
            for &position in &word.positions {
                builder.add(word.text.clone(), Some(position));
            }
        }
        for word in &other.words {
            builder.add(word.text.clone(), None);
            for &position in &word.positions {
                let place = u32::from(place_of(position)).saturating_add(shift);
                builder.add(word.text.clone(), Some(pack(place, weight_of(position))));
            }
        }
        builder.finish()
    }

    pub fn strip(&self) -> Vector {
        Vector { words: self.words.iter().map(|w| Word { text: w.text.clone(), positions: Vec::new() }).collect() }
    }

    /// `setweight`, on every lexeme or only on those listed.
    pub fn set_weight(&self, weight: u8, only: Option<&[String]>) -> Vector {
        let mut out = self.clone();
        for word in &mut out.words {
            if only.is_some_and(|list| !list.contains(&word.text)) {
                continue;
            }
            for position in &mut word.positions {
                *position = pack(u32::from(place_of(*position)), weight);
            }
        }
        out
    }

    /// `ts_delete`: without the lexemes listed.
    pub fn delete(&self, list: &[String]) -> Vector {
        Vector { words: self.words.iter().filter(|w| !list.contains(&w.text)).cloned().collect() }
    }

    /// Keeps at most `most` positions of each lexeme.
    pub fn limit_positions(&mut self, most: usize) {
        for word in &mut self.words {
            word.positions.truncate(most);
        }
    }

    /// `ts_filter`: only positions with one of the weights in `mask`, and lexemes that have any.
    pub fn filter(&self, mask: u8) -> Vector {
        let mut words = Vec::new();
        for word in &self.words {
            let positions: Vec<u16> =
                word.positions.iter().copied().filter(|p| mask & (1u8 << weight_of(*p)) != 0).collect();
            if !positions.is_empty() {
                words.push(Word { text: word.text.clone(), positions });
            }
        }
        Vector { words }
    }

    /// The size that PostgreSQL's stored form would have, which its ordering compares first.
    fn stored_size(&self) -> usize {
        let mut size = 0usize;
        for word in &self.words {
            size = size.saturating_add(word.text.len());
            if !word.positions.is_empty() {
                size = size.saturating_add(size % 2).saturating_add(2)
                    .saturating_add(word.positions.len().saturating_mul(2));
            }
        }
        size.saturating_add(self.words.len().saturating_mul(4))
    }

    /// Appends bytes that sort as `compare` orders, and of which no key begins another.
    pub fn key(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&(self.stored_size() as u64).to_be_bytes());
        out.extend_from_slice(&(self.words.len() as u32).to_be_bytes());
        for word in &self.words {
            out.push(u8::from(word.positions.is_empty()));
            out.extend_from_slice(word.text.as_bytes());
            out.push(0);
            out.extend_from_slice(&(!(word.positions.len() as u16)).to_be_bytes());
            for &position in &word.positions {
                let order = (place_of(position) << 2) | u16::from(weight_of(position));
                out.extend_from_slice(&(!order).to_be_bytes());
            }
        }
    }

    /// PostgreSQL's btree order. Where two positions or weights differ, the greater sorts first.
    pub fn compare(&self, other: &Vector) -> std::cmp::Ordering {
        use std::cmp::Ordering;
        let order = self.stored_size().cmp(&other.stored_size())
            .then(self.words.len().cmp(&other.words.len()));
        if order != Ordering::Equal {
            return order;
        }
        for (a, b) in self.words.iter().zip(&other.words) {
            let order = a.positions.is_empty().cmp(&b.positions.is_empty())
                .then_with(|| a.text.cmp(&b.text))
                .then_with(|| b.positions.len().cmp(&a.positions.len()));
            if order != Ordering::Equal {
                return order;
            }
            for (&p, &q) in a.positions.iter().zip(&b.positions) {
                let order = place_of(q).cmp(&place_of(p)).then(weight_of(q).cmp(&weight_of(p)));
                if order != Ordering::Equal {
                    return order;
                }
            }
        }
        Ordering::Equal
    }
}

/// Reads the big-endian fields of the binary forms.
pub(crate) struct Reader<'a> {
    pub bytes: &'a [u8],
    pub at: usize,
}

impl Reader<'_> {
    pub fn u8(&mut self) -> Option<u8> {
        let byte = self.bytes.get(self.at).copied()?;
        self.at = self.at.checked_add(1)?;
        Some(byte)
    }

    pub fn u16(&mut self) -> Option<u16> {
        Some(u16::from_be_bytes([self.u8()?, self.u8()?]))
    }

    pub fn u32(&mut self) -> Option<u32> {
        Some(u32::from_be_bytes([self.u8()?, self.u8()?, self.u8()?, self.u8()?]))
    }

    /// A string that ends with a zero byte.
    pub fn string(&mut self) -> Option<String> {
        let mut text = Vec::new();
        loop {
            let byte = self.u8()?;
            if byte == 0 {
                break;
            }
            text.push(byte);
        }
        String::from_utf8(text).ok()
    }
}
