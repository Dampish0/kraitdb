//! `lquery`: a pattern of levels, each taking a run of labels.
use super::*;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
struct Variant {
    word: String,
    flags: Flags,
}

/// One level. Without variants it is `*`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Level {
    variants: Vec<Variant>,
    negated: bool,
    low: usize,
    /// `MAX_LEVELS` means no limit.
    high: usize,
    /// Whether braces were written; `*` always counts as having them.
    counted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Lquery(Vec<Level>);

fn syntax_at(at: usize) -> SqlError { SqlError::new("42601", format!("lquery syntax error at character {}", at)) }

fn unexpected_end() -> SqlError {
    error("42601", "lquery syntax error").with_detail("Unexpected end of input.".to_string())
}

fn empty_label(at: usize) -> SqlError { syntax_at(at).with_detail("Empty labels are not allowed.".to_string()) }

fn limit(value: u32, which: &str, at: usize) -> Result<usize> {
    match usize::try_from(value) {
        Ok(v) if v <= MAX_LEVELS => Ok(v),
        _ => Err(error("54000", "lquery syntax error").with_detail(format!(
            "{} limit ({}) exceeds the maximum allowed ({}), at character {}.", which, value, MAX_LEVELS, at))),
    }
}

/// The input, one character at a time, with the position of the next.
struct Cursor<'a> {
    chars: std::iter::Peekable<std::str::Chars<'a>>,
    at: usize,
}

impl Cursor<'_> {
    fn peek(&mut self) -> Option<char> { self.chars.peek().copied() }

    fn advance(&mut self) -> Option<char> {
        let c = self.chars.next()?;
        self.at = self.at.saturating_add(1);
        Some(c)
    }

    /// The error for whatever comes next.
    fn unexpected(&mut self) -> SqlError {
        if self.peek().is_some() { syntax_at(self.at) } else { unexpected_end() }
    }

    fn number(&mut self) -> Option<u32> {
        let mut out: Option<u32> = None;
        while let Some(d) = self.peek().and_then(|c| c.to_digit(10)) {
            self.advance();
            // PostgreSQL reads it with atoi, which wraps.
            out = Some(out.unwrap_or(0).wrapping_mul(10).wrapping_add(d));
        }
        out
    }

    /// What follows `{`, up to and with `}`.
    fn quantifier(&mut self) -> Result<(usize, usize)> {
        let low_at = self.at;
        let low = match self.number() {
            Some(n) => Some(limit(n, "Low", low_at)?),
            None => None,
        };
        match (self.peek(), low) {
            (Some('}'), Some(n)) => {
                self.advance();
                return Ok((n, n));
            }
            (Some(','), _) => { self.advance(); }
            _ => return Err(self.unexpected()),
        }
        let low = low.unwrap_or(0);
        let high_at = self.at;
        let high = match self.number() {
            Some(n) => {
                let high = limit(n, "High", high_at)?;
                if low > high {
                    return Err(error("42601", "lquery syntax error").with_detail(format!(
                        "Low limit ({}) is greater than high limit ({}), at character {}.", low, high, high_at)));
                }
                high
            }
            None => MAX_LEVELS,
        };
        if self.peek() != Some('}') { return Err(self.unexpected()); }
        self.advance();
        Ok((low, high))
    }

    /// One alternative of a level: a word and its modifiers.
    fn variant(&mut self) -> Result<Variant> {
        let mut out = Variant::default();
        let mut length = 0usize;
        while let Some(c) = self.peek().filter(|c| label_char(*c)) {
            self.advance();
            length = length.saturating_add(1);
            if length <= MAX_LABEL { out.word.push(c); }
        }
        if length > MAX_LABEL { return Err(label_too_long(length, self.at)); }
        while self.peek().is_some_and(|c| out.flags.read(c)) { self.advance(); }
        Ok(out)
    }

    fn level(&mut self) -> Result<Level> {
        let mut out = Level { variants: Vec::new(), negated: false, low: 1, high: 1, counted: false };
        match self.peek() {
            Some('*') => {
                self.advance();
                out.low = 0;
                out.high = MAX_LEVELS;
                out.counted = true;
            }
            Some('!') => {
                self.advance();
                out.negated = true;
                match self.peek() {
                    Some(c) if label_char(c) => {}
                    Some('!') => return Err(syntax_at(self.at)),
                    _ => return Err(empty_label(self.at)),
                }
            }
            Some(c) if label_char(c) => {}
            _ => return Err(self.unexpected()),
        }
        if !out.counted || out.negated {
            loop {
                out.variants.push(self.variant()?);
                if out.variants.len() > MAX_LEVELS {
                    return Err(error("54000", "lquery level has too many variants").with_detail(format!(
                        "Number of variants exceeds the maximum allowed ({}).", MAX_LEVELS)));
                }
                if self.peek() != Some('|') { break; }
                self.advance();
                if !self.peek().is_some_and(label_char) { return Err(self.unexpected()); }
            }
        }
        if self.peek() == Some('{') {
            self.advance();
            (out.low, out.high) = self.quantifier()?;
            out.counted = true;
        }
        Ok(out)
    }
}

