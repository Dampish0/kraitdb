//! A recursive-descent parser for the SQL that M1 supports, with PostgreSQL's operator
//! precedence and keyword rules.
//!
//! Recursion is bounded twice: `MAX_NESTING` limits how deeply the parser itself recurses (each
//! level is about fourteen stack frames), and `MAX_HEIGHT` limits the height of the trees it
//! builds, since long operator chains like `1+1+...` are parsed by loops but evaluated and
//! dropped recursively.

mod cursor;
mod notify;
mod partition;
mod ddl;
mod define;
mod dml;
mod explain;
mod expr;
mod json;
mod xml;
mod query;
mod rule;
mod schema;
pub use rule::{rule_command, RuleCommand, RuleDef, RuleEvent};
mod interval;
mod statistics;

use crate::ast::*;
use crate::lexer::{check_reserved, tokenize, Token, TokenKind};
use types::{codes, SqlError};

/// How deeply parentheses, function calls, `CASE`, `NOT` and unary operators may nest.
pub const MAX_NESTING: usize = 200;
/// The tallest expression tree the parser builds.
pub const MAX_HEIGHT: usize = 1000;
/// How deeply queries nest in each other.
pub const MAX_QUERIES: usize = 128;
/// The longest chain of set operations.
pub const MAX_CHAIN: usize = 500;
/// The tallest expressions of a query and those of the queries inside it,
/// added up. A subquery is a leaf to `MAX_HEIGHT`, but not to the code that
/// walks the tree.
pub const MAX_TOTAL: usize = 5000;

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
        "alter" | "analyze" | "analyse" | "call" | "cluster" | "comment" | "copy"
            | "deallocate" | "discard" | "do" | "execute" | "explain" | "grant" | "import"
            | "load" | "lock" | "prepare" | "reassign" | "refresh"
            | "reindex" | "release" | "reset" | "revoke" | "savepoint" | "security" | "set" | "show" | "truncate"
            | "vacuum"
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
    /// The tallest expression of the current query so far.
    tallest: std::cell::Cell<usize>,
    /// The largest total height among the queries inside the current one.
    below: usize,
    cte_count: usize,
    eof: Token,
    /// The session's database: `db.schema.name` naming it is accepted.
    catalog: Option<&'a str>,
    /// A `SELECT .. INTO` not yet turned into `CREATE TABLE AS`.
    into: Option<IntoTarget>,
    /// `SELECT`s of the statement's own query so far.
    branches: usize,
    /// How many of the `query_depth` levels are parentheses around a branch of
    /// the statement's own query.
    grouped: usize,
    /// [`TableRef::system_columns`] of the statement being parsed.
    system_columns: u8,
    /// The columns of `PARTITION OF` are written without types.
    untyped: bool,
}

struct IntoTarget {
    name: QualifiedName,
    temporary: bool,
    unlogged: bool,
}

fn into_refused(position: usize) -> SqlError {
    SqlError::at(codes::SYNTAX_ERROR, String::from("SELECT ... INTO is not allowed here"), position)
}

impl<'a> Parser<'a> {
    /// `AND [NO] CHAIN` after COMMIT or ROLLBACK; true to chain.
    fn chain(&mut self) -> Result<bool, SqlError> {
        if !self.eat_kw("and") { return Ok(false); }
        let no = self.eat_kw("no");
        self.expect_kw("chain")?;
        Ok(!no)
    }

    // ---- Token helpers ----

    fn peek(&self) -> &Token {
        self.tokens.get(self.pos).unwrap_or(&self.eof)
    }

