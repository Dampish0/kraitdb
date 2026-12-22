//! `tsquery`: lexemes combined with `!`, `&`, `|` and `<->`.
//!
//! A query is kept in postfix order, so that nothing has to recurse over user input: a node's
//! right operand ends just before it, and its left operand just before that.

use sqlbase::{codes, SqlError};

use crate::vector::{weight_letter, Reader};
use crate::{error, quote, read_word, MAX_WORD};

/// The most nodes of one query.
pub const MAX_ITEMS: usize = 65_536;

/// The largest distance that `<N>` takes.
pub const MAX_DISTANCE: u16 = 16_384;

#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    /// A lexeme. `weight` has one bit for each of D, C, B and A, and is 0 for any weight.
    Val { word: String, weight: u8, prefix: bool },
    Not,
    And,
    Or,
    Phrase(u16),
    /// Where a stop word was, only until `clean` removes it.
    Stop,
}

impl Item {
    pub fn arity(&self) -> usize {
        match self {
            Item::Val { .. } | Item::Stop => 0,
            Item::Not => 1,
            Item::And | Item::Or | Item::Phrase(_) => 2,
        }
    }

    fn priority(&self) -> u8 {
        match self {
            Item::Or => 1,
            Item::And => 2,
            Item::Phrase(_) => 3,
            _ => 4,
        }
    }
}

/// Where the subtree that ends at each item begins.
pub fn starts(items: &[Item]) -> Vec<usize> {
    let mut out: Vec<usize> = Vec::with_capacity(items.len());
    for (i, item) in items.iter().enumerate() {
        let below = |end: usize| out.get(end).copied().unwrap_or(0);
        let start = match item.arity() {
            0 => i,
            1 => below(i.saturating_sub(1)),
            _ => below(below(i.saturating_sub(1)).saturating_sub(1)),
        };
        out.push(start);
    }
    out
}

