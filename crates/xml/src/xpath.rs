//! XPath 1.0 over the parsed tree, without the namespace axis and `id()`,
//! which are refused by name. Numbers are written as libxml2 writes them. An
//! expression is short and its nesting limited, and evaluation has a fixed
//! budget of work.

use std::collections::{BTreeMap, BTreeSet};

use crate::{escape, escape_attribute, is_name_char, is_name_start, Attribute, Kind, Node, Tree};

/// Why an expression can't be compiled or evaluated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum XPathError {
    Empty,
    /// Not XPath at all.
    Syntax,
    /// A string literal without its closing quote.
    Unfinished,
    /// PostgreSQL has no way to give a variable a value.
    UndefinedVariable,
    /// A function's argument, or a path's start, is not a node set.
    InvalidType,
    ArgumentCount,
    /// XPath that this subset leaves out, naming the construct.
    Unsupported(String),
    UnknownFunction,
    UnknownPrefix,
    /// Too long, too deeply nested, or more work or output than allowed.
    TooComplex,
}

const TOKENS: usize = 256;
const NESTING: usize = 24;
/// Node visits and string bytes that one evaluation may spend.
const WORK: usize = 20_000_000;

#[derive(Clone, Debug, PartialEq)]
enum Token {
    Slash,
    Slashes,
    Open,
    Close,
    Left,
    Right,
    At,
    Dot,
    Dots,
    Comma,
    Pipe,
    Plus,
    Minus,
    Star,
    Axis,
    Compare(Compare),
    /// A name, `prefix:name` or `prefix:*`.
    Name(String),
    Literal(String),
    Number(f64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Compare { Equal, Differ, Less, LessEqual, Greater, GreaterEqual }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Arithmetic { Add, Subtract, Multiply, Divide, Modulo }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Axis {
    Child, Descendant, DescendantOrSelf, Own, Parent, Attribute, Following, FollowingSibling,
    // Positions on these count backwards from the node.
    Ancestor, AncestorOrSelf, Preceding, PrecedingSibling,
}

#[derive(Clone, Debug, PartialEq)]
enum Test {
    Any,
    Node,
    Text,
    Comment,
    Instruction(Option<String>),
    /// A namespace and, unless any will do, a local name.
    Name(Option<String>, Option<String>),
}

#[derive(Clone, Debug, PartialEq)]
struct Step {
    axis: Axis,
    test: Test,
    predicates: Vec<Expr>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Function {
    Count, Last, Position, Name, LocalName, NamespaceUri, Text, Contains, StartsWith, Not, True, False, Boolean,
    Number, Length, Concat, Normalize, Sum, Floor, Ceiling, Round, Substring, SubstringBefore, SubstringAfter,
    Translate, Lang,
}

#[derive(Clone, Debug, PartialEq)]
enum Expr {
    Or(Vec<Expr>),
    And(Vec<Expr>),
    Compare(Compare, Box<Expr>, Box<Expr>),
    Arithmetic(Arithmetic, Box<Expr>, Box<Expr>),
    Negate(Box<Expr>),
    Union(Vec<Expr>),
    Literal(String),
    Number(f64),
    Call(Function, Vec<Expr>),
    /// Steps from the root, the context node or the nodes of an expression.
    Path { from: Option<Box<Expr>>, absolute: bool, steps: Vec<Step> },
    Filter(Box<Expr>, Vec<Expr>),
}

/// The bytes of the exponent that `text` starts with, if it does. Like
/// libxml2, an exponent may lack its digits; it then is 0.
fn exponent(text: &str) -> usize {
    let Some(digits) = text.strip_prefix(['e', 'E']) else { return 0; };
    let digits = digits.strip_prefix(['+', '-']).unwrap_or(digits);
    let n = digits.find(|c: char| !c.is_ascii_digit()).unwrap_or(digits.len());
    text.len().saturating_sub(digits.len()).saturating_add(n)
}

/// A number of digits, a point and what `exponent` takes.
fn decimal(text: &str) -> Option<f64> {
    let whole = text.strip_suffix(['+', '-']).unwrap_or(text);
    whole.strip_suffix(['e', 'E']).unwrap_or(whole).parse::<f64>().ok()
}

fn tokens(text: &str) -> Result<Vec<Token>, XPathError> {
    let mut out = Vec::new();
    let mut rest = text.trim_start();
    while let Some(c) = rest.chars().next() {
        if out.len() >= TOKENS { return Err(XPathError::TooComplex); }
        let two = |s: &str| rest.starts_with(s);
        let (token, length) = if two("//") { (Token::Slashes, 2) }
            else if two("::") { (Token::Axis, 2) }
            else if two("!=") { (Token::Compare(Compare::Differ), 2) }
            else if two("<=") { (Token::Compare(Compare::LessEqual), 2) }
            else if two(">=") { (Token::Compare(Compare::GreaterEqual), 2) }
            else if two("..") { (Token::Dots, 2) }
            else if c.is_ascii_digit() || c == '.' && rest.chars().nth(1).is_some_and(|d| d.is_ascii_digit()) {
                let n = rest.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(rest.len());
                let n = n.saturating_add(exponent(rest.get(n..).unwrap_or("")));
                let number = rest.get(..n).and_then(decimal).ok_or(XPathError::Syntax)?;
                (Token::Number(number), n)
            } else if c == '"' || c == '\'' {
                let body = rest.get(1..).unwrap_or("");
                let n = body.find(c).ok_or(XPathError::Unfinished)?;
                (Token::Literal(body.get(..n).unwrap_or("").to_string()), n.saturating_add(2))
            } else if is_name_start(c) && c != ':' {
                let part = |s: &str| s.find(|c: char| c == ':' || !is_name_char(c)).unwrap_or(s.len());
                let mut n = part(rest);
                let after = rest.get(n..).unwrap_or("");
                if let Some(local) = after.strip_prefix(':') {
                    if local.starts_with('*') {
                        n = n.saturating_add(2);
                    } else if local.chars().next().is_some_and(|c| c != ':' && is_name_start(c)) {
                        n = n.saturating_add(1).saturating_add(part(local));
                    }
                }
                (Token::Name(rest.get(..n).unwrap_or("").to_string()), n)
            } else {
                let token = match c {
                    '/' => Token::Slash,
                    '(' => Token::Open,
                    ')' => Token::Close,
                    '[' => Token::Left,
                    ']' => Token::Right,
                    '@' => Token::At,
                    '.' => Token::Dot,
                    ',' => Token::Comma,
                    '|' => Token::Pipe,
                    '+' => Token::Plus,
                    '-' => Token::Minus,
                    '*' => Token::Star,
                    '=' => Token::Compare(Compare::Equal),
                    '<' => Token::Compare(Compare::Less),
                    '>' => Token::Compare(Compare::Greater),
                    '$' => return Err(XPathError::UndefinedVariable),
                    _ => return Err(XPathError::Syntax),
                };
                (token, c.len_utf8())
            };
        out.push(token);
        rest = rest.get(length..).unwrap_or("").trim_start();
    }
    Ok(out)
}

struct Compiler<'a> {
    tokens: Vec<Token>,
    at: usize,
    depth: usize,
    namespaces: &'a [(String, String)],
}

impl<'a> Compiler<'a> {
    fn peek(&self) -> Option<&Token> { self.tokens.get(self.at) }
    fn second(&self) -> Option<&Token> { self.tokens.get(self.at.saturating_add(1)) }
    fn bump(&mut self) { self.at = self.at.saturating_add(1); }

    fn eat(&mut self, token: &Token) -> bool {
        let found = self.peek() == Some(token);
        if found { self.bump(); }
        found
    }

    fn word(&mut self, word: &str) -> bool {
        let found = matches!(self.peek(), Some(Token::Name(n)) if n == word);
        if found { self.bump(); }
        found
    }

    fn expect(&mut self, token: &Token) -> Result<(), XPathError> {
        if self.eat(token) { Ok(()) } else { Err(XPathError::Syntax) }
    }

    fn expression(&mut self) -> Result<Expr, XPathError> {
        if self.depth >= NESTING { return Err(XPathError::TooComplex); }
        self.depth = self.depth.saturating_add(1);
        let mut parts = vec![self.conjunction()?];
        while self.word("or") { parts.push(self.conjunction()?); }
        self.depth = self.depth.saturating_sub(1);
        Ok(if parts.len() == 1 { parts.pop().ok_or(XPathError::Syntax)? } else { Expr::Or(parts) })
    }

    fn conjunction(&mut self) -> Result<Expr, XPathError> {
        let mut parts = vec![self.equality()?];
        while self.word("and") { parts.push(self.equality()?); }
        Ok(if parts.len() == 1 { parts.pop().ok_or(XPathError::Syntax)? } else { Expr::And(parts) })
    }

    fn equality(&mut self) -> Result<Expr, XPathError> {
        let mut left = self.relation()?;
        while let Some(Token::Compare(op @ (Compare::Equal | Compare::Differ))) = self.peek() {
            let op = *op;
            self.bump();
            left = Expr::Compare(op, Box::new(left), Box::new(self.relation()?));
        }
        Ok(left)
    }

    fn relation(&mut self) -> Result<Expr, XPathError> {
        let mut left = self.sum()?;
        while let Some(Token::Compare(op)) = self.peek() {
            let op = *op;
            if matches!(op, Compare::Equal | Compare::Differ) { break; }
            self.bump();
            left = Expr::Compare(op, Box::new(left), Box::new(self.sum()?));
        }
        Ok(left)
    }

    fn sum(&mut self) -> Result<Expr, XPathError> {
        let mut left = self.product()?;
        loop {
            let op = match self.peek() {
                Some(Token::Plus) => Arithmetic::Add,
                Some(Token::Minus) => Arithmetic::Subtract,
                _ => return Ok(left),
            };
            self.bump();
            left = Expr::Arithmetic(op, Box::new(left), Box::new(self.product()?));
        }
    }

    fn product(&mut self) -> Result<Expr, XPathError> {
        let mut left = self.unary()?;
        loop {
            let op = match self.peek() {
                Some(Token::Star) => Arithmetic::Multiply,
                Some(Token::Name(n)) if n == "div" => Arithmetic::Divide,
                Some(Token::Name(n)) if n == "mod" => Arithmetic::Modulo,
                _ => return Ok(left),
            };
            self.bump();
            left = Expr::Arithmetic(op, Box::new(left), Box::new(self.unary()?));
        }
    }

    fn unary(&mut self) -> Result<Expr, XPathError> {
        let mut negations = 0usize;
        while self.eat(&Token::Minus) { negations = negations.saturating_add(1); }
        let mut parts = vec![self.path()?];
        while self.eat(&Token::Pipe) { parts.push(self.path()?); }
        let mut out = if parts.len() == 1 { parts.pop().ok_or(XPathError::Syntax)? } else { Expr::Union(parts) };
        if negations > 0 {
            out = Expr::Negate(Box::new(out));
            if negations % 2 == 0 { out = Expr::Negate(Box::new(out)); }
        }
        Ok(out)
    }

    /// Whether a function call or another primary expression starts here,
    /// rather than a step of a path.
    fn primary_ahead(&self) -> bool {
        match self.peek() {
            Some(Token::Open | Token::Literal(_) | Token::Number(_)) => true,
            Some(Token::Name(n)) => self.second() == Some(&Token::Open)
                && !matches!(n.as_str(), "text" | "node" | "comment" | "processing-instruction"),
            _ => false,
        }
    }

    fn path(&mut self) -> Result<Expr, XPathError> {
        let mut steps = Vec::new();
        let mut from = None;
        let mut absolute = false;
        if self.primary_ahead() {
            let mut primary = self.primary()?;
            let predicates = self.predicates()?;
            if !predicates.is_empty() { primary = Expr::Filter(Box::new(primary), predicates); }
            if !matches!(self.peek(), Some(Token::Slash | Token::Slashes)) { return Ok(primary); }
            from = Some(Box::new(primary));
        } else if self.peek() == Some(&Token::Slash) {
            self.bump();
            absolute = true;
            if !self.step_ahead() { return Ok(Expr::Path { from, absolute, steps }); }
            steps.push(self.step()?);
        } else if self.peek() == Some(&Token::Slashes) {
            absolute = true;
        } else {
            steps.push(self.step()?);
        }
        loop {
            if self.eat(&Token::Slashes) {
                steps.push(Step { axis: Axis::DescendantOrSelf, test: Test::Node, predicates: Vec::new() });
            } else if !self.eat(&Token::Slash) {
                break;
            }
            steps.push(self.step()?);
        }
        Ok(Expr::Path { from, absolute, steps })
    }

    fn step_ahead(&self) -> bool {
        matches!(self.peek(), Some(Token::Name(_) | Token::Star | Token::At | Token::Dot | Token::Dots))
    }

    fn primary(&mut self) -> Result<Expr, XPathError> {
        let token = self.peek().cloned();
        self.bump();
        match token {
            Some(Token::Literal(s)) => Ok(Expr::Literal(s)),
            Some(Token::Number(n)) => Ok(Expr::Number(n)),
            Some(Token::Open) => {
                let inner = self.expression()?;
                self.expect(&Token::Close)?;
                Ok(inner)
            }
            Some(Token::Name(name)) => {
                self.expect(&Token::Open)?;
                let mut args = Vec::new();
                if !self.eat(&Token::Close) {
                    loop {
                        args.push(self.expression()?);
                        if !self.eat(&Token::Comma) { break; }
                    }
                    self.expect(&Token::Close)?;
                }
                let n = args.len();
                let (function, fits) = match name.as_str() {
                    "count" => (Function::Count, n == 1),
                    "last" => (Function::Last, n == 0),
                    "position" => (Function::Position, n == 0),
                    "name" => (Function::Name, n <= 1),
                    "local-name" => (Function::LocalName, n <= 1),
                    "namespace-uri" => (Function::NamespaceUri, n <= 1),
                    "string" => (Function::Text, n <= 1),
                    "contains" => (Function::Contains, n == 2),
                    "starts-with" => (Function::StartsWith, n == 2),
                    "not" => (Function::Not, n == 1),
                    "true" => (Function::True, n == 0),
                    "false" => (Function::False, n == 0),
                    "boolean" => (Function::Boolean, n == 1),
                    "number" => (Function::Number, n <= 1),
                    "string-length" => (Function::Length, n <= 1),
                    "concat" => (Function::Concat, n >= 2),
                    "normalize-space" => (Function::Normalize, n <= 1),
                    "sum" => (Function::Sum, n == 1),
                    "floor" => (Function::Floor, n == 1),
                    "ceiling" => (Function::Ceiling, n == 1),
                    "round" => (Function::Round, n == 1),
                    "substring" => (Function::Substring, n == 2 || n == 3),
                    "substring-before" => (Function::SubstringBefore, n == 2),
                    "substring-after" => (Function::SubstringAfter, n == 2),
                    "translate" => (Function::Translate, n == 3),
                    "lang" => (Function::Lang, n == 1),
                    "id" => return Err(XPathError::Unsupported("XPath function id()".to_string())),
                    _ => return Err(XPathError::UnknownFunction),
                };
                if !fits { return Err(XPathError::ArgumentCount); }
                Ok(Expr::Call(function, args))
            }
            _ => Err(XPathError::Syntax),
        }
    }

    fn predicates(&mut self) -> Result<Vec<Expr>, XPathError> {
        let mut out = Vec::new();
        while self.eat(&Token::Left) {
            out.push(self.expression()?);
            self.expect(&Token::Right)?;
        }
        Ok(out)
    }

    fn uri(&self, prefix: &str) -> Result<String, XPathError> {
        if let Some((_, uri)) = self.namespaces.iter().find(|(p, _)| p == prefix) { return Ok(uri.clone()); }
        if prefix == "xml" { return Ok("http://www.w3.org/XML/1998/namespace".to_string()); }
        Err(XPathError::UnknownPrefix)
    }

    fn step(&mut self) -> Result<Step, XPathError> {
        if self.eat(&Token::Dot) { return Ok(Step { axis: Axis::Own, test: Test::Node, predicates: self.predicates()? }); }
        if self.eat(&Token::Dots) { return Ok(Step { axis: Axis::Parent, test: Test::Node, predicates: self.predicates()? }); }
        let mut axis = Axis::Child;
        if self.eat(&Token::At) {
            axis = Axis::Attribute;
        } else if self.second() == Some(&Token::Axis) {
            let Some(Token::Name(name)) = self.peek() else { return Err(XPathError::Syntax); };
            axis = match name.as_str() {
                "child" => Axis::Child,
                "descendant" => Axis::Descendant,
                "descendant-or-self" => Axis::DescendantOrSelf,
                "self" => Axis::Own,
                "parent" => Axis::Parent,
                "attribute" => Axis::Attribute,
                "ancestor" => Axis::Ancestor,
                "ancestor-or-self" => Axis::AncestorOrSelf,
                "following" => Axis::Following,
                "following-sibling" => Axis::FollowingSibling,
                "preceding" => Axis::Preceding,
                "preceding-sibling" => Axis::PrecedingSibling,
                "namespace" => return Err(XPathError::Unsupported("XPath axis namespace".to_string())),
                _ => return Err(XPathError::Syntax),
            };
            self.bump();
            self.bump();
        }
        let token = self.peek().cloned();
        self.bump();
        let test = match token {
            Some(Token::Star) => Test::Any,
            Some(Token::Name(name)) if self.peek() == Some(&Token::Open) => {
                self.bump();
                let mut target = None;
                if name == "processing-instruction" {
                    if let Some(Token::Literal(s)) = self.peek() {
                        target = Some(s.clone());
                        self.bump();
                    }
                }
                self.expect(&Token::Close)?;
                match name.as_str() {
                    "text" => Test::Text,
                    "node" => Test::Node,
                    "comment" => Test::Comment,
                    "processing-instruction" => Test::Instruction(target),
                    _ => return Err(XPathError::Syntax),
                }
            }
            Some(Token::Name(name)) => match name.split_once(':') {
                Some((prefix, local)) => Test::Name(Some(self.uri(prefix)?), (local != "*").then(|| local.to_string())),
                None => Test::Name(None, Some(name)),
            },
            _ => return Err(XPathError::Syntax),
        };
        Ok(Step { axis, test, predicates: self.predicates()? })
    }
}

/// A compiled expression.
#[derive(Clone, Debug, PartialEq)]
pub struct XPath(Expr);

/// `namespaces` pairs a prefix of the expression with its URI.
pub fn compile(text: &str, namespaces: &[(String, String)]) -> Result<XPath, XPathError> {
    if text.is_empty() { return Err(XPathError::Empty); }
    let mut compiler = Compiler { tokens: tokens(text)?, at: 0, depth: 0, namespaces };
    let expr = compiler.expression()?;
    if compiler.at < compiler.tokens.len() { return Err(XPathError::Syntax); }
    Ok(XPath(expr))
}

/// A node of a result: a node of the tree, or (from 1) one of its attributes.
/// The order of the pairs is document order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct NodeRef(pub usize, pub usize);

/// What an expression evaluates to.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Nodes(Vec<NodeRef>),
    Text(String),
    Number(f64),
    Boolean(bool),
}

/// The namespaces that one element declares, and where to look further.
struct Scope {
    element: usize,
    outer: usize,
    /// How many scopes a lookup may have to go through.
    depth: usize,
    declared: BTreeMap<String, String>,
}

/// The tree with its namespaces worked out.
struct Document<'a> {
    tree: &'a Tree,
    /// Scope 0 declares nothing.
    scopes: Vec<Scope>,
    scope_of: Vec<usize>,
}

