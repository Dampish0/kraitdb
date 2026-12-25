//! `CREATE RULE` and the other statements about rules. The statement parser
//! keeps their text; the engine parses that again with [`rule_command`].

use super::*;

/// The event a rule is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleEvent { Select, Insert, Update, Delete }

/// `CREATE [OR REPLACE] RULE`.
#[derive(Debug, Clone)]
pub struct RuleDef {
    pub replace: bool,
    pub name: Ident,
    pub event: RuleEvent,
    pub table: QualifiedName,
    pub qual: Option<Expr>,
    pub instead: bool,
    /// Empty for `NOTHING`.
    pub actions: Vec<Statement>,
    /// The text of each action, in the same order.
    pub texts: Vec<String>,
}

/// A statement about a rule.
#[derive(Debug, Clone)]
pub enum RuleCommand {
    Create(Box<RuleDef>),
    Drop { missing: bool, name: Ident, table: QualifiedName, cascade: bool },
    Rename { name: Ident, table: QualifiedName, new: Ident },
    /// `ALTER TABLE .. ENABLE|DISABLE RULE`; `mode` is pg_rewrite.ev_enabled.
    Enable { table: QualifiedName, name: Ident, mode: char, missing: bool },
    Comment { name: Ident, table: QualifiedName, text: Option<String> },
}

fn parser(src: &str) -> Result<Parser<'_>, SqlError> {
    let tokens = tokenize(src)?;
    let eof = Token { kind: TokenKind::Eof, start: src.len(), end: src.len() };
    Ok(Parser { src, tokens, pos: 0, depth: 0, query_depth: 0, tallest: std::cell::Cell::new(0), below: 0, cte_count: 0, eof, catalog: None, into: None, branches: 0, grouped: 0, system_columns: 0, untyped: false })
}

/// The command in `src`, the text of one statement, if it is about a rule.
pub fn rule_command(src: &str) -> Result<Option<RuleCommand>, SqlError> {
    let mut p = parser(src)?;
    if !p.starts_rule() { return Ok(None); }
    let command = p.rule_body()?;
    p.eat(&TokenKind::Semicolon);
    if !p.at_eof() { return Err(p.unexpected()); }
    Ok(Some(command))
}

impl<'a> Parser<'a> {
    /// Whether the statement at hand is one of [`RuleCommand`].
    pub(super) fn starts_rule(&self) -> bool {
        if self.is_kw("create") {
            return self.is_kw_n(1,"rule") || self.is_kw_n(1,"or") && self.is_kw_n(3,"rule");
        }
        if self.is_kw("drop") { return self.is_kw_n(1,"rule"); }
        if self.is_kw("comment") { return self.is_kw_n(2,"rule"); }
        if !self.is_kw("alter") { return false; }
        if self.is_kw_n(1,"rule") { return true; }
        self.is_kw_n(1,"table") && (2..10).any(|n| (self.is_kw_n(n,"enable") || self.is_kw_n(n,"disable"))
            && (self.is_kw_n(n+1,"rule") || self.is_kw_n(n+2,"rule") && (self.is_kw_n(n+1,"replica") || self.is_kw_n(n+1,"always"))))
    }

    /// A rule statement, kept as its text once it is known to parse.
    pub(super) fn rule_statement(&mut self) -> Result<Statement, SqlError> {
        let start = self.start();
        self.rule_body()?;
        Ok(Statement::Routine(self.src.get(start..self.start()).unwrap_or("").trim().to_string()))
    }

    fn rule_on(&mut self) -> Result<(Ident, QualifiedName), SqlError> {
        let name = self.col_id()?;
        self.expect_kw("on")?;
        Ok((name, self.qualified_name()?))
    }

