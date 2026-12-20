//! Precedence-climbing SQL/JSON path parser. Bound both nesting and the
//! left spine built by a long flat chain before constructing the tree.
use super::*;

#[derive(Clone, Debug)]
pub struct JsonPath {
    strict: bool,
    expr: Expr,
}

#[derive(Clone, Debug)]
enum Expr {
    Root,
    Current,
    Last,
    Var(String),
    Literal(Jsonb),
    Access(Box<Expr>, Step),
    Unary(String, Box<Expr>),
    Binary(String, Box<Expr>, Box<Expr>),
    Regex(Box<Expr>, String, String),
}

#[derive(Clone, Debug)]
enum Step {
    Field(String),
    Members,
    Elements,
    Index(Vec<(Expr, Option<Expr>)>),
    Descend(usize, usize),
    Filter(Box<Expr>),
    Method(String, Vec<i32>),
}

use Expr::*;
use Step::*;

#[derive(PartialEq, Eq, Clone, Copy)]
enum Kind { Word, Symbol, Number, String, End }

struct Token {
    kind: Kind,
    text: String,
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
    filters: usize,
    subscripts: usize,
    remaining: usize,
}

fn syntax(s: &str) -> SqlError {
    if s.is_empty() { err("42601", "syntax error at end of jsonpath input") }
    else { SqlError::new("42601", format!("syntax error at or near \"{}\" of jsonpath input", s)) }
}

fn scan(s: &str) -> Res<Vec<Token>> {
    let mut tokens = Vec::new();
    let mut chars = s.char_indices().peekable();
    while let Some((start, c)) = chars.next() {
        if c.is_whitespace() { continue; }
        let next = chars.peek().map(|p| p.1).unwrap_or('\0');
        let mut kind = Kind::Symbol;
        if c == '/' && next == '*' {
            chars.next();
            let mut star = false;
            loop {
                let (_, ch) = chars.next().ok_or_else(|| syntax(""))?;
                if star && ch == '/' { break; }
                star = ch == '*';
            }
            continue;
        } else if c == '"' {
            kind = Kind::String;
            loop {
                let (_, ch) = chars.next().ok_or_else(|| syntax(""))?;
                if ch == '"' { break; }
                if ch == '\\' { chars.next(); }
            }
        } else if c.is_ascii_digit() || (c == '.' && next.is_ascii_digit()) {
            kind = Kind::Number;
            let mut dot = c == '.';
            let mut exp = false;
            while let Some((_, ch)) = chars.peek().copied() {
                if ch.is_ascii_digit() { chars.next(); }
                else if ch == '.' && !dot && !exp {
                    if !s.get(chars.peek().map(|p| p.0 + 1).unwrap_or(s.len())..)
                        .and_then(|t| t.chars().next()).map(|x| x.is_ascii_digit()).unwrap_or(false) { break; }
                    dot = true;
                    chars.next();
                } else if matches!(ch, 'e' | 'E') && !exp {
                    exp = true;
                    chars.next();
                    if matches!(chars.peek().map(|p| p.1), Some('+' | '-')) { chars.next(); }
                } else { break; }
            }
        } else if c.is_alphabetic() || c == '_' {
            kind = Kind::Word;
            while let Some((_, ch)) = chars.peek() {
                if *ch != '_' && !ch.is_alphanumeric() { break; }
                chars.next();
            }
        } else if matches!((c, next), ('*','*') | ('&','&') | ('|','|') |
                            ('<' | '>' | '=' | '!', '=') | ('<','>')) {
            chars.next();
        }
        let end = chars.peek().map(|p| p.0).unwrap_or(s.len());
        let raw = s.get(start..end).ok_or_else(|| syntax(""))?;
        let text = if kind == Kind::String {
            Jsonb::parse(raw)?.text().ok_or_else(|| syntax(raw))?
        } else { raw.to_string() };
        tokens.push(Token { kind, text });
        if tokens.len() > 4096 { return Err(err("54001", "stack depth limit exceeded")); }
    }
    Ok(tokens)
}

fn precedence(op: &str) -> u8 {
    match op {
        "||" => 1,
        "&&" => 2,
        "==" | "!=" | "<>" | "<" | ">" | "<=" | ">=" | "starts" | "like_regex" | "is" => 3,
        "+" | "-" => 4,
        "*" | "/" | "%" => 5,
        _ => 0,
    }
}

impl Parser {
    fn kind(&self) -> Kind { self.tokens.get(self.pos).map(|t| t.kind).unwrap_or(Kind::End) }

    fn peek(&self) -> &str {
        self.tokens.get(self.pos).map(|t| t.text.as_str()).unwrap_or("")
    }

    fn take(&mut self) -> Res<String> {
        let t = self.tokens.get(self.pos).ok_or_else(|| syntax(""))?;
        self.pos += 1;
        Ok(t.text.clone())
    }

    fn eat(&mut self, s: &str) -> bool {
        if self.kind() == Kind::String || !self.peek().eq_ignore_ascii_case(s) { return false; }
        self.pos += 1;
        true
    }

    fn need(&mut self, s: &str) -> Res<()> {
        if self.eat(s) { Ok(()) } else { Err(syntax(self.peek())) }
    }

