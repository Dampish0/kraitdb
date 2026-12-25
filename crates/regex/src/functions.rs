//! SQL uses one-based character positions. Only a zero-width match advances past
//! its end, and only split suppresses zero-width separators at adjacent boundaries.
use crate::{complex, Captures, Matcher, Result, Span};
use types::SqlError;

fn parameter(name: &str, value: i32, min: i32, max: i32) -> Result<usize> {
    if value < min || value > max {
        return Err(SqlError::new("22023", format!("invalid value for parameter \"{}\": {}", name, value)));
    }
    Ok(value as usize)
}

fn start_pos(start: i32) -> Result<usize> {
    Ok(parameter("start", start, 1, i32::MAX)? - 1)
}

fn int(n: usize) -> Result<i32> {
    if n > i32::MAX as usize {
        return Err(SqlError::new("22003", String::from("integer out of range")));
    }
    Ok(n as i32)
}

fn whole(groups: &Captures) -> Result<Span> {
    groups.first().copied().flatten().ok_or_else(complex)
}

fn advance(span: Span) -> usize {
    if span.0 == span.1 { span.1 + 1 } else { span.1 }
}

impl<'a, F: FnMut() -> bool> Matcher<'a, F> {
    fn single(&self, name: &str) -> Result<()> {
        if self.input.flags.global {
            return Err(SqlError::new("22023", format!("{}() does not support the \"global\" option", name)));
        }
        Ok(())
    }

    fn text(&self, span: Span) -> String {
        self.input.text.get(span.0..span.1).unwrap_or(&[]).iter().copied().collect()
    }

    fn row(&self, groups: &Captures) -> Vec<Option<String>> {
        let mut row = Vec::new();
        let skip = if groups.len() > 1 { 1 } else { 0 };
        for group in groups.iter().skip(skip) {
            row.push(group.map(|span| self.text(span)));
        }
        row
    }

    /// SQL regexp_like, ~ and ~*. Negate the result for !~ and !~*.
    pub fn regexp_like(&mut self) -> Result<bool> {
        self.single("regexp_like")?;
        Ok(self.find(0, false)?.is_some())
    }

    /// Return the capture array or SQL NULL if there is no match.
    pub fn regexp_match(&mut self) -> Result<Option<Vec<Option<String>>>> {
        self.single("regexp_match")?;
        Ok(self.search(0)?.map(|groups| self.row(&groups)))
    }

    /// One row per match with g, otherwise at most one row.
    pub fn regexp_matches(&mut self) -> Result<Vec<Vec<Option<String>>>> {
        let mut rows = Vec::new();
        let mut at = 0;
        while let Some(groups) = self.search(at)? {
            rows.push(self.row(&groups));
            if !self.input.flags.global { break; }
            at = advance(whole(&groups)?);
        }
        Ok(rows)
    }

    /// POSIX substring returns group one if present, even when it did not participate.
    /// Compile similar_to_escape's result to use this for SQL-standard substring.
    pub fn substring(&mut self) -> Result<Option<String>> {
        let id = if self.regex.tree.groups > 0 { 1 } else { 0 };
        self.regexp_substr(1, 1, id)
    }

    /// Count all nonoverlapping matches beginning at start (default 1).
    pub fn regexp_count(&mut self, start: i32) -> Result<i32> {
        let mut at = start_pos(start)?;
        self.single("regexp_count")?;
        let mut count = 0;
        while let Some(groups) = self.find(at, false)? {
            count += 1;
            at = advance(whole(&groups)?);
        }
        int(count)
    }

    fn nth(&mut self, mut at: usize, n: usize, id: usize) -> Result<Option<Span>> {
        // PG exposes one result slot even for a pattern without parentheses.
        let id = if id == 1 && self.regex.tree.groups == 0 { 0 } else { id };
        for i in 1..=n {
            let groups = match self.find(at, i == n && id != 0)? {
                Some(g) => g,
                None => break,
            };
            if i == n { return Ok(groups.get(id).copied().flatten()); }
            at = advance(whole(&groups)?);
        }
        Ok(None)
    }