fn declares(attribute: &Attribute) -> Option<&str> {
    if attribute.name == "xmlns" { return Some(""); }
    attribute.name.strip_prefix("xmlns:")
}

impl<'a> Document<'a> {
    fn new(tree: &'a Tree) -> Self {
        let mut scopes = vec![Scope { element: 0, outer: 0, depth: 0, declared: BTreeMap::new() }];
        let mut scope_of: Vec<usize> = Vec::new();
        for (i, node) in tree.nodes.iter().enumerate() {
            let outer = scope_of.get(node.parent).copied().unwrap_or(0);
            let declared: BTreeMap<String, String> = node.attributes.iter()
                .filter_map(|a| declares(a).map(|p| (p.to_string(), a.value.clone()))).collect();
            if declared.is_empty() {
                scope_of.push(outer);
            } else {
                let depth = scopes.get(outer).map_or(0, |s| s.depth).saturating_add(1);
                scope_of.push(scopes.len());
                scopes.push(Scope { element: i, outer, depth, declared });
            }
        }
        Document { tree, scopes, scope_of }
    }

    fn node(&self, i: usize) -> Option<&'a Node> { self.tree.nodes.get(i) }

    fn depth(&self, i: usize) -> usize {
        self.scope_of.get(i).and_then(|s| self.scopes.get(*s)).map_or(0, |s| s.depth)
    }

