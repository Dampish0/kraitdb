//! Expressions, by precedence from OR down to literals and calls.

use super::*;

/// The longest chain of ANDs or ORs that keeps its left grouping.
const LONG_JUNCTION: usize = 100;

impl<'a> Parser<'a> {
    pub(super) fn expr(&mut self) -> Result<Expr, SqlError> {
        self.enter()?;
        let result = self.or_expr();
        self.leave();
        result
    }

    pub(super) fn binary(&self, op: BinaryOp, left: Expr, right: Expr, position: usize) -> Result<Expr, SqlError> {
        self.node(ExprKind::Binary { op, left: Box::new(left), right: Box::new(right) }, position)
    }

    pub(super) fn or_expr(&mut self) -> Result<Expr, SqlError> {
        let first = self.and_expr()?;
        let mut rest = Vec::new();
        while self.is_kw("or") {
            let position = self.bump().start;
            rest.push((position, self.and_expr()?));
        }
        self.junction(&BinaryOp::Or, first, rest)
    }

    pub(super) fn and_expr(&mut self) -> Result<Expr, SqlError> {
        let first = self.not_expr()?;
        let mut rest = Vec::new();
        while self.is_kw("and") {
            let position = self.bump().start;
            rest.push((position, self.not_expr()?));
        }
        self.junction(&BinaryOp::And, first, rest)
    }

    /// A chain of ANDs or ORs, whose terms come with the place of the
    /// operator before them. A short one groups to the left. A long one, as
    /// ORMs write with thousands of terms, becomes a flat tree with the terms
    /// in the same order, so its height stays within `MAX_HEIGHT`.
    fn junction(&self, op: &BinaryOp, first: Expr, mut rest: Vec<(usize, Expr)>) -> Result<Expr, SqlError> {
        if rest.len() > LONG_JUNCTION {
            let mut tail = rest.split_off(rest.len() / 2).into_iter();
            if let Some((position, head)) = tail.next() {
                let left = self.junction(op, first, rest)?;
                let right = self.junction(op, head, tail.collect())?;
                return self.binary(op.clone(), left, right, position);
            }
        }
        let mut left = first;
        for (position, right) in rest { left = self.binary(op.clone(), left, right, position)?; }
        Ok(left)
    }

    pub(super) fn not_expr(&mut self) -> Result<Expr, SqlError> {
        if self.is_kw("not") {
            let position = self.bump().start;
            self.enter()?;
            let operand = self.not_expr();
            self.leave();
            return self.node(ExprKind::Unary { op: UnaryOp::Not, operand: Box::new(operand?) }, position);
        }
        self.is_expr()
    }