impl Level {
    fn accepts(&self, label: &str) -> bool {
        self.variants.is_empty()
            || self.variants.iter().any(|v| v.flags.matches(label, &v.word)) != self.negated
    }

    fn print(&self, out: &mut String) {
        if self.variants.is_empty() {
            out.push('*');
            if self.low == 0 && self.high >= MAX_LEVELS { return; }
        } else {
            if self.negated { out.push('!'); }
            for (i, v) in self.variants.iter().enumerate() {
                if i > 0 { out.push('|'); }
                out.push_str(&v.word);
                v.flags.print(out);
            }
            if !self.counted { return; }
        }
        let (low, high) = (self.low, self.high);
        out.push_str(&if low == high {
            format!("{{{}}}", low)
        } else if high >= MAX_LEVELS {
            if low == 0 { "{,}".to_string() } else { format!("{{{},}}", low) }
        } else if low == 0 {
            format!("{{,{}}}", high)
        } else {
            format!("{{{},{}}}", low, high)
        });
    }
}

impl Lquery {
    pub fn parse(input: &str) -> Result<Lquery> {
        let count = input.bytes().filter(|b| *b == b'.').count().saturating_add(1);
        if count > MAX_LEVELS {
            return Err(SqlError::new("54000", format!(
                "number of lquery items ({}) exceeds the maximum allowed ({})", count, MAX_LEVELS)));
        }
        let mut cursor = Cursor { chars: input.chars().peekable(), at: 1 };
        let mut levels = Vec::new();
        loop {
            levels.push(cursor.level()?);
            match cursor.peek() {
                None => return Ok(Lquery(levels)),
                Some('.') => { cursor.advance(); }
                Some(_) => return Err(syntax_at(cursor.at)),
            }
        }
    }

    pub fn format(&self) -> String {
        let mut out = String::new();
        for (i, level) in self.0.iter().enumerate() {
            if i > 0 { out.push('.'); }
            level.print(&mut out);
        }
        out
    }

    /// Whether the levels, in order, take all of the path's labels. The set of
    /// positions a prefix of the levels can end at is carried forward, so the
    /// time is that of levels times labels, however the pattern is written.
    pub fn matches(&self, path: &Ltree) -> bool {
        let labels: Vec<&str> = path.labels().collect();
        let mut reach = vec![false; labels.len().saturating_add(1)];
        if let Some(first) = reach.first_mut() { *first = true; }
        let mut levels = self.0.iter().peekable();
        while let Some(level) = levels.next() {
            let (mut low, mut high) = (level.low, level.high);
            if level.variants.is_empty() {
                // Neighbouring stars are one star with the limits added.
                while let Some(next) = levels.peek().filter(|l| l.variants.is_empty()) {
                    low = low.saturating_add(next.low);
                    high = high.saturating_add(next.high);
                    levels.next();
                }
            }
            if high >= MAX_LEVELS { high = usize::MAX; }
            // `seen[j]` counts the reachable positions before `j`.
            let mut seen = Vec::with_capacity(reach.len().saturating_add(1));
            let mut total = 0usize;
            seen.push(0usize);
            for r in &reach {
                if *r { total = total.saturating_add(1); }
                seen.push(total);
            }
            if total == 0 { return false; }
            let mut run = 0usize;
            let mut next = Vec::with_capacity(reach.len());
            for at in 0..reach.len() {
                if let Some(label) = at.checked_sub(1).and_then(|i| labels.get(i)) {
                    run = if level.accepts(label) { run.saturating_add(1) } else { 0 };
                }
                let longest = high.min(run);
                let ends_here = longest >= low && at.checked_sub(low).is_some_and(|last| {
                    let first = at.saturating_sub(longest);
                    seen.get(last.saturating_add(1)) > seen.get(first)
                });
                next.push(ends_here);
            }
            reach = next;
        }
        reach.last() == Some(&true)
    }

    pub fn send(&self) -> Vec<u8> { version_one(&self.format()) }

    pub fn recv(bytes: &[u8]) -> Result<Lquery> { Lquery::parse(versioned(bytes, "lquery")?) }
}
