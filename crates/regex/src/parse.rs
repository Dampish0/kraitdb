//! Parse Spencer syntax. Keep quantifier preferences on the tree for submatch dissection.
use crate::{complex, invalid, Result};
use types::SqlError;

const PAREN: &str = "parentheses () not balanced";
const BRACKET: &str = "brackets [] not balanced";
const RANGE: &str = "invalid character range";
const ESC: &str = "invalid escape \\ sequence";
const COUNT: &str = "invalid repetition count(s)";
const OPERAND: &str = "quantifier operand invalid";
const REF: &str = "invalid backreference number";

#[derive(Clone, Copy, PartialEq)]
enum Syntax { Basic, Extended, Advanced, Quote }

#[derive(Clone, Copy)]
pub(crate) struct Flags {
    syntax: Syntax,
    expanded: bool,
    pub fold: bool,
    pub lines: bool,
    pub stop: bool,
    pub global: bool,
}

impl Flags {
    fn option(&mut self, c: char, embedded: bool) -> Result<()> {
        match c {
            'i' => self.fold = true,
            'c' => self.fold = false,
            'g' if !embedded => self.global = true,
            'x' => self.expanded = true,
            't' => self.expanded = false,
            'n' | 'm' | 'p' | 'w' | 's' => {
                self.lines = matches!(c, 'n' | 'm' | 'w');
                self.stop = matches!(c, 'n' | 'm' | 'p');
            }
            'b' => self.syntax = Syntax::Basic,
            // PG17 clears REG_EXTENDED for the external 'e' option as well as 'b'.
            'e' => self.syntax = if embedded { Syntax::Extended } else { Syntax::Basic },
            'q' => self.syntax = Syntax::Quote,
            _ if embedded => return Err(invalid("invalid embedded option")),
            _ => return Err(SqlError::new("22023", format!("invalid regular expression option: \"{}\"", c))),
        }
        Ok(())
    }
}

pub(crate) fn flags(s: &str) -> Result<Flags> {
    let mut f = Flags { syntax: Syntax::Advanced, expanded: false, fold: false,
        lines: false, stop: false, global: false };
    for c in s.chars() { f.option(c, false)?; }
    if f.syntax == Syntax::Quote && (f.expanded || f.lines || f.stop) {
        return Err(invalid("invalid argument to regex function"));
    }
    Ok(f)
}

pub(crate) fn word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn space(c: char) -> bool {
    matches!(c, ' ' | '\n' | '\t' | '\r' | '\x0b' | '\x0c')
}

pub(crate) enum Item {
    Range(char, char),
    Class(String, bool),
}

fn class(name: &str, c: char, fold: bool) -> bool {
    match name {
        "ascii" => c.is_ascii(),
        "alpha" => c.is_ascii_alphabetic(),
        "digit" => c.is_ascii_digit(),
        "alnum" => c.is_ascii_alphanumeric(),
        "blank" => c == ' ' || c == '\t',
        "cntrl" => c <= '\x1f' || c == '\x7f',
        "graph" => c >= '!' && c <= '~',
        "lower" => c.is_ascii_lowercase() || (fold && c.is_ascii_uppercase()),
        "upper" => c.is_ascii_uppercase() || (fold && c.is_ascii_lowercase()),
        "print" => c >= ' ' && c <= '~',
        "punct" => c >= '!' && c <= '~' && !c.is_ascii_alphanumeric(),
        "space" => space(c),
        "word" => word(c),
        "xdigit" => c.is_ascii_hexdigit(),
        _ => false,
    }
}

pub(crate) enum Test {
    Any,
    Char(char),
    Set(Vec<Item>, bool),
}