/// The left and right operands of the binary node at `i`, as their last items.
pub fn operands(starts: &[usize], i: usize) -> (usize, usize) {
    let right = i.saturating_sub(1);
    let left = starts.get(right).copied().unwrap_or(0).saturating_sub(1);
    (left, right)
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Query {
    pub items: Vec<Item>,
}

/// What waits on the parser's stack for its right operand.
#[derive(Clone, Copy)]
enum Pending {
    Open,
    Not,
    Binary(u8, u16),
}

/// The operand that the grammar read: its word, weight mask and prefix flag.
pub struct Operand {
    pub word: String,
    pub weight: u8,
    pub prefix: bool,
}

/// Parses `tsquery` syntax. `operand` turns each word into postfix items, which is where
/// `to_tsquery` applies a configuration.
pub fn parse_with(
    input: &str,
    operand: &mut dyn FnMut(Operand, &mut Vec<Item>),
) -> Result<Vec<Item>, SqlError> {
    let syntax = || error(codes::SYNTAX_ERROR, &format!("syntax error in tsquery: \"{input}\""));
    let chars: Vec<char> = input.chars().collect();
    let mut out: Vec<Item> = Vec::new();
    let mut stack: Vec<Pending> = Vec::new();
    let mut want_operand = true;
    let mut seen = false;
    let mut at = 0usize;
    loop {
        while chars.get(at).is_some_and(|c| c.is_ascii_whitespace()) {
            at = at.saturating_add(1);
        }
        if out.len() > MAX_ITEMS || stack.len() > MAX_ITEMS {
            return Err(error(codes::PROGRAM_LIMIT_EXCEEDED, "tsquery is too large"));
        }
        let Some(&c) = chars.get(at) else { break };
        seen = true;
        if want_operand {
            match c {
                '!' => {
                    stack.push(Pending::Not);
                    at = at.saturating_add(1);
                }
                '(' => {
                    stack.push(Pending::Open);
                    at = at.saturating_add(1);
                }
                '&' | '|' | '<' | ')' => return Err(syntax()),
                _ => {
                    let (word, mut end) = read_word(&chars, at, true).ok_or_else(syntax)?;
                    if word.len() > MAX_WORD {
                        let message = "word is too long in tsquery";
                        return Err(error(codes::SYNTAX_ERROR, &format!("{message}: \"{input}\"")));
                    }
                    let mut weight = 0u8;
                    let mut prefix = false;
                    if chars.get(end) == Some(&':') {
                        end = end.saturating_add(1);
                        while let Some(&letter) = chars.get(end) {
                            if letter == '*' {
                                prefix = true;
                            } else if let Some(w) = weight_letter(letter) {
                                weight |= 1u8 << w;
                            } else {
                                break;
                            }
                            end = end.saturating_add(1);
                        }
                    }
                    at = end;
                    operand(Operand { word, weight, prefix }, &mut out);
                    negate(&mut stack, &mut out);
                    want_operand = false;
                }
            }
            continue;
        }
        let (rank, item_distance) = match c {
            '|' => (1u8, 0u16),
            '&' => (2, 0),
            '<' => {
                let mut end = at.saturating_add(1);
                let distance = if chars.get(end) == Some(&'-') {
                    end = end.saturating_add(1);
                    1u32
                } else {
                    let mut distance = 0u32;
                    let mut digits = false;
                    while let Some(digit) = chars.get(end).and_then(|c| c.to_digit(10)) {
                        distance = distance.saturating_mul(10).saturating_add(digit);
                        digits = true;
                        end = end.saturating_add(1);
                    }
                    if !digits {
                        return Err(syntax());
                    }
                    distance
                };
                if chars.get(end) != Some(&'>') {
                    return Err(syntax());
                }
                if distance > u32::from(MAX_DISTANCE) {
                    return Err(error(codes::INVALID_PARAMETER_VALUE,
                        "distance in phrase operator must be an integer value between zero and 16384 inclusive"));
                }
                at = end;
                (3, distance as u16)
            }
            ')' => {
                loop {
                    match stack.pop() {
                        Some(Pending::Open) => break,
                        Some(Pending::Binary(rank, distance)) => out.push(binary(rank, distance)),
                        Some(Pending::Not) => out.push(Item::Not),
                        None => return Err(syntax()),
                    }
                }
                negate(&mut stack, &mut out);
                at = at.saturating_add(1);
                continue;
            }
            _ => return Err(syntax()),
        };
        while let Some(&Pending::Binary(top, distance)) = stack.last() {
            if top < rank {
                break;
            }
            out.push(binary(top, distance));
            stack.pop();
        }
        stack.push(Pending::Binary(rank, item_distance));
        want_operand = true;
        at = at.saturating_add(1);
    }
    if !seen {
        return Ok(Vec::new());
    }
    if want_operand {
        return Err(error(codes::SYNTAX_ERROR, &format!("no operand in tsquery: \"{input}\"")));
    }
    while let Some(pending) = stack.pop() {
        match pending {
            Pending::Binary(rank, distance) => out.push(binary(rank, distance)),
            Pending::Not => out.push(Item::Not),
            Pending::Open => return Err(syntax()),
        }
    }
    Ok(out)
}

/// Applies the `!` operators that wait for the operand just finished.
fn negate(stack: &mut Vec<Pending>, out: &mut Vec<Item>) {
    while matches!(stack.last(), Some(Pending::Not)) {
        stack.pop();
        out.push(Item::Not);
    }
}

fn binary(rank: u8, distance: u16) -> Item {
    match rank {
        1 => Item::Or,
        2 => Item::And,
        _ => Item::Phrase(distance),
    }
}

/// One step of printing without recursion.
enum Print {
    Node(usize, u8, bool),
    Text(&'static str),
    Operator(usize),
}

impl Query {
    /// Parses the text form. The words are taken as they are.
    pub fn parse(input: &str) -> Result<Query, SqlError> {
        let items = parse_with(input, &mut |operand, out| {
            out.push(Item::Val { word: operand.word, weight: operand.weight, prefix: operand.prefix });
        })?;
        Ok(Query { items })
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// The text form with only the parentheses that precedence needs, as PostgreSQL prints it.
    pub fn format(&self) -> String {
        let starts = starts(&self.items);
        let mut out = String::new();
        let Some(root) = self.items.len().checked_sub(1) else { return out };
        let mut tasks = vec![Print::Node(root, 0, false)];
        while let Some(task) = tasks.pop() {
            match task {
                Print::Text(text) => out.push_str(text),
                Print::Operator(i) => match self.items.get(i) {
                    Some(Item::Or) => out.push_str(" | "),
                    Some(Item::And) => out.push_str(" & "),
                    Some(Item::Phrase(1)) => out.push_str(" <-> "),
                    Some(Item::Phrase(n)) => out.push_str(&format!(" <{n}> ")),
                    _ => {}
                },
                Print::Node(i, parent, under_phrase) => {
                    let Some(item) = self.items.get(i) else { continue };
                    let priority = item.priority();
                    match item {
                        Item::Val { word, weight, prefix } => {
                            quote(&mut out, word);
                            if *weight != 0 || *prefix {
                                out.push(':');
                                if *prefix {
                                    out.push('*');
                                }
                                for (bit, letter) in [(3u8, 'A'), (2, 'B'), (1, 'C'), (0, 'D')] {
                                    if weight & (1u8 << bit) != 0 {
                                        out.push(letter);
                                    }
                                }
                            }
                        }
                        Item::Stop => {}
                        Item::Not => {
                            if priority < parent {
                                out.push_str("( ");
                                tasks.push(Print::Text(" )"));
                            }
                            out.push('!');
                            tasks.push(Print::Node(i.saturating_sub(1), priority, false));
                        }
                        Item::And | Item::Or | Item::Phrase(_) => {
                            let phrase = matches!(item, Item::Phrase(_));
                            if priority < parent || phrase && under_phrase {
                                out.push_str("( ");
                                tasks.push(Print::Text(" )"));
                            }
                            let (left, right) = operands(&starts, i);
                            tasks.push(Print::Node(right, priority, phrase));
                            tasks.push(Print::Operator(i));
                            tasks.push(Print::Node(left, priority, false));
                        }
                    }
                }
            }
        }
        out
    }

    /// PostgreSQL's binary form, in prefix order with the right operand first.
    pub fn send(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&(self.items.len() as u32).to_be_bytes());
        for item in self.items.iter().rev() {
            match item {
                Item::Val { word, weight, prefix } => {
                    out.extend_from_slice(&[1, *weight, u8::from(*prefix)]);
                    out.extend_from_slice(word.as_bytes());
                    out.push(0);
                }
                Item::Not => out.extend_from_slice(&[2, 1]),
                Item::And => out.extend_from_slice(&[2, 2]),
                Item::Or => out.extend_from_slice(&[2, 3]),
                Item::Phrase(n) => {
                    out.extend_from_slice(&[2, 4]);
                    out.extend_from_slice(&n.to_be_bytes());
                }
                Item::Stop => {}
            }
        }
        out
    }

    pub fn receive(bytes: &[u8]) -> Result<Query, SqlError> {
        let bad = || error(codes::INVALID_PARAMETER_VALUE, "invalid tsquery data");
        let mut reader = Reader { bytes, at: 0 };
        let count = reader.u32().ok_or_else(bad)? as usize;
        if count > MAX_ITEMS {
            return Err(bad());
        }
        let mut items = Vec::new();
        for _ in 0..count {
            let item = match reader.u8().ok_or_else(bad)? {
                1 => {
                    let weight = reader.u8().ok_or_else(bad)?;
                    let prefix = reader.u8().ok_or_else(bad)? != 0;
                    let word = reader.string().ok_or_else(bad)?;
                    if weight > 15 || word.len() > MAX_WORD {
                        return Err(bad());
                    }
                    Item::Val { word, weight, prefix }
                }
                2 => match reader.u8().ok_or_else(bad)? {
                    1 => Item::Not,
                    2 => Item::And,
                    3 => Item::Or,
                    4 => Item::Phrase(reader.u16().ok_or_else(bad)?),
                    _ => return Err(bad()),
                },
                _ => return Err(bad()),
            };
            items.push(item);
        }
        if reader.at != bytes.len() {
            return Err(bad());
        }
        items.reverse();
        // Every operator must find its operands, and one tree must be left.
        let mut depth = 0usize;
        for item in &items {
            depth = depth.checked_sub(item.arity()).ok_or_else(bad)?.saturating_add(1);
        }
        if depth > 1 {
            return Err(bad());
        }
        Ok(Query { items })
    }

    /// `a && b`, `a || b` or `a <N> b`. An empty query leaves the other as it is.
    pub fn combine(&self, other: &Query, operator: Item) -> Query {
        if self.is_empty() {
            return other.clone();
        }
        if other.is_empty() {
            return self.clone();
        }
        let mut items = self.items.clone();
        items.extend(other.items.iter().cloned());
        items.push(operator);
        Query { items }
    }

    /// `!! a`.
    pub fn not(&self) -> Query {
        let mut items = self.items.clone();
        if !items.is_empty() {
            items.push(Item::Not);
        }
        Query { items }
    }

    /// The distinct words, in byte order.
    pub fn words(&self) -> Vec<&str> {
        let mut words: Vec<&str> = self.items.iter().filter_map(|item| match item {
            Item::Val { word, .. } => Some(word.as_str()),
            _ => None,
        }).collect();
        words.sort_unstable();
        words.dedup();
        words
    }

    /// `a @> b`: every word of `b` is a word of `a`.
    pub fn contains(&self, other: &Query) -> bool {
        let words = self.words();
        other.words().iter().all(|w| words.binary_search(w).is_ok())
    }

    /// `querytree`: what an index can search for, or `T` if that is everything.
    pub fn querytree(&self) -> String {
        if self.is_empty() {
            return String::new();
        }
        // Each entry is the subtree as an index sees it, or `None` if it matches anything.
        let mut stack: Vec<Option<Query>> = Vec::new();
        for item in &self.items {
            let value = match item {
                Item::Val { .. } => Some(Query { items: vec![item.clone()] }),
                Item::Stop => None,
                Item::Not => {
                    stack.pop();
                    None
                }
                Item::Or => {
                    let right = stack.pop().flatten();
                    let left = stack.pop().flatten();
                    match (left, right) {
                        (Some(left), Some(right)) => Some(left.combine(&right, Item::Or)),
                        _ => None,
                    }
                }
                Item::And | Item::Phrase(_) => {
                    let right = stack.pop().flatten();
                    let left = stack.pop().flatten();
                    match (left, right) {
                        (Some(left), Some(right)) => Some(left.combine(&right, item.clone())),
                        (Some(one), None) | (None, Some(one)) => Some(one),
                        (None, None) => None,
                    }
                }
            };
            stack.push(value);
        }
        stack.pop().flatten().map_or_else(|| "T".to_string(), |q| q.format())
    }

    /// Removes the places of stop words, widening the phrase distances around them.
    pub fn clean(items: Vec<Item>) -> Query {
        /// A subtree: whether anything is left of it, and the distance it lost at each end.
        struct Left {
            kept: bool,
            before: u32,
            after: u32,
        }
        let mut stack: Vec<Left> = Vec::new();
        let mut out: Vec<Item> = Vec::new();
        for item in items {
            match item {
                Item::Val { .. } => {
                    out.push(item);
                    stack.push(Left { kept: true, before: 0, after: 0 });
                }
                Item::Stop => stack.push(Left { kept: false, before: 0, after: 0 }),
                Item::Not => {
                    if stack.last().is_some_and(|l| l.kept) {
                        out.push(item);
                    }
                }
                Item::And | Item::Or | Item::Phrase(_) => {
                    let gone = || Left { kept: false, before: 0, after: 0 };
                    let right = stack.pop().unwrap_or_else(gone);
                    let left = stack.pop().unwrap_or_else(gone);
                    let distance = match item {
                        Item::Phrase(n) => Some(u32::from(n)),
                        _ => None,
                    };
                    let value = match (left.kept, right.kept) {
                        (false, false) => {
                            let width = match distance {
                                Some(d) => left.before.saturating_add(d).saturating_add(right.before),
                                None => left.before.max(right.before),
                            };
                            Left { kept: false, before: width, after: width }
                        }
                        (false, true) => match distance {
                            Some(d) => Left {
                                kept: true,
                                before: left.before.saturating_add(d).saturating_add(right.before),
                                after: right.after,
                            },
                            None => Left { kept: true, before: right.before, after: right.after },
                        },
                        (true, false) => match distance {
                            Some(d) => Left {
                                kept: true,
                                before: left.before,
                                after: left.after.saturating_add(d).saturating_add(right.before),
                            },
                            None => Left { kept: true, before: left.before, after: left.after },
                        },
                        (true, true) => {
                            match distance {
                                Some(d) => {
                                    let widened = d.saturating_add(left.after).saturating_add(right.before);
                                    out.push(Item::Phrase(widened.min(u32::from(MAX_DISTANCE)) as u16));
                                    Left { kept: true, before: left.before, after: right.after }
                                }
                                None => {
                                    out.push(item);
                                    Left { kept: true, before: 0, after: 0 }
                                }
                            }
                        }
                    };
                    stack.push(value);
                }
            }
        }
        Query { items: out }
    }
}
