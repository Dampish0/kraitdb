//! PostgreSQL pattern matching for UTF-8 text with C collation.
mod parse;

use types::SqlError;
type Result<T> = std::result::Result<T, SqlError>;

fn invalid(reason: &str) -> SqlError {
    SqlError::new("2201B", format!("invalid regular expression: {}", reason))
}

fn complex() -> SqlError { invalid("regular expression is too complex") }

struct Work<F: FnMut() -> bool> {
    cancel: F,
    until_check: usize,
    budget: usize,
}

impl<F: FnMut() -> bool> Work<F> {
    fn tick(&mut self) -> Result<()> {
        if self.until_check == 0 {
            if (self.cancel)() {
                return Err(SqlError::new("57014", String::from("canceling statement due to user request")));
            }
            self.until_check = 1024;
        }
        self.until_check -= 1;
        Ok(())
    }

    fn spend(&mut self, n: usize) -> Result<()> {
        self.tick()?;
        self.budget = self.budget.checked_sub(n).ok_or_else(||
            SqlError::new("54001", String::from("regular expression backreference step limit exceeded")))?;
        Ok(())
    }
}

mod nfa;
use nfa::{Input, Program};
use std::sync::Arc;

/// Half-open, zero-based character offsets. Slot zero is the whole match.
pub type Span = (usize, usize);
/// A nonparticipating capture is None, distinct from an empty span.
pub type Captures = Vec<Option<Span>>;

/// Immutable compiled pattern, including SQL flags. Reusable across subjects.
pub struct Regex {
    tree: parse::Parsed,
    main: Program,
    looks: Vec<Program>,
}

impl Regex {
    /// Compile a PostgreSQL pattern and function flags. Use "" for ~ and "i" for ~*.
    pub fn compile(pattern: &str, flags: &str) -> Result<Regex> {
        let tree = parse::parse(pattern, flags)?;
        let main = Program::compile(&tree.root, false, tree.refs)?;
        let mut size = main.size();
        let mut looks = Vec::new();
        for (body, behind) in &tree.looks {
            let p = Program::compile(body, !*behind, false)?;
            size += p.size();
            if size > 16384 { return Err(complex()); }
            looks.push(p);
        }
        Ok(Regex { tree, main, looks })
    }

    /// Prepare one SQL invocation. Return true from cancel to interrupt with 57014.
    pub fn on<F: FnMut() -> bool>(&self, text: &str, cancel: F) -> Result<Matcher<'_, F>> {
        let mut work = Work { cancel, until_check: 0, budget: 500000 };
        work.tick()?;
        let mut chars = Vec::new();
        for c in text.chars() {
            work.tick()?;
            chars.push(c);
        }
        let mut input = Input { text: chars, tests: &self.tree.tests, flags: self.tree.flags,
            looks: Vec::new(), work };
        input.assertions(&self.looks)?;
        Ok(Matcher { regex: self, input })
    }
}

/// Per-session or per-statement LRU. A capacity of zero disables retention.
pub struct Cache {
    entries: Vec<(String, String, Arc<Regex>)>,
    capacity: usize,
}

impl Cache {
    pub fn new(capacity: usize) -> Cache {
        Cache { entries: Vec::new(), capacity: capacity.min(64) }
    }

    /// Look up the exact (pattern, flags) pair. Invalid patterns are never cached.
    pub fn compile(&mut self, pattern: &str, flags: &str) -> Result<Arc<Regex>> {
        let mut hit = None;
        for (i, (p, f, _)) in self.entries.iter().enumerate() {
            if p == pattern && f == flags { hit = Some(i); break; }
        }
        if let Some(i) = hit {
            let entry = self.entries.remove(i);
            let re = entry.2.clone();
            self.entries.push(entry);
            return Ok(re);
        }
        let re = Arc::new(Regex::compile(pattern, flags)?);
        if self.capacity > 0 && flags.len() <= 32768 {
            if self.entries.len() >= self.capacity { self.entries.remove(0); }
            self.entries.push((String::from(pattern), String::from(flags), re.clone()));
        }
        Ok(re)
    }
}

/// Subject and cancellation state shared across nonoverlapping matches.
pub struct Matcher<'a, F: FnMut() -> bool> {
    regex: &'a Regex,
    input: Input<'a, F>,
}

impl<'a, F: FnMut() -> bool> Matcher<'a, F> {
    /// Find a match at or after a zero-based character offset, including all captures.
    pub fn search(&mut self, from: usize) -> Result<Option<Captures>> {
        self.find(from, true)
    }

    fn find(&mut self, from: usize, capture: bool) -> Result<Option<Captures>> {
        let tree = &self.regex.tree;
        let short = tree.root.short();
        if tree.refs {
            return self.input.backtrack(&self.regex.main, from, short, &tree.group_short);
        }
        let span = match self.input.find(&self.regex.main, from, short)? {
            Some(s) => s,
            None => return Ok(None),
        };
        let mut groups = vec![Some(span)];
        if capture && tree.groups > 0 {
            groups.resize(tree.groups + 1, None);
            self.input.dissect(&tree.root, span, &mut groups)?;
        }
        Ok(Some(groups))
    }
}

#[cfg(test)]
mod tests;
mod functions;
mod like;
pub use like::{like, like_prefix, similar_to_escape, similar_to, substring_similar};
#[cfg(test)]
mod fixtures;
