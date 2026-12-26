//! SQL/XML syntax. Every form with its own grammar becomes an ordinary call
//! whose name starts with `#xml`, with its words and names as string
//! arguments, so stored definitions and tree walks need nothing new.
//!
//! - `#xmlparse(mode, value [, 'preserve'])` and `#xmlserialize(mode, value)` under a cast
//! - `#xmlelement(name, count, attribute name, value, ..., content, ...)`
//! - `#xmlforest(name, value, ...)`
//! - `#xmlpi(name [, value])`
//! - `#xmlroot(value, version, standalone)`
//! - `#xmlexists(path, document)`, `#xmlisdocument(value)` and `#xmlconcat(...)`
//!
//! A NULL in the place of an element's, attribute's or forest's name stands for
//! the name of the column that the value is.

use super::*;

impl<'a> Parser<'a> {
    fn xml_form(&self, name: &str, args: Vec<Expr>, position: usize) -> Result<Expr, SqlError> {
        self.node(ExprKind::Function { name: name.to_string(), args, star: false, distinct: false, builtin: false }, position)
    }

    fn xml_word(&self, word: &str, position: usize) -> Result<Expr, SqlError> {
        self.node(ExprKind::String(word.to_string()), position)
    }

    /// `None` where the call is an ordinary one.
    pub(super) fn xml_call(&mut self, name: &str, position: usize) -> Result<Option<Expr>, SqlError> {
        let call = match name {
            "xmltable" => return Err(unsupported("XMLTABLE", position)),
            "xmlparse" => {
                let mode = self.xml_mode()?;
                let mut args = vec![self.xml_word(mode, position)?, self.expr()?];
                let preserve = self.eat_kw("preserve");
                if preserve || self.eat_kw("strip") { self.expect_kw("whitespace")?; }
                if preserve { args.push(self.xml_word("preserve", position)?); }
                self.expect(&TokenKind::RParen)?;
                self.xml_form("#xmlparse", std::mem::take(&mut args), position)?
            }
            "xmlserialize" => {
                let mode = self.xml_mode()?;
                let args = vec![self.xml_word(mode, position)?, self.expr()?];
                self.expect_kw("as")?;
                let type_name = self.type_name()?;
                let no = self.eat_kw("no");
                if self.eat_kw("indent") {
                    if !no { return Err(unsupported("XMLSERIALIZE with INDENT", position)); }
                } else if no {
                    return Err(self.unexpected());
                }
                self.expect(&TokenKind::RParen)?;
                let operand = Box::new(self.xml_form("#xmlserialize", args, position)?);
                self.node(ExprKind::Cast { operand, type_name }, position)?
            }
            "xmlelement" => {
                self.expect_kw("name")?;
                let element = self.label()?;
                let mut attributes = Vec::new();
                let mut content = Vec::new();
                let mut first = true;
                while self.eat(&TokenKind::Comma) {
                    if first && self.is_kw("xmlattributes") && self.peek_n(1).kind == TokenKind::LParen {
                        self.bump();
                        self.bump();
                        self.xml_named(&mut attributes, "attribute")?;
                    } else {
                        content.push(self.expr()?);
                    }
                    first = false;
                }
                self.expect(&TokenKind::RParen)?;
                let count = (attributes.len() / 2).to_string();
                let mut args = vec![self.xml_word(&element, position)?, self.node(ExprKind::Number(count), position)?];
                args.append(&mut attributes);
                args.append(&mut content);
                self.xml_form("#xmlelement", args, position)?
            }
            "xmlforest" => {
                let mut args = Vec::new();
                self.xml_named(&mut args, "element")?;
                self.xml_form("#xmlforest", args, position)?
            }
            "xmlpi" => {
                self.expect_kw("name")?;
                let target = self.label()?;
                let mut args = vec![self.xml_word(&target, position)?];
                if self.eat(&TokenKind::Comma) { args.push(self.expr()?); }
                self.expect(&TokenKind::RParen)?;
                self.xml_form("#xmlpi", args, position)?
            }
            "xmlroot" => {
                let value = self.expr()?;
                self.expect(&TokenKind::Comma)?;
                self.expect_kw("version")?;
                let version = if self.is_kw("no") && self.is_kw_n(1, "value") {
                    self.bump();
                    self.bump();
                    self.node(ExprKind::Null, position)?
                } else {
                    self.expr()?
                };
                let mut standalone = "keep";
                if self.eat(&TokenKind::Comma) {
                    self.expect_kw("standalone")?;
                    standalone = if self.eat_kw("yes") {
                        "yes"
                    } else {
                        self.expect_kw("no")?;
                        if self.eat_kw("value") { "novalue" } else { "no" }
                    };
                }
                self.expect(&TokenKind::RParen)?;
                let standalone = self.xml_word(standalone, position)?;
                self.xml_form("#xmlroot", vec![value, version, standalone], position)?
            }
            "xmlexists" => {
                let path = self.primary()?;
                self.expect_kw("passing")?;
                self.xml_passing_mechanism()?;
                let document = self.primary()?;
                self.xml_passing_mechanism()?;
                self.expect(&TokenKind::RParen)?;
                self.xml_form("#xmlexists", vec![path, document], position)?
            }
            "xmlconcat" => {
                let mut args = Vec::new();
                while !self.is(&TokenKind::RParen) {
                    args.push(self.expr()?);
                    if !self.eat(&TokenKind::Comma) { break; }
                }
                self.expect(&TokenKind::RParen)?;
                self.xml_form("#xmlconcat", args, position)?
            }
            _ => return Ok(None),
        };
        Ok(Some(call))
    }

    fn xml_mode(&mut self) -> Result<&'static str, SqlError> {
        if self.eat_kw("document") { return Ok("document"); }
        self.expect_kw("content")?;
        Ok("content")
    }

    fn xml_passing_mechanism(&mut self) -> Result<(), SqlError> {
        if self.eat_kw("by") && !self.eat_kw("ref") { self.expect_kw("value")?; }
        Ok(())
    }

    /// `value [AS name], ...)` as pairs of name and value.
    fn xml_named(&mut self, into: &mut Vec<Expr>, what: &str) -> Result<(), SqlError> {
        loop {
            let start = self.start();
            let value = self.expr()?;
            let at = value.position;
            let name = if self.eat_kw("as") {
                let name = self.label()?;
                self.xml_word(&name, at)?
            } else {
                if !matches!(value.kind, ExprKind::Column { .. }) {
                    let message = format!("unnamed XML {} value must be a column reference", what);
                    return Err(SqlError::at("42601", message, start));
                }
                self.node(ExprKind::Null, at)?
            };
            into.push(name);
            into.push(value);
            if !self.eat(&TokenKind::Comma) { break; }
        }
        self.expect(&TokenKind::RParen)
    }
}