    fn rule_body(&mut self) -> Result<RuleCommand, SqlError> {
        if self.eat_kw("create") {
            let replace = self.eat_kw("or");
            if replace { self.expect_kw("replace")?; }
            self.expect_kw("rule")?;
            return self.rule_definition(replace);
        }
        if self.eat_kw("drop") {
            self.expect_kw("rule")?;
            let missing = self.eat_kw("if");
            if missing { self.expect_kw("exists")?; }
            let (name, table) = self.rule_on()?;
            let cascade = self.eat_kw("cascade");
            if !cascade { self.eat_kw("restrict"); }
            return Ok(RuleCommand::Drop { missing, name, table, cascade });
        }
        if self.eat_kw("comment") {
            self.expect_kw("on")?;
            self.expect_kw("rule")?;
            let (name, table) = self.rule_on()?;
            self.expect_kw("is")?;
            let text = if self.eat_kw("null") { None } else {
                match self.bump().kind {
                    TokenKind::String(text) => Some(text),
                    _ => return Err(self.unexpected()),
                }
            };
            return Ok(RuleCommand::Comment { name, table, text });
        }
        self.expect_kw("alter")?;
        if self.eat_kw("rule") {
            let (name, table) = self.rule_on()?;
            self.expect_kw("rename")?;
            self.expect_kw("to")?;
            return Ok(RuleCommand::Rename { name, table, new: self.col_id()? });
        }
        self.expect_kw("table")?;
        let missing = self.eat_kw("if");
        if missing { self.expect_kw("exists")?; }
        self.eat_kw("only");
        let table = self.qualified_name()?;
        if self.is_op("*") { self.bump(); }
        let enable = self.eat_kw("enable");
        if !enable { self.expect_kw("disable")?; }
        let mode = if !enable { 'D' } else if self.eat_kw("replica") { 'R' } else if self.eat_kw("always") { 'A' } else { 'O' };
        self.expect_kw("rule")?;
        Ok(RuleCommand::Enable { table, name: self.col_id()?, mode, missing })
    }

    fn rule_definition(&mut self, replace: bool) -> Result<RuleCommand, SqlError> {
        let name = self.col_id()?;
        self.expect_kw("as")?;
        self.expect_kw("on")?;
        let event = if self.eat_kw("select") { RuleEvent::Select }
            else if self.eat_kw("insert") { RuleEvent::Insert }
            else if self.eat_kw("update") { RuleEvent::Update }
            else if self.eat_kw("delete") { RuleEvent::Delete }
            else { return Err(self.unexpected()) };
        self.expect_kw("to")?;
        let table = self.qualified_name()?;
        let qual = if self.eat_kw("where") { Some(self.expr()?) } else { None };
        self.expect_kw("do")?;
        let instead = self.eat_kw("instead");
        if !instead { self.eat_kw("also"); }
        let (mut actions, mut texts) = (Vec::new(), Vec::new());
        if self.eat_kw("nothing") {
        } else if self.eat(&TokenKind::LParen) {
            loop {
                while self.eat(&TokenKind::Semicolon) {}
                if self.eat(&TokenKind::RParen) { break; }
                self.rule_action(&mut actions, &mut texts)?;
                if !self.is(&TokenKind::Semicolon) && !self.is(&TokenKind::RParen) { return Err(self.unexpected()); }
            }
        } else {
            self.rule_action(&mut actions, &mut texts)?;
        }
        Ok(RuleCommand::Create(Box::new(RuleDef { replace, name, event, table, qual, instead, actions, texts })))
    }

    fn rule_action(&mut self, actions: &mut Vec<Statement>, texts: &mut Vec<String>) -> Result<(), SqlError> {
        let allowed = self.is(&TokenKind::LParen)
            || ["select","insert","update","delete","notify","values","with","table"].iter().any(|w| self.is_kw(w));
        if !allowed { return Err(self.unexpected()); }
        let start = self.start();
        let statement = self.statement()?;
        let statement = self.apply_into(statement)?;
        texts.push(self.src.get(start..self.start()).unwrap_or("").trim().to_string());
        actions.push(statement);
        Ok(())
    }
}
