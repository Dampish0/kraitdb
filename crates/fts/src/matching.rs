//! `@@`: whether a document satisfies a query, with the positions that `<->` needs.

use crate::query::{operands, Item, Query};
use crate::vector::{place_of, weight_of, Vector};

/// Where a document has an operand.
pub enum Occurs {
    No,
    /// It is there. The positions are absent for a stripped lexeme, and also where the caller
    /// didn't ask for them.
    Yes(Option<Vec<u16>>),
}

/// What looks an operand up: its word, weight mask and prefix flag, and whether the positions are
/// needed.
pub type Lookup<'a> = dyn Fn(&str, u8, bool, bool) -> Occurs + 'a;

/// The places where part of a phrase matches, or with `negated` where it doesn't. `width` is how
/// far before each place the match begins.
struct Places {
    list: Vec<u32>,
    negated: bool,
    width: u32,
}

/// The result of a node inside a phrase.
enum Phrase {
    No,
    /// The document has no positions to decide with.
    Unknown,
    Yes(Places),
}

enum Value {
    Bool(bool),
    Phrase(Phrase),
}

impl Value {
    fn holds(self) -> bool {
        match self {
            Value::Bool(value) => value,
            Value::Phrase(value) => matches!(value, Phrase::Yes(_)),
        }
    }

    fn phrase(self) -> Phrase {
        match self {
            Value::Phrase(value) => value,
            Value::Bool(_) => Phrase::Unknown,
        }
    }
}

/// Which of two sorted lists a merge keeps.
#[derive(Clone, Copy)]
struct Keep {
    left: bool,
    right: bool,
    both: bool,
}

fn merge(a: &[u32], a_offset: u32, b: &[u32], b_offset: u32, keep: Keep) -> Vec<u32> {
    let mut out = Vec::new();
    let (mut i, mut j) = (0usize, 0usize);
    loop {
        let x = a.get(i).map(|p| p.saturating_add(a_offset));
        let y = b.get(j).map(|p| p.saturating_add(b_offset));
        match (x, y) {
            (Some(x), Some(y)) if x == y => {
                if keep.both {
                    out.push(x);
                }
                i = i.saturating_add(1);
                j = j.saturating_add(1);
            }
            (Some(x), y) if y.is_none_or(|y| x < y) => {
                if keep.left {
                    out.push(x);
                }
                i = i.saturating_add(1);
            }
            (_, Some(y)) => {
                if keep.right {
                    out.push(y);
                }
                j = j.saturating_add(1);
            }
            _ => break,
        }
    }
    out
}

/// Joins the two operands of `<->`, `&` or `|` inside a phrase.
fn join(item: &Item, left: Phrase, right: Phrase) -> Phrase {
    let nowhere = || Places { list: Vec::new(), negated: false, width: 0 };
    let either = matches!(item, Item::Or);
    let (a, b) = match (left, right) {
        (Phrase::Yes(a), Phrase::Yes(b)) => (a, b),
        (Phrase::Yes(a), Phrase::No) if either => (a, nowhere()),
        (Phrase::No, Phrase::Yes(b)) if either => (nowhere(), b),
        (Phrase::Unknown, other) | (other, Phrase::Unknown) => {
            return if either || !matches!(other, Phrase::No) { Phrase::Unknown } else { Phrase::No };
        }
        _ => return Phrase::No,
    };
    let (a_offset, b_offset, width) = match item {
        Item::Phrase(distance) => {
            let offset = u32::from(*distance).saturating_add(b.width);
            (offset, 0, offset.saturating_add(a.width))
        }
        _ => {
            let width = a.width.max(b.width);
            (width.saturating_sub(a.width), width.saturating_sub(b.width), width)
        }
    };
    let all = Keep { left: true, right: true, both: true };
    let left_only = Keep { left: true, right: false, both: false };
    let right_only = Keep { left: false, right: true, both: false };
    let both_only = Keep { left: false, right: false, both: true };
    let (keep, negated) = match (either, a.negated, b.negated) {
        (false, true, true) => (all, true),
        (false, true, false) => (right_only, false),
        (false, false, true) => (left_only, false),
        (false, false, false) => (both_only, false),
        (true, true, true) => (both_only, true),
        (true, true, false) => (left_only, true),
        (true, false, true) => (right_only, true),
        (true, false, false) => (all, false),
    };
    let list = merge(&a.list, a_offset, &b.list, b_offset, keep);
    if list.is_empty() && !negated {
        return Phrase::No;
    }
    Phrase::Yes(Places { list, negated, width })
}