    /// The URI that `prefix` stands for at node `i`, and the declaring element.
    fn lookup(&self, i: usize, prefix: &str) -> Option<(&str, usize)> {
        let mut at = self.scope_of.get(i).copied().unwrap_or(0);
        while at != 0 {
            let scope = self.scopes.get(at)?;
            if let Some(uri) = scope.declared.get(prefix) { return Some((uri.as_str(), scope.element)); }
            if scope.outer >= at { break; }
            at = scope.outer;
        }
        None
    }

    fn attribute(&self, n: NodeRef) -> Option<&'a Attribute> { self.node(n.0)?.attributes.get(n.1.checked_sub(1)?) }

    /// The name of an element, attribute or instruction, as written.
    fn name(&self, n: NodeRef) -> &str {
        if n.1 > 0 { return self.attribute(n).map_or("", |a| a.name.as_str()); }
        self.node(n.0).filter(|node| matches!(node.kind, Kind::Element | Kind::Pi)).map_or("", |node| node.name.as_str())
    }

    /// Namespace URI and local name.
    fn expanded(&self, n: NodeRef) -> (Option<&str>, &str) {
        let name = self.name(n);
        if let Some((prefix, local)) = name.split_once(':') {
            if prefix == "xml" { return (Some("http://www.w3.org/XML/1998/namespace"), local); }
            return match self.lookup(n.0, prefix) {
                Some((uri, _)) => (Some(uri), local),
                None => (None, name),
            };
        }
        let default = if n.1 == 0 && self.node(n.0).is_some_and(|node| node.kind == Kind::Element) {
            self.lookup(n.0, "").map(|d| d.0).filter(|uri| !uri.is_empty())
        } else {
            None
        };
        (default, name)
    }
}

