//! A recursive-descent parser for the SQL that M1 supports, with PostgreSQL's operator
//! precedence and keyword rules.
//!
//! Recursion is bounded twice: `MAX_NESTING` limits how deeply the parser itself recurses (each
//! level is about fourteen stack frames), and `MAX_HEIGHT` limits the height of the trees it
//! builds, since long operator chains like `1+1+...` are parsed by loops but evaluated and
//! dropped recursively.

use crate::ast::*;
use crate::lexer::{tokenize, Token, TokenKind};
use types::{codes, SqlError};

/// How deeply parentheses, function calls, `CASE`, `NOT` and unary operators may nest.
pub const MAX_NESTING: usize = 200;
/// The tallest expression tree the parser builds.
pub const MAX_HEIGHT: usize = 1000;

/// PostgreSQL's reserved keywords, which can't be column, table or function names unquoted.
fn is_reserved(w: &str) -> bool {
    matches!(
        w,
        "all" | "analyse" | "analyze" | "and" | "any" | "array" | "as" | "asc" | "asymmetric" | "both" | "case"
            | "cast" | "check" | "collate" | "column" | "constraint" | "create" | "current_catalog" | "current_date"
            | "current_role" | "current_time" | "current_timestamp" | "current_user" | "default" | "deferrable"
            | "desc" | "distinct" | "do" | "else" | "end" | "except" | "false" | "fetch" | "for" | "foreign"
            | "from" | "grant" | "group" | "having" | "in" | "initially" | "intersect" | "into" | "lateral"
            | "leading" | "limit" | "localtime" | "localtimestamp" | "not" | "null" | "offset" | "on" | "only"
            | "or" | "order" | "placing" | "primary" | "references" | "returning" | "select" | "session_user"
            | "some" | "symmetric" | "system_user" | "table" | "then" | "to" | "trailing" | "true" | "union"
            | "unique" | "user" | "using" | "variadic" | "when" | "where" | "window" | "with"
    )
}

/// Keywords that can name functions and types but not columns or tables.
fn is_type_func_keyword(w: &str) -> bool {
    matches!(
        w,
        "authorization" | "binary" | "collation" | "concurrently" | "cross" | "current_schema" | "freeze" | "full"
            | "ilike" | "inner" | "is" | "isnull" | "join" | "left" | "like" | "natural" | "notnull" | "outer"
            | "overlaps" | "right" | "similar" | "tablesample" | "verbose"
    )
}

/// Words that may not be a column alias without `AS`.
fn is_bare_label_excluded(w: &str) -> bool {
    is_reserved(w)
        || is_type_func_keyword(w)
        || matches!(w, "over" | "filter" | "within" | "varying" | "without" | "day" | "hour" | "minute" | "month" | "second" | "year")
}

/// Statements that PostgreSQL has and rattleDB doesn't yet.
fn is_unsupported_statement(w: &str) -> bool {
    matches!(
        w,
        "alter" | "analyze" | "analyse" | "call" | "checkpoint" | "close" | "cluster" | "comment" | "copy"
            | "deallocate" | "declare" | "discard" | "do" | "execute" | "explain" | "fetch" | "grant" | "import"
            | "listen" | "load" | "lock" | "merge" | "move" | "notify" | "prepare" | "reassign" | "refresh"
            | "reindex" | "release" | "reset" | "revoke" | "savepoint" | "security" | "set" | "show" | "truncate"
            | "unlisten" | "vacuum"
    )
}

fn unsupported(what: &str, position: usize) -> SqlError {
    SqlError::at(codes::FEATURE_NOT_SUPPORTED, format!("{} is not supported yet", what), position)
}

fn too_deep(position: usize) -> SqlError {
    SqlError::at(codes::STATEMENT_TOO_COMPLEX, String::from("stack depth limit exceeded"), position)
}

struct Parser<'a> {
    src: &'a str,
    tokens: Vec<Token>,
    pos: usize,
    depth: usize,
    query_depth: usize,
    cte_count: usize,
    eof: Token,
    /// The session's database: `db.schema.name` naming it is accepted.
    catalog: Option<&'a str>,
}

impl<'a> Parser<'a> {
    // ---- Token helpers ----

    fn peek(&self) -> &Token {
        self.tokens.get(self.pos).unwrap_or(&self.eof)
    }

    fn peek_n(&self, n: usize) -> &Token {
        self.tokens.get(self.pos.saturating_add(n)).unwrap_or(&self.eof)
    }

    fn bump(&mut self) -> Token {
        let token = self.peek().clone();
        if self.pos < self.tokens.len() {
            self.pos += 1;
        }
        token
    }

    fn start(&self) -> usize {
        self.peek().start
    }

    fn at_eof(&self) -> bool {
        self.peek().kind == TokenKind::Eof
    }

    /// The current token's text if it's an unquoted word.
    fn keyword_n(&self, n: usize) -> Option<&str> {
        match &self.peek_n(n).kind {
            TokenKind::Word { text, quoted: false } => Some(text.as_str()),
            _ => None,
        }
    }

    fn keyword(&self) -> Option<&str> {
        self.keyword_n(0)
    }

    fn is_kw(&self, kw: &str) -> bool {
        self.keyword() == Some(kw)
    }

    fn is_kw_n(&self, n: usize, kw: &str) -> bool {
        self.keyword_n(n) == Some(kw)
    }

    fn eat_kw(&mut self, kw: &str) -> bool {
        if self.is_kw(kw) {
            self.bump();
            true
        } else {
            false
        }
    }

    fn expect_kw(&mut self, kw: &str) -> Result<(), SqlError> {
        if self.eat_kw(kw) { Ok(()) } else { Err(self.unexpected()) }
    }

    fn is(&self, kind: &TokenKind) -> bool {
        &self.peek().kind == kind
    }

