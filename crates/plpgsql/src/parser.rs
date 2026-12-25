//! Reuse SQL token boundaries for strings, comments and quoted names.
use super::*;
use sql::lexer::{tokenize, Token, TokenKind as K};
use std::sync::Arc;
mod cursor;

/// The parser's place in a body. (Not an SQL cursor.)
pub struct Cursor<'a> {
    pub src: &'a str,
    tokens: Vec<Token>,
    pub i: usize,
}

impl<'a> Cursor<'a> {
    pub fn new(src: &'a str) -> Result<Self> {
        Ok(Self { src, tokens: tokenize(src)?, i: 0 })
    }

    pub fn at(&self, i: usize) -> usize {
        self.tokens.get(i).map_or(self.src.len(), |t| t.start)
    }

    /// Where the token at `i` ends.
    pub fn end_of(&self, i: usize) -> usize {
        self.tokens.get(i).map_or(self.src.len(), |t| t.end)
    }

    /// Go to the first token at or after the byte `at`.
    pub fn seek(&mut self, at: usize) {
        while self.i < self.tokens.len() && self.at(self.i) < at { self.i = self.i.saturating_add(1); }
    }

    pub fn kind(&self) -> &K {
        self.tokens.get(self.i).map_or(&K::Eof, |t| &t.kind)
    }

    pub fn part(&self, start: usize, end: usize) -> String {
        self.src.get(self.at(start)..self.at(end)).unwrap_or("").trim().to_string()
    }

    pub fn word(&self, n: usize) -> &str {
        let t = match self.tokens.get(self.i.saturating_add(n)) {
            Some(t) => t,
            None => return "",
        };
        match &t.kind {
            K::Word { text, quoted: false } | K::Op(text) => text,
            K::Word { .. } | K::String(_) | K::Number(_) | K::Param(_) => "?",
            K::Eof => "",
            _ => self.src.get(t.start..t.end).unwrap_or(""),
        }
    }

    pub fn bump(&mut self) { self.i = self.i.saturating_add(1); }
    pub fn eat(&mut self, s: &str) -> bool {
        if self.word(0) != s { return false; }
        self.bump();
        true
    }

    pub fn bad(&self) -> SqlError {
        let s = self.part(self.i, self.i.saturating_add(1));
        let mut e = if s.is_empty() { err("42601", "syntax error at end of input") }
            else { err("42601", &format!("syntax error at or near \"{}\"", s)) };
        e.position = Some(self.at(self.i));
        e
    }

    pub fn need(&mut self, s: &str) -> Result<()> {
        if self.eat(s) { Ok(()) } else { Err(self.bad()) }
    }

    /// The OID of a large object, which its statements write as a number.
    pub fn large_object_id(&mut self) -> Result<u32> {
        let found = match self.kind() {
            K::Number(n) => n.parse::<u32>().ok(),
            _ => None,
        };
        let id = found.ok_or_else(|| self.bad())?;
        self.bump();
        Ok(id)
    }

    pub fn id(&mut self) -> Result<String> {
        let s = match self.kind() {
            K::Word { text, .. } => text.clone(),
            K::Param(n) => format!("${}", n),
            _ => return Err(self.bad()),
        };
        self.bump();
        Ok(s)
    }

    pub fn qualified(&mut self) -> Result<String> {
        let mut s = self.id()?;
        if self.eat(".") { s = format!("{}.{}", s, self.id()?); }
        Ok(s)
    }

    /// A name that may be written as a string, as in `LANGUAGE 'plpgsql'`.
    pub fn name_or_string(&mut self) -> Result<String> {
        if let K::String(_) = self.kind() { return self.string(); }
        self.id()
    }

    pub fn string(&mut self) -> Result<String> {
        if let K::String(s) = self.kind() {
            let v = s.clone();
            self.bump();
            return Ok(v);
        }
        Err(self.bad())
    }

    /// Ignore delimiters within SQL CASE and nested expressions.
    pub fn until(&mut self, stops: &[&str]) -> String {
        let start = self.i;
        let mut depth = 0usize;
        while self.word(0) != "" {
            let w = self.word(0);
            if depth == 0 && stops.contains(&w) { break; }
            match w {
                "(" | "[" | "case" => depth = depth.saturating_add(1),
                ")" | "]" | "end" => depth = depth.saturating_sub(1),
                _ => {}
            }
            self.bump();
        }
        self.part(start, self.i)
    }