    fn string(&mut self) -> Res<String> {
        if self.kind() != Kind::String { return Err(syntax(self.peek())); }
        self.take()
    }

    fn charge(&mut self) -> Res<()> {
        self.remaining = self.remaining.checked_sub(1)
            .ok_or_else(|| err("54001", "stack depth limit exceeded"))?;
        Ok(())
    }

    fn atom(&mut self, d: usize) -> Res<Expr> {
        if self.kind() == Kind::String { return Ok(Literal(node(Str(self.take()?)))); }
        if self.kind() == Kind::Number {
            let text = self.take()?;
            return Ok(Literal(node(Num(Numeric::parse(&text).map_err(|_| syntax(&text))?))));
        }
        let token = self.take()?;
        match token.to_ascii_lowercase().as_str() {
            "$" => {
                if self.kind() == Kind::String || (self.kind() == Kind::Word &&
                    !matches!(self.peek(), "starts" | "like_regex" | "is")) {
                    Ok(Var(self.take()?))
                } else { Ok(Root) }
            }
            "@" if self.filters == 0 => Err(err("42601", "@ is not allowed in root expressions")),
            "@" => Ok(Current),
            "last" if self.subscripts == 0 => Err(err("42601", "LAST is allowed only in array subscripts")),
            "last" => Ok(Last),
            "true" => Ok(Literal(node(Bool(true)))),
            "false" => Ok(Literal(node(Bool(false)))),
            "null" => Ok(Literal(node(Null))),
            "(" | "exists" => {
                let exists = token != "(";
                if exists { self.need("(")?; }
                let x = self.expression(1, d + 1)?;
                self.need(")")?;
                if exists { Ok(Unary("exists".to_string(), Box::new(x))) } else { Ok(x) }
            }
            "+" | "-" | "!" => {
                let x = self.expression(6, d + 1)?;
                if let Literal(Jsonb { v: Num(n), .. }) = &x {
                    if token != "!" { return Ok(Literal(node(Num(if token == "-" { n.neg() } else { n.clone() })))); }
                }
                Ok(Unary(token, Box::new(x)))
            }
            _ => Err(syntax(&token)),
        }
    }

    fn level(&mut self) -> Res<usize> {
        if self.eat("last") { return Ok(usize::MAX); }
        let s = self.take()?;
        s.parse::<u32>().map(|n| n as usize).map_err(|_| syntax(&s))
    }

    fn member(&mut self) -> Res<Step> {
        if self.eat("*") { return Ok(Members); }
        if self.eat("**") {
            if !self.eat("{") { return Ok(Descend(0, usize::MAX)); }
            let lo = self.level()?;
            let hi = if self.eat("to") { self.level()? } else { lo };
            self.need("}")?;
            return Ok(Descend(lo, hi));
        }
        if self.kind() == Kind::String { return Ok(Field(self.take()?)); }
        if self.kind() != Kind::Word { return Err(syntax(self.peek())); }
        let key = self.take()?;
        if !self.eat("(") { return Ok(Field(key)); }
        let name = key.to_ascii_lowercase();
        if !matches!(name.as_str(), "type" | "size" | "double" | "ceiling" | "floor" |
            "abs" | "keyvalue" | "datetime" | "number" | "string" | "boolean" |
            "integer" | "bigint" | "decimal") { return Err(syntax("(")); }
        let mut args = Vec::new();
        if name == "decimal" && self.peek() != ")" {
            loop {
                let minus = self.eat("-");
                if self.kind() != Kind::Number { return Err(syntax(self.peek())); }
                let s = self.take()?;
                let x = s.parse::<i32>().map_err(|_| syntax(&s))?;
                args.push(if minus { x.checked_neg().ok_or_else(|| syntax(&s))? } else { x });
                if args.len() == 2 || !self.eat(",") { break; }
            }
        }
        self.need(")")?;
        Ok(Method(name, args))
    }

    fn index(&mut self, d: usize) -> Res<Step> {
        if self.eat("*") { self.need("]")?; return Ok(Elements); }
        self.subscripts += 1;
        let mut ranges = Vec::new();
        loop {
            let left = self.expression(1, d + 1)?;
            let right = if self.eat("to") { Some(self.expression(1, d + 1)?) } else { None };
            ranges.push((left, right));
            if !self.eat(",") { break; }
        }
        self.subscripts -= 1;
        self.need("]")?;
        Ok(Index(ranges))
    }

