//! `ts_rank` and `ts_rank_cd`, with PostgreSQL's arithmetic so that the digits agree.

use std::collections::BTreeMap;

use crate::matching::{evaluate, Occurs};
use crate::query::{Item, Query};
use crate::vector::{place_of, weight_of, Vector};

/// The weights of D, C, B and A positions unless the caller gives others.
pub const DEFAULT_WEIGHTS: [f32; 4] = [0.1, 0.2, 0.4, 1.0];

const BY_LOG_LENGTH: i32 = 1;
const BY_LENGTH: i32 = 2;
const BY_EXTENT: i32 = 4;
const BY_UNIQUE: i32 = 8;
const BY_LOG_UNIQUE: i32 = 16;
const BY_ITSELF: i32 = 32;

/// The position that stands for a lexeme that has none.
const NO_POSITION: u16 = 16383;

/// The words in a document, counting a lexeme without positions once.
fn length(vector: &Vector) -> f64 {
    vector.words.iter().fold(0f64, |sum, w| sum + w.positions.len().max(1) as f64)
}

/// The query's operands in word order, each word once.
fn operands(query: &Query) -> Vec<(&str, bool)> {
    let mut list: Vec<(&str, bool)> = query.items.iter().filter_map(|item| match item {
        Item::Val { word, prefix, .. } => Some((word.as_str(), *prefix)),
        _ => None,
    }).collect();
    list.sort_by(|a, b| a.0.cmp(b.0));
    list.dedup_by(|a, b| a.0 == b.0);
    list
}

fn entries<'a>(vector: &'a Vector, word: &'a str, prefix: bool) -> Vec<&'a crate::vector::Word> {
    if prefix {
        vector.starting_with(word).collect()
    } else {
        vector.find(word).into_iter().collect()
    }
}

fn weight(weights: &[f32; 4], position: u16) -> f32 {
    weights.get(usize::from(weight_of(position))).copied().unwrap_or(0.0)
}

fn distance_factor(distance: i32) -> f32 {
    if distance > 100 {
        return 1e-30;
    }
    (1.0 / (1.005 + 0.05 * f64::from(distance as f32 / 1.5 - 2.0).exp())) as f32
}

fn rank_or(weights: &[f32; 4], vector: &Vector, list: &[(&str, bool)]) -> f32 {
    let mut result = 0.0f32;
    for &(word, prefix) in list {
        for entry in entries(vector, word, prefix) {
            let positions: &[u16] = if entry.positions.is_empty() { &[0] } else { &entry.positions };
            let mut sum = 0.0f32;
            let mut best = -1.0f32;
            let mut best_at = 0usize;
            for (j, &position) in positions.iter().enumerate() {
                let w = weight(weights, position);
                let step = j.saturating_add(1) as f32;
                sum = (f64::from(sum) + f64::from(w / (step * step))) as f32;
                if w > best {
                    best = w;
                    best_at = j;
                }
            }
            let step = best_at.saturating_add(1) as f32;
            result = (f64::from(result)
                + f64::from(best + sum - best / (step * step)) / 1.64493406685) as f32;
        }
    }
    if !list.is_empty() {
        result /= list.len() as f32;
    }
    result
}