struct Machine<'a> {
    document: Document<'a>,
    work: usize,
}

impl<'a> Machine<'a> {
    fn spend(&mut self, amount: usize) -> Result<(), XPathError> {
        self.work = self.work.checked_sub(amount).ok_or(XPathError::TooComplex)?;
        Ok(())
    }

    /// The string value of a node.
    fn string_value(&mut self, n: NodeRef) -> Result<String, XPathError> {
        if n.1 > 0 {
            let value = self.document.attribute(n).map_or("", |a| a.value.as_str()).to_string();
            self.spend(value.len())?;
            return Ok(value);
        }
        let Some(node) = self.document.node(n.0) else { return Ok(String::new()); };
        if !matches!(node.kind, Kind::Root | Kind::Element) {
            self.spend(node.value.len())?;
            return Ok(node.value.clone());
        }
        let mut out = String::new();
        let nodes = self.document.tree.nodes.get(n.0..node.end).unwrap_or(&[]);
        self.spend(nodes.len())?;
        for child in nodes {
            if matches!(child.kind, Kind::Text | Kind::CData) {
                self.spend(child.value.len())?;
                out.push_str(&child.value);
            }
        }
        Ok(out)
    }

    fn text(&mut self, value: Outcome) -> Result<String, XPathError> {
        Ok(match value {
            Outcome::Nodes(nodes) => match nodes.first() {
                Some(n) => self.string_value(*n)?,
                None => String::new(),
            },
            Outcome::Text(s) => s,
            Outcome::Number(n) => number_text(n),
            Outcome::Boolean(b) => String::from(if b { "true" } else { "false" }),
        })
    }