    /// The global transaction identifier that ends a two-phase statement.
    fn two_phase(&mut self, what: TwoPhase) -> Result<Statement, SqlError> {
        let TokenKind::String(gid) = &self.peek().kind else { return Err(self.unexpected()); };
        let gid = gid.clone();
        self.bump();
        Ok(Statement::TwoPhase(what, gid))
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
        self.tallest.set(self.tallest.get().max(height));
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
            if self.is(&TokenKind::Dot) {
                let mut all = format!("{}.{}.{}", first.name, second, third);
                while self.eat(&TokenKind::Dot) {
                    all.push('.');
                    all.push_str(&self.label()?);
                }
                return Err(SqlError::at(codes::SYNTAX_ERROR,
                    format!("improper qualified name (too many dotted names): {}", all), first.position));
            }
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

    /// `(p)` after the name of a time type: a number without a sign.
    fn time_precision(&mut self) -> Result<Vec<i64>, SqlError> {
        if self.peek().kind == TokenKind::LParen && !matches!(self.peek_n(1).kind, TokenKind::Number(_)) {
            self.bump();
            return Err(self.unexpected());
        }
        self.type_modifiers()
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
                    let mut modifiers = self.type_modifiers()?;
                    // `bit` alone is `bit(1)`; a quoted "bit" has no length.
                    if name == "bit" && modifiers.is_empty() { modifiers.push(1); }
                    (String::from(name), modifiers)
                }
                "timestamp" | "time" => {
                    let modifiers = self.time_precision()?;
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
                "interval" => {
                    let mut modifiers = self.type_modifiers()?;
                    if modifiers.len() > 1 { return Err(self.unexpected()); }
                    if modifiers.is_empty() { modifiers = self.interval_fields()?; }
                    (text, modifiers)
                }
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

    /// The position of `LANGUAGE` in `CREATE [OR REPLACE] [TRUSTED]
    /// [PROCEDURAL] LANGUAGE`, if the statement is one.
    fn language_at(&self) -> Option<usize> {
        let mut at = if self.is_kw_n(1, "or") && self.is_kw_n(2, "replace") { 3 } else { 1 };
        if self.is_kw_n(at, "trusted") { at += 1; }
        if self.is_kw_n(at, "procedural") { at += 1; }
        self.is_kw_n(at, "language").then_some(at)
    }

    /// Without a HANDLER, `CREATE LANGUAGE x` is `CREATE EXTENSION x`, and with
    /// OR REPLACE it is `IF NOT EXISTS`, as in PostgreSQL.
    fn create_language(&mut self) -> Result<Statement, SqlError> {
        let at = self.language_at().ok_or_else(|| self.unexpected())?;
        if self.is_kw_n(at + 2, "handler") { return self.utility(); }
        let skip = self.is_kw_n(1, "or");
        for _ in 0..=at { self.bump(); }
        let name = self.col_id()?.name;
        Ok(Statement::Extension { create: true, names: vec![name], skip, schema: None, cascade: false, alter: false, version: None })
    }

    // ---- Statements ----

    fn setting_value(&mut self, name: &str) -> Result<String,SqlError> {
        let sign = if self.is_op("-") { self.bump(); "-" } else if self.is_op("+") { self.bump(); "+" } else { "" };
        let value = self.copy_value()?;
        // Each item of a list of names is one name, whatever it contains.
        let listed = matches!(name,"search_path"|"temp_tablespaces"|"local_preload_libraries"|"session_preload_libraries");
        let plain = value.bytes().enumerate().all(|(i,b)| b.is_ascii_lowercase() || b == b'_' || i > 0 && b.is_ascii_digit());
        if listed && (value.is_empty() || !plain) { return Ok(format!("\"{}\"", value.replace('"', "\"\""))); }
        Ok(format!("{}{}",sign,value))
    }

    /// The modes of SET TRANSACTION, as assignments separated by `;`.
    fn transaction_modes(&mut self, prefix: &str) -> Result<String,SqlError> {
        let mut out = Vec::new();
        loop {
            let (name,value) = if self.eat_kw("isolation") {
                self.expect_kw("level")?;
                ("isolation",if self.eat_kw("serializable") { "serializable" }
                    else if self.eat_kw("repeatable") { self.expect_kw("read")?; "repeatable read" }
                    else {
                        self.expect_kw("read")?;
                        if self.eat_kw("uncommitted") { "read uncommitted" } else { self.expect_kw("committed")?; "read committed" }
                    })
            } else if self.eat_kw("read") {
                ("read_only",if self.eat_kw("write") { "off" } else { self.expect_kw("only")?; "on" })
            } else if self.eat_kw("not") { self.expect_kw("deferrable")?; ("deferrable","off") }
            else { self.expect_kw("deferrable")?; ("deferrable","on") };
            out.push(format!("{}transaction_{}={}",prefix,name,value));
            // The commas are optional.
            if !self.eat(&TokenKind::Comma) && (self.at_eof() || self.is(&TokenKind::Semicolon)) { return Ok(out.join(";")); }
        }
    }

    fn setting(&mut self) -> Result<Statement,SqlError> {
        let mut command = self.label()?;
        let dotted = matches!(self.peek_n(1).kind,TokenKind::Dot);
        if command == "set" {
            if self.is_kw("session") && self.is_kw_n(1,"characteristics") {
                self.bump(); self.bump();
                self.expect_kw("as")?;
                self.expect_kw("transaction")?;
                let modes = self.transaction_modes("default_")?;
                return Ok(Statement::Setting { command, name: "characteristics".to_string(), value: Some(modes) });
            }
            if !dotted && self.eat_kw("local") { command = "set local".to_string(); }
            else if !dotted && !self.is_kw_n(1,"authorization") { self.eat_kw("session"); }
            if self.is_kw("transaction") && !dotted {
                self.bump();
                if self.is_kw("snapshot") { return Err(unsupported("SET TRANSACTION SNAPSHOT",self.start())); }
                let modes = self.transaction_modes("")?;
                return Ok(Statement::Setting { command, name: "transaction".to_string(), value: Some(modes) });
            }
        }
        let set = command != "show" && command != "reset";
        let mut spaced = true;
        let name = if self.is_kw("time") && self.is_kw_n(1,"zone") { self.bump(); self.bump(); "timezone".to_string() }
            else if self.is_kw("session") && self.is_kw_n(1,"authorization") { self.bump(); self.bump(); "session_authorization".to_string() }
            else if self.is_kw("role") && !self.is_kw_n(1,"to") && !matches!(&self.peek_n(1).kind,TokenKind::Op(o) if o == "=") { self.bump(); "role".to_string() }
            else if set && self.is_kw("names") {
                // `SET NAMES` alone is the default.
                self.bump();
                if self.is(&TokenKind::Semicolon) || self.is(&TokenKind::Eof) {
                    return Ok(Statement::Setting { command, name: "client_encoding".to_string(), value: None });
                }
                "client_encoding".to_string()
            } else if set && self.is_kw("xml") && self.is_kw_n(1,"option") {
                self.bump();
                self.bump();
                let word = self.label()?.to_ascii_lowercase();
                if !matches!(word.as_str(),"document" | "content") { return Err(self.unexpected()); }
                return Ok(Statement::Setting { command, name: "xmloption".to_string(), value: Some(word) });
            } else if !set && self.is_kw("transaction") {
                self.bump();
                self.expect_kw("isolation")?;
                self.expect_kw("level")?;
                "transaction_isolation".to_string()
            } else {
                spaced = false;
                let mut n = self.label()?.to_ascii_lowercase();
                // Custom settings such as app.user_id.
                while self.eat(&TokenKind::Dot) { n.push('.'); n.push_str(&self.label()?.to_ascii_lowercase()); }
                n
            };
        if !set { return Ok(Statement::Setting { command, name, value: None }); }
        if !spaced {
            if self.is_op("=") { self.bump(); } else { self.expect_kw("to")?; }
        }
        if self.eat_kw("default") || spaced && name == "timezone" && self.eat_kw("local") {
            return Ok(Statement::Setting { command, name, value: None });
        }
        let mut value = self.setting_value(&name)?;
        while self.eat(&TokenKind::Comma) {
            if !matches!(name.as_str(),"search_path"|"datestyle"|"temp_tablespaces"|"createrole_self_grant"|"log_destination"
                |"local_preload_libraries"|"session_preload_libraries"|"wal_consistency_checking") {
                return Err(SqlError::new("22023",format!("SET {} takes only one argument",name)));
            }
            value.push_str(", ");
            value.push_str(&self.setting_value(&name)?);
        }
        Ok(Statement::Setting { command, name, value: Some(value) })
    }

    /// `SELECT .. INTO t` is `CREATE TABLE t AS SELECT ..`; anywhere but at
    /// the top of a query statement PostgreSQL refuses it.
    fn apply_into(&mut self, statement: Statement) -> Result<Statement, SqlError> {
        if let Statement::Prepare(name, types, inner) = statement {
            return Ok(Statement::Prepare(name, types, Box::new(self.apply_into(*inner)?)));
        }
        if let Statement::Explain(e) = statement {
            let Explain { analyze, timing, summary, generic, format, statement } = *e;
            let statement = self.apply_into(statement)?;
            return Ok(Statement::Explain(Box::new(Explain { analyze, timing, summary, generic, format, statement })));
        }
        let Some(target) = self.into.take() else { return Ok(statement) };
        let Statement::Select(query) = statement else { return Err(into_refused(target.name.position)) };
        let table = CreateTable { unlogged: target.unlogged, name: target.name, into: true, ..CreateTable::default() };
        let action = if target.temporary { Some(OnCommit::Preserve) } else { None };
        Ok(Statement::TableAs(table, action, Vec::new(), Box::new(query), true))
    }

    /// Whether the statement ahead has a word that names a system column.
    fn names_system_columns(&self) -> u8 {
        let mut found = 0;
        let mut open = 0usize;
        for token in self.tokens.iter().skip(self.pos) {
            match &token.kind {
                TokenKind::LParen => open = open.saturating_add(1),
                TokenKind::RParen => open = open.saturating_sub(1),
                TokenKind::Semicolon if open == 0 => break,
                TokenKind::Word { text, .. } => match text.as_str() {
                    "ctid" => return 2,
                    "xmin" | "xmax" | "cmin" | "cmax" | "tableoid" => found = 1,
                    _ => {}
                },
                _ => {}
            }
        }
        found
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
            "create" | "alter" | "drop" | "comment" if self.starts_rule() => self.rule_statement(),
            "reindex" => self.reindex(),
            "cluster" => self.cluster(),
            "set" if self.is_kw_n(1,"constraints") => {
                self.bump(); self.bump();
                let mut ids = Vec::new();
                if !self.eat_kw("all") {
                    loop {
                        // PostgreSQL finds another database's name later, without its place.
                        ids.push(self.qualified_name().map_err(|mut e| {
                            if e.code == codes::FEATURE_NOT_SUPPORTED { e.position = None; }
                            e
                        })?);
                        if !self.eat(&TokenKind::Comma) { break; }
                    }
                }
                let deferred = self.eat_kw("deferred");
                if !deferred { self.expect_kw("immediate")?; }
                Ok(Statement::SetConstraints(ids,deferred))
            }
            "grant" | "revoke" | "reassign" => self.utility(),
            "create" | "alter" | "drop" if matches!(self.keyword_n(1),Some("role"|"user"|"group"|"policy"|"owned"|"default"|"database")) => self.utility(),
            "alter" if self.keyword_n(1) == Some("large") => self.utility(),
            "alter" if self.is_kw_n(1,"table") && (2..9).any(|n| self.is_kw_n(n,"row") && self.is_kw_n(n+1,"level")) => self.utility(),
            "set" | "show" | "reset" => self.setting(),
            "call" => { self.bump(); self.expr().map(Statement::Call) }
            "refresh" => {
                self.bump();
                self.expect_kw("materialized")?;
                self.expect_kw("view")?;
                let concurrent = self.eat_kw("concurrently");
                let name = self.qualified_name()?;
                Ok(Statement::Refresh(name,concurrent,self.with_data()?))
            }
            "create" | "alter" | "drop" if self.is_kw_n(1,"text") && self.is_kw_n(2,"search") && self.is_kw_n(3,"configuration") => self.utility(),
            "create" | "alter" | "drop" if self.is_kw_n(1,"text") && self.is_kw_n(2,"search") =>
                Err(unsupported("changing text search parsers, templates or dictionaries", position)),
            "create" | "alter" if matches!(self.keyword_n(1),Some("domain"|"type")) => self.type_ddl(),
            "do" => self.utility(),
            "create" if self.language_at().is_some() => self.create_language(),
            "drop" if self.is_kw_n(1, "language") || self.is_kw_n(1, "procedural") && self.is_kw_n(2, "language") => self.utility(),
            "create" if (self.is_kw_n(1,"constraint") && self.is_kw_n(2,"trigger")) ||
                (self.is_kw_n(1,"or") && self.is_kw_n(3,"constraint") && self.is_kw_n(4,"trigger")) => self.utility(),
            "create" | "drop" if matches!(self.keyword_n(if self.is_kw_n(1, "or") { 3 } else { 1 }),
                Some("function" | "procedure" | "routine" | "trigger" | "aggregate" | "operator" | "cast" | "collation")) => self.utility(),
            "create" | "alter" | "drop" if self.is_kw_n(1,"event") && self.is_kw_n(2,"trigger") => self.utility(),
            "create" | "drop" if self.is_kw_n(1,"access") && self.is_kw_n(2,"method") => self.utility(),
            "alter" if matches!(self.keyword_n(1),Some("function"|"procedure"|"routine"|"trigger"|"aggregate"|"operator"|"collation")) => self.utility(),
            "alter" if self.is_kw_n(1, "table") && (2..7).any(|n| matches!(self.keyword_n(n), Some("enable" | "disable"))) => self.utility(),
            "copy" => self.copy_statement(),
            "prepare" if self.keyword_n(1) == Some("transaction") && matches!(self.peek_n(2).kind, TokenKind::String(_)) => {
                self.bump();
                self.bump();
                self.two_phase(TwoPhase::Prepare)
            }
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
                if !matches!(self.keyword(), Some("select" | "with" | "insert" | "delete" | "update" | "merge" | "table")) {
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
            "discard" => {
                self.bump();
                let what = match self.keyword() {
                    Some("all") => Discard::All,
                    Some("plans") => Discard::Plans,
                    Some("sequences") => Discard::Sequences,
                    Some("temp" | "temporary") => Discard::Temp,
                    _ => return Err(self.unexpected()),
                };
                self.bump();
                Ok(Statement::Discard(what))
            }
            "select" => self.select().map(Statement::Select),
            "declare" => self.declare_cursor(),
            "listen" => self.listen_statement(),
            "unlisten" => self.unlisten_statement(),
            "notify" => self.notify_statement(),
            "fetch" | "move" => self.fetch_cursor(word == "move"),
            "close" => self.close_cursor(),
            "table" => self.select().map(Statement::Select),
            "insert" => self.insert().map(Statement::Insert),
            "update" => self.update().map(Statement::Update),
            "delete" => self.delete().map(Statement::Delete),
            "merge" => self.merge().map(Statement::Merge),
            "lock" => {
                self.bump();
                self.eat_kw("table");
                let mut names = Vec::new();
                loop {
                    let only = self.eat_kw("only");
                    let paren = only && self.eat(&TokenKind::LParen);
                    names.push((self.qualified_name()?, only));
                    if paren { self.expect(&TokenKind::RParen)?; }
                    if !only && self.is_op("*") { self.bump(); }
                    if !self.eat(&TokenKind::Comma) { break; }
                }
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
            "comment" => Ok(match self.utility()? {
                Statement::Routine(text) => Statement::Comment(text),
                other => other,
            }),
            "create" => self.create(),
            "alter" => self.alter(),
            "truncate" => {
                self.bump();
                self.eat_kw("table");
                let mut names = Vec::new();
                let mut only = Vec::new();
                loop {
                    let alone = self.eat_kw("only");
                    let paren = alone && self.eat(&TokenKind::LParen);
                    names.push(self.qualified_name()?);
                    if paren { self.expect(&TokenKind::RParen)?; }
                    if !alone && self.is_op("*") { self.bump(); }
                    only.push(alone);
                    if !self.eat(&TokenKind::Comma) { break; }
                }
                let restart = self.eat_kw("restart");
                if restart || self.eat_kw("continue") { self.expect_kw("identity")?; }
                let cascade = self.eat_kw("cascade");
                if !cascade { self.eat_kw("restrict"); }
                Ok(Statement::Truncate(names, restart, cascade, only))
            }
            "vacuum" | "analyze" | "analyse" => self.maintenance(word == "vacuum"),
            "drop" => self.drop(),
            "explain" => self.explain(),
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
            "commit" if self.keyword_n(1) == Some("prepared") => {
                self.bump();
                self.bump();
                self.two_phase(TwoPhase::Commit)
            }
            "rollback" if self.keyword_n(1) == Some("prepared") => {
                self.bump();
                self.bump();
                self.two_phase(TwoPhase::Rollback)
            }
            "commit" | "end" => {
                self.bump();
                if !self.eat_kw("work") {
                    self.eat_kw("transaction");
                }
                Ok(if self.chain()? { Statement::Chain(true) } else { Statement::Commit })
            }
            "checkpoint" => {
                self.bump();
                Ok(Statement::Checkpoint)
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
                Ok(if self.chain()? { Statement::Chain(false) } else { Statement::Rollback })
            }
            "values" => self.select().map(Statement::Select),
            "with" => {
                let ctes = self.with_list(true)?;
                let body = match self.keyword() {
                    Some("insert"|"update"|"delete"|"merge") => self.statement()?,
                    _ if ctes.iter().all(|c|c.change.is_none()) => return self.select_tail(ctes).map(Statement::Select),
                    _ => Statement::Select(self.select_tail(Vec::new())?),
                };
                Ok(Statement::With(ctes,Box::new(body)))
            }
            w if is_unsupported_statement(w) => Err(unsupported(&w.to_ascii_uppercase(), position)),
            _ => Err(self.unexpected()),
        }
    }
}

/// Parses a query string into statements. Empty statements (`;;`) are skipped, so an empty
/// query gives an empty list. As in PostgreSQL, a syntax error anywhere fails the whole string.
pub fn parse(src: &str) -> Result<Vec<Statement>, SqlError> {
    parse_in(src, None)
}

/// Like `parse`, for the source of a stored definition: it may name objects
/// by OID, which `parse` refuses. Never for text that a user can write.
pub fn parse_stored(src: &str) -> Result<Vec<Statement>, SqlError> {
    Ok(statements(src, tokenize(src)?, None)?.into_iter().map(|(_, s)| s).collect())
}

/// A query for the value of the variable `name`, or of the field `name` of
/// `row`, with the part at `path` replaced by the expression `value`.
pub fn parse_place(row: Option<&str>, name: &str, path: &str, value: &str) -> Result<Select, SqlError> {
    let wrong = || SqlError::new("42601", "syntax error in assignment".to_string());
    let text = format!("UPDATE a SET \"{}\"{} = {}", row.unwrap_or(name).replace('"', "\"\""), path, value);
    let mut statements = parse(&text)?.into_iter();
    let (Some(Statement::Update(mut update)), None) = (statements.next(), statements.next()) else { return Err(wrong()); };
    if !update.from.is_empty() || update.filter.is_some() || update.assignments.len() != 1 { return Err(wrong()); }
    let mut expr = update.assignments.pop().ok_or_else(wrong)?.value;
    if let ExprKind::Function { args, .. } = &mut expr.kind {
        if let Some(ExprKind::Column { table, name: column }) = args.first_mut().map(|a| &mut a.kind) {
            *table = row.map(str::to_string);
            *column = name.to_string();
        }
    }
    Ok(Select { items: vec![SelectItem::Expr { expr, alias: None }], ..Select::default() })
}

/// Like `parse`, for a session connected to `catalog`: a three-part name
/// whose first part is that database resolves as `schema.name`.
pub fn parse_in<'a>(src: &'a str, catalog: Option<&'a str>) -> Result<Vec<Statement>, SqlError> {
    Ok(located(src, catalog)?.into_iter().map(|(_, s)| s).collect())
}

/// As `parse`, each statement with the offset of its first word.
pub fn parse_located(src: &str) -> Result<Vec<(usize, Statement)>, SqlError> {
    located(src, None)
}

fn located<'a>(src: &'a str, catalog: Option<&'a str>) -> Result<Vec<(usize, Statement)>, SqlError> {
    let tokens = tokenize(src)?;
    check_reserved(&tokens)?;
    statements(src, tokens, catalog)
}

fn statements<'a>(src: &'a str, tokens: Vec<Token>, catalog: Option<&'a str>) -> Result<Vec<(usize, Statement)>, SqlError> {
    let eof = Token { kind: TokenKind::Eof, start: src.len(), end: src.len() };
    let mut parser = Parser { src, tokens, pos: 0, depth: 0, query_depth: 0, tallest: std::cell::Cell::new(0), below: 0, cte_count: 0, eof, catalog, into: None, branches: 0, grouped: 0, system_columns: 0, untyped: false };
    let mut statements = Vec::new();
    loop {
        while parser.eat(&TokenKind::Semicolon) {}
        if parser.at_eof() {
            return Ok(statements);
        }
        parser.cte_count = 0;
        parser.branches = 0;
        parser.system_columns = parser.names_system_columns();
        let start = parser.tokens.get(parser.pos).map_or(src.len(), |t| t.start);
        let statement = parser.statement()?;
        let mut statement = parser.apply_into(statement)?;
        if let Statement::DeclareCursor(c) = &mut statement { c.source = src.to_string(); }
        statements.push((start, statement));
        if !parser.eat(&TokenKind::Semicolon) && !parser.at_eof() {
            return Err(parser.unexpected());
        }
    }
}