fn rank_and(weights: &[f32; 4], vector: &Vector, list: &[(&str, bool)]) -> f32 {
    if list.len() < 2 {
        return rank_or(weights, vector, list);
    }
    let none = [NO_POSITION];
    let mut seen: Vec<Option<&[u16]>> = vec![None; list.len()];
    let mut result = -1.0f32;
    // A bound on the pairs of positions, so that a large document can't stall the server.
    let mut budget = 50_000_000usize;
    for (i, &(word, prefix)) in list.iter().enumerate() {
        for entry in entries(vector, word, prefix) {
            let stripped = entry.positions.is_empty();
            let current: &[u16] = if stripped { &none } else { &entry.positions };
            if let Some(slot) = seen.get_mut(i) {
                *slot = Some(if stripped { &[] } else { current });
            }
            for &position in current {
                // A lexeme without positions weighs as class D does.
                let w = weight(weights, if stripped { 0 } else { position });
                for other in seen.iter().take(i).flatten() {
                    let other_stripped = other.is_empty();
                    let other: &[u16] = if other_stripped { &none } else { other };
                    for &q in other {
                        budget = budget.saturating_sub(1);
                        if budget == 0 {
                            return result;
                        }
                        let here = if stripped { NO_POSITION } else { place_of(position) };
                        let there = if other_stripped { NO_POSITION } else { place_of(q) };
                        let mut distance = i32::from(here).saturating_sub(i32::from(there)).saturating_abs();
                        if distance == 0 && !stripped && !other_stripped {
                            continue;
                        }
                        if distance == 0 {
                            distance = 16384;
                        }
                        let other_weight = weight(weights, if other_stripped { 0 } else { q });
                        let current = f64::from(w * other_weight * distance_factor(distance)).sqrt() as f32;
                        result = if result < 0.0 {
                            current
                        } else {
                            (1.0 - (1.0 - f64::from(result)) * (1.0 - f64::from(current))) as f32
                        };
                    }
                }
            }
        }
    }
    result
}

/// `ts_rank`.
pub fn rank(weights: &[f32; 4], vector: &Vector, query: &Query, method: i32) -> f32 {
    if vector.words.is_empty() || query.is_empty() {
        return 0.0;
    }
    let list = operands(query);
    let all = matches!(query.items.last(), Some(Item::And | Item::Phrase(_)));
    let mut result = if all {
        rank_and(weights, vector, &list)
    } else {
        rank_or(weights, vector, &list)
    };
    if result < 0.0 {
        result = 1e-20;
    }
    let size = vector.words.len() as f64;
    let mut value = result;
    let divide = |value: f32, by: f64| (f64::from(value) / by) as f32;
    if method & BY_LOG_LENGTH != 0 {
        value = divide(value, (length(vector) + 1.0).ln() / 2f64.ln());
    }
    if method & BY_LENGTH != 0 {
        value = divide(value, length(vector));
    }
    if method & BY_UNIQUE != 0 {
        value = divide(value, size);
    }
    if method & BY_LOG_UNIQUE != 0 {
        value = divide(value, (size + 1.0).ln() / 2f64.ln());
    }
    if method & BY_ITSELF != 0 {
        value /= value + 1.0;
    }
    value
}

/// The operands of a query as covers are searched: which of them each place of a document has.
pub struct Document<'a> {
    query: &'a Query,
    keys: BTreeMap<(&'a str, u8, bool), usize>,
    /// The places in order, each with the operands found there.
    pub places: Vec<(u32, Vec<usize>)>,
}