    fn number(&mut self, value: Outcome) -> Result<f64, XPathError> {
        Ok(match value {
            Outcome::Number(n) => n,
            Outcome::Boolean(b) => if b { 1.0 } else { 0.0 },
            other => text_number(&self.text(other)?),
        })
    }

    /// The nodes along `axis` from `n` that pass `test`, in the order of the axis.
    fn select(&mut self, n: NodeRef, axis: Axis, test: &Test) -> Result<Vec<NodeRef>, XPathError> {
        let mut found = Vec::new();
        let Some(node) = self.document.node(n.0) else { return Ok(found); };
        match axis {
            Axis::Own => found.push(n),
            Axis::Parent => if n.1 > 0 { found.push(NodeRef(n.0, 0)) } else if n.0 > 0 { found.push(NodeRef(node.parent, 0)) },
            Axis::Attribute => if n.1 == 0 {
                for (i, a) in node.attributes.iter().enumerate() {
                    if declares(a).is_none() { found.push(NodeRef(n.0, i.saturating_add(1))); }
                }
            },
            Axis::Child => if n.1 == 0 {
                let mut at = n.0.saturating_add(1);
                while at < node.end {
                    found.push(NodeRef(at, 0));
                    let Some(child) = self.document.node(at) else { break; };
                    at = child.end.max(at.saturating_add(1));
                }
            },
            Axis::Descendant | Axis::DescendantOrSelf => {
                if axis == Axis::DescendantOrSelf { found.push(n); }
                if n.1 == 0 { for at in n.0.saturating_add(1)..node.end { found.push(NodeRef(at, 0)); } }
            }
            Axis::Ancestor | Axis::AncestorOrSelf => {
                if axis == Axis::AncestorOrSelf { found.push(n); }
                let mut at = n.0;
                if n.1 > 0 { found.push(NodeRef(at, 0)); }
                while at > 0 {
                    let above = self.document.node(at).map_or(0, |node| node.parent);
                    if above >= at { break; }
                    at = above;
                    found.push(NodeRef(at, 0));
                }
            }
            Axis::Following => for at in node.end..self.document.tree.nodes.len() { found.push(NodeRef(at, 0)); }
            Axis::Preceding => for at in (1..n.0).rev() {
                // An ancestor ends after the node begins.
                if self.document.node(at).is_some_and(|before| before.end <= n.0) { found.push(NodeRef(at, 0)); }
            },
            Axis::FollowingSibling | Axis::PrecedingSibling => if n.1 == 0 && n.0 > 0 {
                let after = axis == Axis::FollowingSibling;
                let end = if after { self.document.node(node.parent).map_or(0, |parent| parent.end) } else { n.0 };
                let mut at = if after { node.end } else { node.parent.saturating_add(1) };
                while at < end {
                    found.push(NodeRef(at, 0));
                    let Some(sibling) = self.document.node(at) else { break; };
                    at = sibling.end.max(at.saturating_add(1));
                }
                if !after { found.reverse(); }
            },
        }
        self.spend(found.len().saturating_add(1))?;
        if axis == Axis::Preceding { self.spend(n.0)?; }
        if matches!(test, Test::Name(..)) {
            let mut lookups = 0usize;
            for m in &found { lookups = lookups.saturating_add(self.document.depth(m.0)); }
            self.spend(lookups)?;
        }
        found.retain(|m| self.passes(*m, axis, test));
        Ok(found)
    }

    fn passes(&self, n: NodeRef, axis: Axis, test: &Test) -> bool {
        let kind = if n.1 > 0 { None } else { self.document.node(n.0).map(|node| node.kind) };
        // What a name test means depends on the axis.
        let principal = if axis == Axis::Attribute { n.1 > 0 } else { kind == Some(Kind::Element) };
        match test {
            Test::Node => true,
            Test::Text => matches!(kind, Some(Kind::Text | Kind::CData)),
            Test::Comment => kind == Some(Kind::Comment),
            Test::Instruction(target) => kind == Some(Kind::Pi) && target.as_ref().is_none_or(|t| t == self.document.name(n)),
            Test::Any => principal,
            Test::Name(uri, local) => principal && {
                let found = self.document.expanded(n);
                found.0 == uri.as_deref() && local.as_ref().is_none_or(|l| l == found.1)
            },
        }
    }

    fn filter(&mut self, mut nodes: Vec<NodeRef>, predicates: &[Expr]) -> Result<Vec<NodeRef>, XPathError> {
        for predicate in predicates {
            let size = nodes.len();
            let mut kept = Vec::new();
            for (i, n) in nodes.into_iter().enumerate() {
                let position = i.saturating_add(1);
                let keep = match self.evaluate(predicate, n, position, size)? {
                    Outcome::Number(wanted) => wanted == position as f64,
                    other => truth(&other),
                };
                if keep { kept.push(n); }
            }
            nodes = kept;
        }
        Ok(nodes)
    }

    fn nodes(&mut self, e: &Expr, context: NodeRef, position: usize, size: usize) -> Result<Vec<NodeRef>, XPathError> {
        match self.evaluate(e, context, position, size)? {
            Outcome::Nodes(nodes) => Ok(nodes),
            _ => Err(XPathError::InvalidType),
        }
    }