impl Test {
    pub fn accepts(&self, c: char, f: Flags) -> bool {
        match self {
            Test::Any => !f.stop || c != '\n',
            Test::Char(x) => c == *x || (f.fold && x.to_ascii_lowercase() == c.to_ascii_lowercase()),
            Test::Set(items, neg) => {
                if *neg && f.stop && c == '\n' { return false; }
                for item in items {
                    let found = match item {
                        Item::Range(a, b) => (*a <= c && c <= *b) || (f.fold &&
                            ((*a <= c.to_ascii_lowercase() && c.to_ascii_lowercase() <= *b)
                            || (*a <= c.to_ascii_uppercase() && c.to_ascii_uppercase() <= *b))),
                        Item::Class(s, inv) => class(s, c, f.fold) != *inv,
                    };
                    if found { return !*neg; }
                }
                *neg
            }
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Bounds {
    pub min: usize,
    pub max: Option<usize>,
    pub short: bool,
}

pub(crate) enum Expr {
    Atom(usize),
    Anchor(char),
    Ref(usize),
    Look(usize, bool),
    Group(usize, Box<Expr>),
    Seq(Vec<Expr>),
    Alt(Vec<Expr>),
    Repeat(Box<Expr>, Bounds, bool),
}

impl Expr {
    /// None leaves the preference to the next atom. Fixed {m} inherits its operand.
    pub fn preference(&self) -> Option<bool> {
        match self {
            Expr::Repeat(body, b, fixed) => if *fixed { body.preference() } else { Some(b.short) },
            Expr::Alt(_) => Some(false),
            Expr::Group(_, body) => body.preference(),
            Expr::Seq(parts) => {
                for part in parts {
                    if let Some(p) = part.preference() { return Some(p); }
                }
                None
            }
            _ => None,
        }
    }

    pub fn short(&self) -> bool { self.preference().unwrap_or(false) }

    pub fn captures(&self) -> bool {
        match self {
            Expr::Group(n, body) => *n != 0 || body.captures(),
            Expr::Seq(v) | Expr::Alt(v) => v.iter().any(|e| e.captures()),
            Expr::Repeat(body, _, _) => body.captures(),
            _ => false,
        }
    }
}

pub(crate) struct Parsed {
    pub root: Expr,
    pub tests: Vec<Test>,
    pub looks: Vec<(Expr, bool)>,
    pub flags: Flags,
    pub groups: usize,
    pub group_short: Vec<bool>,
    pub refs: bool,
}

struct Parser {
    src: Vec<char>,
    at: usize,
    f: Flags,
    tests: Vec<Test>,
    looks: Vec<(Expr, bool)>,
    closed: Vec<Option<bool>>,
    refs: bool,
}

pub(crate) fn parse(pattern: &str, options: &str) -> Result<Parsed> {
    if pattern.len() > 32768 { return Err(complex()); }
    let mut p = Parser {
        src: pattern.chars().collect(), at: 0, f: flags(options)?, tests: Vec::new(),
        looks: Vec::new(), closed: Vec::new(), refs: false,
    };
    p.directors()?;
    let root = p.expression(0, false)?;
    if p.peek(0).is_some() { return Err(invalid(PAREN)); }
    Ok(Parsed { root, tests: p.tests, looks: p.looks, flags: p.f,
        groups: p.closed.len(), group_short: p.closed.into_iter().map(|x| x.unwrap_or(false)).collect(),
        refs: p.refs })
}

impl Parser {
    fn peek(&self, offset: usize) -> Option<char> {
        self.src.get(self.at + offset).copied()
    }

    fn next(&mut self) -> Option<char> {
        let c = self.peek(0)?;
        self.at += 1;
        Some(c)
    }

    fn eat(&mut self, token: &str) -> bool {
        let mut len = 0;
        for c in token.chars() {
            if self.peek(len) != Some(c) { return false; }
            len += 1;
        }
        self.at += len;
        true
    }

    fn advanced(&self) -> bool { self.f.syntax == Syntax::Advanced }
    fn basic(&self) -> bool { self.f.syntax == Syntax::Basic }

    fn directors(&mut self) -> Result<()> {
        if self.f.syntax == Syntax::Quote { return Ok(()); }
        if self.eat("***=") {
            self.f.syntax = Syntax::Quote;
            self.f.expanded = false;
        } else if self.eat("***:") {
            self.f.syntax = Syntax::Advanced;
        } else if self.eat("***?") {
            return Err(invalid("invalid regexp (reg version 0.8)"));
        }
        if self.advanced() && self.peek(2).map(|c| c.is_ascii_alphabetic()).unwrap_or(false)
            && self.eat("(?") {
            loop {
                match self.next() {
                    Some(')') => break,
                    Some(c) => self.f.option(c, true)?,
                    None => return Err(invalid("invalid embedded option")),
                }
            }
            if self.f.syntax == Syntax::Quote {
                self.f.expanded = false;
                self.f.lines = false;
                self.f.stop = false;
            }
        }
        Ok(())
    }

    fn skip(&mut self) {
        loop {
            if self.f.expanded && self.peek(0).map(space).unwrap_or(false) {
                self.at += 1;
            } else if self.f.expanded && self.eat("#") {
                while let Some(c) = self.next() { if c == '\n' { break; } }
            } else if self.advanced() && self.eat("(?#") {
                while let Some(c) = self.next() { if c == ')' { break; } }
            } else { break; }
        }
    }

    fn atom(&mut self, test: Test) -> Expr {
        let id = self.tests.len();
        self.tests.push(test);
        Expr::Atom(id)
    }

    fn expression(&mut self, depth: usize, inside: bool) -> Result<Expr> {
        if depth > 64 { return Err(complex()); }
        let mut branches = Vec::new();
        loop {
            let mut parts = Vec::new();
            loop {
                self.skip();
                let c = match self.peek(0) { Some(c) => c, None => break };
                if self.f.syntax == Syntax::Quote {
                    self.at += 1;
                    parts.push(self.atom(Test::Char(c)));
                    continue;
                }
                if self.basic() {
                    if c == '\\' && self.peek(1) == Some(')') { break; }
                } else if c == '|' || (c == ')' && (depth > 0 || self.advanced())) {
                    break;
                }
                let first = parts.is_empty();
                let mut e = self.primary(depth, inside, first)?;
                self.skip();
                if let Some((mut b, fixed)) = self.quantifier()? {
                    if matches!(e, Expr::Anchor(_) | Expr::Look(_, _)) { return Err(invalid(OPERAND)); }
                    if fixed { b.short = e.short(); }
                    // A required repeated capture comes after a prefix whose
                    // preference controls the start of the final iteration.
                    if b.min > 0 && b.max != Some(1) {
                        if let Expr::Group(id, _) = &e {
                            if *id > 0 {
                                if let Some(slot) = self.closed.get_mut(*id - 1) {
                                    *slot = Some(!b.short);
                                }
                            }
                        }
                    }
                    e = Expr::Repeat(Box::new(e), b, fixed);
                }
                parts.push(e);
            }
            branches.push(Expr::Seq(parts));
            if self.basic() || !self.eat("|") { break; }
        }
        if branches.len() == 1 { return branches.pop().ok_or_else(complex); }
        Ok(Expr::Alt(branches))
    }

    fn primary(&mut self, depth: usize, inside: bool, first: bool) -> Result<Expr> {
        let basic = self.basic();
        if self.eat(if basic { "\\(" } else { "(" }) {
            let mut capture = !inside;
            let mut look = None;
            if self.advanced() && self.eat("?") {
                capture = false;
                if !self.eat(":") {
                    let behind = self.eat("<");
                    if self.eat("=") { look = Some((behind, true)); }
                    else if self.eat("!") { look = Some((behind, false)); }
                    else { return Err(invalid(OPERAND)); }
                }
            }
            let mut id = 0;
            if capture {
                self.closed.push(None);
                id = self.closed.len();
                if id > 512 { return Err(complex()); }
            }
            let body = self.expression(depth + 1, inside || look.is_some())?;
            if !self.eat(if basic { "\\)" } else { ")" }) { return Err(invalid(PAREN)); }
            if let Some((behind, positive)) = look {
                let index = self.looks.len();
                self.looks.push((body, behind));
                return Ok(Expr::Look(index, positive));
            }
            if id > 0 {
                if let Some(v) = self.closed.get_mut(id - 1) { *v = Some(body.short()); }
            }
            return Ok(Expr::Group(id, Box::new(body)));
        }
        if self.eat("[[:<:]]") { return Ok(Expr::Anchor('m')); }
        if self.eat("[[:>:]]") { return Ok(Expr::Anchor('M')); }
        if !(basic && first && self.peek(0) == Some('*')) && self.quantifier()?.is_some() {
            return Err(invalid(OPERAND));
        }
        let c = self.next().ok_or_else(complex)?;
        match c {
            '[' => self.bracket(),
            '.' => Ok(self.atom(Test::Any)),
            '^' if !basic || first => Ok(Expr::Anchor(c)),
            '$' if !basic || self.peek(0).is_none() ||
                (self.peek(0) == Some('\\') && self.peek(1) == Some(')')) => Ok(Expr::Anchor(c)),
            '\\' => self.escape(inside),
            _ => Ok(self.atom(Test::Char(c))),
        }
    }

    fn decimal(&mut self) -> usize {
        let mut n = 0usize;
        while let Some(c @ '0'..='9') = self.peek(0) {
            n = (n * 10 + (c as usize - '0' as usize)).min(10000);
            self.at += 1;
        }
        n
    }

    fn quantifier(&mut self) -> Result<Option<(Bounds, bool)>> {
        let basic = self.basic();
        let mut fixed = false;
        let (min, max) = if self.eat("*") { (0, None) }
            else if !basic && self.eat("+") { (1, None) }
            else if !basic && self.eat("?") { (0, Some(1)) }
            else {
                let start = self.at;
                if !self.eat(if basic { "\\{" } else { "{" }) { return Ok(None); }
                self.skip();
                if !matches!(self.peek(0), Some('0'..='9')) && !basic {
                    self.at = start;
                    return Ok(None);
                }
                let m = self.decimal();
                self.skip();
                let n = if self.eat(",") {
                    self.skip();
                    if matches!(self.peek(0), Some('0'..='9')) { Some(self.decimal()) } else { None }
                } else {
                    fixed = true;
                    Some(m)
                };
                self.skip();
                if self.peek(0).is_none() { return Err(invalid("braces {} not balanced")); }
                if !self.eat(if basic { "\\}" } else { "}" }) || m > 255 ||
                    n.map(|v| v < m || v > 255).unwrap_or(false) {
                    return Err(invalid(COUNT));
                }
                (m, n)
            };
        let short = self.advanced() && self.eat("?");
        Ok(Some((Bounds { min, max, short }, fixed)))
    }

    fn escape(&mut self, inside: bool) -> Result<Expr> {
        let c = self.next().ok_or_else(|| invalid(ESC))?;
        if self.advanced() && matches!(c, 'A' | 'Z' | 'm' | 'M' | 'y' | 'Y') {
            return Ok(Expr::Anchor(c));
        }
        if (self.advanced() || self.basic()) && matches!(c, '1'..='9') {
            let at = self.at;
            let mut n = c as usize - '0' as usize;
            if self.advanced() {
                self.at -= 1;
                n = self.decimal();
            }
            if self.at == at || n <= self.closed.len() {
                if inside || self.closed.get(n - 1).copied().flatten().is_none() {
                    return Err(invalid(REF));
                }
                self.refs = true;
                return Ok(Expr::Ref(n));
            }
            self.at = at;
        }
        if !self.advanced() { return Ok(self.atom(Test::Char(c))); }
        match self.escaped_item(c)? {
            Item::Range(x, _) => Ok(self.atom(Test::Char(x))),
            item => Ok(self.atom(Test::Set(vec![item], false))),
        }
    }

    fn escaped_item(&mut self, c: char) -> Result<Item> {
        let x = match c {
            'd' | 'D' | 's' | 'S' | 'w' | 'W' => {
                let name = match c { 'd' | 'D' => "digit", 's' | 'S' => "space", _ => "word" };
                return Ok(Item::Class(String::from(name), c.is_ascii_uppercase()));
            }
            'n' => '\n', 't' => '\t', 'r' => '\r', 'v' => '\x0b', 'f' => '\x0c',
            'a' => '\x07', 'b' => '\x08', 'e' => '\x1b', 'B' => '\\',
            'c' => char::from_u32(self.next().ok_or_else(|| invalid(ESC))? as u32 & 31)
                .ok_or_else(|| invalid(ESC))?,
            '0'..='7' | 'x' | 'u' | 'U' => {
                let (base, max, min) = match c {
                    'x' => (16, 32768, 1),
                    'u' => (16, 4, 4),
                    'U' => (16, 8, 8),
                    _ => { self.at -= 1; (8, 3, 1) }
                };
                let mut n = 0u32;
                let mut len = 0;
                while len < max {
                    let d = match self.peek(0) {
                        Some(ch @ '0'..='9') => ch as u32 - '0' as u32,
                        Some(ch @ 'a'..='f') => ch as u32 - 'a' as u32 + 10,
                        Some(ch @ 'A'..='F') => ch as u32 - 'A' as u32 + 10,
                        _ => break,
                    };
                    if d >= base { break; }
                    n = n.wrapping_mul(base).wrapping_add(d);
                    self.at += 1;
                    len += 1;
                }
                if len < min || n > 0x7ffffffe { return Err(invalid(ESC)); }
                if base == 8 && n > 255 { self.at -= 1; n /= 8; }
                // Non-scalar codes cannot occur in a PostgreSQL text datum.
                char::from_u32(n).unwrap_or('\0')
            }
            _ if c.is_ascii_alphanumeric() => return Err(invalid(ESC)),
            _ => c,
        };
        Ok(Item::Range(x, x))
    }

    fn element(&mut self) -> Result<(Item, bool)> {
        let c = self.next().ok_or_else(|| invalid(BRACKET))?;
        if c == '\\' && self.advanced() {
            let code = self.next().ok_or_else(|| invalid(ESC))?;
            if matches!(code, '1'..='9') { return Err(invalid(ESC)); }
            return Ok((self.escaped_item(code)?, false));
        }
        if c == '[' && matches!(self.peek(0), Some(':' | '.' | '=')) {
            let kind = self.next().ok_or_else(|| invalid(BRACKET))?;
            let mut name = String::new();
            loop {
                let ch = self.next().ok_or_else(|| invalid(BRACKET))?;
                if ch == kind && self.eat("]") { break; }
                name.push(ch);
            }
            if kind == ':' {
                if !matches!(name.as_str(), "alnum" | "alpha" | "ascii" | "blank" | "cntrl" |
                    "digit" | "graph" | "lower" | "print" | "punct" | "space" | "upper" |
                    "word" | "xdigit") {
                    return Err(invalid("invalid character class"));
                }
                return Ok((Item::Class(name, false), true));
            }
            let x = collating(&name).ok_or_else(|| invalid("invalid collating element"))?;
            return Ok((Item::Range(x, x), kind == '='));
        }
        Ok((Item::Range(c, c), false))
    }

    fn bracket(&mut self) -> Result<Expr> {
        let neg = self.eat("^");
        let mut items = Vec::new();
        loop {
            if !items.is_empty() {
                if self.eat("]") { break; }
                if self.peek(0) == Some('-') && self.peek(1) != Some(']') { return Err(invalid(RANGE)); }
            }
            let (item, special) = self.element()?;
            if self.peek(1) != Some(']') && self.eat("-") {
                let (last, other) = self.element()?;
                match (item, last) {
                    (Item::Range(a, _), Item::Range(b, _)) if !special && !other && a <= b =>
                        items.push(Item::Range(a, b)),
                    _ => return Err(invalid(RANGE)),
                }
            } else { items.push(item); }
        }
        Ok(self.atom(Test::Set(items, neg)))
    }
}

/// C collation has single-character elements. Spencer also accepts ASCII names.
fn collating(s: &str) -> Option<char> {
    let mut chars = s.chars();
    let first = chars.next()?;
    if chars.next().is_none() { return Some(first); }
    let names = "NUL SOH STX ETX EOT ENQ ACK BEL BS HT LF VT FF CR SO SI DLE DC1 DC2 DC3 DC4 NAK SYN ETB CAN EM SUB ESC IS4 IS3 IS2 IS1 space exclamation-mark quotation-mark number-sign dollar-sign percent-sign ampersand apostrophe left-parenthesis right-parenthesis asterisk plus-sign comma hyphen-minus period slash zero one two three four five six seven eight nine colon semicolon less-than-sign equals-sign greater-than-sign question-mark commercial-at";
    for (i, name) in names.split(' ').enumerate() {
        if name == s { return char::from_u32(i as u32); }
    }
    match s {
        "alert" => Some('\x07'), "backspace" => Some('\x08'), "tab" => Some('\t'),
        "newline" => Some('\n'), "vertical-tab" => Some('\x0b'), "form-feed" => Some('\x0c'),
        "carriage-return" => Some('\r'), "hyphen" => Some('-'), "full-stop" => Some('.'),
        "solidus" => Some('/'), "left-square-bracket" => Some('['), "backslash" |
        "reverse-solidus" => Some('\\'), "right-square-bracket" => Some(']'),
        "circumflex" | "circumflex-accent" => Some('^'), "underscore" | "low-line" => Some('_'),
        "grave-accent" => Some('`'), "left-brace" | "left-curly-bracket" => Some('{'),
        "vertical-line" => Some('|'), "right-brace" | "right-curly-bracket" => Some('}'),
        "tilde" => Some('~'), "DEL" => Some('\x7f'),
        _ => None,
    }
}
