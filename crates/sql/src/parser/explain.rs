//! `EXPLAIN`, its options and what it may explain.
use super::*;

/// One option in parentheses: its name, its value as written, and where the
/// name stands.
struct Choice {
    name: String,
    value: Option<Setting>,
    position: usize,
}

enum Setting {
    Word(String),
    Number(String),
}

impl Choice {
    /// A Boolean, which is true when only the name is given.
    fn enabled(&self) -> Result<bool, SqlError> {
        let known = match &self.value {
            None => Some(true),
            Some(Setting::Number(n)) => match n.as_str() { "0" => Some(false), "1" => Some(true), _ => None },
            Some(Setting::Word(w)) => match w.to_ascii_lowercase().as_str() {
                "true" | "on" => Some(true),
                "false" | "off" => Some(false),
                _ => None,
            },
        };
        known.ok_or_else(|| SqlError::new(codes::SYNTAX_ERROR, format!("{} requires a Boolean value", self.name)))
    }

    fn text(&self) -> Option<&str> {
        match &self.value {
            None => None,
            Some(Setting::Word(w) | Setting::Number(w)) => Some(w),
        }
    }

    fn unrecognized(&self) -> SqlError {
        SqlError::at("22023", format!("unrecognized value for EXPLAIN option \"{}\": \"{}\"",
            self.name, self.text().unwrap_or_default()), self.position)
    }
}

/// What the options ask for together. Those that would add numbers rattleDB
/// doesn't have are checked like the others and change nothing.
fn resolve(choices: &[Choice], statement: Statement) -> Result<Explain, SqlError> {
    let mut e = Explain { analyze: false, timing: false, summary: false, generic: false, format: PlanFormat::Text, statement };
    let (mut timing, mut summary, mut wal, mut serialize) = (None, None, false, false);
    for c in choices {
        match c.name.as_str() {
            "analyze" => e.analyze = c.enabled()?,
            "timing" => timing = Some(c.enabled()?),
            "summary" => summary = Some(c.enabled()?),
            "generic_plan" => e.generic = c.enabled()?,
            "wal" => wal = c.enabled()?,
            "verbose" | "costs" | "buffers" | "settings" | "memory" => { c.enabled()?; }
            "serialize" => serialize = match c.text() {
                None | Some("text" | "binary") => true,
                Some("off" | "none") => false,
                Some(_) => return Err(c.unrecognized()),
            },
            "format" => e.format = match c.text() {
                Some("text") => PlanFormat::Text,
                Some("json") => PlanFormat::Json,
                Some("xml") => PlanFormat::Xml,
                Some("yaml") => PlanFormat::Yaml,
                Some(_) => return Err(c.unrecognized()),
                None => return Err(SqlError::new(codes::SYNTAX_ERROR, "format requires a parameter".to_string())),
            },
            _ => return Err(SqlError::at(codes::SYNTAX_ERROR, format!("unrecognized EXPLAIN option \"{}\"", c.name), c.position)),
        }
    }
    e.timing = timing.unwrap_or(e.analyze);
    e.summary = summary.unwrap_or(e.analyze);
    for (name, on) in [("WAL", wal), ("TIMING", e.timing), ("SERIALIZE", serialize)] {
        if on && !e.analyze { return Err(SqlError::new("22023", format!("EXPLAIN option {} requires ANALYZE", name))); }
    }
    if e.generic && e.analyze {
        return Err(SqlError::new("22023", "EXPLAIN options ANALYZE and GENERIC_PLAN cannot be used together".to_string()));
    }
    Ok(e)
}

impl Parser<'_> {
    pub(super) fn explain(&mut self) -> Result<Statement, SqlError> {
        self.expect_kw("explain")?;
        let mut choices = Vec::new();
        if self.is(&TokenKind::LParen) && !self.explains_query() {
            self.bump();
            loop {
                choices.push(self.explain_option()?);
                if !self.eat(&TokenKind::Comma) { break; }
            }
            self.expect(&TokenKind::RParen)?;
        } else {
            for name in ["analyze", "verbose"] {
                let position = self.start();
                if self.eat_kw(name) || name == "analyze" && self.eat_kw("analyse") {
                    choices.push(Choice { name: name.to_string(), value: None, position });
                }
            }
        }
        let statement = self.explained()?;
        Ok(Statement::Explain(Box::new(resolve(&choices, statement)?)))
    }

    /// Whether the parenthesis ahead opens a query and not a list of options.
    fn explains_query(&self) -> bool {
        let mut n = 1usize;
        while matches!(self.peek_n(n).kind, TokenKind::LParen) { n = n.saturating_add(1); }
        matches!(self.keyword_n(n), Some("select" | "with" | "values" | "table"))
    }

    fn explain_option(&mut self) -> Result<Choice, SqlError> {
        let position = self.start();
        let name = if self.eat_kw("analyze") || self.eat_kw("analyse") { "analyze".to_string() }
            else if self.is_kw("verbose") { self.label()? }
            else { self.col_id()?.name };
        let value = match self.peek().kind.clone() {
            TokenKind::Comma | TokenKind::RParen => None,
            TokenKind::Word { text, .. } => { self.bump(); Some(Setting::Word(text)) }
            TokenKind::String(text) => { self.bump(); Some(Setting::Word(text)) }
            TokenKind::Number(text) => { self.bump(); Some(Setting::Number(text)) }
            _ => return Err(self.unexpected()),
        };
        Ok(Choice { name, value, position })
    }

    fn explained(&mut self) -> Result<Statement, SqlError> {
        // Of what CREATE makes, only relations with a query's rows.
        let at = self.pos;
        if self.is_kw("create") { self.bump(); }
        let refused = self.unexpected();
        self.pos = at;
        match self.keyword() {
            None if self.is(&TokenKind::LParen) => self.statement(),
            Some("select" | "with" | "values" | "table" | "insert" | "update" | "delete" | "merge" | "execute" | "declare") =>
                self.statement(),
            Some("create") => match self.statement()? {
                Statement::Existing(inner) if stored(&inner) => Ok(*inner),
                s if stored(&s) => Ok(s),
                _ => Err(refused),
            },
            _ => Err(refused),
        }
    }
}

/// Whether the statement stores the rows of a query in a new relation.
fn stored(statement: &Statement) -> bool {
    match statement {
        Statement::TableAs(..) => true,
        Statement::View(v) => v.materialized,
        _ => false,
    }
}