    fn evaluate(&mut self, e: &Expr, context: NodeRef, position: usize, size: usize) -> Result<Outcome, XPathError> {
        self.spend(1)?;
        Ok(match e {
            Expr::Literal(s) => {
                self.spend(s.len())?;
                Outcome::Text(s.clone())
            }
            Expr::Number(n) => Outcome::Number(*n),
            Expr::Or(parts) | Expr::And(parts) => {
                let any = matches!(e, Expr::Or(_));
                for part in parts {
                    if truth(&self.evaluate(part, context, position, size)?) == any { return Ok(Outcome::Boolean(any)); }
                }
                Outcome::Boolean(!any)
            }
            Expr::Compare(op, a, b) => {
                let a = self.evaluate(a, context, position, size)?;
                let b = self.evaluate(b, context, position, size)?;
                Outcome::Boolean(self.compare(*op, a, b)?)
            }
            Expr::Arithmetic(op, a, b) => {
                let a = self.evaluate(a, context, position, size)?;
                let a = self.number(a)?;
                let b = self.evaluate(b, context, position, size)?;
                let b = self.number(b)?;
                Outcome::Number(match op {
                    Arithmetic::Add => a + b,
                    Arithmetic::Subtract => a - b,
                    Arithmetic::Multiply => a * b,
                    Arithmetic::Divide => a / b,
                    Arithmetic::Modulo => a % b,
                })
            }
            Expr::Negate(a) => {
                let a = self.evaluate(a, context, position, size)?;
                Outcome::Number(-self.number(a)?)
            }
            Expr::Union(parts) => {
                let mut all = BTreeSet::new();
                for part in parts {
                    let found = self.nodes(part, context, position, size)?;
                    self.spend(found.len())?;
                    all.extend(found);
                }
                Outcome::Nodes(all.into_iter().collect())
            }
            Expr::Filter(primary, predicates) => {
                let nodes = self.nodes(primary, context, position, size)?;
                Outcome::Nodes(self.filter(nodes, predicates)?)
            }
            Expr::Path { from, absolute, steps } => {
                let mut current = match from {
                    Some(from) => self.nodes(from, context, position, size)?,
                    None => vec![if *absolute { NodeRef(0, 0) } else { context }],
                };
                for step in steps {
                    let mut next = BTreeSet::new();
                    for n in current {
                        let found = self.select(n, step.axis, &step.test)?;
                        let found = self.filter(found, &step.predicates)?;
                        self.spend(found.len())?;
                        next.extend(found);
                    }
                    current = next.into_iter().collect();
                }
                Outcome::Nodes(current)
            }
            Expr::Call(function, args) => self.call(*function, args, context, position, size)?,
        })
    }

    fn call(&mut self, function: Function, args: &[Expr], context: NodeRef, position: usize, size: usize)
        -> Result<Outcome, XPathError> {
        let mut values = Vec::new();
        for a in args { values.push(self.evaluate(a, context, position, size)?); }
        let mut values = values.into_iter();
        // Without an argument these look at the context node.
        let first = values.next().unwrap_or_else(|| Outcome::Nodes(vec![context]));
        Ok(match function {
            Function::True => Outcome::Boolean(true),
            Function::False => Outcome::Boolean(false),
            Function::Last => Outcome::Number(size as f64),
            Function::Position => Outcome::Number(position as f64),
            Function::Count => match first {
                Outcome::Nodes(nodes) => Outcome::Number(nodes.len() as f64),
                _ => return Err(XPathError::InvalidType),
            },
            Function::Name | Function::LocalName | Function::NamespaceUri => {
                let Outcome::Nodes(nodes) = first else { return Err(XPathError::InvalidType); };
                let text = match nodes.first() {
                    Some(n) if function == Function::Name => self.document.name(*n).to_string(),
                    Some(n) if function == Function::LocalName => self.document.expanded(*n).1.to_string(),
                    Some(n) => self.document.expanded(*n).0.unwrap_or("").to_string(),
                    None => String::new(),
                };
                self.spend(text.len())?;
                Outcome::Text(text)
            }
            Function::Text => Outcome::Text(self.text(first)?),
            Function::Boolean => Outcome::Boolean(truth(&first)),
            Function::Not => Outcome::Boolean(!truth(&first)),
            Function::Number => Outcome::Number(self.number(first)?),
            Function::Length => Outcome::Number(self.text(first)?.chars().count() as f64),
            Function::Normalize => {
                let text = self.text(first)?;
                let words: Vec<&str> = text.split([' ', '\t', '\n', '\r']).filter(|w| !w.is_empty()).collect();
                Outcome::Text(words.join(" "))
            }
            Function::Contains | Function::StartsWith => {
                let haystack = self.text(first)?;
                let needle = self.text(values.next().ok_or(XPathError::Syntax)?)?;
                self.spend(haystack.len().saturating_add(needle.len()))?;
                Outcome::Boolean(if function == Function::Contains { haystack.contains(&needle) }
                    else { haystack.starts_with(&needle) })
            }
            Function::Concat => {
                let mut out = self.text(first)?;
                for value in values {
                    let part = self.text(value)?;
                    self.spend(part.len())?;
                    out.push_str(&part);
                }
                Outcome::Text(out)
            }
            Function::Sum => {
                let Outcome::Nodes(nodes) = first else { return Err(XPathError::InvalidType); };
                let mut sum = 0.0;
                for n in nodes { sum += text_number(&self.string_value(n)?); }
                Outcome::Number(sum)
            }
            Function::Floor => Outcome::Number(self.number(first)?.floor()),
            Function::Ceiling => Outcome::Number(self.number(first)?.ceil()),
            Function::Round => Outcome::Number(round(self.number(first)?)),
            Function::Substring => {
                let text = self.text(first)?;
                let from = self.number(values.next().ok_or(XPathError::ArgumentCount)?)?;
                let from = round(from);
                // A NaN is neither before nor after anything, so it selects nothing.
                let to = match values.next() {
                    Some(length) => Some(from + round(self.number(length)?)),
                    None => None,
                };
                let mut out = String::new();
                for (i, c) in text.chars().enumerate() {
                    let at = i.saturating_add(1) as f64;
                    if at >= from && to.is_none_or(|to| at < to) { out.push(c); }
                }
                Outcome::Text(out)
            }
            Function::SubstringBefore | Function::SubstringAfter => {
                let text = self.text(first)?;
                let mark = self.text(values.next().ok_or(XPathError::ArgumentCount)?)?;
                self.spend(text.len().saturating_add(mark.len()))?;
                let found = text.split_once(mark.as_str());
                Outcome::Text(found.map_or("", |(before, after)|
                    if function == Function::SubstringBefore { before } else { after }).to_string())
            }
            Function::Translate => {
                let text = self.text(first)?;
                let from = self.text(values.next().ok_or(XPathError::ArgumentCount)?)?;
                let to = self.text(values.next().ok_or(XPathError::ArgumentCount)?)?;
                self.spend(from.len().saturating_add(to.len()))?;
                let mut map: BTreeMap<char, Option<char>> = BTreeMap::new();
                let mut to = to.chars();
                for c in from.chars() {
                    let into = to.next();
                    map.entry(c).or_insert(into);
                }
                let mut out = String::new();
                for c in text.chars() {
                    match map.get(&c) {
                        Some(Some(into)) => out.push(*into),
                        Some(None) => {}
                        None => out.push(c),
                    }
                }
                Outcome::Text(out)
            }
            Function::Lang => {
                let wanted = self.text(first)?.to_ascii_lowercase();
                let mut at = context.0;
                let mut spoken = None;
                loop {
                    self.spend(1)?;
                    let Some(node) = self.document.node(at) else { break; };
                    spoken = node.attributes.iter().find(|a| a.name == "xml:lang").map(|a| a.value.to_ascii_lowercase());
                    if spoken.is_some() || node.parent >= at { break; }
                    at = node.parent;
                }
                Outcome::Boolean(spoken.is_some_and(|s|
                    s.strip_prefix(wanted.as_str()).is_some_and(|rest| rest.is_empty() || rest.starts_with('-'))))
            }
        })
    }

