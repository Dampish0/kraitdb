//! `DECLARE`, `FETCH`, `MOVE` and `CLOSE`.
use super::*;

impl<'a> Parser<'a> {
    pub(super) fn declare_cursor(&mut self) -> Result<Statement, SqlError> {
        self.bump();
        let name = self.col_id()?.name;
        let (mut binary, mut scroll, mut no_scroll, mut asensitive, mut insensitive) = (false, false, false, false, false);
        loop {
            let position = self.start();
            if self.eat_kw("binary") {
                binary = true;
            } else if self.eat_kw("scroll") {
                scroll = true;
            } else if self.is_kw("no") && self.is_kw_n(1, "scroll") {
                self.bump();
                self.bump();
                no_scroll = true;
            } else if self.eat_kw("asensitive") {
                asensitive = true;
            } else if self.eat_kw("insensitive") {
                insensitive = true;
            } else {
                break;
            }
            let clash = if scroll && no_scroll { Some(("SCROLL", "NO SCROLL")) }
                else if asensitive && insensitive { Some(("ASENSITIVE", "INSENSITIVE")) } else { None };
            if let Some((a, b)) = clash {
                return Err(SqlError::at("42P11", format!("cannot specify both {} and {}", a, b), position));
            }
        }
        self.expect_kw("cursor")?;
        let hold = if self.eat_kw("with") { self.expect_kw("hold")?; true }
            else { if self.eat_kw("without") { self.expect_kw("hold")?; } false };
        self.expect_kw("for")?;
        if !matches!(self.keyword(), Some("select" | "with" | "values" | "table")) && !self.is(&TokenKind::LParen) {
            return Err(self.unexpected());
        }
        let query = self.statement()?;
        if !matches!(query, Statement::Select(_) | Statement::With(..)) { return Err(self.unexpected()); }
        let scroll = if scroll { Some(true) } else if no_scroll { Some(false) } else { None };
        Ok(Statement::DeclareCursor(Box::new(DeclareCursor {
            name, binary, scroll, insensitive, hold, query: Box::new(query), source: String::new(),
        })))
    }

    /// A signed `integer` constant.
    fn fetch_count(&mut self) -> Result<i64, SqlError> {
        let negative = self.is_op("-");
        if negative || self.is_op("+") { self.bump(); }
        let n = match &self.peek().kind {
            TokenKind::Number(n) => n.parse::<i32>().ok(),
            _ => None,
        };
        let Some(n) = n else { return Err(self.unexpected()); };
        self.bump();
        Ok(if negative { -i64::from(n) } else { i64::from(n) })
    }

    fn at_count(&self) -> bool {
        self.is_op("-") || self.is_op("+") || matches!(self.peek().kind, TokenKind::Number(_))
    }

    pub(super) fn fetch_cursor(&mut self, is_move: bool) -> Result<Statement, SqlError> {
        use FetchDirection::{Absolute, Backward, Forward, Relative};
        self.bump();
        // A direction word that ends the statement is the cursor's name.
        let last = matches!(self.peek_n(1).kind, TokenKind::Eof | TokenKind::Semicolon);
        let word = if last { None } else { self.keyword().map(String::from) };
        let direction = match word.as_deref() {
            Some("next") => { self.bump(); Forward(Some(1)) }
            Some("prior") => { self.bump(); Backward(Some(1)) }
            Some("first") => { self.bump(); Absolute(1) }
            Some("last") => { self.bump(); Absolute(-1) }
            Some("absolute") => { self.bump(); Absolute(self.fetch_count()?) }
            Some("relative") => { self.bump(); Relative(self.fetch_count()?) }
            Some("all") => { self.bump(); Forward(None) }
            Some(w @ ("forward" | "backward")) => {
                self.bump();
                let n = if self.eat_kw("all") { None }
                    else if self.at_count() { Some(self.fetch_count()?) }
                    else { Some(1) };
                if w == "forward" { Forward(n) } else { Backward(n) }
            }
            _ if self.at_count() => Forward(Some(self.fetch_count()?)),
            _ => Forward(Some(1)),
        };
        if !self.eat_kw("from") { self.eat_kw("in"); }
        let name = self.col_id()?.name;
        Ok(Statement::Fetch { name, direction, is_move })
    }

    pub(super) fn close_cursor(&mut self) -> Result<Statement, SqlError> {
        self.bump();
        let name = if self.eat_kw("all") { None } else { Some(self.col_id()?.name) };
        Ok(Statement::CloseCursor(name))
    }
}