fn invert(value: Phrase) -> Phrase {
    match value {
        Phrase::No => Phrase::Yes(Places { list: Vec::new(), negated: true, width: 0 }),
        Phrase::Unknown => Phrase::Unknown,
        Phrase::Yes(mut places) => {
            if !places.list.is_empty() {
                places.negated = !places.negated;
                Phrase::Yes(places)
            } else {
                Phrase::No
            }
        }
    }
}

/// Evaluates a query against whatever `lookup` describes. An empty query matches nothing.
pub fn evaluate(query: &Query, lookup: &Lookup<'_>) -> bool {
    let items = &query.items;
    let starts = crate::query::starts(items);
    // Which nodes are operands within a phrase, found from the root down.
    let mut inside = vec![false; items.len()];
    for (i, item) in items.iter().enumerate().rev() {
        let passes = inside.get(i) == Some(&true) || matches!(item, Item::Phrase(_));
        if !passes {
            continue;
        }
        let (left, right) = operands(&starts, i);
        let children = match item.arity() {
            1 => [Some(i.saturating_sub(1)), None],
            2 => [Some(left), Some(right)],
            _ => [None, None],
        };
        for child in children.into_iter().flatten() {
            if let Some(flag) = inside.get_mut(child) {
                *flag = true;
            }
        }
    }
    let mut stack: Vec<Value> = Vec::new();
    let pop = |stack: &mut Vec<Value>| stack.pop().unwrap_or(Value::Bool(false));
    for (i, item) in items.iter().enumerate() {
        let in_phrase = inside.get(i) == Some(&true);
        let value = match item {
            Item::Val { word, weight, prefix } => {
                let found = lookup(word, *weight, *prefix, in_phrase);
                if !in_phrase {
                    Value::Bool(matches!(found, Occurs::Yes(_)))
                } else {
                    Value::Phrase(match found {
                        Occurs::No => Phrase::No,
                        Occurs::Yes(None) => Phrase::Unknown,
                        Occurs::Yes(Some(list)) => Phrase::Yes(Places {
                            list: list.into_iter().map(u32::from).collect(),
                            negated: false,
                            width: 0,
                        }),
                    })
                }
            }
            Item::Stop => Value::Bool(false),
            Item::Not => {
                let child = pop(&mut stack);
                if in_phrase {
                    Value::Phrase(invert(child.phrase()))
                } else {
                    Value::Bool(!child.holds())
                }
            }
            Item::And | Item::Or if !in_phrase => {
                let right = pop(&mut stack).holds();
                let left = pop(&mut stack).holds();
                Value::Bool(if matches!(item, Item::And) { left && right } else { left || right })
            }
            Item::And | Item::Or | Item::Phrase(_) => {
                let right = pop(&mut stack).phrase();
                let left = pop(&mut stack).phrase();
                let joined = join(item, left, right);
                if in_phrase {
                    Value::Phrase(joined)
                } else {
                    Value::Bool(matches!(joined, Phrase::Yes(_)))
                }
            }
        };
        stack.push(value);
    }
    stack.pop().is_some_and(Value::holds)
}

/// The positions of an operand in a vector, filtered by weight and without the weights.
pub fn lookup_in(vector: &Vector, word: &str, weight: u8, prefix: bool, places: bool) -> Occurs {
    let allowed = |p: &u16| weight == 0 || weight & (1u8 << weight_of(*p)) != 0;
    let found: Vec<&crate::vector::Word> = if prefix {
        vector.starting_with(word).collect()
    } else {
        vector.find(word).into_iter().collect()
    };
    let mut list = Vec::new();
    let mut any = false;
    let mut stripped = false;
    for entry in found {
        if entry.positions.is_empty() {
            any = true;
            stripped = true;
            continue;
        }
        for position in entry.positions.iter().filter(|p| allowed(p)) {
            any = true;
            if !places {
                break;
            }
            list.push(place_of(*position));
        }
    }
    if !any {
        return Occurs::No;
    }
    if !places || stripped && list.is_empty() {
        return Occurs::Yes(None);
    }
    list.sort_unstable();
    list.dedup();
    Occurs::Yes(Some(list))
}

impl Query {
    /// `vector @@ query`.
    pub fn matches(&self, vector: &Vector) -> bool {
        evaluate(self, &|word, weight, prefix, places| lookup_in(vector, word, weight, prefix, places))
    }
}