    /// XPath 1.0 section 3.4: a node set compares true if any of its nodes does.
    fn compare(&mut self, op: Compare, a: Outcome, b: Outcome) -> Result<bool, XPathError> {
        Ok(match (a, b) {
            (Outcome::Nodes(x), Outcome::Nodes(y)) => {
                for n in x {
                    let left = self.string_value(n)?;
                    for m in &y {
                        let right = self.string_value(*m)?;
                        if scalar(op, &Outcome::Text(left.clone()), &Outcome::Text(right)) { return Ok(true); }
                        self.spend(left.len().saturating_add(1))?;
                    }
                }
                false
            }
            (Outcome::Nodes(x), Outcome::Boolean(y)) => scalar(op, &Outcome::Boolean(!x.is_empty()), &Outcome::Boolean(y)),
            (Outcome::Boolean(x), Outcome::Nodes(y)) => scalar(op, &Outcome::Boolean(x), &Outcome::Boolean(!y.is_empty())),
            (Outcome::Nodes(x), other) => {
                for n in x {
                    let value = Outcome::Text(self.string_value(n)?);
                    if scalar(op, &value, &other) { return Ok(true); }
                }
                false
            }
            (other, Outcome::Nodes(y)) => {
                for n in y {
                    let value = Outcome::Text(self.string_value(n)?);
                    if scalar(op, &other, &value) { return Ok(true); }
                }
                false
            }
            (x, y) => scalar(op, &x, &y),
        })
    }
}

/// XPath's `boolean()`.
fn truth(value: &Outcome) -> bool {
    match value {
        Outcome::Nodes(n) => !n.is_empty(),
        Outcome::Text(s) => !s.is_empty(),
        Outcome::Number(n) => *n != 0.0 && !n.is_nan(),
        Outcome::Boolean(b) => *b,
    }
}

fn text_number(text: &str) -> f64 {
    let text = text.trim_matches([' ', '\t', '\n', '\r']);
    let digits = text.strip_prefix('-').unwrap_or(text);
    let n = digits.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(digits.len());
    if exponent(digits.get(n..).unwrap_or("")) != digits.len().saturating_sub(n) { return f64::NAN; }
    decimal(text).unwrap_or(f64::NAN)
}

/// XPath rounds a half up, also below zero.
fn round(n: f64) -> f64 {
    if n >= -0.5 && n < 0.5 { return if n < 0.0 { -0.0 } else { 0.0 }; }
    (n + 0.5).floor()
}

/// `string()` of a number, with libxml2's 15 digits (`xmlXPathFormatNumber`).
fn number_text(n: f64) -> String {
    if n == 0.0 { return "0".to_string(); }
    if n.is_nan() { return "NaN".to_string(); }
    if n.is_infinite() { return String::from(if n > 0.0 { "Infinity" } else { "-Infinity" }); }
    let size = n.abs();
    if size < 2147483647.0 && n.floor() == n { return format!("{n:.0}"); }
    let short = |digits: &str| {
        if !digits.contains('.') { return digits.to_string(); }
        digits.trim_end_matches('0').trim_end_matches('.').to_string()
    };
    let scientific = format!("{n:.14e}");
    let (digits, power) = scientific.split_once('e').unwrap_or((scientific.as_str(), "0"));
    let power = power.parse::<i32>().unwrap_or(0);
    if size > 1e9 || size < 1e-5 {
        let sign = if power < 0 { '-' } else { '+' };
        return format!("{}e{sign}{:02}", short(digits), power.unsigned_abs());
    }
    // Digits after the point: 15 in all, not counting zeros right after it.
    let places = if power == 0 { 15 } else { 14i32.saturating_sub(power) };
    let places = usize::try_from(places).unwrap_or(0).min(25);
    short(&format!("{n:.places$}"))
}

