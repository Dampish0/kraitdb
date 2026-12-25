//! `CREATE SCHEMA`, with the objects that it may make in the new schema.
use super::*;

/// PostgreSQL's order: what an object may need comes before it.
fn rank(statement: &Statement) -> usize {
    match statement {
        Statement::Sequence { .. } => 0,
        Statement::View(_) => 2,
        Statement::CreateIndex(_) => 3,
        Statement::Routine(src) => if src.trim_start().get(..5).map_or(false, |w| w.eq_ignore_ascii_case("grant")) { 5 } else { 4 },
        _ => 1,
    }
}

impl Parser<'_> {
    /// What follows `CREATE SCHEMA`.
    pub(super) fn create_schema(&mut self) -> Result<Statement, SqlError> {
        let skip = self.eat_kw("if");
        if skip { self.expect_kw("not")?; self.expect_kw("exists")?; }
        let name = if self.is_kw("authorization") { String::new() } else { self.col_id()?.name };
        let owner = if self.eat_kw("authorization") { Some(self.label()?) } else { None };
        let first = self.start();
        let mut elements = Vec::new();
        while self.is_kw("create") || self.is_kw("grant") { elements.push(self.schema_element()?); }
        if skip && !elements.is_empty() {
            return Err(SqlError::at("0A000", "CREATE SCHEMA IF NOT EXISTS cannot include schema elements".to_string(), first));
        }
        elements.sort_by_key(rank);
        Ok(Statement::CreateSchema(name, skip, owner, elements))
    }

    fn schema_element(&mut self) -> Result<Statement, SqlError> {
        let trigger = if self.is_kw_n(1, "or") && self.is_kw_n(2, "replace") { 3 } else { 1 };
        if self.is_kw("grant") || self.is_kw_n(trigger, "trigger") || self.is_kw_n(trigger, "constraint") {
            return Ok(self.element_text());
        }
        if !matches!(self.keyword_n(1), Some("table" | "temp" | "temporary" | "unlogged" | "sequence" | "unique" | "index" | "view" | "or")) {
            self.bump();
            return Err(self.unexpected());
        }
        self.cte_count = 0;
        self.branches = 0;
        let start = self.pos;
        let statement = self.statement()?;
        let made = match &statement { Statement::Existing(inner) => &**inner, other => other };
        let temporary = match made {
            Statement::Temporary(t, _) => Some(t.name.position),
            Statement::View(v) if v.temporary => Some(v.name.position),
            Statement::Sequence { name, options, .. } if options.temporary => Some(name.position),
            Statement::TableAs(..) => {
                // Only CREATE TABLE with columns is one of the elements.
                self.pos = start;
                while !self.at_eof() && !self.is_kw("as") { self.bump(); }
                return Err(self.unexpected());
            }
            _ => None,
        };
        match temporary {
            Some(at) => Err(SqlError::at("42P16", "cannot create temporary relation in non-temporary schema".to_string(), at)),
            None => Ok(statement),
        }
    }

    /// The text of a GRANT or CREATE TRIGGER, up to the next element.
    /// `GRANT CREATE ON` and `WITH GRANT OPTION` start none.
    fn element_text(&mut self) -> Statement {
        let start = self.start();
        let mut depth = 0usize;
        let mut end = start;
        loop {
            let with = self.is_kw("with");
            if self.is(&TokenKind::LParen) { depth = depth.saturating_add(1); }
            if self.is(&TokenKind::RParen) { depth = depth.saturating_sub(1); }
            end = end.max(self.peek().end);
            self.bump();
            if self.at_eof() || self.is(&TokenKind::Semicolon) { break; }
            let next = self.is_kw("grant") && !with
                || self.is_kw("create") && !self.is_kw_n(1, "on") && !matches!(self.peek_n(1).kind, TokenKind::Comma | TokenKind::LParen);
            if depth == 0 && next { break; }
        }
        Statement::Routine(self.src.get(start..end).unwrap_or("").to_string())
    }
}