impl<'a> Document<'a> {
    pub fn new(query: &'a Query) -> Document<'a> {
        let mut keys = BTreeMap::new();
        for item in &query.items {
            if let Item::Val { word, weight, prefix } = item {
                let next = keys.len();
                keys.entry((word.as_str(), *weight, *prefix)).or_insert(next);
            }
        }
        Document { query, keys, places: Vec::new() }
    }

    /// Each distinct operand with its number.
    pub fn operands(&self) -> impl Iterator<Item = (&'a str, u8, bool, usize)> + '_ {
        self.keys.iter().map(|(&(word, weight, prefix), &n)| (word, weight, prefix, n))
    }

    fn satisfied(&self, present: &[Vec<u16>]) -> bool {
        evaluate(self.query, &|word, weight, prefix, places| {
            let found = self.keys.get(&(word, weight, prefix)).and_then(|&n| present.get(n));
            match found {
                Some(list) if !list.is_empty() => Occurs::Yes(places.then(|| {
                    let mut list = list.clone();
                    list.sort_unstable();
                    list
                })),
                _ => Occurs::No,
            }
        })
    }

    fn add(&self, present: &mut [Vec<u16>], at: usize) {
        let Some((place, operands)) = self.places.get(at) else { return };
        for &n in operands {
            if let Some(list) = present.get_mut(n) {
                list.push((*place).min(16383) as u16);
            }
        }
    }

    /// The next minimal run of places from index `from` that satisfies the query, as the indexes
    /// of its first and last. `budget` bounds the work over a whole document.
    pub fn cover(&self, from: usize, budget: &mut usize) -> Option<(usize, usize)> {
        let mut from = from;
        while from < self.places.len() {
            let mut present = vec![Vec::new(); self.keys.len()];
            let mut end = None;
            for i in from..self.places.len() {
                *budget = budget.checked_sub(self.query.items.len())?;
                self.add(&mut present, i);
                if self.satisfied(&present) {
                    end = Some(i);
                    break;
                }
            }
            let end = end?;
            let mut present = vec![Vec::new(); self.keys.len()];
            for i in (from..=end).rev() {
                *budget = budget.checked_sub(self.query.items.len())?;
                self.add(&mut present, i);
                if self.satisfied(&present) {
                    return Some((i, end));
                }
            }
            from = from.saturating_add(1);
        }
        None
    }
}

/// The work that one document may cost a cover search.
pub const COVER_BUDGET: usize = 20_000_000;

/// `ts_rank_cd`: how densely the query's words cover the document.
pub fn rank_cd(weights: &[f32; 4], vector: &Vector, query: &Query, method: i32) -> f32 {
    let mut document = Document::new(query);
    // Each place with a weight, and the operands that match there.
    let mut found: BTreeMap<(u16, u8), Vec<usize>> = BTreeMap::new();
    for (word, mask, prefix, n) in document.operands() {
        for entry in entries(vector, word, prefix) {
            for &position in &entry.positions {
                if mask == 0 || mask & (1u8 << weight_of(position)) != 0 {
                    found.entry((place_of(position), weight_of(position))).or_default().push(n);
                }
            }
        }
    }
    let mut weight_at = Vec::new();
    for ((place, weight), operands) in found {
        document.places.push((u32::from(place), operands));
        weight_at.push(weight);
    }
    let inverse: Vec<f64> = weights.iter().map(|&w| 1.0 / f64::from(w)).collect();
    let mut total = 0.0f64;
    let mut apart = 0.0f64;
    let mut previous = 0.0f64;
    let mut extents = 0u32;
    let mut from = 0usize;
    let mut budget = COVER_BUDGET;
    while let Some((first, last)) = document.cover(from, &mut budget) {
        let sum = weight_at.iter().take(last.saturating_add(1)).skip(first)
            .fold(0f64, |sum, &w| sum + inverse.get(usize::from(w)).copied().unwrap_or(0.0));
        let count = last.saturating_sub(first);
        let density = count.saturating_add(1) as f64 / sum;
        let place = |i: usize| document.places.get(i).map_or(0, |p| p.0);
        let (p, q) = (place(first), place(last));
        let noise = (q.saturating_sub(p) as usize).checked_sub(count).unwrap_or(count / 2);
        total += density / noise.saturating_add(1) as f64;
        let middle = f64::from(q.saturating_add(p)) / 2.0;
        if extents > 0 && middle > previous {
            apart += 1.0 / (middle - previous);
        }
        previous = middle;
        extents = extents.saturating_add(1);
        from = first.saturating_add(1);
    }
    let size = vector.words.len() as f64;
    if method & BY_LOG_LENGTH != 0 && size > 0.0 {
        total /= (length(vector) + 1.0).ln();
    }
    if method & BY_LENGTH != 0 && length(vector) > 0.0 {
        total /= length(vector);
    }
    if method & BY_EXTENT != 0 && extents > 0 && apart > 0.0 {
        total /= f64::from(extents) / apart;
    }
    if method & BY_UNIQUE != 0 && size > 0.0 {
        total /= size;
    }
    if method & BY_LOG_UNIQUE != 0 && size > 0.0 {
        total /= (size + 1.0).ln() / 2f64.ln();
    }
    if method & BY_ITSELF != 0 {
        total /= total + 1.0;
    }
    total as f32
}