/// A comparison of two values that are not node sets.
fn scalar(op: Compare, a: &Outcome, b: &Outcome) -> bool {
    let number = |v: &Outcome| match v {
        Outcome::Number(n) => *n,
        Outcome::Boolean(x) => if *x { 1.0 } else { 0.0 },
        Outcome::Text(s) => text_number(s),
        Outcome::Nodes(_) => f64::NAN,
    };
    match op {
        Compare::Equal | Compare::Differ => {
            let equal = match (a, b) {
                (Outcome::Boolean(_), _) | (_, Outcome::Boolean(_)) => truth(a) == truth(b),
                (Outcome::Number(_), _) | (_, Outcome::Number(_)) => number(a) == number(b),
                (Outcome::Text(x), Outcome::Text(y)) => x == y,
                _ => false,
            };
            equal == (op == Compare::Equal)
        }
        Compare::Less => number(a) < number(b),
        Compare::LessEqual => number(a) <= number(b),
        Compare::Greater => number(a) > number(b),
        Compare::GreaterEqual => number(a) >= number(b),
    }
}

/// Evaluates `path` with the document as the context node.
pub fn evaluate(tree: &Tree, path: &XPath) -> Result<Outcome, XPathError> {
    if tree.entities { return Err(XPathError::Unsupported("XPath over a document with declared entities".to_string())); }
    let mut machine = Machine { document: Document::new(tree), work: WORK };
    machine.evaluate(&path.0, NodeRef(0, 0), 1, 1)
}

fn text_out(out: &mut String, text: &str) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\r' => out.push_str("&#13;"),
            c => out.push(c),
        }
    }
}

/// Namespaces that the subtree at `from` uses and declares further out; the
/// copy has to declare them itself.
fn borrowed(document: &Document<'_>, from: usize, end: usize) -> String {
    let mut seen = BTreeSet::new();
    let mut out = String::new();
    for (i, node) in document.tree.nodes.iter().enumerate().take(end).skip(from) {
        if node.kind != Kind::Element { continue; }
        let own = node.name.split_once(':').map_or("", |p| p.0);
        let others = node.attributes.iter().filter(|a| declares(a).is_none()).filter_map(|a| a.name.split_once(':').map(|p| p.0));
        for prefix in std::iter::once(own).chain(others) {
            let Some((uri, element)) = document.lookup(i, prefix) else { continue; };
            if element < from && seen.insert(prefix) {
                let colon = if prefix.is_empty() { "" } else { ":" };
                out.push_str(&format!(" xmlns{colon}{prefix}=\"{}\"", escape_attribute(uri)));
            }
        }
    }
    out
}

/// A node and what it holds, written as libxml2 writes a copy of it.
fn dump(document: &Document<'_>, from: usize, limit: usize, out: &mut String) -> Result<(), XPathError> {
    let Some(top) = document.node(from) else { return Ok(()); };
    let mut open: Vec<(usize, &str)> = Vec::new();
    for (i, node) in document.tree.nodes.iter().enumerate().take(top.end).skip(from) {
        while let Some((end, name)) = open.last().copied() {
            if i < end { break; }
            out.push_str(&format!("</{name}>"));
            open.pop();
        }
        match node.kind {
            Kind::Root => {}
            Kind::Element => {
                out.push('<');
                out.push_str(&node.name);
                let write = |a: &Attribute, out: &mut String| {
                    out.push_str(&format!(" {}=\"{}\"", a.name, escape_attribute(&a.value)));
                };
                for a in node.attributes.iter().filter(|a| declares(a).is_some()) { write(a, out); }
                if i == from { out.push_str(&borrowed(document, from, top.end)); }
                for a in node.attributes.iter().filter(|a| declares(a).is_none()) { write(a, out); }
                if node.end > i.saturating_add(1) {
                    out.push('>');
                    open.push((node.end, node.name.as_str()));
                } else {
                    out.push_str("/>");
                }
            }
            Kind::Text => text_out(out, &node.value),
            Kind::CData => out.push_str(&format!("<![CDATA[{}]]>", node.value)),
            Kind::Comment => out.push_str(&format!("<!--{}-->", node.value)),
            Kind::Pi => {
                let space = if node.value.is_empty() { "" } else { " " };
                out.push_str(&format!("<?{}{space}{}?>", node.name, node.value));
            }
            Kind::Entity => out.push_str(&format!("&{};", node.name)),
        }
        if out.len() > limit { return Err(XPathError::TooComplex); }
    }
    while let Some((_, name)) = open.pop() { out.push_str(&format!("</{name}>")); }
    Ok(())
}

/// Each node of a result as PostgreSQL's `xpath` gives it: the value of an
/// attribute or text node, escaped, and any other node written out. `limit`
/// bounds the bytes of all of them together.
pub fn render(tree: &Tree, nodes: &[NodeRef], limit: usize) -> Result<Vec<String>, XPathError> {
    let document = Document::new(tree);
    let mut out = Vec::new();
    let mut left = limit;
    for n in nodes {
        let node = document.node(n.0);
        let text = if n.1 > 0 {
            escape(document.attribute(*n).map_or("", |a| a.value.as_str()))
        } else if node.is_some_and(|node| node.kind == Kind::Text) {
            escape(node.map_or("", |node| node.value.as_str()))
        } else if n.0 == 0 {
            let mut text = String::new();
            let mut at = 1;
            while let Some(child) = document.node(at) {
                dump(&document, at, left, &mut text)?;
                text.push('\n');
                at = child.end.max(at.saturating_add(1));
            }
            text
        } else {
            let mut text = String::new();
            dump(&document, n.0, left, &mut text)?;
            text
        };
        left = left.checked_sub(text.len()).ok_or(XPathError::TooComplex)?;
        out.push(text);
    }
    Ok(out)
}
