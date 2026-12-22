//! `CREATE`, `ALTER` and `DROP STATISTICS`.
use super::*;

impl Parser<'_> {
    /// What follows `CREATE STATISTICS`.
    pub(super) fn create_statistics(&mut self) -> Result<Statement, SqlError> {
        let if_not_exists = self.eat_kw("if");
        if if_not_exists { self.expect_kw("not")?; self.expect_kw("exists")?; }
        // IF NOT EXISTS needs a name; otherwise it may be left out.
        let unnamed = !if_not_exists && (self.is_kw("on") || self.is(&TokenKind::LParen));
        let name = if unnamed { None } else { Some(self.qualified_name()?) };
        let mut kinds = Vec::new();
        if self.eat(&TokenKind::LParen) {
            loop {
                kinds.push(self.col_id()?.name);
                if !self.eat(&TokenKind::Comma) { break; }
            }
            self.expect(&TokenKind::RParen)?;
        }
        self.expect_kw("on")?;
        let mut items = Vec::new();
        loop {
            items.push(self.statistics_item()?);
            if !self.eat(&TokenKind::Comma) { break; }
        }
        self.expect_kw("from")?;
        let mut from = Vec::new();
        loop {
            from.push(self.qualified_name()?);
            self.eat_kw("as");
            if !self.at_eof() && !self.is(&TokenKind::Comma) && !self.is(&TokenKind::Semicolon) {
                self.col_id()?;
            }
            if !self.eat(&TokenKind::Comma) { break; }
        }
        Ok(Statement::Statistics(Box::new(StatisticsStmt::Create { name, if_not_exists, kinds, items, from })))
    }

    /// A column, a function call, or an expression in parentheses.
    fn statistics_item(&mut self) -> Result<Expr, SqlError> {
        if self.eat(&TokenKind::LParen) {
            let e = self.expr()?;
            self.expect(&TokenKind::RParen)?;
            return Ok(e);
        }
        if matches!(self.peek_n(1).kind, TokenKind::LParen | TokenKind::Dot) {
            let e = self.expr()?;
            if !matches!(e.kind, ExprKind::Function { .. }) { return Err(self.unexpected()); }
            return Ok(e);
        }
        let column = self.col_id()?;
        Ok(Expr { kind: ExprKind::Column { table: None, name: column.name }, position: column.position, height: 1 })
    }

    /// What follows `ALTER STATISTICS`.
    pub(super) fn alter_statistics(&mut self) -> Result<Statement, SqlError> {
        let if_exists = self.eat_kw("if");
        if if_exists { self.expect_kw("exists")?; }
        let name = self.qualified_name()?;
        let change = if self.eat_kw("owner") {
            self.expect_kw("to")?;
            StatisticsChange::Owner(self.label()?)
        } else if self.eat_kw("rename") {
            self.expect_kw("to")?;
            StatisticsChange::Rename(self.col_id()?.name)
        } else {
            self.expect_kw("set")?;
            if self.eat_kw("schema") {
                StatisticsChange::Schema(self.col_id()?.name)
            } else {
                self.expect_kw("statistics")?;
                StatisticsChange::Target(if self.eat_kw("default") { None } else { Some(self.signed()?) })
            }
        };
        Ok(Statement::Statistics(Box::new(StatisticsStmt::Alter { name, if_exists, change })))
    }

    /// What follows `DROP STATISTICS`.
    pub(super) fn drop_statistics(&mut self) -> Result<Statement, SqlError> {
        let if_exists = self.eat_kw("if");
        if if_exists { self.expect_kw("exists")?; }
        let mut names = vec![self.qualified_name()?];
        while self.eat(&TokenKind::Comma) { names.push(self.qualified_name()?); }
        let cascade = self.eat_kw("cascade");
        if !cascade { self.eat_kw("restrict"); }
        Ok(Statement::Statistics(Box::new(StatisticsStmt::Drop { names, if_exists, cascade })))
    }
}