    /// Return a match's start or the position after its end. Defaults are 1, 1, 0, 0.
    pub fn regexp_instr(&mut self, start: i32, n: i32, endoption: i32, subexpr: i32) -> Result<i32> {
        let at = start_pos(start)?;
        let which = parameter("n", n, 1, i32::MAX)?;
        parameter("endoption", endoption, 0, 1)?;
        let id = parameter("subexpr", subexpr, 0, i32::MAX)?;
        self.single("regexp_instr")?;
        match self.nth(at, which, id)? {
            Some((a, b)) => int(if endoption == 0 { a + 1 } else { b + 1 }),
            None => Ok(0),
        }
    }

    /// Return group subexpr of match n, with zero selecting the whole match.
    pub fn regexp_substr(&mut self, start: i32, n: i32, subexpr: i32) -> Result<Option<String>> {
        let at = start_pos(start)?;
        let which = parameter("n", n, 1, i32::MAX)?;
        let id = parameter("subexpr", subexpr, 0, i32::MAX)?;
        self.single("regexp_substr")?;
        Ok(self.nth(at, which, id)?.map(|s| self.text(s)))
    }

    fn expand(&mut self, out: &mut String, replacement: &str, groups: &Captures) -> Result<()> {
        let mut chars = replacement.chars();
        while let Some(c) = chars.next() {
            self.input.work.tick()?;
            if c != '\\' { out.push(c); continue; }
            let id = match chars.next() {
                Some('&') => 0,
                Some(d @ '1'..='9') => d as usize - '0' as usize,
                Some('\\') | None => { out.push('\\'); continue; }
                Some(other) => { out.push('\\'); out.push(other); continue; }
            };
            if let Some(Some(s)) = groups.get(id) { out.push_str(&self.text(*s)); }
        }
        Ok(())
    }

    /// Omit n for the flags-only overload. Explicit zero means all, even without g.
    pub fn regexp_replace(&mut self, replacement: &str, start: i32, n: Option<i32>) -> Result<String> {
        let mut at = start_pos(start)?;
        let which = parameter("n", n.unwrap_or(if self.input.flags.global { 0 } else { 1 }), 0, i32::MAX)?;
        let mut copied = 0;
        let mut index = 0;
        let mut out = String::new();
        let capture = replacement.contains('\\');
        while let Some(groups) = self.find(at, capture)? {
            let s = whole(&groups)?;
            index += 1;
            if which == 0 || which == index {
                out.push_str(&self.text((copied, s.0)));
                self.expand(&mut out, replacement, &groups)?;
                // The longest text a value can be, as in PostgreSQL.
                if out.len() > 0x3fff_ffff { return Err(SqlError::new("54000", "out of memory".to_string())); }
                copied = s.1;
                if which != 0 { break; }
            }
            at = advance(s);
        }
        out.push_str(&self.text((copied, self.input.text.len())));
        Ok(out)
    }

    fn split(&mut self, name: &str) -> Result<Vec<String>> {
        self.single(name)?;
        let mut fields = Vec::new();
        let mut at = 0;
        let mut last = 0;
        let len = self.input.text.len();
        while let Some(groups) = self.find(at, false)? {
            let s = whole(&groups)?;
            if s.0 != s.1 || (s.0 != last && s.0 != len) {
                fields.push(self.text((last, s.0)));
                last = s.1;
            }
            at = advance(s);
        }
        fields.push(self.text((last, len)));
        Ok(fields)
    }

    /// Return fields in array order, ignoring captures in the delimiter.
    pub fn regexp_split_to_array(&mut self) -> Result<Vec<String>> {
        self.split("regexp_split_to_array")
    }

    /// The table form emits exactly the same fields as rows.
    pub fn regexp_split_to_table(&mut self) -> Result<Vec<String>> {
        self.split("regexp_split_to_table")
    }
}