    fn expression(&mut self, min: u8, d: usize) -> Res<Expr> {
        depth(d)?;
        self.charge()?;
        let mut x = self.atom(d)?;
        loop {
            let step = if self.eat(".") { Some(self.member()?) }
            else if self.eat("[") { Some(self.index(d)?) }
            else if self.eat("?") {
                self.need("(")?;
                self.filters += 1;
                let test = self.expression(1, d + 1)?;
                self.filters -= 1;
                if !test.predicate() { return Err(syntax(self.peek())); }
                self.need(")")?;
                Some(Filter(Box::new(test)))
            } else { None };
            if let Some(s) = step {
                self.charge()?;
                x = Access(Box::new(x), s);
                continue;
            }
            let mut op = self.peek().to_ascii_lowercase();
            let p = precedence(&op);
            if p < min || self.kind() == Kind::String { break; }
            self.charge()?;
            self.take()?;
            if op == "is" {
                self.need("unknown")?;
                x = Unary("is unknown".to_string(), Box::new(x));
            } else if op == "like_regex" {
                let pattern = self.string()?;
                let flags = if self.eat("flag") { self.string()? } else { String::new() };
                super::pattern::validate(&pattern, &flags)?;
                x = Regex(Box::new(x), pattern, flags);
            } else {
                if op == "starts" { self.need("with")?; op.push_str(" with"); }
                if op == "<>" { op = "!=".to_string(); }
                let y = self.expression(p + 1, d + 1)?;
                x = Binary(op, Box::new(x), Box::new(y));
            }
        }
        Ok(x)
    }
}

impl JsonPath {
    /// Compile once during binding. Evaluate repeatedly against different rows.
    pub fn parse(text: &str) -> Res<Self> {
        let mut p = Parser { tokens: scan(text)?, pos: 0, filters: 0, subscripts: 0, remaining: LIMIT };
        let strict = p.eat("strict");
        if !strict { p.eat("lax"); }
        let expr = p.expression(1, 0)?;
        if p.kind() != Kind::End { return Err(syntax(p.peek())); }
        Ok(Self { strict, expr })
    }
}

impl Expr {
    fn predicate(&self) -> bool {
        match self {
            Unary(op, _) => matches!(op.as_str(), "exists" | "!" | "is unknown"),
            Binary(op, _, _) => precedence(op) <= 3,
            Regex(_, _, _) => true,
            _ => false,
        }
    }
}

fn level_text(n: usize) -> String {
    if n == usize::MAX { "last".to_string() } else { n.to_string() }
}

impl Step {
    fn print(&self, out: &mut String) {
        match self {
            Field(k) => { out.push('.'); quote(out, k); }
            Members => out.push_str(".*"),
            Elements => out.push_str("[*]"),
            Index(ranges) => {
                out.push('[');
                for (i, (lo, hi)) in ranges.iter().enumerate() {
                    if i != 0 { out.push(','); }
                    lo.print(out, 0);
                    if let Some(end) = hi { out.push_str(" to "); end.print(out, 0); }
                }
                out.push(']');
            }
            Descend(lo, hi) => {
                out.push_str(".**");
                if *lo != 0 || *hi != usize::MAX {
                    out.push('{');
                    out.push_str(&level_text(*lo));
                    if lo != hi { out.push_str(" to "); out.push_str(&level_text(*hi)); }
                    out.push('}');
                }
            }
            Filter(x) => { out.push_str("?("); x.print(out, 0); out.push(')'); }
            Method(name, args) => {
                out.push('.');
                out.push_str(name);
                out.push('(');
                for (i, n) in args.iter().enumerate() {
                    if i != 0 { out.push(','); }
                    out.push_str(&n.to_string());
                }
                out.push(')');
            }
        }
    }
}

impl Expr {
    fn print(&self, out: &mut String, parent: u8) {
        let p = match self {
            Binary(op, _, _) => precedence(op),
            Regex(_, _, _) => 3,
            Unary(op, _) if op == "-" || op == "+" => 6,
            _ => 8,
        };
        let wrap = p <= parent || (parent == 7 && matches!(self, Literal(Jsonb { v: Num(_), .. })));
        if wrap { out.push('('); }
        match self {
            Root => out.push('$'),
            Current => out.push('@'),
            Last => out.push_str("last"),
            Var(s) => { out.push('$'); quote(out, s); }
            Literal(v) => v.render(out, 0),
            Access(x, s) => { x.print(out, 7); s.print(out); }
            Unary(op, x) => match op.as_str() {
                "!" => { out.push_str("!("); x.print(out, 0); out.push(')'); }
                "exists" => { out.push_str("exists ("); x.print(out, 0); out.push(')'); }
                "is unknown" => { out.push('('); x.print(out, 0); out.push_str(") is unknown"); }
                _ => { out.push_str(op); x.print(out, p); }
            }
            Binary(op, a, b) => {
                a.print(out, p);
                out.push(' ');
                out.push_str(op);
                out.push(' ');
                b.print(out, p);
            }
            Regex(x, pattern, flags) => {
                x.print(out, p);
                out.push_str(" like_regex ");
                quote(out, pattern);
                if !flags.is_empty() { out.push_str(" flag "); quote(out, flags); }
            }
        }
        if wrap { out.push(')'); }
    }
}

impl JsonPath {
    /// Canonical jsonpath_out spelling, including quoted names and implicit lax mode.
    pub fn to_string(&self) -> String {
        let mut out = String::new();
        if self.strict { out.push_str("strict "); }
        self.expr.print(&mut out, 6);
        out
    }
}

mod eval;

// Structural identity for bound constants. SQL has no jsonpath equality operator.
impl PartialEq for JsonPath {
    fn eq(&self, rhs: &Self) -> bool { self.to_string() == rhs.to_string() }
}