    pub fn expr(&mut self, stops: &[&str]) -> Result<String> {
        let s = self.until(stops);
        if s.is_empty() { Err(self.bad()) } else { Ok(s) }
    }

    fn targets(&mut self) -> Result<Vec<String>> {
        let mut v = vec![self.qualified()?];
        while self.eat(",") { v.push(self.qualified()?); }
        Ok(v)
    }
}

pub struct Program(pub(super) Stmt);
pub(super) type Body = Vec<Stmt>;
pub(super) struct Stmt(pub usize, pub Op);

pub(super) struct Decl {
    pub name: String, pub spec: String, pub constant: bool, pub required: bool, pub init: String,
    /// Set for a cursor declared with its query.
    pub cursor: Option<Arc<Bound>>,
}
/// `CURSOR (args) FOR query`: each argument is a name and a type.
pub(super) struct Bound {
    pub args: Vec<(String, String)>, pub scroll: Option<bool>, pub query: String,
}
pub(super) enum Open {
    Bound(Vec<(Option<String>, String)>),
    Query(Option<bool>, Query),
}
/// The expressions are the counts; `None` is `ALL`.
pub(super) enum Direction {
    Forward(Option<String>),
    Backward(Option<String>),
    Absolute(String),
    Relative(String),
}
pub(super) enum Iter {
    While(String),
    Range(String, bool, String, String, String),
    Query(Vec<String>, Query),
    Array(String, usize, String),
}
#[derive(Default)]
pub(super) struct Query {
    pub text: String, pub dynamic: bool, pub args: Vec<String>,
    pub into: Vec<String>, pub strict: bool,
}
pub(super) enum Subscript {
    Index(String),
    Slice(String, String),
}

pub(super) enum Op {
    Block(String, Vec<Decl>, Body, Vec<(Vec<String>, Body)>),
    Assign(String, Vec<Subscript>, String),
    /// The names, the rest of the path as text, and the value.
    Place(Vec<String>, String, String),
    Branch(Option<String>, Vec<(String, Body)>, Option<Body>),
    Loop(String, Iter, Body),
    Jump(bool, String, String),
    Return(bool, String),
    Sql(Query, bool, bool),
    Diagnostics(bool, Vec<(String, String)>),
    Open(String, Open),
    /// `MOVE` when there are no targets.
    Fetch(String, Direction, Vec<String>),
    Close(String),
    Raise(String),
    Assert(String, String),
    /// `COMMIT` or, with false, `ROLLBACK`; then whether it has `AND CHAIN`.
    End(bool, bool),
    /// `CALL` or a nested `DO`, as text.
    Call(String),
    Null,
}

pub fn parse(src: &str) -> Result<Program> {
    let mut p = Cursor::new(src)?;
    sql::lexer::check_reserved(&p.tokens)?;
    let root = p.statement(0)?;
    if !matches!(root.1, Op::Block(..)) { return Err(p.bad()); }
    p.eat(";");
    p.need("")?;
    Ok(Program(root))
}