/// PL declarations use the same modifiers, array syntax and temporal names as SQL.
pub fn parse_type(src: &str) -> Result<TypeName, SqlError> {
    let tokens = tokenize(src)?;
    check_reserved(&tokens)?;
    let eof = Token { kind: TokenKind::Eof, start: src.len(), end: src.len() };
    let mut parser = Parser { src, tokens, pos: 0, depth: 0, query_depth: 0, tallest: std::cell::Cell::new(0), below: 0, cte_count: 0, eof, catalog: None, into: None, branches: 0, grouped: 0, system_columns: 0, untyped: false };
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
        assert!(show(&expr("@ a - b * 2 | c")) == "((@(a - (b * 2))) | c)");
        assert!(show(&expr("a * ~ b + 1 = c")) == "((a * (~(b + 1))) = c)");
        assert!(show(&expr("- @ a + 1")) == "(-(@(a + 1)))");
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
        for word in ["AND", "OR"] {
            let long = format!("SELECT a = 1{}", format!(" {} a = 2", word).repeat(MAX_HEIGHT * 5));
            assert!(parse(&long).is_ok());
        }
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
        let nested = |n: usize| format!("{}1{}", "SELECT (".repeat(n), ")".repeat(n));
        assert!(parse(&nested(100)).is_ok());
        assert!(err(&nested(MAX_QUERIES + 2)).code == "54001");
        // Each level is short enough, but not all of them together.
        let tall = |n: usize| format!("SELECT {}1{}", "(SELECT ".repeat(n), format!("{})", "+1".repeat(900)).repeat(n));
        assert!(parse(&tall(5)).is_ok());
        assert!(err(&tall(6)).code == "54001");
        // Neighbours don't add up.
        let wide = format!("SELECT {}1", format!("(SELECT 1{}), ", "+1".repeat(900)).repeat(20));
        assert!(parse(&wide).is_ok());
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