    pub(super) fn is_expr(&mut self) -> Result<Expr, SqlError> {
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
                } else if self.eat_kw("json") {
                    let test = self.is_json(*operand, position)?;
                    left = if negated { self.node(ExprKind::Unary { op: UnaryOp::Not, operand: Box::new(test) }, position)? } else { test };
                    continue;
                } else if self.eat_kw("document") {
                    let test = self.node(ExprKind::Function { name: "#xmlisdocument".to_string(), args: vec![*operand],
                        star: false, distinct: false, builtin: false }, position)?;
                    left = if negated { self.node(ExprKind::Unary { op: UnaryOp::Not, operand: Box::new(test) }, position)? } else { test };
                    continue;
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

    pub(super) fn comparison_op(&self) -> Option<BinaryOp> {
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
    pub(super) fn comparison(&mut self) -> Result<Expr, SqlError> {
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
    pub(super) fn quantified(&mut self, left: Expr, op: BinaryOp, position: usize) -> Result<Expr, SqlError> {
        let all = self.is_kw("all");
        self.bump();
        self.expect(&TokenKind::LParen)?;
        if !self.query_start() && self.parenthesised_query().is_none() {
            let rhs = self.expr()?;
            self.expect(&TokenKind::RParen)?;
            let name = format!("{}{}",if all { "#all" } else { "#any" },op.symbol());
            return self.node(ExprKind::Function { name,args:vec![left,rhs],star:false,distinct:false,builtin:false },position);
        }
        let query = self.subquery()?;
        self.node(ExprKind::Quantified { operand: Box::new(left), op, all, query }, position)
    }

    pub(super) fn like_expr(&mut self) -> Result<Expr, SqlError> {
        let left = self.other_expr()?;
        let negated = self.is_kw("not")
            && matches!(self.keyword_n(1), Some("like") | Some("ilike") | Some("between") | Some("in") | Some("similar"));
        let position = self.start();
        if negated {
            self.bump();
        }
        let operand = Box::new(left);
        let kind = match self.keyword() {
            Some("like") | Some("ilike") => {
                let case_insensitive = self.is_kw("ilike");
                self.bump();
                if matches!(self.keyword(), Some("any" | "some" | "all")) {
                    let symbol = match (negated, case_insensitive) {
                        (false, false) => "~~",
                        (true, false) => "!~~",
                        (false, true) => "~~*",
                        (true, true) => "!~~*",
                    };
                    return self.quantified(*operand, BinaryOp::Other(symbol.to_string()), position);
                }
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
                if self.query_start() || self.parenthesised_query().is_some() {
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
                ExprKind::Function { name, args, star: false, distinct: false,builtin:false }
            }
            _ => return Ok(*operand),
        };
        self.node(kind, position)
    }

    pub(super) fn other_expr(&mut self) -> Result<Expr, SqlError> {
        let mut left = self.additive()?;
        loop {
            if self.is_kw("operator") && self.peek_n(1).kind == TokenKind::LParen {
                let position = self.bump().start;
                self.bump();
                let schema = self.operator_schema()?;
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
                let op = match schema {
                    Some(schema) => BinaryOp::Other(format!("{}.{}", schema, op.symbol())),
                    None => op,
                };
                // pg_dump and psql write `x OPERATOR(pg_catalog.=) ANY (array[...])`.
                if matches!(self.keyword(), Some("any" | "some" | "all")) {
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
            let op = if op == "||" { BinaryOp::Concat } else { BinaryOp::Other(op) };
            if op != BinaryOp::Concat && matches!(self.keyword(), Some("any" | "some" | "all")) {
                left = self.quantified(left, op, position)?;
                continue;
            }
            let right = self.additive()?;
            left = self.binary(op, left, right, position)?;
        }
    }

    pub(super) fn additive(&mut self) -> Result<Expr, SqlError> {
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

    pub(super) fn multiplicative(&mut self) -> Result<Expr, SqlError> {
        let mut left = self.power()?;
        loop {
            let op = match self.op() {
                Some("*") => BinaryOp::Mul,
                Some("/") => BinaryOp::Div,
                Some("%") => BinaryOp::Mod,
                _ => return Ok(left),
            };
            let position = self.bump().start;
            // pg_trgm's `word % ANY (words)`.
            if op == BinaryOp::Mod && matches!(self.keyword(), Some("any" | "some" | "all")) {
                left = self.quantified(left, op, position)?;
                continue;
            }
            let right = self.power()?;
            left = self.binary(op, left, right, position)?;
        }
    }

    pub(super) fn power(&mut self) -> Result<Expr, SqlError> {
        let mut left = self.unary()?;
        while self.is_op("^") {
            let position = self.bump().start;
            let right = self.unary()?;
            left = self.binary(BinaryOp::Pow, left, right, position)?;
        }
        Ok(left)
    }

    /// The schema of `OPERATOR(schema.op)`, at the word after the parenthesis.
    /// `pg_catalog` is left out, as it means the built-in operator.
    fn operator_schema(&mut self) -> Result<Option<String>, SqlError> {
        if !matches!(self.peek().kind, TokenKind::Word { .. }) { return Ok(None); }
        let schema = self.label()?;
        self.expect(&TokenKind::Dot)?;
        Ok(if schema == "pg_catalog" { None } else { Some(schema) })
    }

    pub(super) fn unary(&mut self) -> Result<Expr, SqlError> {
        let mut schema = None;
        let written = self.is_kw("operator") && self.peek_n(1).kind == TokenKind::LParen;
        let start = self.start();
        if written {
            self.bump();
            self.bump();
            schema = self.operator_schema()?;
        }
        let op = match self.op() {
            Some(s) if schema.is_some() => UnaryOp::Other(format!("{}.{}", schema.as_deref().unwrap_or(""), s)),
            Some("-") => UnaryOp::Minus,
            Some("+") => UnaryOp::Plus,
            Some(s) if s.starts_with(|c: char| matches!(c, '~' | '@' | '!' | '#' | '&' | '|' | '`' | '?' | '^' | '%'))
                || s.len() > 1 && !matches!(s, "=>" | "..") => UnaryOp::Other(String::from(s)),
            _ if written => return Err(self.unexpected()),
            _ => return self.postfix(),
        };
        let position = self.bump().start;
        let position = if written { self.expect(&TokenKind::RParen)?; start } else { position };
        self.enter()?;
        // A sign holds only what follows it. Any other prefix operator, and
        // one written as OPERATOR(), takes all arithmetic: `@ a - b` is `@ (a - b)`.
        let loose = written || matches!(op, UnaryOp::Other(_));
        let operand = if loose { self.additive() } else { self.unary() };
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

    pub(super) fn array_items(&mut self, position: usize) -> Result<Expr,SqlError> {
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
        self.node(ExprKind::Function { name:"array".to_string(),args,star:false,distinct:false,builtin:false },position)
    }

    /// Keep omitted bounds distinct from expressions evaluating to NULL.
    /// i is an index, b both bounds, l/r one bound and a the whole axis.
    pub(super) fn subscripts(&mut self, base: Expr, prefix: &str) -> Result<(String,Vec<Expr>),SqlError> {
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

    pub(super) fn postfix(&mut self) -> Result<Expr, SqlError> {
        // Only a name, a parameter or something in parentheses takes a
        // subscript or a field.
        let open = self.is(&TokenKind::LParen);
        let mut expr = self.primary()?;
        let mut parts = open || matches!(expr.kind, ExprKind::Column { .. } | ExprKind::Param(_));
        loop {
            if !parts && (self.is(&TokenKind::LBracket) || self.is(&TokenKind::Dot)) { return Ok(expr); }
            if self.is(&TokenKind::DoubleColon) {
                parts = false;
                let position = self.bump().start;
                let type_name = self.type_name()?;
                expr = self.node(ExprKind::Cast { operand: Box::new(expr), type_name }, position)?;
            } else if self.is(&TokenKind::LBracket) {
                let at = self.start();
                let (name,args) = self.subscripts(expr,"#get")?;
                expr = self.node(ExprKind::Function { name,args,star:false,distinct:false,builtin:false },at)?;
            } else if self.eat(&TokenKind::Dot) {
                let at = self.start();
                let field = if self.is_op("*") { self.bump(); "*".to_string() } else { self.label()? };
                expr = self.node(ExprKind::Function { name:format!("#field{}",field),args:vec![expr],star:false,distinct:false,builtin:false },at)?;
            } else if self.is_kw("collate") {
                expr = self.collated(expr)?;
            } else if self.is_kw("at") && self.is_kw_n(1, "time") {
                let position = self.bump().start;
                self.bump();
                self.expect_kw("zone")?;
                let zone = self.primary()?;
                expr = self.node(ExprKind::Function { name: "timezone".to_string(),
                    args: vec![zone, expr], star: false, distinct: false,builtin:false }, position)?;
            } else {
                return Ok(expr);
            }
        }
    }

    /// Normalize SQL's keyword forms into ordinary calls. POSITION takes
    /// the haystack first internally, just like strpos.
    pub(super) fn special_call(&mut self, name: &str, position: usize) -> Result<Expr, SqlError> {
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
        self.node(ExprKind::Function { name: String::from(function), args, star: false, distinct: false,builtin:false }, position)
    }

    pub(super) fn function_call(&mut self, name: String, position: usize) -> Result<Expr, SqlError> {
        self.expect(&TokenKind::LParen)?;
        if matches!(name.as_str(), "extract" | "substring" | "trim" | "position" | "overlay") {
            return self.special_call(&name, position);
        }
        if name.starts_with("xml") {
            if let Some(e) = self.xml_call(&name, position)? { return Ok(e); }
        }
        if name.starts_with("json") {
            if let Some(e) = self.json_call(&name, position)? { return Ok(e); }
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
                    let arg = self.argument()?;
                    args.push(self.node(ExprKind::Function { name: "\0variadic".to_string(),
                        args: vec![arg], star: false, distinct: false,builtin:false }, at)?);
                    self.expect(&TokenKind::RParen)?;
                    break;
                }
                args.push(self.argument()?);
                if self.eat(&TokenKind::Comma) {
                    continue;
                }
                options.order = self.order_list()?;
                self.expect(&TokenKind::RParen)?;
                break;
            }
        }
        let last = name.rsplit('\0').next().unwrap_or("");
        let name = if last.starts_with('#') && !last.starts_with(crate::lexer::PIN) {
            format!("{}{}", crate::WRITTEN, name)
        } else { name };
        let call = self.node(ExprKind::Function { name, args, star, distinct, builtin: false }, position)?;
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

    /// One argument of a call: an expression, or `name => expression`, which
    /// is a call of `\0named:name` here.
    fn argument(&mut self) -> Result<Expr, SqlError> {
        let at = self.start();
        let TokenKind::Word { text, quoted } = self.peek().kind.clone() else { return self.expr(); };
        let named = |n: usize| matches!(&self.peek_n(n).kind, TokenKind::Op(o) if o == "=");
        // `:=` is two tokens that touch.
        let width = if matches!(&self.peek_n(1).kind, TokenKind::Op(o) if o == "=>") { 2 }
            else if self.peek_n(1).kind == TokenKind::Colon && named(2) && self.peek_n(1).end == self.peek_n(2).start { 3 }
            else { 0 };
        if width == 0 || !quoted && is_reserved(&text) { return self.expr(); }
        for _ in 0..width { self.bump(); }
        let value = self.expr()?;
        self.node(ExprKind::Function { name: format!("\0named:{}", text), args: vec![value], star: false, distinct: false,builtin:false }, at)
    }

    pub(super) fn edge(&mut self) -> Result<Edge, SqlError> {
        if self.eat_kw("current") { self.expect_kw("row")?; return Ok(Edge::Current); }
        let offset = if self.eat_kw("unbounded") { None } else { Some(self.expr()?) };
        if self.eat_kw("preceding") { return Ok(Edge::Before(offset)); }
        self.expect_kw("following")?;
        Ok(Edge::After(offset))
    }

    pub(super) fn window(&mut self) -> Result<Window, SqlError> {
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

    pub(super) fn case_expr(&mut self) -> Result<Expr, SqlError> {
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
    pub(super) fn typed_literal(&mut self) -> Result<Option<Expr>, SqlError> {
        let save = self.pos;
        let position = self.start();
        let type_name = match self.type_name() {
            Ok(t) => t,
            Err(_) => {
                self.pos = save;
                return Ok(None);
            }
        };
        let mut type_name = type_name;
        let string = match self.peek().kind.clone() {
            TokenKind::String(s) => s,
            _ => {
                self.pos = save;
                return Ok(None);
            }
        };
        // `bit '101'` has no length, unlike `'101'::bit`.
        if type_name.name == "bit" && self.tokens.get(self.pos.saturating_sub(1)).is_some_and(|t| t.kind != TokenKind::RParen) {
            type_name.modifiers.clear();
        }
        let string_position = self.bump().start;
        // `interval '1' year`
        if type_name.name == "interval" && type_name.modifiers.is_empty() {
            type_name.modifiers = self.interval_fields()?;
        }
        let operand = self.node(ExprKind::String(string), string_position)?;
        self.node(ExprKind::Cast { operand: Box::new(operand), type_name }, position).map(Some)
    }

    pub(super) fn primary(&mut self) -> Result<Expr, SqlError> {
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
            TokenKind::Word { ref text, quoted: false } if text == "collation" && self.is_kw_n(1, "for") => {
                self.bump();
                self.bump();
                self.expect(&TokenKind::LParen)?;
                let operand = self.expr()?;
                self.expect(&TokenKind::RParen)?;
                return self.node(ExprKind::Function { name: "#collation_for".to_string(),
                    args: vec![operand], star: false, distinct: false,builtin:false }, position);
            }
            TokenKind::BitString(s) => {
                self.bump();
                let operand = self.node(ExprKind::String(s), position)?;
                let type_name = crate::TypeName { dimensions: 0, name: String::from("bit"), modifiers: Vec::new(), position };
                return self.node(ExprKind::Cast { operand: Box::new(operand), type_name }, position);
            }
            TokenKind::Param(n) => {
                self.bump();
                let index = n.parse::<usize>().map_err(|_| SqlError::at("22023", String::from("parameter number too large"), position))?;
                return self.node(ExprKind::Param(index), position);
            }
            TokenKind::LParen => {
                self.bump();
                if self.query_start() || self.parenthesised_query() == Some(true) {
                    let q = self.subquery()?;
                    return self.node(ExprKind::Scalar(q), position);
                }
                let inner = self.expr()?;
                if self.is(&TokenKind::Comma) {
                    let mut args = vec![inner];
                    while self.eat(&TokenKind::Comma) { args.push(self.expr()?); }
                    self.expect(&TokenKind::RParen)?;
                    return self.node(ExprKind::Function { name:"row".to_string(),args,star:false,distinct:false,builtin:false },position);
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
                    let mut args = Vec::new();
                    if text != "current_date" {
                        let start = self.peek_n(1).start;
                        if let Some(p) = self.time_precision()?.first() { args.push(self.node(ExprKind::Number(p.to_string()), start)?); }
                    }
                    return self.node(ExprKind::Function { name: text, args,
                        star: false, distinct: false,builtin:false }, position);
                }
                "current_user" | "session_user" | "user" | "current_role" | "current_catalog" => {
                    self.bump();
                    return self.node(ExprKind::Function { name: text, args: Vec::new(), star: false, distinct: false,builtin:false }, position);
                }
                "current_schema" if self.peek_n(1).kind != TokenKind::LParen => {
                    self.bump();
                    return self.node(ExprKind::Function { name: text, args: Vec::new(), star: false, distinct: false,builtin:false }, position);
                }
                "coalesce" | "nullif" | "greatest" | "least" if self.peek_n(1).kind == TokenKind::LParen => {
                    self.bump();
                    return self.function_call(text, position);
                }
                // PostgreSQL's grammar gives it no argument list.
                "merge_action" if self.peek_n(1).kind == TokenKind::LParen => {
                    self.bump();
                    self.bump();
                    self.expect(&TokenKind::RParen)?;
                    return self.node(ExprKind::Function { name: text, args: Vec::new(), star: false, distinct: false,builtin:false }, position);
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
            if text != "pg_catalog" { return self.function_call(format!("{}\0{}",text,name), position); }
            let mut call = self.function_call(name, position)?;
            written_builtin(&mut call);
            return Ok(call);
        }
        if let Some(call) = self.catalog_call(&text, position)? { return Ok(call); }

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
        // `t.*` is the whole row; its column name is [`WHOLE_ROW`].
        let mut parts = vec![text];
        let mut name = self.column_label()?;
        while name != crate::WHOLE_ROW && self.eat(&TokenKind::Dot) {
            parts.push(name);
            name = self.column_label()?;
        }
        self.node(ExprKind::Column { table: Some(parts.join("\0")), name }, position)
    }

    /// A call of `database.schema.name`, or `None` if the name isn't that long.
    fn catalog_call(&mut self, database: &str, position: usize) -> Result<Option<Expr>, SqlError> {
        let mut dots = 0usize;
        while self.peek_n(dots.saturating_mul(2).saturating_add(1)).kind == TokenKind::Dot { dots = dots.saturating_add(1); }
        if dots < 2 || self.peek_n(dots.saturating_mul(2).saturating_add(1)).kind != TokenKind::LParen { return Ok(None); }
        self.bump();
        let mut parts = Vec::new();
        for _ in 0..dots {
            self.bump();
            parts.push(self.label()?);
        }
        let ([schema, name], true) = (parts.as_slice(), dots == 2) else {
            return Err(SqlError::at("42601", format!("improper qualified name (too many dotted names): {}.{}", database, parts.join(".")), position));
        };
        if self.catalog != Some(database) {
            return Err(SqlError::at("0A000", format!("cross-database references are not implemented: {}.{}.{}", database, schema, name), position));
        }
        if schema != "pg_catalog" { return self.function_call(format!("{}\0{}", schema, name), position).map(Some); }
        let mut call = self.function_call(name.to_string(), position)?;
        written_builtin(&mut call);
        Ok(Some(call))
    }

    /// The part of a column reference after a dot.
    fn column_label(&mut self) -> Result<String, SqlError> {
        if self.is_op("*") {
            self.bump();
            return Ok(String::from(crate::WHOLE_ROW));
        }
        self.label()
    }
}

/// Mark a call that was written `pg_catalog.name`, also under its clauses.
pub(super) fn written_builtin(call: &mut Expr) {
    match &mut call.kind {
        ExprKind::Function { builtin, .. } => *builtin = true,
        ExprKind::Modified(inner, _) => if let ExprKind::Function { builtin, .. } = &mut inner.kind { *builtin = true; },
        _ => {}
    }
}