    fn eat(&mut self, kind: &TokenKind) -> bool {
        if self.is(kind) {
            self.bump();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, kind: &TokenKind) -> Result<(), SqlError> {
        if self.eat(kind) { Ok(()) } else { Err(self.unexpected()) }
    }

    fn op(&self) -> Option<&str> {
        match &self.peek().kind {
            TokenKind::Op(s) => Some(s.as_str()),
            _ => None,
        }
    }

    fn is_op(&self, op: &str) -> bool {
        self.op() == Some(op)
    }

    fn unexpected(&self) -> SqlError {
        let token = self.peek();
        if token.kind == TokenKind::Eof {
            return SqlError::at(codes::SYNTAX_ERROR, String::from("syntax error at end of input"), self.src.len());
        }
        let near = self.src.get(token.start..token.end).unwrap_or("");
        SqlError::at(codes::SYNTAX_ERROR, format!("syntax error at or near \"{}\"", near), token.start)
    }

    fn enter(&mut self) -> Result<(), SqlError> {
        self.depth += 1;
        if self.depth > MAX_NESTING { Err(too_deep(self.start())) } else { Ok(()) }
    }

    fn leave(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }

    fn node(&self, kind: ExprKind, position: usize) -> Result<Expr, SqlError> {
        let height = kind.child_height() + 1;
        if height > MAX_HEIGHT {
            return Err(too_deep(position));
        }
        Ok(Expr { kind, position, height })
    }

    // ---- Names ----

    /// A column, table or alias name: an identifier or a keyword that isn't reserved.
    fn col_id(&mut self) -> Result<Ident, SqlError> {
        let token = self.peek().clone();
        match token.kind {
            TokenKind::Word { text, quoted } if quoted || !(is_reserved(&text) || is_type_func_keyword(&text)) => {
                self.bump();
                Ok(Ident { name: text, position: token.start })
            }
            _ => Err(self.unexpected()),
        }
    }

    /// Any word, as after `AS` or a dot.
    fn label(&mut self) -> Result<String, SqlError> {
        match self.peek().kind.clone() {
            TokenKind::Word { text, .. } => {
                self.bump();
                Ok(text)
            }
            _ => Err(self.unexpected()),
        }
    }

    fn qualified_name(&mut self) -> Result<QualifiedName, SqlError> {
        let first = self.col_id()?;
        if !self.eat(&TokenKind::Dot) {
            return Ok(QualifiedName { schema: None, name: first.name, position: first.position });
        }
        let second = self.label()?;
        if self.eat(&TokenKind::Dot) {
            // Only the current database may be named.
            let third = self.label()?;
            if self.catalog == Some(first.name.as_str()) {
                return Ok(QualifiedName { schema: Some(second), name: third, position: first.position });
            }
            return Err(SqlError::at(
                codes::FEATURE_NOT_SUPPORTED,
                format!("cross-database references are not implemented: \"{}.{}.{}\"", first.name, second, third),
                first.position,
            ));
        }
        Ok(QualifiedName { schema: Some(first.name), name: second, position: first.position })
    }

    fn type_modifiers(&mut self) -> Result<Vec<i64>, SqlError> {
        let mut modifiers = Vec::new();
        if !self.eat(&TokenKind::LParen) {
            return Ok(modifiers);
        }
        loop {
            let negative = self.is_op("-");
            if negative {
                self.bump();
            }
            let value = match &self.peek().kind {
                TokenKind::Number(n) => n.parse::<i64>().ok(),
                _ => None,
            };
            match value {
                Some(v) => {
                    self.bump();
                    modifiers.push(if negative { -v } else { v });
                }
                None => return Err(self.unexpected()),
            }
            if self.eat(&TokenKind::Comma) {
                continue;
            }
            self.expect(&TokenKind::RParen)?;
            return Ok(modifiers);
        }
    }

    fn type_name(&mut self) -> Result<TypeName, SqlError> {
        let position = self.start();
        let (text, quoted) = match self.peek().kind.clone() {
            TokenKind::Word { text, quoted } => (text, quoted),
            _ => return Err(self.unexpected()),
        };
        self.bump();
        if !quoted && text == "pg_catalog" && self.eat(&TokenKind::Dot) {
            self.enter()?;
            let ty = self.type_name()?;
            self.leave();
            let name = ty.name;
            return Ok(TypeName { dimensions: ty.dimensions, name, modifiers: ty.modifiers, position });
        }
        let (name, modifiers) = if self.eat(&TokenKind::Dot) {
            (format!("{}.{}",text,self.label()?),self.type_modifiers()?)
        } else if quoted {
            (text, self.type_modifiers()?)
        } else {
            match text.as_str() {
                "double" => {
                    self.expect_kw("precision")?;
                    (String::from("double precision"), Vec::new())
                }
                "character" | "char" => {
                    let name = if self.eat_kw("varying") { "character varying" } else { "character" };
                    (String::from(name), self.type_modifiers()?)
                }
                "national" => return Err(unsupported("type national character", position)),
                "bit" => {
                    let name = if self.eat_kw("varying") { "bit varying" } else { "bit" };
                    (String::from(name), self.type_modifiers()?)
                }
                "timestamp" | "time" => {
                    let modifiers = self.type_modifiers()?;
                    let mut name = text.clone();
                    if self.eat_kw("with") {
                        self.expect_kw("time")?;
                        self.expect_kw("zone")?;
                        name.push_str("tz");
                    } else if self.eat_kw("without") {
                        self.expect_kw("time")?;
                        self.expect_kw("zone")?;
                    }
                    (name, modifiers)
                }
                "float" => {
                    let modifiers = self.type_modifiers()?;
                    let name = match modifiers.first() {
                        None => "double precision",
                        Some(p) if *p < 1 => {
                            return Err(SqlError::at(
                                codes::INVALID_PARAMETER_VALUE,
                                String::from("precision for type float must be at least 1 bit"),
                                position,
                            ))
                        }
                        Some(p) if *p <= 24 => "real",
                        Some(p) if *p <= 53 => "double precision",
                        Some(_) => {
                            return Err(SqlError::at(
                                codes::INVALID_PARAMETER_VALUE,
                                String::from("precision for type float must be less than 54 bits"),
                                position,
                            ))
                        }
                    };
                    (String::from(name), Vec::new())
                }
                "dec" => (String::from("decimal"), self.type_modifiers()?),
                _ => (text, self.type_modifiers()?),
            }
        };
        let array = self.eat_kw("array");
        let mut dimensions = 0u16;
        while self.eat(&TokenKind::LBracket) {
            if matches!(self.peek().kind,TokenKind::Number(_)) { self.bump(); }
            self.expect(&TokenKind::RBracket)?;
            dimensions = dimensions.checked_add(1).ok_or_else(|| self.unexpected())?;
        }
        if array && dimensions == 0 { dimensions = 1; }
        let name = if dimensions != 0 { format!("{}[]",name) } else { name };
        Ok(TypeName { dimensions, name, modifiers, position })
    }

    // ---- Expressions ----

    fn expr(&mut self) -> Result<Expr, SqlError> {
        self.enter()?;
        let result = self.or_expr();
        self.leave();
        result
    }

    fn binary(&self, op: BinaryOp, left: Expr, right: Expr, position: usize) -> Result<Expr, SqlError> {
        self.node(ExprKind::Binary { op, left: Box::new(left), right: Box::new(right) }, position)
    }

    fn or_expr(&mut self) -> Result<Expr, SqlError> {
        let mut left = self.and_expr()?;
        while self.is_kw("or") {
            let position = self.bump().start;
            let right = self.and_expr()?;
            left = self.binary(BinaryOp::Or, left, right, position)?;
        }
        Ok(left)
    }

    fn and_expr(&mut self) -> Result<Expr, SqlError> {
        let mut left = self.not_expr()?;
        while self.is_kw("and") {
            let position = self.bump().start;
            let right = self.not_expr()?;
            left = self.binary(BinaryOp::And, left, right, position)?;
        }
        Ok(left)
    }

    fn not_expr(&mut self) -> Result<Expr, SqlError> {
        if self.is_kw("not") {
            let position = self.bump().start;
            self.enter()?;
            let operand = self.not_expr();
            self.leave();
            return self.node(ExprKind::Unary { op: UnaryOp::Not, operand: Box::new(operand?) }, position);
        }
        self.is_expr()
    }

    fn is_expr(&mut self) -> Result<Expr, SqlError> {
        let mut left = self.comparison()?;
        loop {
            let position = self.start();
            if self.eat_kw("is") {
                let negated = self.eat_kw("not");
                let operand = Box::new(left);
                let kind = if self.eat_kw("null") {
                    ExprKind::IsNull { operand, negated }
                } else if self.eat_kw("true") {
                    ExprKind::IsBool { operand, value: Some(true), negated }
                } else if self.eat_kw("false") {
                    ExprKind::IsBool { operand, value: Some(false), negated }
                } else if self.eat_kw("unknown") {
                    ExprKind::IsBool { operand, value: None, negated }
                } else if self.eat_kw("distinct") {
                    self.expect_kw("from")?;
                    let right = self.comparison()?;
                    ExprKind::IsDistinctFrom { left: operand, right: Box::new(right), negated }
                } else {
                    return Err(self.unexpected());
                };
                left = self.node(kind, position)?;
            } else if self.eat_kw("isnull") {
                left = self.node(ExprKind::IsNull { operand: Box::new(left), negated: false }, position)?;
            } else if self.eat_kw("notnull") {
                left = self.node(ExprKind::IsNull { operand: Box::new(left), negated: true }, position)?;
            } else {
                return Ok(left);
            }
        }
    }

    fn comparison_op(&self) -> Option<BinaryOp> {
        match self.op()? {
            "=" => Some(BinaryOp::Eq),
            "<>" => Some(BinaryOp::NotEq),
            "<" => Some(BinaryOp::Lt),
            "<=" => Some(BinaryOp::LtEq),
            ">" => Some(BinaryOp::Gt),
            ">=" => Some(BinaryOp::GtEq),
            _ => None,
        }
    }

    /// Comparisons don't associate: `a < b < c` is a syntax error, as in PostgreSQL.
    fn comparison(&mut self) -> Result<Expr, SqlError> {
        let left = self.like_expr()?;
        let op = match self.comparison_op() {
            Some(op) => op,
            None => return Ok(left),
        };
        let position = self.bump().start;
        if matches!(self.keyword(), Some("any" | "some" | "all")) {
            return self.quantified(left, op, position);
        }
        let right = self.like_expr()?;
        if self.comparison_op().is_some() {
            return Err(self.unexpected());
        }
        self.binary(op, left, right, position)
    }

    /// `left op ANY|SOME|ALL (array or subquery)`, at the quantifier keyword.
    fn quantified(&mut self, left: Expr, op: BinaryOp, position: usize) -> Result<Expr, SqlError> {
        let all = self.is_kw("all");
        self.bump();
        self.expect(&TokenKind::LParen)?;
        if !self.query_start() {
            let rhs = self.expr()?;
            self.expect(&TokenKind::RParen)?;
            let name = format!("{}{}",if all { "#all" } else { "#any" },op.symbol());
            return self.node(ExprKind::Function { name,args:vec![left,rhs],star:false,distinct:false },position);
        }
        let query = self.subquery()?;
        self.node(ExprKind::Quantified { operand: Box::new(left), op, all, query }, position)
    }

    fn like_expr(&mut self) -> Result<Expr, SqlError> {
        let left = self.other_expr()?;
        let negated = self.is_kw("not")
            && matches!(self.keyword_n(1), Some("like") | Some("ilike") | Some("between") | Some("in") | Some("similar"));
        if negated {
            self.bump();
        }
        let position = self.start();
        let operand = Box::new(left);
        let kind = match self.keyword() {
            Some("like") | Some("ilike") => {
                let case_insensitive = self.is_kw("ilike");
                self.bump();
                let pattern = Box::new(self.other_expr()?);
                let escape = if self.eat_kw("escape") { Some(Box::new(self.other_expr()?)) } else { None };
                ExprKind::Like { operand, pattern, escape, negated, case_insensitive }
            }
            Some("between") => {
                self.bump();
                let symmetric = if self.eat_kw("symmetric") {
                    true
                } else {
                    self.eat_kw("asymmetric");
                    false
                };
                let low = Box::new(self.other_expr()?);
                self.expect_kw("and")?;
                let high = Box::new(self.other_expr()?);
                ExprKind::Between { operand, low, high, negated, symmetric }
            }
            Some("in") => {
                self.bump();
                self.expect(&TokenKind::LParen)?;
                if self.query_start() {
                    let query = self.subquery()?;
                    let op = if negated { BinaryOp::NotEq } else { BinaryOp::Eq };
                    return self.node(ExprKind::Quantified { operand, op, all: negated, query }, position);
                }
                let mut list = Vec::new();
                loop {
                    list.push(self.expr()?);
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(&TokenKind::RParen)?;
                ExprKind::InList { operand, list, negated }
            }
            Some("similar") => {
                self.bump();
                self.expect_kw("to")?;
                let mut args = vec![*operand, self.other_expr()?];
                if self.eat_kw("escape") { args.push(self.other_expr()?); }
                let name = String::from(if negated { "!similar" } else { "similar" });
                ExprKind::Function { name, args, star: false, distinct: false }
            }
            _ => return Ok(*operand),
        };
        self.node(kind, position)
    }

    fn other_expr(&mut self) -> Result<Expr, SqlError> {
        let mut left = self.additive()?;
        loop {
            if self.is_kw("operator") && self.peek_n(1).kind == TokenKind::LParen {
                let position = self.bump().start;
                self.bump();
                if self.eat_kw("pg_catalog") { self.expect(&TokenKind::Dot)?; }
                let op = self.op().ok_or_else(|| self.unexpected())?.to_string();
                self.bump();
                self.expect(&TokenKind::RParen)?;
                // OPERATOR() keeps the precedence of other operators but means the built-in one.
                let op = match op.as_str() {
                    "=" => BinaryOp::Eq, "<>" | "!=" => BinaryOp::NotEq, "<" => BinaryOp::Lt,
                    "<=" => BinaryOp::LtEq, ">" => BinaryOp::Gt, ">=" => BinaryOp::GtEq,
                    "+" => BinaryOp::Add, "-" => BinaryOp::Sub, "*" => BinaryOp::Mul,
                    "/" => BinaryOp::Div, "%" => BinaryOp::Mod, "^" => BinaryOp::Pow,
                    "||" => BinaryOp::Concat, _ => BinaryOp::Other(op),
                };
                // pg_dump and psql write `x OPERATOR(pg_catalog.=) ANY (array[...])`.
                if matches!(self.keyword(), Some("any" | "some" | "all"))
                    && matches!(op, BinaryOp::Eq | BinaryOp::NotEq | BinaryOp::Lt | BinaryOp::LtEq | BinaryOp::Gt | BinaryOp::GtEq) {
                    left = self.quantified(left, op, position)?;
                    continue;
                }
                let right = self.additive()?;
                left = self.binary(op, left, right, position)?;
                continue;
            }
            let op = match self.op() {
                Some(s) if !matches!(s, "+" | "-" | "*" | "/" | "%" | "^" | "=" | "<>" | "<" | ">" | "<=" | ">=") => {
                    String::from(s)
                }
                _ => return Ok(left),
            };
            let position = self.bump().start;
            let right = self.additive()?;
            let op = if op == "||" { BinaryOp::Concat } else { BinaryOp::Other(op) };
            left = self.binary(op, left, right, position)?;
        }
    }

    fn additive(&mut self) -> Result<Expr, SqlError> {
        let mut left = self.multiplicative()?;
        loop {
            let op = match self.op() {
                Some("+") => BinaryOp::Add,
                Some("-") => BinaryOp::Sub,
                _ => return Ok(left),
            };
            let position = self.bump().start;
            let right = self.multiplicative()?;
            left = self.binary(op, left, right, position)?;
        }
    }

    fn multiplicative(&mut self) -> Result<Expr, SqlError> {
        let mut left = self.power()?;
        loop {
            let op = match self.op() {
                Some("*") => BinaryOp::Mul,
                Some("/") => BinaryOp::Div,
                Some("%") => BinaryOp::Mod,
                _ => return Ok(left),
            };
            let position = self.bump().start;
            let right = self.power()?;
            left = self.binary(op, left, right, position)?;
        }
    }

    fn power(&mut self) -> Result<Expr, SqlError> {
        let mut left = self.unary()?;
        while self.is_op("^") {
            let position = self.bump().start;
            let right = self.unary()?;
            left = self.binary(BinaryOp::Pow, left, right, position)?;
        }
        Ok(left)
    }

    fn unary(&mut self) -> Result<Expr, SqlError> {
        let op = match self.op() {
            Some("-") => UnaryOp::Minus,
            Some("+") => UnaryOp::Plus,
            Some(s) if s.starts_with(|c: char| matches!(c, '~' | '@' | '!' | '#' | '&' | '|' | '`' | '?')) => {
                UnaryOp::Other(String::from(s))
            }
            _ => return self.postfix(),
        };
        let position = self.bump().start;
        self.enter()?;
        let operand = self.unary();
        self.leave();
        let operand = operand?;
        // PostgreSQL folds a minus into a numeric literal, so `-2147483648` is an integer.
        if op == UnaryOp::Minus {
            if let ExprKind::Number(n) = &operand.kind {
                let folded = match n.strip_prefix('-') {
                    Some(rest) => String::from(rest),
                    None => format!("-{}", n),
                };
                return self.node(ExprKind::Number(folded), position);
            }
        }
        self.node(ExprKind::Unary { op, operand: Box::new(operand) }, position)
    }

    fn array_items(&mut self, position: usize) -> Result<Expr,SqlError> {
        self.expect(&TokenKind::LBracket)?;
        self.enter()?;
        let mut args = Vec::new();
        if !self.eat(&TokenKind::RBracket) {
            loop {
                let at = self.start();
                args.push(if self.is(&TokenKind::LBracket) { self.array_items(at)? } else { self.expr()? });
                if !self.eat(&TokenKind::Comma) { break; }
            }
            self.expect(&TokenKind::RBracket)?;
        }
        self.leave();
        self.node(ExprKind::Function { name:"array".to_string(),args,star:false,distinct:false },position)
    }

    /// Keep omitted bounds distinct from expressions evaluating to NULL.
    /// i is an index, b both bounds, l/r one bound and a the whole axis.
    fn subscripts(&mut self, base: Expr, prefix: &str) -> Result<(String,Vec<Expr>),SqlError> {
        let mut name = prefix.to_string();
        let mut args = vec![base];
        while self.eat(&TokenKind::LBracket) {
            let left = !self.is(&TokenKind::Colon);
            if left { args.push(self.expr()?); }
            if self.eat(&TokenKind::Colon) {
                let right = !self.is(&TokenKind::RBracket);
                if right { args.push(self.expr()?); }
                name.push(match (left,right) {
                    (true,true) => 'b', (true,false) => 'l', (false,true) => 'r', _ => 'a',
                });
            } else { name.push('i'); }
            self.expect(&TokenKind::RBracket)?;
        }
        Ok((name,args))
    }

    fn postfix(&mut self) -> Result<Expr, SqlError> {
        let mut expr = self.primary()?;
        loop {
            if self.is(&TokenKind::DoubleColon) {
                let position = self.bump().start;
                let type_name = self.type_name()?;
                expr = self.node(ExprKind::Cast { operand: Box::new(expr), type_name }, position)?;
            } else if self.is(&TokenKind::LBracket) {
                let at = self.start();
                let (name,args) = self.subscripts(expr,"#get")?;
                expr = self.node(ExprKind::Function { name,args,star:false,distinct:false },at)?;
            } else if self.eat(&TokenKind::Dot) {
                let at = self.start();
                let field = if self.is_op("*") { self.bump(); "*".to_string() } else { self.label()? };
                expr = self.node(ExprKind::Function { name:format!("#field{}",field),args:vec![expr],star:false,distinct:false },at)?;
            } else if self.is_kw("collate") {
                let at = self.bump().start;
                if self.eat_kw("pg_catalog") { self.expect(&TokenKind::Dot)?; }
                if !matches!(self.label()?.as_str(),"default"|"C"|"POSIX") { return Err(unsupported("COLLATE", at)); }
            } else if self.is_kw("at") && self.is_kw_n(1, "time") {
                let position = self.bump().start;
                self.bump();
                self.expect_kw("zone")?;
                let zone = self.primary()?;
                expr = self.node(ExprKind::Function { name: "timezone".to_string(),
                    args: vec![zone, expr], star: false, distinct: false }, position)?;
            } else {
                return Ok(expr);
            }
        }
    }

    /// Normalize SQL's keyword forms into ordinary calls. POSITION takes
    /// the haystack first internally, just like strpos.
    fn special_call(&mut self, name: &str, position: usize) -> Result<Expr, SqlError> {
        let mut args = Vec::new();
        let mut function = name;
        if name == "extract" {
            let at = self.start();
            let field = self.copy_value()?;
            args.push(self.node(ExprKind::String(field), at)?);
            self.expect_kw("from")?;
            args.push(self.expr()?);
        } else if name == "overlay" {
            args.push(self.expr()?);
            self.expect_kw("placing")?;
            args.push(self.expr()?);
            self.expect_kw("from")?;
            args.push(self.expr()?);
            if self.eat_kw("for") { args.push(self.expr()?); }
        } else if name == "position" {
            let needle = self.other_expr()?;
            self.expect_kw("in")?;
            args.push(self.expr()?);
            args.push(needle);
        } else if name == "trim" {
            function = if self.eat_kw("leading") { "ltrim" }
                else if self.eat_kw("trailing") { "rtrim" }
                else { self.eat_kw("both"); "btrim" };
            if self.eat_kw("from") {
                args.push(self.expr()?);
            } else {
                let first = self.expr()?;
                if self.eat_kw("from") { args.push(self.expr()?); }
                args.push(first);
            }
            while self.eat(&TokenKind::Comma) { args.push(self.expr()?); }
        } else {
            args.push(if name == "substring" { self.other_expr()? } else { self.expr()? });
            if self.eat_kw("similar") {
                args.push(self.expr()?);
                self.expect_kw("escape")?;
                args.push(self.expr()?);
            } else if self.eat_kw("from") {
                args.push(self.expr()?);
                if self.eat_kw("for") { args.push(self.expr()?); }
            } else if self.eat_kw("for") {
                let len = self.expr()?;
                if self.eat_kw("from") { args.push(self.expr()?); }
                else { args.push(self.node(ExprKind::Number(String::from("1")), position)?); }
                args.push(len);
            } else {
                while self.eat(&TokenKind::Comma) { args.push(self.expr()?); }
            }
        }
        self.expect(&TokenKind::RParen)?;
        if self.is_kw("over") { return Err(unsupported("window functions", self.start())); }
        self.node(ExprKind::Function { name: String::from(function), args, star: false, distinct: false }, position)
    }

    fn function_call(&mut self, name: String, position: usize) -> Result<Expr, SqlError> {
        self.expect(&TokenKind::LParen)?;
        if name == "make_interval" && matches!(self.peek_n(1).kind,TokenKind::Op(ref s) if s == "=>") {
            let mut args = vec![self.node(ExprKind::Number("0".to_string()), position)?; 7];
            let mut seen = Vec::new();
            loop {
                let key = self.label()?;
                let fields = ["years","months","weeks","days","hours","mins","secs"];
                let i = fields.iter().position(|v| *v == key).ok_or_else(|| self.unexpected())?;
                if seen.contains(&i) || !self.is_op("=>") { return Err(self.unexpected()); }
                seen.push(i);
                self.bump();
                let arg = self.expr()?;
                *args.get_mut(i).ok_or_else(|| self.unexpected())? = arg;
                if !self.eat(&TokenKind::Comma) { break; }
            }
            self.expect(&TokenKind::RParen)?;
            return self.node(ExprKind::Function { name, args, star: false, distinct: false },position);
        }
        if matches!(name.as_str(), "extract" | "substring" | "trim" | "position" | "overlay") {
            return self.special_call(&name, position);
        }
        let mut args = Vec::new();
        let mut options = Options::default();
        let mut star = false;
        let mut distinct = false;
        if self.is_op("*") {
            self.bump();
            star = true;
            self.expect(&TokenKind::RParen)?;
        } else if !self.eat(&TokenKind::RParen) {
            distinct = self.eat_kw("distinct");
            if !distinct {
                self.eat_kw("all");
            }
            loop {
                // Keep explicit VARIADIC distinct from the ordinary last
                // argument, even for NULL and unknown string literals.
                if self.eat_kw("variadic") {
                    let at = self.start();
                    let arg = self.expr()?;
                    args.push(self.node(ExprKind::Function { name: "\0variadic".to_string(),
                        args: vec![arg], star: false, distinct: false }, at)?);
                    self.expect(&TokenKind::RParen)?;
                    break;
                }
                args.push(self.expr()?);
                if self.eat(&TokenKind::Comma) {
                    continue;
                }
                options.order = self.order_list()?;
                self.expect(&TokenKind::RParen)?;
                break;
            }
        }
        let call = self.node(ExprKind::Function { name, args, star, distinct }, position)?;
        if self.eat_kw("within") {
            self.expect_kw("group")?;
            self.expect(&TokenKind::LParen)?;
            if !self.is_kw("order") || !options.order.is_empty() || distinct { return Err(self.unexpected()); }
            options.within = true;
            options.order = self.order_list()?;
            self.expect(&TokenKind::RParen)?;
        }
        if self.eat_kw("filter") {
            self.expect(&TokenKind::LParen)?;
            self.expect_kw("where")?;
            options.filter = Some(self.expr()?);
            self.expect(&TokenKind::RParen)?;
        }
        if self.eat_kw("over") {
            options.over = Some(if self.is(&TokenKind::LParen) { self.window()? }
                else { Window { base: Some(self.col_id()?), direct: true, ..Window::default() } });
        }
        if options.order.is_empty() && options.filter.is_none() && options.over.is_none() { return Ok(call); }
        self.node(ExprKind::Modified(Box::new(call), Box::new(options)), position)
    }

    fn edge(&mut self) -> Result<Edge, SqlError> {
        if self.eat_kw("current") { self.expect_kw("row")?; return Ok(Edge::Current); }
        let offset = if self.eat_kw("unbounded") { None } else { Some(self.expr()?) };
        if self.eat_kw("preceding") { return Ok(Edge::Before(offset)); }
        self.expect_kw("following")?;
        Ok(Edge::After(offset))
    }

    fn window(&mut self) -> Result<Window, SqlError> {
        // PostgreSQL locates invalid window definitions at the opening
        // parenthesis, but invalid bounds at the offending edge.
        let position = self.start();
        self.expect(&TokenKind::LParen)?;
        let mut w = Window::default();
        if !self.is(&TokenKind::RParen) && !matches!(self.keyword(), Some("partition"|"order"|"rows"|"range"|"groups")) {
            w.base = Some(self.col_id()?);
        }
        if self.eat_kw("partition") {
            self.expect_kw("by")?;
            loop {
                w.partition.push(self.expr()?);
                if !self.eat(&TokenKind::Comma) { break; }
            }
        }
        w.order = self.order_list()?;
        if matches!(self.keyword(), Some("rows"|"range"|"groups")) {
            let unit = self.label()?;
            let between = self.eat_kw("between");
            let at = self.start();
            let start = self.edge()?;
            if matches!(start, Edge::After(None)) {
                return Err(SqlError::at("42P20","frame start cannot be UNBOUNDED FOLLOWING".to_string(),at));
            }
            if between { self.expect_kw("and")?; }
            let at = if between { self.start() } else { at };
            let end = if between { self.edge()? } else { Edge::Current };
            let invalid = match (&start,&end) {
                (_, Edge::Before(None)) => Some("frame end cannot be UNBOUNDED PRECEDING"),
                (Edge::Current, Edge::Before(_)) => Some("frame starting from current row cannot have preceding rows"),
                (Edge::After(_), Edge::Before(_) | Edge::Current) => Some("frame starting from following row cannot have preceding rows"),
                _ => None,
            };
            if let Some(msg) = invalid { return Err(SqlError::at("42P20", msg.to_string(), at)); }
            let exclude = if !self.eat_kw("exclude") { "" }
                else if self.eat_kw("current") { self.expect_kw("row")?; "current" }
                else if self.eat_kw("group") { "group" }
                else if self.eat_kw("ties") { "ties" }
                else { self.expect_kw("no")?; self.expect_kw("others")?; "" };
            w.frame = Some(Frame { position, unit, start, end, exclude: exclude.to_string() });
        }
        self.expect(&TokenKind::RParen)?;
        Ok(w)
    }

    fn case_expr(&mut self) -> Result<Expr, SqlError> {
        let position = self.bump().start;
        let operand = if self.is_kw("when") { None } else { Some(Box::new(self.expr()?)) };
        let mut whens = Vec::new();
        while self.eat_kw("when") {
            let condition = self.expr()?;
            self.expect_kw("then")?;
            let result = self.expr()?;
            whens.push(WhenClause { condition, result });
        }
        if whens.is_empty() {
            return Err(self.unexpected());
        }
        let else_result = if self.eat_kw("else") { Some(Box::new(self.expr()?)) } else { None };
        self.expect_kw("end")?;
        self.node(ExprKind::Case { operand, whens, else_result }, position)
    }

    /// A typed literal such as `integer '5'` or `double precision '1.5'`, if one starts here.
    fn typed_literal(&mut self) -> Result<Option<Expr>, SqlError> {
        let save = self.pos;
        let position = self.start();
        let type_name = match self.type_name() {
            Ok(t) => t,
            Err(_) => {
                self.pos = save;
                return Ok(None);
            }
        };
        let string = match self.peek().kind.clone() {
            TokenKind::String(s) => s,
            _ => {
                self.pos = save;
                return Ok(None);
            }
        };
        let string_position = self.bump().start;
        let operand = self.node(ExprKind::String(string), string_position)?;
        self.node(ExprKind::Cast { operand: Box::new(operand), type_name }, position).map(Some)
    }

    fn primary(&mut self) -> Result<Expr, SqlError> {
        let token = self.peek().clone();
        let position = token.start;
        let (text, quoted) = match token.kind {
            TokenKind::Number(n) => {
                self.bump();
                return self.node(ExprKind::Number(n), position);
            }
            TokenKind::String(s) => {
                self.bump();
                return self.node(ExprKind::String(s), position);
            }
            TokenKind::Param(n) => {
                self.bump();
                let index = n.parse::<usize>().map_err(|_| SqlError::at("22023", String::from("parameter number too large"), position))?;
                return self.node(ExprKind::Param(index), position);
            }
            TokenKind::LParen => {
                self.bump();
                if self.query_start() {
                    let q = self.subquery()?;
                    return self.node(ExprKind::Scalar(q), position);
                }
                let inner = self.expr()?;
                if self.is(&TokenKind::Comma) {
                    let mut args = vec![inner];
                    while self.eat(&TokenKind::Comma) { args.push(self.expr()?); }
                    self.expect(&TokenKind::RParen)?;
                    return self.node(ExprKind::Function { name:"row".to_string(),args,star:false,distinct:false },position);
                }
                self.expect(&TokenKind::RParen)?;
                return Ok(inner);
            }
            TokenKind::Word { text, quoted } => (text, quoted),
            _ => return Err(self.unexpected()),
        };

        if !quoted {
            match text.as_str() {
                "null" => {
                    self.bump();
                    return self.node(ExprKind::Null, position);
                }
                "true" | "false" => {
                    self.bump();
                    return self.node(ExprKind::Bool(text == "true"), position);
                }
                "case" => return self.case_expr(),
                "cast" => {
                    self.bump();
                    self.expect(&TokenKind::LParen)?;
                    let operand = self.expr()?;
                    self.expect_kw("as")?;
                    let type_name = self.type_name()?;
                    self.expect(&TokenKind::RParen)?;
                    return self.node(ExprKind::Cast { operand: Box::new(operand), type_name }, position);
                }
                "exists" => {
                    self.bump();
                    self.expect(&TokenKind::LParen)?;
                    let q = self.subquery()?;
                    return self.node(ExprKind::Exists(q), position);
                }
                "array" => {
                    self.bump();
                    if self.eat(&TokenKind::LParen) {
                        let query = self.subquery()?;
                        return self.node(ExprKind::ArrayQuery(query),position);
                    }
                    return self.array_items(position);
                }
                "current_date" | "current_time" | "current_timestamp" | "localtime" | "localtimestamp" => {
                    self.bump();
                    self.type_modifiers()?;
                    return self.node(ExprKind::Function { name: text, args: Vec::new(),
                        star: false, distinct: false }, position);
                }
                "current_user" | "session_user" | "user" | "current_role" | "current_catalog" => {
                    self.bump();
                    return self.node(ExprKind::Function { name: text, args: Vec::new(), star: false, distinct: false }, position);
                }
                "current_schema" if self.peek_n(1).kind != TokenKind::LParen => {
                    self.bump();
                    return self.node(ExprKind::Function { name: text, args: Vec::new(), star: false, distinct: false }, position);
                }
                "coalesce" | "nullif" | "greatest" | "least" if self.peek_n(1).kind == TokenKind::LParen => {
                    self.bump();
                    return self.function_call(text, position);
                }
                "double" | "character" | "char" | "timestamp" | "time" | "national" | "bit" | "interval" => {
                    if let Some(e) = self.typed_literal()? {
                        return Ok(e);
                    }
                }
                _ => {}
            }
            if is_reserved(&text) {
                return Err(self.unexpected());
            }
            if matches!(self.peek_n(1).kind, TokenKind::String(_)) || (self.peek_n(1).kind == TokenKind::LBracket && self.peek_n(2).kind == TokenKind::RBracket) {
                if let Some(e) = self.typed_literal()? {
                    return Ok(e);
                }
            }
        }

        // A function call, possibly qualified with `pg_catalog.`.
        if self.peek_n(1).kind == TokenKind::LParen {
            self.bump();
            return self.function_call(text, position);
        }
        if self.peek_n(1).kind == TokenKind::Dot && self.peek_n(3).kind == TokenKind::LParen {
            self.bump();
            self.bump();
            let name = self.label()?;
            return self.function_call(if text == "pg_catalog" { name } else { format!("{}\0{}",text,name) }, position);
        }

        // A column reference.
        if !quoted && is_type_func_keyword(&text) {
            return Err(self.unexpected());
        }
        self.bump();
        if !self.eat(&TokenKind::Dot) {
            return self.node(ExprKind::Column { table: None, name: text }, position);
        }
        // `schema.table.column` and longer: the qualifier keeps every part,
        // joined by NUL, and the binder applies PostgreSQL's rules to it.
        let mut parts = vec![text];
        let mut name = self.label()?;
        while self.eat(&TokenKind::Dot) {
            parts.push(name);
            name = self.label()?;
        }
        self.node(ExprKind::Column { table: Some(parts.join("\0")), name }, position)
    }

    /// Only SQL-standard bodies can contain unquoted statement separators.
    fn utility(&mut self) -> Result<Statement, SqlError> {
        let start = self.start();
        let mut depth = 0usize;
        while !self.at_eof() && (depth > 0 || !self.is(&TokenKind::Semicolon)) {
            if self.is_kw("begin") && self.is_kw_n(1, "atomic") || depth > 0 && self.is_kw("case") {
                depth = depth.saturating_add(1);
            } else if depth > 0 && self.is_kw("end") { depth -= 1; }
            self.bump();
        }
        if depth != 0 { return Err(self.unexpected()); }
        Ok(Statement::Routine(self.src.get(start..self.start()).unwrap_or("").trim().to_string()))
    }

    // ---- Statements ----

    fn setting_value(&mut self, name: &str) -> Result<String,SqlError> {
        let quoted = matches!(self.peek().kind, TokenKind::Word { quoted: true, .. });
        let value = self.copy_value()?;
        if name == "search_path" && (quoted || value == "$user") {
            return Ok(format!("\"{}\"", value.replace('"', "\"\"")));
        }
        Ok(value)
    }

    fn statement(&mut self) -> Result<Statement, SqlError> {
        let position = self.start();
        let word = match self.keyword() {
            Some(w) => String::from(w),
            None => {
                if self.is(&TokenKind::LParen) {
                    return self.select().map(Statement::Select);
                }
                return Err(self.unexpected());
            }
        };
        match word.as_str() {
            "reindex" => {
                self.bump();
                self.expect_kw("index")?;
                Ok(Statement::Alter(self.qualified_name()?,Alter::Reindex))
            }
            "set" if self.is_kw_n(1,"constraints") => {
                self.bump(); self.bump();
                let mut ids = Vec::new();
                if !self.eat_kw("all") {
                    loop {
                        ids.push(self.col_id()?);
                        if !self.eat(&TokenKind::Comma) { break; }
                    }
                }
                let deferred = self.eat_kw("deferred");
                if !deferred { self.expect_kw("immediate")?; }
                Ok(Statement::SetConstraints(ids,deferred))
            }
            "grant" | "revoke" | "reassign" => self.utility(),
            "set" | "reset" | "show" if self.is_kw_n(1,"role") ||
                self.is_kw_n(1,"session") && matches!(self.keyword_n(2),Some("authorization"|"role")) => self.utility(),
            "create" | "alter" | "drop" if matches!(self.keyword_n(1),Some("role"|"user"|"group"|"policy"|"owned"|"default"|"database")) => self.utility(),
            "alter" if self.is_kw_n(1,"table") && (2..9).any(|n| self.is_kw_n(n,"row") && self.is_kw_n(n+1,"level")) => self.utility(),
            "set" | "show" | "reset" => {
                self.bump();
                if word == "set" && self.is_kw("transaction") && self.is_kw_n(1,"isolation") {
                    self.bump();
                    self.bump();
                    self.expect_kw("level")?;
                    self.expect_kw("repeatable")?;
                    self.expect_kw("read")?;
                    self.expect(&TokenKind::Comma)?;
                    self.expect_kw("read")?;
                    self.expect_kw("only")?;
                    return Ok(Statement::Setting { command: word, name: "transaction_read_only".to_string(), value: Some("on".to_string()) });
                }
                if word == "set" { self.eat_kw("session"); }
                let zone = self.is_kw("time") && self.is_kw_n(1, "zone");
                let name = if word == "show" && self.eat_kw("transaction") {
                    self.expect_kw("isolation")?;
                    self.expect_kw("level")?;
                    "transaction_isolation".to_string()
                } else if zone { self.bump(); self.bump(); String::from("timezone") }
                    else {
                        let mut n = self.label()?.to_ascii_lowercase();
                        // Extension settings such as pg_stat_statements.max.
                        while self.eat(&TokenKind::Dot) { n.push('.'); n.push_str(&self.label()?.to_ascii_lowercase()); }
                        n
                    };
                let value = if word != "set" { None } else {
                    if self.is_op("=") { self.bump(); }
                    else if !zone { self.expect_kw("to")?; }
                    if self.eat_kw("default") { None } else {
                        let sign = if self.is_op("-") { self.bump(); "-" }
                            else if self.is_op("+") { self.bump(); "+" } else { "" };
                        let mut v = format!("{}{}", sign, self.setting_value(&name)?);
                        while self.eat(&TokenKind::Comma) {
                            v.push_str(", ");
                            v.push_str(&self.setting_value(&name)?);
                        }
                        Some(v)
                    }
                };
                Ok(Statement::Setting { command: word, name, value })
            }
            "call" => { self.bump(); self.expr().map(Statement::Call) }
            "refresh" => {
                self.bump();
                self.expect_kw("materialized")?;
                self.expect_kw("view")?;
                let concurrent = self.eat_kw("concurrently");
                let name = self.qualified_name()?;
                Ok(Statement::Refresh(name,concurrent,self.with_data()?))
            }
            "create" | "alter" if matches!(self.keyword_n(1),Some("domain"|"type")) => self.type_ddl(),
            "do" => self.utility(),
            "create" | "drop" if matches!(self.keyword_n(if self.is_kw_n(1, "or") { 3 } else { 1 }),
                Some("function" | "procedure" | "trigger")) => self.utility(),
            "alter" if matches!(self.keyword_n(1),Some("function"|"procedure")) => self.utility(),
            "alter" if self.is_kw_n(1, "table") && (2..7).any(|n| matches!(self.keyword_n(n), Some("enable" | "disable"))) => self.utility(),
            "copy" => self.copy_statement(),
            "prepare" => {
                self.bump();
                let name = self.col_id()?.name;
                let mut types = Vec::new();
                if self.eat(&TokenKind::LParen) {
                    types.push(self.type_name()?);
                    while self.eat(&TokenKind::Comma) { types.push(self.type_name()?); }
                    self.expect(&TokenKind::RParen)?;
                }
                self.expect_kw("as")?;
                if !matches!(self.keyword(), Some("select" | "with" | "insert" | "delete" | "update" | "table")) {
                    return Err(self.unexpected());
                }
                Ok(Statement::Prepare(name, types, Box::new(self.statement()?)))
            }
            "execute" => {
                self.bump();
                let name = self.col_id()?.name;
                let mut args = Vec::new();
                if self.eat(&TokenKind::LParen) {
                    args.push(self.expr()?);
                    while self.eat(&TokenKind::Comma) { args.push(self.expr()?); }
                    self.expect(&TokenKind::RParen)?;
                }
                Ok(Statement::Execute(name, args))
            }
            "deallocate" => {
                self.bump();
                self.eat_kw("prepare");
                Ok(Statement::Deallocate(if self.eat_kw("all") { None } else { Some(self.col_id()?.name) }))
            }
            "select" => self.select().map(Statement::Select),
            "table" => {
                self.bump();
                let name = self.qualified_name()?;
                Ok(Statement::Select(Select {
                    locks:Vec::new(), with_ties:false, ctes: Vec::new(),
                    set: None,
                    distinct: None,
                    items: vec![SelectItem::Wildcard { position }],
                    from: vec![FromItem {
                        first: TableRef { lateral: false, rows_from: Vec::new(), function: None, name, derived: None, alias: None, columns: Vec::new() },
                        joins: Vec::new(),
                    }],
                    filter: None,
                    group_by: Vec::new(), sets: Vec::new(), group_distinct: false, windows: Vec::new(),
                    having: None,
                    order_by: Vec::new(),
                    limit: None,
                    offset: None,
                }))
            }
            "insert" => self.insert().map(Statement::Insert),
            "update" => self.update().map(Statement::Update),
            "delete" => self.delete().map(Statement::Delete),
            "lock" => {
                self.bump();
                self.eat_kw("table");
                let mut names = vec![self.qualified_name()?];
                while self.eat(&TokenKind::Comma) { names.push(self.qualified_name()?); }
                let mode = if self.eat_kw("in") {
                    let m = if self.eat_kw("access") {
                        if self.eat_kw("share") { 0 } else { self.expect_kw("exclusive")?; 7 }
                    } else if self.eat_kw("row") {
                        if self.eat_kw("share") { 1 } else { self.expect_kw("exclusive")?; 2 }
                    } else if self.eat_kw("share") {
                        if self.eat_kw("update") { self.expect_kw("exclusive")?; 3 }
                        else if self.eat_kw("row") { self.expect_kw("exclusive")?; 5 }
                        else { 4 }
                    } else { self.expect_kw("exclusive")?; 6 };
                    self.expect_kw("mode")?;
                    m
                } else { 7 };
                Ok(Statement::LockTable(names,mode,self.eat_kw("nowait")))
            }
            "comment" => {
                self.bump();
                self.expect_kw("on")?;
                let kind = self.label()?;
                let mut name = QualifiedName { schema: None, name: self.col_id()?.name, position };
                let mut column = None;
                if self.eat(&TokenKind::Dot) {
                    let second = self.label()?;
                    if kind == "column" && !self.is(&TokenKind::Dot) {
                        column = Some(second);
                    } else {
                        name.schema = Some(name.name);
                        name.name = second;
                        if kind == "column" { self.expect(&TokenKind::Dot)?; column = Some(self.label()?); }
                    }
                }
                if kind == "column" && column.is_none() { return Err(self.unexpected()); }
                self.expect_kw("is")?;
                let value = if self.eat_kw("null") { None }
                    else if let TokenKind::String(s) = self.peek().kind.clone() { self.bump(); Some(s) }
                    else { return Err(self.unexpected()); };
                Ok(Statement::Comment(kind,name,column,value))
            }
            "create" => self.create(),
            "alter" => self.alter(),
            "truncate" => {
                self.bump();
                self.eat_kw("table");
                let mut names = vec![self.qualified_name()?];
                while self.eat(&TokenKind::Comma) { names.push(self.qualified_name()?); }
                let restart = self.eat_kw("restart");
                if restart || self.eat_kw("continue") { self.expect_kw("identity")?; }
                let cascade = self.eat_kw("cascade");
                if !cascade { self.eat_kw("restrict"); }
                Ok(Statement::Truncate(names, restart, cascade))
            }
            "vacuum" | "analyze" | "analyse" => self.maintenance(word == "vacuum"),
            "drop" => self.drop(),
            "explain" => {
                self.bump();
                if self.eat(&TokenKind::LParen) {
                    self.expect_kw("costs")?;
                    if !self.eat_kw("off") { self.expect_kw("false")?; }
                    self.expect(&TokenKind::RParen)?;
                }
                let inner = match self.keyword() {
                    Some("select" | "with") => Statement::Select(self.select()?),
                    Some("update") => Statement::Update(self.update()?),
                    Some("delete") => Statement::Delete(self.delete()?),
                    _ => return Err(unsupported("EXPLAIN statement", self.start())),
                };
                Ok(Statement::Explain(Box::new(inner)))
            }
            "begin" | "start" => {
                self.bump();
                if word == "start" {
                    self.expect_kw("transaction")?;
                } else if !self.eat_kw("work") {
                    self.eat_kw("transaction");
                }
                let mut begin = Statement::Begin;
                while !self.at_eof() && !self.is(&TokenKind::Semicolon) {
                    if self.is_kw("read") {
                        match self.keyword_n(1) {
                            Some("write") => begin = Statement::BeginReadWrite,
                            Some("only") => begin = Statement::BeginReadOnly,
                            _ => {}
                        }
                    }
                    self.bump();
                }
                if word == "start" {
                    return Ok(Statement::Start(match begin {
                        Statement::BeginReadWrite => Some(false), Statement::BeginReadOnly => Some(true), _ => None,
                    }));
                }
                Ok(begin)
            }
            "commit" | "end" => {
                self.bump();
                if !self.eat_kw("work") {
                    self.eat_kw("transaction");
                }
                if self.is_kw("and") {
                    return Err(unsupported("COMMIT AND CHAIN", self.start()));
                }
                Ok(Statement::Commit)
            }
            "savepoint" => {
                self.bump();
                Ok(Statement::Savepoint(self.col_id()?.name))
            }
            "release" => {
                self.bump();
                self.eat_kw("savepoint");
                Ok(Statement::Release(self.col_id()?.name))
            }
            "rollback" | "abort" => {
                self.bump();
                if !self.eat_kw("work") {
                    self.eat_kw("transaction");
                }
                if self.eat_kw("to") {
                    self.eat_kw("savepoint");
                    return Ok(Statement::RollbackTo(self.col_id()?.name));
                }
                if self.is_kw("and") {
                    return Err(unsupported("ROLLBACK AND CHAIN", self.start()));
                }
                Ok(Statement::Rollback)
            }
            "values" => self.select().map(Statement::Select),
            "with" => {
                let ctes = self.with_list(true)?;
                let body = match self.keyword() {
                    Some("insert"|"update"|"delete") => self.statement()?,
                    _ if ctes.iter().all(|c|c.change.is_none()) => return self.select_tail(ctes).map(Statement::Select),
                    _ => Statement::Select(self.select_tail(Vec::new())?),
                };
                Ok(Statement::With(ctes,Box::new(body)))
            }
            w if is_unsupported_statement(w) => Err(unsupported(&w.to_ascii_uppercase(), position)),
            _ => Err(self.unexpected()),
        }
    }

    fn at_targets_end(&self) -> bool {
        match &self.peek().kind {
            TokenKind::Semicolon | TokenKind::Eof | TokenKind::RParen => true,
            TokenKind::Word { text, quoted: false } => matches!(
                text.as_str(),
                "from" | "where" | "group" | "having" | "order" | "limit" | "offset" | "fetch" | "into" | "union"
                    | "intersect" | "except" | "window" | "for"
            ),
            _ => false,
        }
    }

    fn target(&mut self) -> Result<SelectItem, SqlError> {
        let position = self.start();
        if self.is_op("*") {
            self.bump();
            return Ok(SelectItem::Wildcard { position });
        }
        if let TokenKind::Word { text, quoted } = self.peek().kind.clone() {
            // `t.*`, `schema.t.*`, ...: qualifier parts joined by NUL.
            let mut n = 1;
            while self.peek_n(n).kind == TokenKind::Dot && matches!(self.peek_n(n.saturating_add(1)).kind, TokenKind::Word { .. }) {
                n = n.saturating_add(2);
            }
            let wildcard = self.peek_n(n).kind == TokenKind::Dot
                && self.peek_n(n.saturating_add(1)).kind == TokenKind::Op(String::from("*"));
            if wildcard && (quoted || !is_reserved(&text)) {
                let mut parts = Vec::new();
                for _ in 0..n.saturating_add(2) {
                    if let TokenKind::Word { text, .. } = self.bump().kind { parts.push(text); }
                }
                return Ok(SelectItem::TableWildcard { table: parts.join("\0"), position });
            }
        }
        let expr = self.expr()?;
        let alias = if self.eat_kw("as") {
            Some(self.label()?)
        } else {
            match self.peek().kind.clone() {
                TokenKind::Word { text, quoted } if quoted || !is_bare_label_excluded(&text) => {
                    self.bump();
                    Some(text)
                }
                _ => None,
            }
        };
        Ok(SelectItem::Expr { expr, alias })
    }

    /// A table in `FROM`, `UPDATE` or `DELETE`, with an optional alias. In `UPDATE` and
    /// `DELETE` a bare alias can't be `set`, which would start the next clause.
    fn table_ref(&mut self, dml: bool) -> Result<TableRef, SqlError> {
        let lateral = !dml && self.eat_kw("lateral");
        let rows = !dml && self.is_kw("rows") && self.is_kw_n(1,"from");
        let mut rows_from = Vec::new();
        if rows { self.bump(); self.bump(); self.expect(&TokenKind::LParen)?; }
        let position = self.start();
        let derived = if !dml && self.eat(&TokenKind::LParen) { Some(self.subquery()?) } else { None };
        if self.is_kw("only") {
            return Err(unsupported("ONLY", self.start()));
        }
        let name = if derived.is_some() {
            QualifiedName { schema: None, name: String::new(), position }
        } else {
            self.qualified_name()?
        };
        let function = if !dml && derived.is_none() && self.is(&TokenKind::LParen) {
            let call = self.function_call(match &name.schema {
                Some(s) if s != "pg_catalog" => format!("{}\0{}",s,name.name),
                _ => name.name.clone(),
            }, position)?;
            if rows {
                while self.eat(&TokenKind::Comma) {
                    let f = self.qualified_name()?;
                    rows_from.push(self.function_call(match &f.schema {
                        Some(s) if s != "pg_catalog" => format!("{}\0{}",s,f.name),
                        _ => f.name,
                    },f.position)?);
                }
                self.expect(&TokenKind::RParen)?;
            }
            let ord = self.eat_kw("with");
            if ord { self.expect_kw("ordinality")?; }
            Some((call, ord))
        } else { None };
        let alias = if self.eat_kw("as") {
            Some(self.col_id()?.name)
        } else {
            match self.peek().kind.clone() {
                TokenKind::Word { text, quoted }
                    if quoted || !(is_reserved(&text) || is_type_func_keyword(&text) || (dml && text == "set")) =>
                {
                    self.bump();
                    Some(text)
                }
                _ => None,
            }
        };
        let columns = if !dml && alias.is_some() && self.is(&TokenKind::LParen) {
            self.name_list()?
        } else {
            Vec::new()
        };
        if (lateral && derived.is_none() || rows) && function.is_none() { return Err(unsupported("LATERAL", position)); }
        Ok(TableRef { lateral, rows_from, name, alias, columns, derived, function })
    }

    fn copy_value(&mut self) -> Result<String, SqlError> {
        self.eat_kw("as");
        let value = match self.peek().kind.clone() {
            TokenKind::String(s) | TokenKind::Word { text: s, .. } | TokenKind::Number(s) => s,
            _ => return Err(self.unexpected()),
        };
        self.bump();
        Ok(value)
    }

    fn copy_byte(&mut self, option: &str) -> Result<u8, SqlError> {
        match self.copy_value()?.as_bytes() {
            [byte] => Ok(*byte),
            _ => Err(SqlError::new("0A000", format!("COPY {} must be a single one-byte character", option))),
        }
    }

    fn copy_statement(&mut self) -> Result<Statement, SqlError> {
        self.bump();
        let source = if self.eat(&TokenKind::LParen) {
            CopySource::Query(self.subquery()?)
        } else {
            let table = self.qualified_name()?;
            let columns = if self.is(&TokenKind::LParen) { Some(self.name_list()?) } else { None };
            CopySource::Table(table, columns)
        };
        let input = self.eat_kw("from");
        if !input { self.expect_kw("to")?; }
        if input && matches!(source, CopySource::Query(_)) { return Err(self.unexpected()); }
        if matches!(self.peek().kind, TokenKind::String(_)) || self.is_kw("program") {
            return Err(unsupported("server-side COPY", self.start()));
        }
        self.expect_kw(if input { "stdin" } else { "stdout" })?;
        self.eat_kw("with");
        let modern = self.eat(&TokenKind::LParen);
        let mut csv = false;
        let mut header = false;
        let mut delimiter = None;
        let mut quote = None;
        let mut escape = None;
        let mut null = None;
        let mut force = None;
        let mut seen = std::collections::BTreeSet::new();
        while modern || !(self.at_eof() || self.is(&TokenKind::Semicolon)) {
            let at = self.start();
            let option = self.keyword().ok_or_else(|| self.unexpected())?.to_string();
            self.bump();
            if !seen.insert(option.clone()) {
                return Err(SqlError::at("42601", String::from("conflicting or redundant options"), at));
            }
            match option.as_str() {
                "csv" if !modern => csv = true,
                "format" => match self.copy_value()?.to_ascii_lowercase().as_str() {
                    "csv" => csv = true,
                    "text" => csv = false,
                    _ => return Err(unsupported("COPY format", at)),
                },
                "delimiter" => delimiter = Some(self.copy_byte("delimiter")?),
                "null" => null = Some(self.copy_value()?),
                "quote" => quote = Some(self.copy_byte("quote")?),
                "escape" => escape = Some(self.copy_byte("escape")?),
                "header" | "freeze" => {
                    let enabled = if modern && !self.is(&TokenKind::Comma) && !self.is(&TokenKind::RParen) {
                        match self.copy_value()?.to_ascii_lowercase().as_str() {
                            "true" | "on" | "yes" | "1" => true,
                            "false" | "off" | "no" | "0" => false,
                            _ => return Err(SqlError::at("22P02", format!("invalid value for {}", option.to_ascii_uppercase()), at)),
                        }
                    } else { true };
                    if option == "header" {
                        header = enabled;
                    } else if enabled && !input {
                        return Err(SqlError::new("0A000", String::from("COPY FREEZE is only available using COPY FROM")));
                    }
                    // M1 stores no MVCC tuple headers, so all loaded rows
                    // already have the same lifetime as frozen rows.
                }
                "force_quote" | "force" => {
                    if option == "force" { self.expect_kw("quote")?; }
                    force = Some(if self.is_op("*") { self.bump(); Vec::new() }
                        else if modern { self.name_list()? }
                        else {
                            let mut names = vec![self.col_id()?];
                            while self.eat(&TokenKind::Comma) { names.push(self.col_id()?); }
                            names
                        });
                }
                _ => return Err(SqlError::at("42601", format!("option \"{}\" not recognized", option), at)),
            }
            if modern && !self.eat(&TokenKind::Comma) { self.expect(&TokenKind::RParen)?; break; }
        }
        if !csv && (quote.is_some() || escape.is_some() || force.is_some()) {
            return Err(SqlError::new("0A000", String::from("COPY option available only in CSV mode")));
        }
        if input && force.is_some() {
            return Err(SqlError::new("0A000", String::from("COPY force quote only available using COPY TO")));
        }
        let delimiter = delimiter.unwrap_or(if csv { b',' } else { b'\t' });
        let quote = quote.unwrap_or(b'"');
        let escape = escape.unwrap_or(quote);
        let null = null.unwrap_or_else(|| String::from(if csv { "" } else { "\\N" }));
        if matches!(delimiter, b'\n' | b'\r') || (!csv && b"\\.abcdefghijklmnopqrstuvwxyz0123456789".contains(&delimiter)) {
            return Err(SqlError::new("0A000", String::from("COPY delimiter cannot be used")));
        }
        if csv && delimiter == quote {
            return Err(SqlError::new("0A000", String::from("COPY delimiter and quote must be different")));
        }
        if null.bytes().any(|b| b == delimiter || b == b'\n' || b == b'\r' || (csv && b == quote)) {
            return Err(SqlError::new("0A000", String::from("invalid COPY null representation")));
        }
        Ok(Statement::Copy(CopyStatement { source, input, csv, header, delimiter, quote, escape, null, force }))
    }

    fn name_list(&mut self) -> Result<Vec<Ident>, SqlError> {
        self.expect(&TokenKind::LParen)?;
        let mut names = vec![self.col_id()?];
        while self.eat(&TokenKind::Comma) { names.push(self.col_id()?); }
        self.expect(&TokenKind::RParen)?;
        Ok(names)
    }

    fn from_item(&mut self) -> Result<FromItem, SqlError> {
        let first = self.table_ref(false)?;
        let mut joins = Vec::new();
        while matches!(self.keyword(), Some("join" | "natural" | "cross" | "inner" | "left" | "right" | "full")) {
            let natural = self.eat_kw("natural");
            let cross = !natural && self.eat_kw("cross");
            let kind = if cross {
                JoinKind::Inner
            } else if self.eat_kw("left") {
                JoinKind::Left
            } else if self.eat_kw("right") {
                JoinKind::Right
            } else if self.eat_kw("full") {
                JoinKind::Full
            } else {
                self.eat_kw("inner");
                JoinKind::Inner
            };
            if kind != JoinKind::Inner { self.eat_kw("outer"); }
            self.expect_kw("join")?;
            let table = self.table_ref(false)?;
            let condition = if natural {
                JoinCondition::Natural
            } else if cross {
                JoinCondition::Cross
            } else if self.eat_kw("using") {
                JoinCondition::Using(self.name_list()?)
            } else {
                self.expect_kw("on")?;
                JoinCondition::On(self.expr()?)
            };
            joins.push(Join { kind, table, condition });
        }
        Ok(FromItem { first, joins })
    }

    fn query_start(&self) -> bool {
        matches!(self.keyword(), Some("select" | "with" | "values"))
    }

    /// The caller consumed '('. Keep query recursion bounded independently
    /// of expression recursion, including subqueries in FROM.
    fn subquery(&mut self) -> Result<Box<Select>, SqlError> {
        if self.query_depth >= 16 { return Err(too_deep(self.start())); }
        if !self.query_start() && !self.is(&TokenKind::LParen) { return Err(unsupported("non-SELECT subqueries", self.start())); }
        self.enter()?;
        self.query_depth += 1;
        let q = self.select()?;
        self.query_depth -= 1;
        self.leave();
        self.expect(&TokenKind::RParen)?;
        Ok(Box::new(q))
    }

    fn branch(&mut self) -> Result<Select, SqlError> {
        if self.eat(&TokenKind::LParen) { return Ok(*self.subquery()?); }
        if self.eat_kw("values") {
            // Small inline tables share UNION ALL's column coercions.
            let mut rows: Option<Select> = None;
            let mut height = 0usize;
            loop {
                self.expect(&TokenKind::LParen)?;
                let mut row = Select::default();
                loop {
                    let alias = Some(format!("column{}", row.items.len().saturating_add(1)));
                    row.items.push(SelectItem::Expr { expr: self.expr()?, alias });
                    if !self.eat(&TokenKind::Comma) { break; }
                }
                self.expect(&TokenKind::RParen)?;
                rows = Some(match rows {
                    None => row,
                    Some(left) => {
                        height += 1;
                        if height > 64 { return Err(too_deep(self.start())); }
                        let set = Some(Box::new(Compound { op: SetOp::Union, all: true, left, right: row, height }));
                        Select { set, ..Select::default() }
                    }
                });
                if !self.eat(&TokenKind::Comma) { return rows.ok_or_else(|| self.unexpected()); }
            }
        }
        self.expect_kw("select")?;
        let distinct = if self.eat_kw("distinct") {
            let mut keys = Vec::new();
            if self.eat_kw("on") {
                self.expect(&TokenKind::LParen)?;
                keys.push(self.expr()?);
                while self.eat(&TokenKind::Comma) { keys.push(self.expr()?); }
                self.expect(&TokenKind::RParen)?;
            }
            if self.at_targets_end() { return Err(self.unexpected()); }
            Some(keys)
        } else {
            self.eat_kw("all");
            None
        };
        let mut items = Vec::new();
        if !self.at_targets_end() {
            loop {
                items.push(self.target()?);
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
        }
        if self.is_kw("into") {
            return Err(unsupported("SELECT INTO", self.start()));
        }
        let mut from = Vec::new();
        if self.eat_kw("from") {
            from.push(self.from_item()?);
            while self.eat(&TokenKind::Comma) { from.push(self.from_item()?); }
        }
        let filter = if self.eat_kw("where") { Some(self.expr()?) } else { None };
        let mut group_by = Vec::new();
        let mut group_distinct = false;
        let mut sets = Vec::new();
        if self.eat_kw("group") {
            self.expect_kw("by")?;
            group_distinct = self.eat_kw("distinct");
            if !group_distinct { self.eat_kw("all"); }
            sets = self.group_list(&mut group_by, "product", 0)?;
        }
        let having = if self.eat_kw("having") { Some(self.expr()?) } else { None };
        let mut windows = Vec::new();
        if self.eat_kw("window") {
            loop {
                let name = self.col_id()?;
                self.expect_kw("as")?;
                windows.push((name,self.window()?));
                if !self.eat(&TokenKind::Comma) { break; }
            }
        }
        Ok(Select { distinct, items, from, filter, group_by, group_distinct, sets, having, windows, ..Select::default() })
    }

    /// Expand alternatives as lists of key indexes. Cap both the number
    /// and width before taking a Cartesian product.
    fn group_list(&mut self, keys: &mut Vec<Expr>, mode: &str, depth: usize) -> Result<Vec<Vec<usize>>,SqlError> {
        if depth > 16 { return Err(too_deep(self.start())); }
        let mut out = if mode == "sets" { Vec::new() } else { vec![Vec::new()] };
        let mut prefix = Vec::new();
        loop {
            let nested = if self.is_kw("grouping") && self.is_kw_n(1,"sets") {
                self.bump(); self.bump(); Some("sets")
            } else if matches!(self.keyword(),Some("rollup"|"cube")) && self.peek_n(1).kind == TokenKind::LParen {
                if self.eat_kw("cube") { Some("cube") } else { self.bump(); Some("rollup") }
            } else if self.is(&TokenKind::LParen) { Some("product") } else { None };
            let mut next = if let Some(kind) = nested {
                self.expect(&TokenKind::LParen)?;
                let v = if self.is(&TokenKind::RParen) { vec![Vec::new()] }
                    else { self.group_list(keys,kind,depth + 1)? };
                self.expect(&TokenKind::RParen)?;
                v
            } else {
                if keys.len() >= 512 { return Err(too_deep(self.start())); }
                keys.push(self.expr()?);
                vec![vec![keys.len().saturating_sub(1)]]
            };
            match mode {
                "sets" => out.extend(next),
                "rollup" => {
                    if next.len() != 1 { return Err(self.unexpected()); }
                    prefix.extend(next.pop().unwrap_or_default());
                    out.push(prefix.clone());
                }
                _ => {
                    if mode == "cube" { next.push(Vec::new()); }
                    if out.len().saturating_mul(next.len()) > 4096 { return Err(too_deep(self.start())); }
                    let mut product = Vec::new();
                    for a in out {
                        for b in &next {
                            let mut v = a.clone();
                            v.extend_from_slice(b);
                            product.push(v);
                        }
                    }
                    out = product;
                }
            }
            if out.len() > 4096 { return Err(too_deep(self.start())); }
            if !self.eat(&TokenKind::Comma) { break; }
        }
        if mode == "rollup" { out.reverse(); }
        Ok(out)
    }

    /// The upper tier consumes only INTERSECT. Each tier folds to the left.
    fn set_expr(&mut self, upper: bool) -> Result<Select, SqlError> {
        let mut left = if upper { self.branch()? } else { self.set_expr(true)? };
        loop {
            let op = match self.keyword() {
                Some("union") if !upper => SetOp::Union,
                Some("except") if !upper => SetOp::Except,
                Some("intersect") if upper => SetOp::Intersect,
                _ => break,
            };
            let at = self.bump().start;
            let all = self.eat_kw("all");
            if !all { self.eat_kw("distinct"); }
            let right = if upper { self.branch()? } else { self.set_expr(true)? };
            let height = left.set.as_ref().map_or(0, |s| s.height)
                .max(right.set.as_ref().map_or(0, |s| s.height)).saturating_add(1);
            if height > 64 { return Err(too_deep(at)); }
            let set = Some(Box::new(Compound { op, all, left, right, height }));
            left = Select { set, ..Select::default() };
        }
        Ok(left)
    }

    fn order_list(&mut self) -> Result<Vec<OrderItem>,SqlError> {
        let mut order_by = Vec::new();
        if self.eat_kw("order") {
            self.expect_kw("by")?;
            loop {
                let expr = self.expr()?;
                let descending = if self.eat_kw("desc") {
                    true
                } else {
                    self.eat_kw("asc");
                    false
                };
                if self.is_kw("using") {
                    return Err(unsupported("ORDER BY ... USING", self.start()));
                }
                let nulls_first = if self.eat_kw("nulls") {
                    if self.eat_kw("first") {
                        Some(true)
                    } else {
                        self.expect_kw("last")?;
                        Some(false)
                    }
                } else {
                    None
                };
                order_by.push(OrderItem { expr, descending, nulls_first });
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
        }
        Ok(order_by)
    }

    fn cte_keys(&mut self) -> Result<Vec<Ident>, SqlError> {
        let mut keys = vec![self.col_id()?];
        while self.eat(&TokenKind::Comma) { keys.push(self.col_id()?); }
        self.expect_kw("set")?;
        Ok(keys)
    }

    fn select(&mut self) -> Result<Select, SqlError> {
        let ctes = self.with_list(false)?;
        self.select_tail(ctes)
    }

    fn with_list(&mut self,top:bool) -> Result<Vec<Cte>,SqlError> {
        let mut ctes = Vec::new();
        if self.eat_kw("with") {
            let recursive = self.eat_kw("recursive");
            loop {
                // A long dependency chain can recurse even without nested parentheses.
                if self.cte_count >= 32 { return Err(too_deep(self.start())); }
                self.cte_count += 1;
                let name = self.col_id()?;
                let columns = if self.is(&TokenKind::LParen) { self.name_list()? } else { Vec::new() };
                self.expect_kw("as")?;
                let materialized = if self.eat_kw("not") { self.expect_kw("materialized")?; Some(false) }
                    else if self.eat_kw("materialized") { Some(true) } else { None };
                self.expect(&TokenKind::LParen)?;
                let mut change = None;
                let query = if matches!(self.keyword(),Some("insert"|"update"|"delete")) {
                    if !top { return Err(SqlError::at("0A000","WITH clause containing a data-modifying statement must be at the top level".to_string(),name.position)); }
                    change = Some(Box::new(self.statement()?));
                    self.expect(&TokenKind::RParen)?;
                    Box::new(Select::default())
                } else { self.subquery()? };
                let search = if self.eat_kw("search") {
                    let breadth = self.eat_kw("breadth");
                    if !breadth { self.expect_kw("depth")?; }
                    self.expect_kw("first")?;
                    self.expect_kw("by")?;
                    let keys = self.cte_keys()?;
                    Some(Search { breadth, keys, column: self.col_id()? })
                } else { None };
                let cycle = if self.eat_kw("cycle") {
                    let keys = self.cte_keys()?;
                    let mark = self.col_id()?;
                    let values = if self.eat_kw("to") {
                        let yes = self.expr()?;
                        self.expect_kw("default")?;
                        Some((yes,self.expr()?))
                    } else { None };
                    self.expect_kw("using")?;
                    Some(Cycle { keys, mark, values, path: self.col_id()? })
                } else { None };
                ctes.push(Cte { change, name, columns, query, recursive, materialized, search, cycle });
                if !self.eat(&TokenKind::Comma) { break; }
            }
        }
        Ok(ctes)
    }

    fn select_tail(&mut self,ctes:Vec<Cte>) -> Result<Select,SqlError> {
        let mut query = self.set_expr(false)?;
        if !ctes.is_empty() { query.ctes = ctes; }
        let order_by = self.order_list()?;
        let mut limit: Option<Option<Expr>> = None;
        let mut offset: Option<Expr> = None;
        loop {
            let position = self.start();
            if self.eat_kw("limit") {
                if limit.is_some() {
                    return Err(SqlError::at(codes::SYNTAX_ERROR, String::from("multiple LIMIT clauses not allowed"), position));
                }
                limit = Some(if self.eat_kw("all") { None } else { Some(self.expr()?) });
                if self.is(&TokenKind::Comma) {
                    return Err(SqlError::at(codes::SYNTAX_ERROR, String::from("LIMIT #,# syntax is not supported"), position));
                }
            } else if self.eat_kw("offset") {
                if offset.is_some() {
                    return Err(SqlError::at(codes::SYNTAX_ERROR, String::from("multiple OFFSET clauses not allowed"), position));
                }
                offset = Some(self.expr()?);
                if !self.eat_kw("rows") {
                    self.eat_kw("row");
                }
            } else if self.eat_kw("fetch") {
                if limit.is_some() {
                    return Err(SqlError::at(codes::SYNTAX_ERROR, String::from("multiple LIMIT clauses not allowed"), position));
                }
                if !self.eat_kw("first") {
                    self.expect_kw("next")?;
                }
                let count = if self.is_kw("row") || self.is_kw("rows") {
                    self.node(ExprKind::Number(String::from("1")), self.start())?
                } else {
                    self.unary()?
                };
                if !self.eat_kw("rows") {
                    self.expect_kw("row")?;
                }
                if self.eat_kw("with") {
                    self.expect_kw("ties")?;
                    if order_by.is_empty() {
                        return Err(SqlError::new("42601","WITH TIES cannot be specified without ORDER BY clause".to_string()));
                    }
                    query.with_ties = true;
                } else { self.expect_kw("only")?; }
                limit = Some(Some(count));
            } else if self.eat_kw("for") {
                let strength = if self.eat_kw("key") { self.expect_kw("share")?; 0 }
                    else if self.eat_kw("share") { 1 }
                    else if self.eat_kw("no") { self.expect_kw("key")?; self.expect_kw("update")?; 2 }
                    else { self.expect_kw("update")?; 3 };
                let mut targets = Vec::new();
                if self.eat_kw("of") {
                    targets.push(self.col_id()?);
                    while self.eat(&TokenKind::Comma) { targets.push(self.col_id()?); }
                }
                let nowait = self.eat_kw("nowait");
                let skip = !nowait && self.eat_kw("skip");
                if skip { self.expect_kw("locked")?; }
                query.locks.push(RowLock { strength,targets,nowait,skip });
            } else {
                break;
            }
        }
        if !order_by.is_empty() { query.order_by = order_by; }
        if let Some(l) = limit { query.limit = l; }
        if offset.is_some() { query.offset = offset; }
        Ok(query)
    }

    fn value_or_default(&mut self) -> Result<Expr, SqlError> {
        if self.is_kw("default") {
            let position = self.bump().start;
            return self.node(ExprKind::Default, position);
        }
        self.expr()
    }

    fn insert(&mut self) -> Result<Insert, SqlError> {
        self.bump();
        self.expect_kw("into")?;
        let table = self.qualified_name()?;
        let alias = if self.eat_kw("as") { Some(self.col_id()?.name) } else { None };
        let mut columns = None;
        if self.is(&TokenKind::LParen) && !matches!(self.keyword_n(1), Some("select" | "with" | "values")) {
            self.bump();
            let mut list = Vec::new();
            loop {
                list.push(self.col_id()?);
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
            self.expect(&TokenKind::RParen)?;
            columns = Some(list);
        }
        let overriding = if self.eat_kw("overriding") {
            let system = self.eat_kw("system");
            if !system { self.expect_kw("user")?; }
            self.expect_kw("value")?;
            Some(system)
        } else { None };
        let source = if self.eat_kw("default") {
            self.expect_kw("values")?;
            InsertSource::DefaultValues
        } else if self.eat_kw("values") {
            let mut rows: Vec<Vec<Expr>> = Vec::new();
            loop {
                self.expect(&TokenKind::LParen)?;
                let mut row = Vec::new();
                loop {
                    row.push(self.value_or_default()?);
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(&TokenKind::RParen)?;
                if let Some(first) = rows.first() {
                    if first.len() != row.len() {
                        let position = row.first().map_or(self.start(), |e| e.position);
                        return Err(SqlError::at(
                            codes::SYNTAX_ERROR,
                            String::from("VALUES lists must all be the same length"),
                            position,
                        ));
                    }
                }
                rows.push(row);
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
            InsertSource::Values(rows)
        } else if self.is_kw("select") || self.is_kw("with") || self.is(&TokenKind::LParen) {
            InsertSource::Select(Box::new(self.select()?))
        } else if self.is_kw("table") {
            return Err(unsupported("INSERT ... TABLE", self.start()));
        } else {
            return Err(self.unexpected());
        };
        let at = self.start();
        let conflict = if self.eat_kw("on") {
            self.expect_kw("conflict")?;
            let mut keys = Vec::new();
            let mut constraint = None;
            let mut predicate = None;
            if self.eat(&TokenKind::LParen) {
                loop {
                    keys.push(self.index_key()?);
                    if !self.eat(&TokenKind::Comma) { break; }
                }
                self.expect(&TokenKind::RParen)?;
                predicate = self.where_clause()?;
            }
            else if self.eat_kw("on") {
                self.expect_kw("constraint")?;
                constraint = Some(self.col_id()?);
            }
            self.expect_kw("do")?;
            let mut assignments = Vec::new();
            let mut filter = None;
            if !self.eat_kw("nothing") {
                self.expect_kw("update")?;
                if keys.is_empty() && constraint.is_none() {
                    return Err(SqlError::at("42601",
                        "ON CONFLICT DO UPDATE requires inference specification or constraint name".to_string(), at));
                }
                assignments = self.assignments(alias.as_ref().unwrap_or(&table.name))?;
                filter = self.where_clause()?;
            }
            Some(Conflict { predicate, columns: keys, constraint, assignments, filter })
        } else { None };
        Ok(Insert { alias, conflict, overriding, returning: self.returning()?, table, columns, source })
    }

    fn returning(&mut self) -> Result<Vec<SelectItem>, SqlError> {
        let mut items = Vec::new();
        if self.eat_kw("returning") {
            loop {
                items.push(self.target()?);
                if !self.eat(&TokenKind::Comma) { break; }
            }
        }
        Ok(items)
    }

    fn update(&mut self) -> Result<Update, SqlError> {
        self.bump();
        let table = self.table_ref(true)?;
        let assignments = self.assignments(table.alias.as_ref().unwrap_or(&table.name.name))?;
        let from = self.dml_source("from")?;
        let filter = self.where_clause()?;
        Ok(Update { from, returning: self.returning()?, table, assignments, filter })
    }

    fn dml_source(&mut self, keyword: &str) -> Result<Vec<FromItem>, SqlError> {
        let mut items = Vec::new();
        if self.eat_kw(keyword) {
            loop {
                items.push(self.from_item()?);
                if !self.eat(&TokenKind::Comma) { break; }
            }
        }
        Ok(items)
    }

    fn assignments(&mut self, target_name: &str) -> Result<Vec<Assignment>, SqlError> {
        self.expect_kw("set")?;
        let mut assignments = Vec::new();
        loop {
            if self.is(&TokenKind::LParen) {
                let columns = self.name_list()?;
                if !self.is_op("=") { return Err(self.unexpected()); }
                self.bump();
                self.eat_kw("row");
                self.expect(&TokenKind::LParen)?;
                for (i,column) in columns.into_iter().enumerate() {
                    if i != 0 { self.expect(&TokenKind::Comma)?; }
                    assignments.push(Assignment { column,value:self.value_or_default()? });
                }
                self.expect(&TokenKind::RParen)?;
                if self.eat(&TokenKind::Comma) { continue; }
                break;
            }
            let column = self.col_id()?;
            let target = if self.is(&TokenKind::LBracket) {
                // Only the synthesized array base belongs to the target. An
                // unqualified base would be ambiguous in self joins and upserts.
                let base = self.node(ExprKind::Column { table:Some(target_name.to_string()),name:column.name.clone() },column.position)?;
                Some(self.subscripts(base,"#set")?)
            } else { None };
            if self.is(&TokenKind::Dot) { return Err(unsupported("assigning to fields",self.start())); }
            if !self.is_op("=") {
                return Err(self.unexpected());
            }
            self.bump();
            let value = self.value_or_default()?;
            let value = if let Some((name,mut args)) = target {
                args.push(value);
                self.node(ExprKind::Function { name,args,star:false,distinct:false },column.position)?
            } else { value };
            assignments.push(Assignment { column, value });
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        Ok(assignments)
    }

    fn where_clause(&mut self) -> Result<Option<Expr>, SqlError> {
        if !self.is_kw("where") {
            return Ok(None);
        }
        if self.is_kw_n(1, "current") && self.is_kw_n(2, "of") {
            return Err(unsupported("WHERE CURRENT OF", self.start()));
        }
        self.bump();
        Ok(Some(self.expr()?))
    }

    fn delete(&mut self) -> Result<Delete, SqlError> {
        self.bump();
        self.expect_kw("from")?;
        let table = self.table_ref(true)?;
        let from = self.dml_source("using")?;
        let filter = self.where_clause()?;
        Ok(Delete { from, returning: self.returning()?, table, filter })
    }

    fn signed(&mut self) -> Result<i64, SqlError> {
        let neg = self.is_op("-");
        if neg || self.is_op("+") { self.bump(); }
        let TokenKind::Number(n) = self.peek().kind.clone() else { return Err(self.unexpected()); };
        self.bump();
        let value = if neg { format!("-{}", n) } else { n };
        value.parse().map_err(|_| SqlError::new("22003", format!("value \"{}\" is out of range for type bigint",value)))
    }

    fn restart_value(&mut self) -> Result<Option<i64>, SqlError> {
        if self.eat_kw("with") || self.is_op("-") || self.is_op("+") || matches!(self.peek().kind, TokenKind::Number(_)) {
            return Ok(Some(self.signed()?));
        }
        Ok(None)
    }

    fn sequence(&mut self, alter: bool) -> Result<Statement, SqlError> {
        self.bump();
        let missing_ok = self.eat_kw("if");
        if missing_ok {
            if !alter { self.expect_kw("not")?; }
            self.expect_kw("exists")?;
        }
        let name = self.qualified_name()?;
        if alter && self.eat_kw("owner") {
            self.expect_kw("to")?;
            return Ok(Statement::Owner(name,false,self.label()?));
        }
        Ok(Statement::Sequence { name, alter, missing_ok, options: self.sequence_options()? })
    }

    fn sequence_options(&mut self) -> Result<SequenceOptions, SqlError> {
        let mut o = SequenceOptions::default();
        loop {
            let at = self.start();
            let no = self.eat_kw("no");
            let duplicate = if self.eat_kw("minvalue") {
                o.min.replace(if no { None } else { Some(self.signed()?) }).is_some()
            } else if self.eat_kw("maxvalue") {
                o.max.replace(if no { None } else { Some(self.signed()?) }).is_some()
            } else if self.eat_kw("cycle") {
                o.cycle.replace(!no).is_some()
            } else if no { return Err(self.unexpected()); }
            else if self.eat_kw("as") { o.ty.replace(self.type_name()?.name).is_some() }
            else if self.eat_kw("start") {
                self.eat_kw("with");
                o.start.replace(self.signed()?).is_some()
            } else if self.eat_kw("increment") {
                self.eat_kw("by");
                o.increment.replace(self.signed()?).is_some()
            } else if self.eat_kw("restart") { o.restart.replace(self.restart_value()?).is_some() }
            else if self.eat_kw("cache") { o.cache.replace(self.signed()?).is_some() }
            else if self.eat_kw("sequence") {
                self.expect_kw("name")?;
                o.name.replace(self.qualified_name()?).is_some()
            }
            else if self.eat_kw("owned") {
                self.expect_kw("by")?;
                let owner = if self.eat_kw("none") { None } else {
                    let first = self.col_id()?;
                    self.expect(&TokenKind::Dot)?;
                    let second = self.col_id()?.name;
                    let (schema, name, col) = if self.eat(&TokenKind::Dot) {
                        (Some(first.name), second, self.col_id()?.name)
                    } else { (None, first.name, second) };
                    Some((QualifiedName { schema, name, position: first.position }, col))
                };
                o.owner.replace(owner).is_some()
            } else { break; };
            if duplicate { return Err(SqlError::at("42601", "conflicting or redundant options".to_string(), at)); }
        }
        Ok(o)
    }

    fn generated(&mut self) -> Result<bool, SqlError> {
        self.expect_kw("generated")?;
        if self.eat_kw("always") { return Ok(true); }
        self.expect_kw("by")?;
        self.expect_kw("default")?;
        Ok(false)
    }

    fn identity(&mut self) -> Result<(bool, SequenceOptions), SqlError> {
        let always = self.generated()?;
        self.expect_kw("as")?;
        if !self.eat_kw("identity") { return Err(unsupported("generated columns", self.start())); }
        let options = if self.eat(&TokenKind::LParen) {
            let opts = self.sequence_options()?;
            self.expect(&TokenKind::RParen)?;
            opts
        } else { SequenceOptions::default() };
        Ok((always, options))
    }

    fn action(&mut self, delete: bool) -> Result<Action, SqlError> {
        if self.eat_kw("cascade") { return Ok(Action::Cascade); }
        if self.eat_kw("restrict") { return Ok(Action::Restrict); }
        if self.eat_kw("no") {
            self.expect_kw("action")?;
            return Ok(Action::NoAction);
        }
        self.expect_kw("set")?;
        let null = self.eat_kw("null");
        if !null { self.expect_kw("default")?; }
        let cols = if delete && self.is(&TokenKind::LParen) { self.name_list()? } else { Vec::new() };
        Ok(if null { Action::SetNull(cols) } else { Action::SetDefault(cols) })
    }

    fn constraint(&mut self, name: Option<String>, column: Option<Ident>) -> Result<Constraint, SqlError> {
        if self.eat_kw("check") {
            self.expect(&TokenKind::LParen)?;
            let expr = self.expr()?;
            self.expect(&TokenKind::RParen)?;
            return Ok(Constraint::Check(name, expr));
        }
        let columns = if let Some(id) = column { vec![id] } else {
            self.expect_kw("foreign")?;
            self.expect_kw("key")?;
            self.name_list()?
        };
        self.expect_kw("references")?;
        let parent = self.qualified_name()?;
        let keys = if self.is(&TokenKind::LParen) { self.name_list()? } else { Vec::new() };
        let mut full = false;
        if self.eat_kw("match") {
            full = self.eat_kw("full");
            if !full { self.expect_kw("simple")?; }
        }
        let mut delete = Action::NoAction;
        let mut update = Action::NoAction;
        while self.eat_kw("on") {
            if self.eat_kw("delete") { delete = self.action(true)?; }
            else { self.expect_kw("update")?; update = self.action(false)?; }
        }
        let mode = self.timing()?;
        Ok(Constraint::Foreign { mode, name, columns, parent, keys, full, delete, update })
    }

    fn enum_label(&mut self) -> Result<String,SqlError> {
        if let TokenKind::String(s) = self.peek().kind.clone() { self.bump(); Ok(s) }
        else { Err(self.unexpected()) }
    }

    fn domain_action(&mut self, alter: bool) -> Result<DomainAction,SqlError> {
        if alter && self.eat_kw("drop") {
            if self.eat_kw("default") { return Ok(DomainAction::Default(None)); }
            if self.eat_kw("not") { self.expect_kw("null")?; return Ok(DomainAction::NotNull(false)); }
            self.expect_kw("constraint")?;
            let skip = self.eat_kw("if");
            if skip { self.expect_kw("exists")?; }
            return Ok(DomainAction::Drop(self.col_id()?.name,skip));
        }
        if alter && !self.eat_kw("set") { self.expect_kw("add")?; }
        let name = if self.eat_kw("constraint") { Some(self.col_id()?.name) } else { None };
        if self.eat_kw("default") { return Ok(DomainAction::Default(Some(self.expr()?))); }
        if self.eat_kw("not") { self.expect_kw("null")?; return Ok(DomainAction::NotNull(true)); }
        if self.eat_kw("null") { return Ok(DomainAction::NotNull(false)); }
        self.expect_kw("check")?;
        self.expect(&TokenKind::LParen)?;
        let expr = self.expr()?;
        self.expect(&TokenKind::RParen)?;
        Ok(DomainAction::Check(name,expr))
    }

    fn type_ddl(&mut self) -> Result<Statement,SqlError> {
        use TypeAction::*;
        let start = self.start();
        let create = self.eat_kw("create");
        if !create { self.expect_kw("alter")?; }
        let domain = self.eat_kw("domain");
        if !domain { self.expect_kw("type")?; }
        let n = self.qualified_name()?;
        let action = if !create && self.eat_kw("owner") {
            self.expect_kw("to")?;
            TypeAction::Owner(self.label()?,domain)
        } else if domain && create {
            self.eat_kw("as");
            let ty = self.type_name()?;
            let mut actions = Vec::new();
            while !self.at_eof() && !self.is(&TokenKind::Semicolon) {
                actions.push(self.domain_action(false)?);
            }
            Domain(ty,actions)
        } else if domain { AlterDomain(self.domain_action(true)?) }
        else if create {
            self.expect_kw("as")?;
            let labels = self.eat_kw("enum");
            self.expect(&TokenKind::LParen)?;
            let mut values = Vec::new();
            let mut fields = Vec::new();
            if !self.eat(&TokenKind::RParen) {
                loop {
                    if labels { values.push(self.enum_label()?); }
                    else { fields.push((self.col_id()?.name,self.type_name()?)); }
                    if !self.eat(&TokenKind::Comma) { break; }
                }
                self.expect(&TokenKind::RParen)?;
            }
            if labels { Enum(values) } else { Composite(fields) }
        } else if self.eat_kw("add") {
            self.expect_kw("value")?;
            let skip = self.eat_kw("if");
            if skip { self.expect_kw("not")?; self.expect_kw("exists")?; }
            let value = self.enum_label()?;
            let before = self.eat_kw("before");
            let place = if before || self.eat_kw("after") { Some((before,self.enum_label()?)) } else { None };
            AddValue(value,place,skip)
        } else {
            self.expect_kw("rename")?;
            self.expect_kw("value")?;
            let old = self.enum_label()?;
            self.expect_kw("to")?;
            RenameValue(old,self.enum_label()?)
        };
        let src = self.src.get(start..self.start()).ok_or_else(|| self.unexpected())?.trim().to_string();
        Ok(Statement::TypeDdl(n,action,src))
    }

    fn with_data(&mut self) -> Result<bool,SqlError> {
        if !self.eat_kw("with") { return Ok(true); }
        let no = self.eat_kw("no");
        self.expect_kw("data")?;
        Ok(!no)
    }

    fn on_commit(&mut self) -> Result<OnCommit,SqlError> {
        if !self.eat_kw("on") { return Ok(OnCommit::Preserve); }
        self.expect_kw("commit")?;
        if self.eat_kw("drop") { return Ok(OnCommit::Drop); }
        let delete = self.eat_kw("delete");
        if !delete { self.expect_kw("preserve")?; }
        self.expect_kw("rows")?;
        Ok(if delete { OnCommit::Delete } else { OnCommit::Preserve })
    }

    fn table_statement(&mut self, temporary:bool) -> Result<Statement,SqlError> {
        let start = self.pos;
        self.expect_kw("table")?;
        let if_not_exists = self.eat_kw("if");
        if if_not_exists { self.expect_kw("not")?; self.expect_kw("exists")?; }
        let name = self.qualified_name()?;
        // A list of names alone introduces CTAS. A type following the
        // first name belongs to an ordinary table declaration.
        let columns = if self.is(&TokenKind::LParen) &&
            matches!(self.peek_n(2).kind,TokenKind::Comma|TokenKind::RParen)
            && !matches!(self.peek_n(1).kind,TokenKind::RParen) {
            self.name_list()?
        } else if self.is_kw("as") || temporary && self.is_kw("on") {
            Vec::new()
        } else {
            self.pos = start;
            let table = self.create_table()?;
            if !temporary { return Ok(Statement::CreateTable(table)); }
            return Ok(Statement::Temporary(table,self.on_commit()?));
        };
        let action = if temporary { Some(self.on_commit()?) } else { None };
        self.expect_kw("as")?;
        let table = CreateTable { primary_mode:None,name,if_not_exists,constraints:Vec::new(),columns: Vec::new(),unique: Vec::new(),
            key_name: None,primary_key: None,fillfactor: None };
        let query = Box::new(self.select()?);
        Ok(Statement::TableAs(table,action,columns,query,self.with_data()?))
    }

    fn view_security(&mut self, reset: bool) -> Result<bool,SqlError> {
        self.expect(&TokenKind::LParen)?;
        self.expect_kw("security_invoker")?;
        let mut invoker = !reset;
        if !reset && self.is_op("=") {
            self.bump();
            invoker = match self.copy_value()?.to_ascii_lowercase().as_str() {
                "true"|"on"|"yes"|"1" => true,
                "false"|"off"|"no"|"0" => false,
                _ => return Err(SqlError::new("22023","invalid value for security_invoker".to_string())),
            };
        }
        self.expect(&TokenKind::RParen)?;
        Ok(invoker)
    }

    fn view(&mut self, replace: bool, temporary: bool) -> Result<Statement,SqlError> {
        let materialized = !replace && !temporary && self.eat_kw("materialized");
        self.expect_kw("view")?;
        let skip = materialized && self.eat_kw("if");
        if skip { self.expect_kw("not")?; self.expect_kw("exists")?; }
        let name = self.qualified_name()?;
        let columns = if self.is(&TokenKind::LParen) { self.name_list()? } else { Vec::new() };
        let invoker = !materialized && self.eat_kw("with") && self.view_security(false)?;
        self.expect_kw("as")?;
        let start = self.start();
        let query = Box::new(self.select()?);
        let source = self.src.get(start..self.start()).ok_or_else(|| self.unexpected())?.trim().to_string();
        let populated = !materialized || self.with_data()?;
        let mut check = String::new();
        if !materialized && self.eat_kw("with") {
            check = if self.eat_kw("local") { "LOCAL" } else { self.eat_kw("cascaded"); "CASCADED" }.to_string();
            self.expect_kw("check")?;
            self.expect_kw("option")?;
        }
        Ok(Statement::View(View { name,replace,temporary,materialized,invoker,skip,populated,columns,check,query,source }))
    }

    fn timing(&mut self) -> Result<Option<bool>,SqlError> {
        let no = self.is_kw("not") && self.is_kw_n(1,"deferrable");
        if no { self.bump(); }
        let mut mode = if self.eat_kw("deferrable") && !no { Some(false) } else { None };
        if self.eat_kw("initially") {
            if self.eat_kw("deferred") {
                if no { return Err(self.unexpected()); }
                mode = Some(true);
            } else { self.expect_kw("immediate")?; }
        }
        Ok(mode)
    }

    fn nulls_equal(&mut self) -> Result<bool,SqlError> {
        if !self.eat_kw("nulls") { return Ok(false); }
        let equal = self.eat_kw("not");
        self.expect_kw("distinct")?;
        Ok(equal)
    }

    fn unique_key(&mut self) -> Result<(Vec<Ident>,KeyOptions),SqlError> {
        let exclude = self.eat_kw("exclude");
        let mut columns = Vec::new();
        let mut nulls_equal = false;
        let mut access = None;
        if exclude {
            let method = if self.eat_kw("using") { self.label()?.to_ascii_lowercase() } else { "btree".to_string() };
            let mut spec = Access { method, ..Access::default() };
            self.expect(&TokenKind::LParen)?;
            loop {
                columns.push(self.col_id()?);
                spec.opclasses.push(self.opclass()?);
                self.expect_kw("with")?;
                spec.operators.push(self.exclusion_operator()?);
                if !self.eat(&TokenKind::Comma) { break; }
            }
            self.expect(&TokenKind::RParen)?;
            if self.is_kw("include") { return Err(unsupported("INCLUDE in exclusion constraints",self.start())); }
            spec.options = self.index_with()?.1;
            if self.eat_kw("where") {
                self.expect(&TokenKind::LParen)?;
                spec.predicate = Some(self.expr()?);
                self.expect(&TokenKind::RParen)?;
            }
            let plain = spec.method == "btree" && spec.operators.iter().all(|o| o == "=") && spec.options.is_empty()
                && spec.predicate.is_none() && spec.opclasses.iter().all(Option::is_none);
            if !plain { access = Some(Box::new(spec)); }
        } else {
            self.expect_kw("unique")?;
            nulls_equal = self.nulls_equal()?;
            columns = self.name_list()?;
        }
        Ok((columns,KeyOptions { mode:self.timing()?,exclude,nulls_equal,access }))
    }

    /// `op` or `OPERATOR(schema.op)` after WITH in an exclusion element.
    fn exclusion_operator(&mut self) -> Result<String,SqlError> {
        if self.eat_kw("operator") {
            self.expect(&TokenKind::LParen)?;
            if matches!(self.peek().kind,TokenKind::Word {..}) {
                self.label()?;
                self.expect(&TokenKind::Dot)?;
            }
            let op = self.op().map(str::to_string).ok_or_else(|| self.unexpected())?;
            self.bump();
            self.expect(&TokenKind::RParen)?;
            return Ok(op);
        }
        let op = self.op().map(str::to_string).ok_or_else(|| self.unexpected())?;
        self.bump();
        Ok(op)
    }

    /// An optional operator class name after an index element.
    fn opclass(&mut self) -> Result<Option<String>,SqlError> {
        match self.keyword() {
            None if !matches!(self.peek().kind,TokenKind::Word {..}) => return Ok(None),
            Some("asc" | "desc" | "nulls" | "with" | "collate") => return Ok(None),
            _ => {}
        }
        let mut name = self.label()?;
        if self.eat(&TokenKind::Dot) { name = self.label()?; }
        if self.is(&TokenKind::LParen) { return Err(unsupported("operator class parameters",self.start())); }
        Ok(Some(name))
    }

    /// `WITH (name [= value], ...)` storage parameters of an index, in
    /// written order; fillfactor also appears separately.
    fn index_with(&mut self) -> Result<(Option<i64>,Vec<(String,String)>),SqlError> {
        let mut fillfactor = None;
        let mut options = Vec::new();
        if !self.eat_kw("with") { return Ok((None,options)); }
        self.expect(&TokenKind::LParen)?;
        loop {
            let name = self.label()?.to_ascii_lowercase();
            let mut value = "true".to_string();
            if self.is_op("=") {
                self.bump();
                let negative = self.is_op("-");
                if negative || self.is_op("+") { self.bump(); }
                value = match &self.peek().kind {
                    TokenKind::Number(n) | TokenKind::String(n) => n.clone(),
                    TokenKind::Word { text, .. } => text.clone(),
                    _ => return Err(self.unexpected()),
                };
                self.bump();
                if negative { value = format!("-{}",value); }
            }
            if name == "fillfactor" {
                let n = value.parse::<i64>().map_err(|_| SqlError::new("22023",
                    format!("invalid value for integer option \"fillfactor\": {}",value)))?;
                fillfactor = Some(n);
            }
            options.push((name,value));
            if !self.eat(&TokenKind::Comma) { break; }
        }
        self.expect(&TokenKind::RParen)?;
        Ok((fillfactor,options))
    }

    fn index_key(&mut self) -> Result<Expr,SqlError> {
        if self.eat(&TokenKind::LParen) {
            let e = self.expr()?;
            self.expect(&TokenKind::RParen)?;
            Ok(e)
        } else {
            self.unary()
        }
    }

    fn create(&mut self) -> Result<Statement, SqlError> {
        self.bump();
        let position = self.start();
        let replace = self.eat_kw("or");
        if replace { self.expect_kw("replace")?; }
        let temporary = self.eat_kw("temp") || self.eat_kw("temporary");
        if self.is_kw("view") || self.is_kw("materialized") { return self.view(replace,temporary); }
        if replace { return Err(unsupported("CREATE OR REPLACE",position)); }
        if temporary && self.is_kw("sequence") {
            let mut stmt = self.sequence(false)?;
            if let Statement::Sequence { options,.. } = &mut stmt { options.temporary = true; }
            return Ok(stmt);
        }
        if temporary { return self.table_statement(true); }
        if self.is_kw("extension") { return self.extension(true); }
        match self.keyword() {
            Some("schema") => {
                self.bump();
                let skip = self.eat_kw("if");
                if skip { self.expect_kw("not")?; self.expect_kw("exists")?; }
                let name = self.col_id()?.name;
                let owner = if self.eat_kw("authorization") { Some(self.label()?) } else { None };
                Ok(Statement::CreateSchema(name, skip, owner))
            }
            Some("sequence") => self.sequence(false),
            Some("unique" | "index") => {
                let unique = self.eat_kw("unique");
                self.expect_kw("index")?;
                let if_not_exists = self.eat_kw("if");
                if if_not_exists { self.expect_kw("not")?; self.expect_kw("exists")?; }
                let name = if self.is_kw("on") && !if_not_exists { None } else { Some(self.col_id()?.name) };
                self.expect_kw("on")?;
                let table = self.qualified_name()?;
                let method = if self.eat_kw("using") { self.label()?.to_ascii_lowercase() } else { "btree".to_string() };
                self.expect(&TokenKind::LParen)?;
                let mut columns = Vec::new();
                let mut opclasses = Vec::new();
                loop {
                    let col = self.index_key()?;
                    opclasses.push(self.opclass()?);
                    let desc = self.eat_kw("desc");
                    if !desc { self.eat_kw("asc"); }
                    let first = if self.eat_kw("nulls") {
                        if self.eat_kw("first") { true } else { self.expect_kw("last")?; false }
                    } else { desc };
                    columns.push((col, desc, first));
                    if !self.eat(&TokenKind::Comma) { break; }
                }
                self.expect(&TokenKind::RParen)?;
                let include = if self.eat_kw("include") { self.name_list()? } else { Vec::new() };
                let nulls_equal = self.nulls_equal()?;
                let (fillfactor,options) = self.index_with()?;
                if method == "btree" && options.iter().any(|(k,_)| k != "fillfactor") {
                    return Err(unsupported("CREATE TABLE options", self.start()));
                }
                let predicate = self.where_clause()?;
                let access = if method == "btree" && opclasses.iter().all(Option::is_none) { None }
                    else { Some(Box::new(Access { method, opclasses, options, ..Access::default() })) };
                Ok(Statement::CreateIndex(CreateIndex { name, table, unique, if_not_exists, columns, include, predicate, nulls_equal, fillfactor, access }))
            }
            Some("table") => self.table_statement(false),
            Some("temp") | Some("temporary") | Some("unlogged") | Some("global") | Some("local") => {
                Err(unsupported("temporary and unlogged tables", position))
            }
            Some(w) => Err(unsupported(&format!("CREATE {}", w.to_ascii_uppercase()), position)),
            None => Err(self.unexpected()),
        }
    }

    fn alter(&mut self) -> Result<Statement, SqlError> {
        let at = self.bump().start;
        if self.eat_kw("schema") {
            let name = self.col_id()?.name;
            if self.eat_kw("owner") {
                self.expect_kw("to")?;
                return Ok(Statement::Owner(QualifiedName { name,schema: None,position: at },true,self.label()?));
            }
            self.expect_kw("rename")?;
            self.expect_kw("to")?;
            return Ok(Statement::RenameSchema(name,self.col_id()?.name));
        }
        if self.is_kw("sequence") { return self.sequence(true); }
        if self.eat_kw("index") {
            let name = self.qualified_name()?;
            self.expect_kw("rename")?;
            self.expect_kw("to")?;
            return Ok(Statement::Alter(name,Alter::RenameIndex(self.col_id()?)));
        }
        let materialized = self.eat_kw("materialized");
        let view = self.eat_kw("view");
        if materialized && !view { return Err(self.unexpected()); }
        if !view && !self.eat_kw("table") { return Err(unsupported("ALTER", at)); }
        self.eat_kw("only");
        let table = self.qualified_name()?;
        if self.eat_kw("owner") {
            self.expect_kw("to")?;
            if view { return Ok(Statement::ViewOwner(table,materialized,self.label()?)); }
            return Ok(Statement::Owner(table,false,self.label()?));
        }
        if view && !materialized && self.eat_kw("reset") {
            return Ok(Statement::ViewSecurity(table,self.view_security(true)?));
        }
        let mut actions = Vec::new();
        loop {
        let action = if self.eat_kw("set") {
            if view && !materialized && self.is(&TokenKind::LParen) {
                return Ok(Statement::ViewSecurity(table,self.view_security(false)?));
            }
            self.expect_kw("schema")?;
            Alter::SetSchema(self.col_id()?.name)
        } else if self.eat_kw("add") {
            let position = self.start();
            let name = if self.eat_kw("constraint") { Some(self.col_id()?.name) } else { None };
            if self.eat_kw("primary") {
                self.expect_kw("key")?;
                Alter::PrimaryKey { name, columns: self.name_list()?, mode:self.timing()?, position }
            } else if self.is_kw("unique") || self.is_kw("exclude") {
                let (columns,options) = self.unique_key()?;
                Alter::Unique { name, columns, options }
            } else if self.is_kw("check") || self.is_kw("foreign") {
                let rule = self.constraint(name, None)?;
                let invalid = self.eat_kw("not");
                if invalid { self.expect_kw("valid")?; }
                Alter::Constraint(rule, invalid)
            } else if name.is_some() {
                return Err(unsupported("ALTER TABLE ADD CONSTRAINT", position));
            } else {
                self.eat_kw("column");
                if self.eat_kw("if") {
                    self.expect_kw("not")?;
                    self.expect_kw("exists")?;
                    Alter::AddMissing(self.column_def(&table,false)?)
                } else { Alter::Add(self.column_def(&table, false)?) }
            }
        } else if self.eat_kw("drop") {
            if self.eat_kw("constraint") { Alter::DropConstraint(self.col_id()?) }
            else {
                self.eat_kw("column");
                let skip = self.eat_kw("if");
                if skip { self.expect_kw("exists")?; }
                let col = self.col_id()?;
                let cascade = self.eat_kw("cascade");
                if !cascade { self.eat_kw("restrict"); }
                if skip { Alter::DropExisting(col,cascade) } else { Alter::Drop(col,cascade) }
            }
        } else if self.eat_kw("validate") {
            self.expect_kw("constraint")?;
            Alter::Validate(self.col_id()?)
        } else if self.eat_kw("alter") {
            self.eat_kw("column");
            let id = self.col_id()?;
            if self.is_kw("type") || self.is_kw("set") && self.is_kw_n(1,"data") {
                if self.eat_kw("set") { self.expect_kw("data")?; }
                self.expect_kw("type")?;
                let ty = self.type_name()?;
                let using = if self.eat_kw("using") { Some(self.expr()?) } else { None };
                Alter::ColumnType(id,ty,using)
            } else if self.eat_kw("add") {
                let (always, opts) = self.identity()?;
                Alter::Identity(id, IdentityChange::Add(always, opts))
            } else if self.eat_kw("restart") {
                Alter::Identity(id, IdentityChange::Restart(self.restart_value()?))
            } else {
                let set = self.eat_kw("set");
                if !set { self.expect_kw("drop")?; }
                if set && self.eat_kw("statistics") {
                    Alter::Statistics(id, self.signed()?)
                } else if self.eat_kw("not") {
                    self.expect_kw("null")?;
                    Alter::NotNull(id, set)
                } else if self.eat_kw("default") {
                    Alter::Default(id,if set { Some(self.expr()?) } else { None })
                } else if set {
                    Alter::Identity(id, IdentityChange::Set(self.generated()?))
                } else {
                    self.expect_kw("identity")?;
                    let missing = self.eat_kw("if");
                    if missing { self.expect_kw("exists")?; }
                    Alter::Identity(id, IdentityChange::Drop(missing))
                }
            }
        } else if self.eat_kw("rename") {
            if self.eat_kw("to") {
                let rename = Alter::RenameRelation(self.col_id()?);
                return Ok(if view { Statement::AlterView(table,rename) } else { Statement::Alter(table,rename) });
            }
            let constraint = self.eat_kw("constraint");
            if !constraint { self.eat_kw("column"); }
            let old = self.col_id()?;
            self.expect_kw("to")?;
            if constraint { Alter::RenameConstraint(old,self.col_id()?) } else { Alter::Rename(old, self.col_id()?) }
        } else {
            return Err(unsupported("ALTER TABLE", self.start()));
        };
        actions.push(action);
        if view || !self.eat(&TokenKind::Comma) { break; }
        }
        let action = if actions.len()==1 { actions.pop().ok_or_else(||self.unexpected())? } else { Alter::Multiple(actions) };
        Ok(if view { Statement::AlterView(table, action) } else { Statement::Alter(table, action) })
    }

    /// `VACUUM [FULL] [FREEZE] [VERBOSE] [ANALYZE]` or `VACUUM (options)`,
    /// and `ANALYZE [VERBOSE]` or `ANALYZE (options)`, then optional
    /// `table [(column, ...)]` targets.
    fn maintenance(&mut self, vacuum: bool) -> Result<Statement, SqlError> {
        self.bump();
        let mut spec = Maintain::default();
        if self.eat(&TokenKind::LParen) {
            loop {
                let position = self.start();
                let name = self.label()?;
                let mut value = None;
                if !self.is(&TokenKind::Comma) && !self.is(&TokenKind::RParen) {
                    let negative = self.is_op("-");
                    if negative { self.bump(); }
                    let token = self.bump();
                    value = Some(match token.kind {
                        TokenKind::Word { text, .. } => text,
                        TokenKind::Number(text) if negative => format!("-{}", text),
                        TokenKind::Number(text) => text,
                        TokenKind::String(text) => text,
                        _ => return Err(self.unexpected()),
                    });
                }
                spec.options.push(MaintOption { name, value, position });
                if !self.eat(&TokenKind::Comma) { break; }
            }
            self.expect(&TokenKind::RParen)?;
        } else if vacuum {
            spec.full = self.eat_kw("full");
            spec.freeze = self.eat_kw("freeze");
            spec.verbose = self.eat_kw("verbose");
            spec.analyze = self.eat_kw("analyze") || self.eat_kw("analyse");
        } else {
            spec.verbose = self.eat_kw("verbose");
        }
        while !self.at_eof() && !self.is(&TokenKind::Semicolon) {
            let name = self.qualified_name()?;
            let mut columns = Vec::new();
            if self.eat(&TokenKind::LParen) {
                loop {
                    columns.push(self.col_id()?);
                    if !self.eat(&TokenKind::Comma) { break; }
                }
                self.expect(&TokenKind::RParen)?;
            }
            spec.targets.push((name, columns));
            if !self.eat(&TokenKind::Comma) { break; }
        }
        let table = spec.targets.first().map(|t| t.0.clone());
        Ok(Statement::Maintenance { vacuum, table, spec: Box::new(spec) })
    }

    fn create_table(&mut self) -> Result<CreateTable, SqlError> {
        self.bump();
        let if_not_exists = if self.eat_kw("if") {
            self.expect_kw("not")?;
            self.expect_kw("exists")?;
            true
        } else {
            false
        };
        let name = self.qualified_name()?;
        match self.keyword() {
            Some("of") | Some("partition") => return Err(unsupported("typed and partition tables", self.start())),
            _ => {}
        }
        self.expect(&TokenKind::LParen)?;
        let mut columns = Vec::new();
        let mut primary_key: Option<Vec<Ident>> = None;
        let mut primary_mode = None;
        let mut key_name = None;
        let mut constraints = Vec::new();
        let mut unique = Vec::new();
        if !self.eat(&TokenKind::RParen) {
            loop {
                self.table_element(&name, &mut columns, &mut primary_key, &mut key_name, &mut primary_mode, &mut unique, &mut constraints)?;
                if self.eat(&TokenKind::Comma) {
                    continue;
                }
                self.expect(&TokenKind::RParen)?;
                break;
            }
        }
        let fillfactor = self.fillfactor()?;
        if let Some(w) = self.keyword() {
            if matches!(w, "inherits" | "partition" | "using" | "with" | "without" | "tablespace") {
                return Err(unsupported("CREATE TABLE options", self.start()));
            }
        }
        Ok(CreateTable { primary_mode, constraints, name, if_not_exists, columns, primary_key, key_name, unique, fillfactor })
    }

    fn fillfactor(&mut self) -> Result<Option<i64>,SqlError> {
        let mut fillfactor = None;
        if self.eat_kw("with") {
            self.expect(&TokenKind::LParen)?;
            if !self.eat_kw("fillfactor") { return Err(unsupported("CREATE TABLE options", self.start())); }
            if !self.is_op("=") { return Err(self.unexpected()); }
            self.bump();
            let negative = self.is_op("-");
            if negative || self.is_op("+") { self.bump(); }
            let n = match &self.peek().kind {
                TokenKind::Number(n) | TokenKind::String(n) => n.parse::<i64>().map_err(|_| self.unexpected())?,
                _ => return Err(self.unexpected()),
            };
            self.bump();
            fillfactor = Some(if negative { n.saturating_neg() } else { n });
            self.expect(&TokenKind::RParen)?;
        }
        Ok(fillfactor)
    }

    fn table_element(
        &mut self,
        table: &QualifiedName,
        columns: &mut Vec<ColumnDef>,
        primary_key: &mut Option<Vec<Ident>>,
        key_name: &mut Option<String>,
        primary_mode: &mut Option<bool>,
        unique: &mut Vec<(Option<String>, Vec<Ident>,KeyOptions)>,
        constraints: &mut Vec<Constraint>,
    ) -> Result<(), SqlError> {
        let position = self.start();
        let named = self.eat_kw("constraint");
        let constraint = if named { Some(self.col_id()?.name) } else { None };
        let pk_taken = primary_key.is_some() || columns.iter().any(|c| c.primary_key);
        match self.keyword() {
            Some("primary") => {
                self.bump();
                self.expect_kw("key")?;
                self.expect(&TokenKind::LParen)?;
                let mut list = Vec::new();
                loop {
                    list.push(self.col_id()?);
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(&TokenKind::RParen)?;
                if pk_taken {
                    return Err(SqlError::at(
                        codes::INVALID_TABLE_DEFINITION,
                        format!("multiple primary keys for table \"{}\" are not allowed", table.name),
                        position,
                    ));
                }
                *primary_mode = self.timing()?;
                *key_name = constraint;
                *primary_key = Some(list);
                Ok(())
            }
            Some("unique" | "exclude") => {
                let (columns,options) = self.unique_key()?;
                unique.push((constraint,columns,options));
                Ok(())
            }
            Some("check" | "foreign") => {
                constraints.push(self.constraint(constraint, None)?);
                Ok(())
            }
            Some("like") => Err(unsupported("CREATE TABLE ... LIKE", position)),
            _ if named => Err(self.unexpected()),
            _ => {
                let column = self.column_def(table, pk_taken)?;
                columns.push(column);
                Ok(())
            }
        }
    }

    /// A column definition. `pk_taken` says an earlier element already declared the primary key.
    fn column_def(&mut self, table: &QualifiedName, pk_taken: bool) -> Result<ColumnDef, SqlError> {
        let name = self.col_id()?;
        let type_name = self.type_name()?;
        let mut not_null = false;
        let mut identity = None;
        let mut constraints = Vec::new();
        let mut explicit_null = false;
        let mut primary_key = false;
        let mut primary_mode = None;
        let mut key_name = None;
        let mut unique = false;
        let mut options = KeyOptions::default();
        let mut generated = None;
        let mut unique_name = None;
        let mut default: Option<Expr> = None;
        loop {
            let position = self.start();
            let named = self.eat_kw("constraint");
            let constraint = if named { Some(self.col_id()?.name) } else { None };
            match self.keyword() {
                Some("not") => {
                    self.bump();
                    self.expect_kw("null")?;
                    not_null = true;
                }
                Some("null") => {
                    self.bump();
                    explicit_null = true;
                }
                Some("primary") => {
                    self.bump();
                    self.expect_kw("key")?;
                    if primary_key || pk_taken {
                        return Err(SqlError::at(
                            codes::INVALID_TABLE_DEFINITION,
                            format!("multiple primary keys for table \"{}\" are not allowed", table.name),
                            position,
                        ));
                    }
                    primary_key = true;
                    primary_mode = self.timing()?;
                    key_name = constraint;
                }
                Some("unique") => {
                    self.bump();
                    unique = true;
                    options.nulls_equal = self.nulls_equal()?;
                    options.mode = self.timing()?;
                    unique_name = constraint;
                }
                Some("default") => {
                    self.bump();
                    if default.is_some() {
                        return Err(SqlError::at(
                            codes::SYNTAX_ERROR,
                            format!(
                                "multiple default values specified for column \"{}\" of table \"{}\"",
                                name.name, table.name
                            ),
                            position,
                        ));
                    }
                    // PostgreSQL takes a `b_expr` here, which stops before `IS`, `NOT`, `AND` and `OR`.
                    self.enter()?;
                    let value = self.comparison();
                    self.leave();
                    default = Some(value?);
                }
                Some("check" | "references") => constraints.push(self.constraint(constraint, Some(name.clone()))?),
                Some("generated") => {
                    if self.is_kw_n(1,"always") && self.is_kw_n(2,"as") && !self.is_kw_n(3,"identity") {
                        self.bump(); self.bump(); self.bump();
                        self.expect(&TokenKind::LParen)?;
                        generated = Some(self.expr()?);
                        self.expect(&TokenKind::RParen)?;
                        self.expect_kw("stored")?;
                    } else {
                        identity = Some(self.identity()?);
                        not_null = true;
                    }
                }
                Some(w @ "collate") => {
                    return Err(unsupported(&format!("{} on a column", w.to_ascii_uppercase()), position));
                }
                _ if named => return Err(self.unexpected()),
                _ => break,
            }
            if not_null && explicit_null {
                return Err(SqlError::at(
                    codes::SYNTAX_ERROR,
                    format!("conflicting NULL/NOT NULL declarations for column \"{}\" of table \"{}\"", name.name, table.name),
                    position,
                ));
            }
        }
        Ok(ColumnDef { primary_mode, options, generated, constraints, identity, name, type_name, not_null, primary_key, key_name, unique, unique_name, default })
    }

    /// `CREATE EXTENSION [IF NOT EXISTS] name [WITH] [SCHEMA s] [VERSION v] [CASCADE]`
    /// and `DROP EXTENSION [IF EXISTS] name [CASCADE | RESTRICT]`.
    fn extension(&mut self, create: bool) -> Result<Statement, SqlError> {
        self.bump();
        let skip = self.eat_kw("if");
        if skip {
            if create { self.expect_kw("not")?; }
            self.expect_kw("exists")?;
        }
        let mut names = vec![self.col_id()?.name];
        let mut schema = None;
        let mut cascade = false;
        if create {
            self.eat_kw("with");
            loop {
                if self.eat_kw("schema") { schema = Some(self.col_id()?.name); }
                else if self.eat_kw("version") {
                    if matches!(self.peek().kind, TokenKind::String(_)) { self.bump(); } else { self.col_id()?; }
                }
                else if self.eat_kw("cascade") { cascade = true; }
                else { break; }
            }
        } else {
            while self.eat(&TokenKind::Comma) { names.push(self.col_id()?.name); }
            cascade = self.eat_kw("cascade");
            if !cascade { self.eat_kw("restrict"); }
        }
        Ok(Statement::Extension { create, names, skip, schema, cascade })
    }

    fn drop(&mut self) -> Result<Statement, SqlError> {
        self.bump();
        let position = self.start();
        if self.is_kw("extension") { return self.extension(false); }
        if self.eat_kw("schema") {
            let skip = self.eat_kw("if");
            if skip { self.expect_kw("exists")?; }
            let mut names = vec![self.col_id()?.name];
            while self.eat(&TokenKind::Comma) { names.push(self.col_id()?.name); }
            let cascade = self.eat_kw("cascade");
            if !cascade { self.eat_kw("restrict"); }
            return Ok(Statement::DropSchema(names,skip,cascade));
        }
        let domain = self.eat_kw("domain");
        let named = domain || self.eat_kw("type");
        let mat = !named && self.eat_kw("materialized");
        let view = !named && self.eat_kw("view");
        if mat && !view { return Err(self.unexpected()); }
        let index = !named && !view && self.eat_kw("index");
        let sequence = !named && !view && !index && self.eat_kw("sequence");
        if !named && !view && !index && !sequence && !self.eat_kw("table") {
            return match self.keyword() {
                Some(w) => Err(unsupported(&format!("DROP {}", w.to_ascii_uppercase()), position)),
                None => Err(self.unexpected()),
            };
        }
        let if_exists = if self.eat_kw("if") {
            self.expect_kw("exists")?;
            true
        } else {
            false
        };
        let mut names = Vec::new();
        loop {
            names.push(self.qualified_name()?);
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        let cascade = if self.eat_kw("cascade") {
            true
        } else {
            self.eat_kw("restrict");
            false
        };
        let drop = DropTable { names, if_exists, cascade };
        Ok(if named { Statement::DropType(drop,domain) } else if view { Statement::DropView(drop,mat) } else if sequence { Statement::DropSequence(drop) } else if index { Statement::DropIndex(drop) } else { Statement::DropTable(drop) })
    }
}

/// Parses a query string into statements. Empty statements (`;;`) are skipped, so an empty
/// query gives an empty list. As in PostgreSQL, a syntax error anywhere fails the whole string.
pub fn parse(src: &str) -> Result<Vec<Statement>, SqlError> {
    parse_in(src, None)
}

/// Like `parse`, for a session connected to `catalog`: a three-part name
/// whose first part is that database resolves as `schema.name`.
pub fn parse_in<'a>(src: &'a str, catalog: Option<&'a str>) -> Result<Vec<Statement>, SqlError> {
    let tokens = tokenize(src)?;
    let eof = Token { kind: TokenKind::Eof, start: src.len(), end: src.len() };
    let mut parser = Parser { src, tokens, pos: 0, depth: 0, query_depth: 0, cte_count: 0, eof, catalog };
    let mut statements = Vec::new();
    loop {
        while parser.eat(&TokenKind::Semicolon) {}
        if parser.at_eof() {
            return Ok(statements);
        }
        parser.cte_count = 0;
        statements.push(parser.statement()?);
        if !parser.eat(&TokenKind::Semicolon) && !parser.at_eof() {
            return Err(parser.unexpected());
        }
    }
}

/// PL declarations use the same modifiers, array syntax and temporal names as SQL.
pub fn parse_type(src: &str) -> Result<TypeName, SqlError> {
    let tokens = tokenize(src)?;
    let eof = Token { kind: TokenKind::Eof, start: src.len(), end: src.len() };
    let mut parser = Parser { src, tokens, pos: 0, depth: 0, query_depth: 0, cte_count: 0, eof, catalog: None };
    let ty = parser.type_name()?;
    if !parser.at_eof() { return Err(parser.unexpected()); }
    Ok(ty)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(src: &str) -> Statement {
        match parse(src) {
            Ok(mut v) if v.len() == 1 => match v.pop() {
                Some(s) => s,
                None => Statement::Begin,
            },
            _ => {
                assert!(false);
                Statement::Begin
            }
        }
    }

    fn expr(src: &str) -> Expr {
        match one(&format!("SELECT {}", src)) {
            Statement::Select(mut s) => match s.items.pop() {
                Some(SelectItem::Expr { expr, .. }) => expr,
                _ => Expr { kind: ExprKind::Null, position: 0, height: 0 },
            },
            _ => Expr { kind: ExprKind::Null, position: 0, height: 0 },
        }
    }

    /// Renders an expression with full parentheses, to check precedence.
    fn show(e: &Expr) -> String {
        match &e.kind {
            ExprKind::Null => String::from("NULL"),
            ExprKind::Bool(b) => b.to_string(),
            ExprKind::Number(n) => n.clone(),
            ExprKind::String(s) => format!("'{}'", s),
            ExprKind::Param(n) => format!("${}", n),
            ExprKind::Default => String::from("DEFAULT"),
            ExprKind::Column { table: Some(t), name } => format!("{}.{}", t, name),
            ExprKind::Column { table: None, name } => name.clone(),
            ExprKind::Unary { op, operand } => {
                let o = match op {
                    UnaryOp::Not => String::from("NOT "),
                    UnaryOp::Minus => String::from("-"),
                    UnaryOp::Plus => String::from("+"),
                    UnaryOp::Other(s) => s.clone(),
                };
                format!("({}{})", o, show(operand))
            }
            ExprKind::Binary { op, left, right } => format!("({} {} {})", show(left), op.symbol(), show(right)),
            ExprKind::IsNull { operand, negated } => {
                format!("({} IS {}NULL)", show(operand), if *negated { "NOT " } else { "" })
            }
            ExprKind::Cast { operand, type_name } => format!("({}::{})", show(operand), type_name.name),
            ExprKind::Function { name, args, star, .. } => {
                let a: Vec<String> = args.iter().map(show).collect();
                format!("{}({}{})", name, if *star { "*" } else { "" }, a.join(", "))
            }
            ExprKind::Between { operand, low, high, negated, .. } => format!(
                "({} {}BETWEEN {} AND {})",
                show(operand),
                if *negated { "NOT " } else { "" },
                show(low),
                show(high)
            ),
            ExprKind::InList { operand, list, negated } => {
                let a: Vec<String> = list.iter().map(show).collect();
                format!("({} {}IN ({}))", show(operand), if *negated { "NOT " } else { "" }, a.join(", "))
            }
            ExprKind::Like { operand, pattern, negated, .. } => {
                format!("({} {}LIKE {})", show(operand), if *negated { "NOT " } else { "" }, show(pattern))
            }
            other => format!("{:?}", other),
        }
    }

    fn err(src: &str) -> SqlError {
        match parse(src) {
            Err(e) => e,
            Ok(_) => {
                assert!(false);
                SqlError::new("", String::new())
            }
        }
    }

    #[test]
    fn follows_postgres_precedence() {
        assert!(show(&expr("1 + 2 * 3")) == "(1 + (2 * 3))");
        assert!(show(&expr("1 - 2 - 3")) == "((1 - 2) - 3)");
        assert!(show(&expr("-2 ^ 2")) == "(-2 ^ 2)");
        assert!(show(&expr("- x ^ 2")) == "((-x) ^ 2)");
        assert!(show(&expr("a OR b AND NOT c = d")) == "(a OR (b AND (NOT (c = d))))");
        assert!(show(&expr("a || b = c")) == "((a || b) = c)");
        assert!(show(&expr("a + 1 IS NOT NULL")) == "((a + 1) IS NOT NULL)");
        assert!(show(&expr("x::int + 1")) == "((x::int) + 1)");
        assert!(show(&expr("-1::int")) == "(-(1::int))");
        assert!(show(&expr("- -5")) == "5");
        assert!(show(&expr("x NOT BETWEEN 1 AND 2 + 3")) == "(x NOT BETWEEN 1 AND (2 + 3))");
        assert!(show(&expr("x NOT IN (1, 2)")) == "(x NOT IN (1, 2))");
        assert!(show(&expr("name LIKE 'a%' AND t.b")) == "((name LIKE 'a%') AND t.b)");
        assert!(show(&expr("count(*)")) == "count(*)");
        assert!(show(&expr("pg_catalog.lower('A')")) == "lower('A')");
        assert!(show(&expr("CAST(1.5 AS double precision)")) == "(1.5::double precision)");
        assert!(show(&expr("integer '5'")) == "('5'::integer)");
        assert!(show(&expr("coalesce(a, 1)")) == "coalesce(a, 1)");
    }

    #[test]
    fn parses_select() {
        let s = match one("SELECT a, t.*, b + 1 AS c, d e FROM public.t AS x WHERE a > 1 ORDER BY a DESC NULLS LAST, 2 LIMIT 5 OFFSET 2") {
            Statement::Select(s) => s,
            _ => return assert!(false),
        };
        assert!(s.items.len() == 4);
        assert!(matches!(&s.items[1], SelectItem::TableWildcard { table, .. } if table == "t"));
        assert!(matches!(&s.items[2], SelectItem::Expr { alias: Some(a), .. } if a == "c"));
        assert!(matches!(&s.items[3], SelectItem::Expr { alias: Some(a), .. } if a == "e"));
        let from = match s.from.first() {
            Some(f) => &f.first,
            None => return assert!(false),
        };
        assert!(from.name.schema.as_deref() == Some("public") && from.name.name == "t");
        assert!(from.alias.as_deref() == Some("x"));
        assert!(s.order_by.len() == 2 && s.order_by[0].descending && s.order_by[0].nulls_first == Some(false));
        assert!(s.limit.is_some() && s.offset.is_some());

        let s = match one("SELECT") {
            Statement::Select(s) => s,
            _ => return assert!(false),
        };
        assert!(s.items.is_empty());
        let s = match one("SELECT * FROM t FETCH FIRST 3 ROWS ONLY") {
            Statement::Select(s) => s,
            _ => return assert!(false),
        };
        assert!(matches!(s.limit, Some(Expr { kind: ExprKind::Number(ref n), .. }) if n == "3"));
    }

    #[test]
    fn parses_ddl_and_dml() {
        let c = match one("CREATE TABLE IF NOT EXISTS t (id int, name varchar(20) NOT NULL DEFAULT 'x', v double precision, PRIMARY KEY (id))") {
            Statement::CreateTable(c) => c,
            _ => return assert!(false),
        };
        assert!(c.if_not_exists && c.columns.len() == 3);
        assert!(!c.columns[0].primary_key);
        let inline = match one("CREATE TABLE t (id int PRIMARY KEY)") {
            Statement::CreateTable(c) => c,
            _ => return assert!(false),
        };
        assert!(inline.columns[0].primary_key && inline.primary_key.is_none());
        assert!(c.columns[1].type_name.name == "varchar" && c.columns[1].type_name.modifiers == vec![20]);
        assert!(c.columns[1].not_null && c.columns[1].default.is_some());
        assert!(c.columns[2].type_name.name == "double precision");
        assert!(c.primary_key.as_ref().map_or(0, |p| p.len()) == 1);

        let i = match one("INSERT INTO t (a, b) VALUES (1, DEFAULT), (-2, 'x')") {
            Statement::Insert(i) => i,
            _ => return assert!(false),
        };
        assert!(i.columns.as_ref().map_or(0, |c| c.len()) == 2);
        assert!(matches!(&i.source, InsertSource::Values(rows) if rows.len() == 2 && rows[0][1].kind == ExprKind::Default));

        let u = match one("UPDATE t SET a = a + 1, b = DEFAULT WHERE a < 3") {
            Statement::Update(u) => u,
            _ => return assert!(false),
        };
        assert!(u.assignments.len() == 2 && u.filter.is_some() && u.table.alias.is_none());
        let d = match one("DELETE FROM t x WHERE x.a = 1") {
            Statement::Delete(d) => d,
            _ => return assert!(false),
        };
        assert!(d.table.alias.as_deref() == Some("x"));
        assert!(matches!(one("DROP TABLE IF EXISTS a, b CASCADE"), Statement::DropTable(d) if d.names.len() == 2 && d.if_exists && d.cascade));
        assert!(one("BEGIN ISOLATION LEVEL SERIALIZABLE") == Statement::Begin);
        assert!(one("end") == Statement::Commit);
        assert!(one("ROLLBACK WORK") == Statement::Rollback);
        assert!(matches!(parse(" ; ;"), Ok(ref v) if v.is_empty()));
        assert!(matches!(parse("SELECT 1; SELECT 2;"), Ok(ref v) if v.len() == 2));
    }

    #[test]
    fn reports_syntax_errors_like_postgres() {
        let e = err("SELECT 1 +");
        assert!(e.code == "42601" && e.message == "syntax error at end of input" && e.position == Some(10));
        let e = err("SELECT * FORM t");
        assert!(e.message == "syntax error at or near \"t\"" || e.message == "syntax error at or near \"FORM\"");
        let e = err("SELEC 1");
        assert!(e.message == "syntax error at or near \"SELEC\"" && e.position == Some(0));
        let e = err("SELECT 1; SELECT (");
        assert!(e.message == "syntax error at end of input" && e.position == Some(18));
        let e = err("SELECT a < b < c");
        assert!(e.code == "42601" && e.position == Some(13));
        let e = err("CREATE TABLE t (select int)");
        assert!(e.message == "syntax error at or near \"select\"");
        assert!(err("INSERT INTO t VALUES (1), (1, 2)").message == "VALUES lists must all be the same length");
        assert!(parse("SELECT $1").is_ok());
        assert!(err("SELECT * FROM a, LATERAL b").code == "0A000");
        assert!(err("SELECT DISTINCT ON () a FROM t").code == "42601");
        assert!(parse("SELECT a FROM t GROUP BY GROUPING SETS ((a))").is_ok());
        assert!(parse("SET x = 1").is_ok());
        assert!(err("SET x =").code == "42601");
        assert!(matches!(one("CREATE INDEX i ON t (a)"), Statement::CreateIndex(_)));
        assert!(err("CREATE INDEX i ON t (a NULLS)").code == "42601");
        assert!(err("SELECT * FROM t LIMIT 1, 2").message == "LIMIT #,# syntax is not supported");
        assert!(err("CREATE TABLE t (a int PRIMARY KEY, PRIMARY KEY (a), PRIMARY KEY (a))").code == "42P16");
        assert!(err("CREATE TABLE t (a int NULL NOT NULL)").code == "42601");
        let e = err("CREATE TABLE t (a int PRIMARY KEY, b int NOT NULL PRIMARY KEY)");
        assert!(e.code == "42P16" && e.position == Some(50));
        let e = err("CREATE TABLE t (a);");
        assert!(e.message == "syntax error at or near \";\"" && e.position == Some(18));
        assert!(matches!(one("CREATE TABLE t (a, b) AS SELECT 1, 2"),
            Statement::TableAs(_,None,cols,q,true) if cols.len()==2 && q.items.len()==2));
        assert!(err("CREATE TABLE t (a, b int)").message == "syntax error at or near \"int\"");
        assert!(err("SELECT 'abc;").message == "unterminated quoted string at or near \"'abc;\"");
    }

    #[test]
    fn limits_nesting() {
        let deep = format!("SELECT {}1{}", "(".repeat(MAX_NESTING - 1), ")".repeat(MAX_NESTING - 1));
        assert!(parse(&deep).is_ok());
        let too_deep = format!("SELECT {}1{}", "(".repeat(MAX_NESTING + 1), ")".repeat(MAX_NESTING + 1));
        assert!(matches!(parse(&too_deep), Err(ref e) if e.code == "54001"));
        let nots = format!("SELECT {}true", "NOT ".repeat(MAX_NESTING + 1));
        assert!(matches!(parse(&nots), Err(ref e) if e.code == "54001"));
        let long_chain = format!("SELECT 1{}", " + 1".repeat(MAX_HEIGHT + 5));
        assert!(matches!(parse(&long_chain), Err(ref e) if e.code == "54001"));
        let ok_chain = format!("SELECT 1{}", " + 1".repeat(MAX_HEIGHT / 2));
        assert!(parse(&ok_chain).is_ok());
        let wide = format!("SELECT 1 IN ({}1)", "1, ".repeat(5000));
        assert!(parse(&wide).is_ok());
    }

    #[test]
    fn grouping() {
        match one("SELECT count(DISTINCT b) FROM t GROUP BY a, b+1 HAVING count(*)>1") {
            Statement::Select(q) => assert!(q.group_by.len() == 2 && q.having.is_some()),
            _ => assert!(false),
        }
    }

    #[test]
    fn explicit_joins_bind_before_commas() {
        match one("SELECT * FROM t, a x(i) FULL OUTER JOIN b USING(i) NATURAL LEFT JOIN c") {
            Statement::Select(q) => {
                assert!(q.from.len() == 2);
                assert!(q.from.last().map(|f| f.joins.len()) == Some(2));
            }
            _ => assert!(false),
        }
    }

    #[test]
    fn distinct_on_keys() {
        match one("SELECT DISTINCT ON (a,b) * FROM t") {
            Statement::Select(q) => assert!(q.distinct.map(|keys| keys.len()) == Some(2)),
            _ => assert!(false),
        }
    }

    #[test]
    fn nested_queries() {
        assert!(parse("SELECT (SELECT 1) FROM (SELECT 2) s WHERE EXISTS(SELECT 1) AND 1=ANY(SELECT 1)").is_ok());
        let deep = format!("{}1{}", "SELECT (".repeat(18), ")".repeat(18));
        assert!(err(&deep).code == "54001");
    }

    #[test]
    fn intersect_binds_tighter() {
        match one("SELECT 1 UNION ALL SELECT 2 INTERSECT SELECT 3 ORDER BY 1") {
            Statement::Select(q) => {
                assert!(q.order_by.len() == 1);
                assert!(q.set.map_or(false, |s| s.op == SetOp::Union && s.all && s.right.set.is_some()));
            }
            _ => assert!(false),
        }
    }

    #[test]
    fn cte_list() {
        assert!(parse("WITH q(x) AS (SELECT 1), r AS (SELECT x FROM q) SELECT * FROM r").is_ok());
        assert!(parse("WITH RECURSIVE q AS (SELECT 1) SELECT * FROM q").is_ok());
    }

    #[test]
    fn pgbench_ddl() {
        assert!(parse("CREATE TABLE t(i int,c char(4)) WITH(fillfactor=100); ALTER TABLE t ADD CONSTRAINT pk PRIMARY KEY(i)").is_ok());
        assert!(parse("ALTER TABLE t RENAME c TO d; ALTER TABLE t DROP COLUMN d; ALTER TABLE t ADD j int DEFAULT 5").is_ok());
        assert!(parse("TRUNCATE TABLE t,u; VACUUM ANALYZE t; ANALYZE").is_ok());
    }

    #[test]
    fn sql_function_syntax() {
        assert!(show(&expr("trim(leading 'a' from 'abc')")) == "ltrim('abc', 'a')");
        assert!(show(&expr("position('c' in 'abc')")) == "position('abc', 'c')");
        assert!(show(&expr("substring('abc' for 2)")) == "substring('abc', 1, 2)");
        assert!(parse("SELECT round(2.5,1), sqrt(9), div(5,2)").is_ok());
    }
}