impl Cursor<'_> {
    fn body(&mut self, depth: usize) -> Result<Body> {
        let mut body = Vec::new();
        while !matches!(self.word(0), "end" | "else" | "elsif" | "elseif" | "exception" | "when" | "") {
            // There is no empty statement.
            if self.word(0) == ";" { return Err(self.bad()); }
            body.push(self.statement(depth)?);
            self.need(";")?;
        }
        Ok(body)
    }

    fn statement(&mut self, depth: usize) -> Result<Stmt> {
        if depth >= 128 { return Err(err("54001", "stack depth limit exceeded")); }
        let line = self.src.get(..self.at(self.i)).unwrap_or("").bytes().filter(|b| *b == b'\n').count().saturating_add(1);
        let label = if self.eat("<<") { let l = self.id()?; self.need(">>")?; l } else { String::new() };
        Ok(Stmt(line, self.op(depth.saturating_add(1), label)?))
    }

    fn block(&mut self, d: usize, label: String) -> Result<Op> {
        let mut decls = Vec::new();
        if self.eat("declare") {
            while self.word(0) != "begin" {
                let name = self.id()?;
                let constant = self.eat("constant");
                if let Some(cursor) = self.cursor_declaration()? {
                    self.need(";")?;
                    decls.push(Decl { name, spec: "refcursor".to_string(), constant, required: false,
                        init: String::new(), cursor: Some(Arc::from(cursor)) });
                    continue;
                }
                let spec = self.expr(&["not", ":", "=", "default", ";"])?;
                let required = self.eat("not");
                if required { self.need("null")?; }
                let init = if self.eat("default") || self.assignment()? { self.expr(&[";"])? } else { String::new() };
                self.need(";")?;
                decls.push(Decl { name, spec, constant, required, init, cursor: None });
            }
        }
        self.need("begin")?;
        let body = self.body(d)?;
        let mut handlers = Vec::new();
        if self.eat("exception") {
            self.need("when")?;
            loop {
                let mut conditions = Vec::new();
                loop {
                    conditions.push(if self.eat("sqlstate") { self.string()? } else { self.id()? });
                    if !self.eat("or") { break; }
                }
                self.need("then")?;
                handlers.push((conditions, self.body(d)?));
                if !self.eat("when") { break; }
            }
        }
        self.need("end")?;
        if !label.is_empty() { self.eat(&label); }
        Ok(Op::Block(label, decls, body, handlers))
    }

    fn assignment(&mut self) -> Result<bool> {
        if self.eat(":") { self.need("=")?; return Ok(true); }
        Ok(self.eat("="))
    }

    fn branch(&mut self, d: usize) -> Result<Op> {
        let case = self.eat("case");
        let subject = if case {
            let s = self.until(&["when"]);
            self.need("when")?;
            Some(s)
        } else { self.need("if")?; None };
        let mut arms = Vec::new();
        loop {
            let cond = self.expr(&["then"])?;
            self.need("then")?;
            arms.push((cond, self.body(d)?));
            if !(if case { self.eat("when") } else { self.eat("elsif") || self.eat("elseif") }) { break; }
        }
        let other = if self.eat("else") { Some(self.body(d)?) } else { None };
        self.need("end")?;
        self.need(if case { "case" } else { "if" })?;
        Ok(Op::Branch(subject, arms, other))
    }

    fn iteration(&mut self, d: usize, label: String) -> Result<Op> {
        let iter = if self.eat("foreach") {
            let name = self.qualified()?;
            let slice = if self.eat("slice") {
                let n = self.part(self.i,self.i.saturating_add(1)).parse::<usize>().map_err(|_| self.bad())?;
                self.bump();
                n
            } else { 0 };
            self.need("in")?;
            self.need("array")?;
            Iter::Array(name,slice,self.expr(&["loop"])?)
        } else if self.eat("for") {
            let names = self.targets()?;
            self.need("in")?;
            let rev = self.eat("reverse");
            if self.word(0) == "execute" {
                Iter::Query(names, self.dynamic("loop")?)
            } else {
                let lo = self.expr(&["..", "loop"])?;
                if self.eat("..") {
                    let hi = self.expr(&["by", "loop"])?;
                    let by = if self.eat("by") { self.expr(&["loop"])? } else { "1".to_string() };
                    Iter::Range(names.first().cloned().ok_or_else(|| self.bad())?, rev, lo, hi, by)
                } else { Iter::Query(names, Query { text: lo, ..Query::default() }) }
            }
        } else if self.eat("while") { Iter::While(self.expr(&["loop"])?) }
        else { Iter::While("true".to_string()) };
        self.need("loop")?;
        let body = self.body(d)?;
        self.need("end")?;
        self.need("loop")?;
        if !label.is_empty() { self.eat(&label); }
        Ok(Op::Loop(label, iter, body))
    }

    fn dynamic(&mut self, end: &str) -> Result<Query> {
        self.need("execute")?;
        let mut q = Query { text: self.expr(&[end,"into","using"])?, dynamic: true, ..Query::default() };
        loop {
            if self.eat("into") {
                q.strict = self.eat("strict");
                q.into = self.targets()?;
            } else if self.eat("using") {
                loop {
                    q.args.push(self.expr(&[end,",","into"])?);
                    if !self.eat(",") { break; }
                }
            } else { break; }
        }
        Ok(q)
    }

    fn sql(&mut self, ret: bool) -> Result<Op> {
        let perform = self.eat("perform");
        if self.word(0) == "execute" { return Ok(Op::Sql(self.dynamic(";")?, ret, false)); }
        let start = self.i;
        // The INTO of these commands is not the variable list.
        if self.eat("insert") || self.eat("merge") { self.eat("into"); }
        self.until(&["into",";"]);
        let mut q = Query { text: self.part(start, self.i), ..Query::default() };
        if self.eat("into") {
            q.strict = self.eat("strict");
            q.into = self.targets()?;
            q.text = format!("{} {}", q.text, self.until(&[";"]));
        }
        if perform { q.text = format!("SELECT {}", q.text); }
        Ok(Op::Sql(q, ret, perform))
    }

    fn op(&mut self, d: usize, label: String) -> Result<Op> {
        match self.word(0) {
            "declare" | "begin" => self.block(d, label),
            "if" | "case" => self.branch(d),
            "foreach" | "for" | "while" | "loop" => self.iteration(d, label),
            "exit" | "continue" => {
                let exit = self.eat("exit");
                if !exit { self.bump(); }
                let l = if matches!(self.word(0), "when" | ";") { String::new() } else { self.id()? };
                let cond = if self.eat("when") { self.expr(&[";"])? } else { String::new() };
                Ok(Op::Jump(exit, l, cond))
            }
            "return" => {
                self.bump();
                if self.eat("query") { return self.sql(true); }
                let next = self.eat("next");
                Ok(Op::Return(next, self.until(&[";"])))
            }
            "raise" => { self.bump(); Ok(Op::Raise(self.until(&[";"]))) }
            "assert" => {
                self.bump();
                let cond = self.expr(&[",",";"])?;
                let msg = if self.eat(",") { self.expr(&[";"])? } else { String::new() };
                Ok(Op::Assert(cond, msg))
            }
            "get" => {
                self.bump();
                let stacked = self.eat("stacked");
                self.eat("current");
                self.need("diagnostics")?;
                let mut pairs = Vec::new();
                loop {
                    let name = self.qualified()?;
                    if !self.assignment()? { return Err(self.bad()); }
                    pairs.push((name, self.id()?));
                    if !self.eat(",") { break; }
                }
                Ok(Op::Diagnostics(stacked, pairs))
            }
            "null" => { self.bump(); Ok(Op::Null) }
            "open" | "fetch" | "move" | "close" if !matches!(self.word(1), ":" | "=" | "[" | ".") => {
                match self.word(0) {
                    "open" => self.open_statement(),
                    "close" => { self.bump(); Ok(Op::Close(self.qualified()?)) }
                    _ => self.fetch_statement(),
                }
            }
            "commit" | "rollback" if !matches!(self.word(1), ":" | "=" | "[" | ".") => {
                let commit = self.eat("commit");
                if !commit { self.bump(); }
                let mut chain = false;
                if self.eat("and") {
                    chain = !self.eat("no");
                    self.need("chain")?;
                }
                Ok(Op::End(commit, chain))
            }
            "call" | "do" if !matches!(self.word(1), ":" | "=" | "[" | ".") => {
                let text = self.until(&[";","into"]);
                if self.word(0) == "into" { Err(self.bad()) } else { Ok(Op::Call(text)) }
            }
            _ if matches!(self.word(1), ":" | "=" | "." | "[") => {
                let start = self.i;
                let target = self.qualified()?;
                let mut subs = Vec::new();
                while self.eat("[") {
                    let lo = self.until(&[":","]"]);
                    if self.eat(":") {
                        subs.push(Subscript::Slice(lo,self.until(&["]"])));
                    } else if lo.is_empty() { return Err(self.bad()); }
                    else { subs.push(Subscript::Index(lo)); }
                    self.need("]")?;
                }
                if self.word(0) == "." {
                    // More than a field or an element: a path of both.
                    self.i = start;
                    let mut names = vec![self.id()?];
                    while self.eat(".") { names.push(self.id()?); }
                    let path = self.until(&[":","=",";"]);
                    if !self.assignment()? { return Err(self.bad()); }
                    return Ok(Op::Place(names, path, self.expr(&[";"])?));
                }
                if !self.assignment()? { return Err(self.bad()); }
                Ok(Op::Assign(target, subs, self.expr(&[";"])?))
            }
            _ => self.sql(false),
        }
    }
}
