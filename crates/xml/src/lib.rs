//! XML text: whether it is well formed, and the tree that XPath reads.
//!
//! This crate owns the XML rules that the SQL `xml` type needs: a small parser,
//! PostgreSQL's handling of the XML declaration and the escaping of names and
//! values. It knows no SQL and no SQLSTATEs. It never reads a file or a URL,
//! never expands an entity that a document declares, keeps open elements on an
//! explicit stack and works in time linear in the input.

use std::collections::BTreeSet;

mod text;
pub use text::*;
mod xpath;
pub use xpath::*;

#[cfg(test)]
mod tests;

/// PostgreSQL's `XMLOPTION`: what a value has to be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// One root element, with comments and processing instructions around it.
    Document,
    /// Text and any number of elements. With a DOCTYPE it has to be a document.
    Content,
}

/// Why the text is not well formed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub line: usize,
    pub reason: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Node 0: the document or the fragment itself.
    Root,
    Element,
    Text,
    CData,
    Comment,
    Pi,
    /// A reference to an entity that the document type declares. It is not expanded.
    Entity,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attribute {
    pub name: String,
    pub value: String,
}

/// One node. Nodes are in document order, so the descendants of node `i` are
/// the nodes after it and before `end`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    pub kind: Kind,
    pub parent: usize,
    pub end: usize,
    /// Element and entity name, or the target of a processing instruction.
    pub name: String,
    /// Text, CDATA, comment or processing instruction content.
    pub value: String,
    pub attributes: Vec<Attribute>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tree {
    pub nodes: Vec<Node>,
    /// A declared entity was referred to, so values in the tree are incomplete.
    pub entities: bool,
    /// The text was parsed as a document.
    pub document: bool,
}

/// libxml2's nesting limit. A document may have one level more than content,
/// which libxml2 parses inside an element of its own.
const DOCUMENT_DEPTH: usize = 257;
const CONTENT_DEPTH: usize = 256;

/// The XML `Char` production.
pub fn is_char(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\r' | '\u{20}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}' | '\u{10000}'..)
}

fn is_space(c: char) -> bool { matches!(c, ' ' | '\t' | '\n' | '\r') }

pub fn is_name_start(c: char) -> bool {
    matches!(c, ':' | '_' | 'A'..='Z' | 'a'..='z' | '\u{C0}'..='\u{D6}' | '\u{D8}'..='\u{F6}' | '\u{F8}'..='\u{2FF}'
        | '\u{370}'..='\u{37D}' | '\u{37F}'..='\u{1FFF}' | '\u{200C}'..='\u{200D}' | '\u{2070}'..='\u{218F}'
        | '\u{2C00}'..='\u{2FEF}' | '\u{3001}'..='\u{D7FF}' | '\u{F900}'..='\u{FDCF}' | '\u{FDF0}'..='\u{FFFD}'
        | '\u{10000}'..='\u{EFFFF}')
}

pub fn is_name_char(c: char) -> bool {
    is_name_start(c) || matches!(c, '-' | '.' | '0'..='9' | '\u{B7}' | '\u{300}'..='\u{36F}' | '\u{203F}'..='\u{2040}')
}

/// A position in the text that only moves forward.
struct Cursor<'a> {
    text: &'a str,
    at: usize,
}

impl<'a> Cursor<'a> {
    fn rest(&self) -> &'a str { self.text.get(self.at..).unwrap_or("") }
    fn peek(&self) -> Option<char> { self.rest().chars().next() }
    fn done(&self) -> bool { self.rest().is_empty() }
    fn starts(&self, prefix: &str) -> bool { self.rest().starts_with(prefix) }
    fn skip(&mut self, bytes: usize) { self.at = self.at.saturating_add(bytes).min(self.text.len()); }

    fn eat(&mut self, prefix: &str) -> bool {
        let found = self.starts(prefix);
        if found { self.skip(prefix.len()); }
        found
    }

    /// Whether any white space was skipped.
    fn space(&mut self) -> bool {
        let rest = self.rest();
        let n = rest.len() - rest.trim_start_matches(is_space).len();
        self.skip(n);
        n > 0
    }

    /// The text before `end`, leaving the cursor after `end`.
    fn until(&mut self, end: &str) -> Option<&'a str> {
        let rest = self.rest();
        let at = rest.find(end)?;
        let inner = rest.get(..at)?;
        self.skip(at.saturating_add(end.len()));
        Some(inner)
    }

    fn name(&mut self) -> Option<&'a str> {
        let rest = self.rest();
        if !rest.chars().next().is_some_and(is_name_start) { return None; }
        let n = rest.find(|c: char| !is_name_char(c)).unwrap_or(rest.len());
        self.skip(n);
        rest.get(..n)
    }

    /// A quoted literal.
    fn quoted(&mut self) -> Option<&'a str> {
        let quote = match self.peek() {
            Some('"') => "\"",
            Some('\'') => "'",
            _ => return None,
        };
        self.skip(1);
        self.until(quote)
    }

    fn error(&self, reason: impl Into<String>) -> Error {
        let before = self.text.get(..self.at).unwrap_or(self.text);
        Error { line: before.bytes().filter(|b| *b == b'\n').count().saturating_add(1), reason: reason.into() }
    }
}

fn lines(text: &str) -> String {
    if text.contains('\r') { text.replace("\r\n", "\n").replace('\r', "\n") } else { text.to_string() }
}

struct Parser<'a> {
    input: Cursor<'a>,
    tree: Tree,
    /// The open nodes with their names; the root stays at the bottom.
    open: Vec<(usize, &'a str)>,
    /// Without it only the root is kept, to check a text without its tree.
    keep: bool,
    declared: BTreeSet<&'a str>,
    /// The document type names an external subset, which may declare anything.
    external: bool,
    doctype: bool,
    rooted: bool,
}

impl<'a> Parser<'a> {
    fn parent(&self) -> usize { self.open.last().map_or(0, |o| o.0) }
    fn top_level(&self) -> bool { self.open.len() <= 1 }

    fn add(&mut self, kind: Kind, name: &str, value: String) -> usize {
        if !self.keep { return 0; }
        let at = self.tree.nodes.len();
        self.tree.nodes.push(Node {
            kind, parent: self.parent(), end: at.saturating_add(1), name: name.to_string(), value, attributes: Vec::new(),
        });
        at
    }

    fn close(&mut self) {
        let end = self.tree.nodes.len();
        if let Some((at, _)) = self.open.pop() {
            if let Some(node) = self.tree.nodes.get_mut(at) { node.end = end; }
        }
    }

    fn comment(&mut self) -> Result<(), Error> {
        self.input.skip(4);
        let Some(body) = self.input.until("--") else { return Err(self.input.error("unterminated comment")); };
        if !self.input.eat(">") { return Err(self.input.error("double hyphen within comment")); }
        self.add(Kind::Comment, "", lines(body));
        Ok(())
    }

    fn instruction(&mut self) -> Result<(), Error> {
        self.input.skip(2);
        let Some(target) = self.input.name() else { return Err(self.input.error("invalid processing instruction name")); };
        if target.eq_ignore_ascii_case("xml") {
            return Err(self.input.error(if target == "xml" {
                "XML declaration allowed only at the start"
            } else {
                "invalid processing instruction name"
            }));
        }
        let spaced = self.input.space();
        let Some(body) = self.input.until("?>") else { return Err(self.input.error("unterminated processing instruction")); };
        if !spaced && !body.is_empty() { return Err(self.input.error("space required after the processing instruction name")); }
        self.add(Kind::Pi, target, lines(body));
        Ok(())
    }

    /// `&name;`, `&#n;` or `&#xn;` at the cursor: the character, or the name of
    /// a declared entity.
    fn reference(&mut self) -> Result<Result<char, &'a str>, Error> {
        self.input.skip(1);
        if self.input.eat("#") {
            let radix = if self.input.eat("x") { 16 } else { 10 };
            let rest = self.input.rest();
            let n = rest.find(|c: char| !c.is_digit(radix)).unwrap_or(rest.len());
            let digits = rest.get(..n).unwrap_or("");
            self.input.skip(n);
            if digits.is_empty() || !self.input.eat(";") { return Err(self.input.error("invalid character reference")); }
            return match u32::from_str_radix(digits, radix).ok().and_then(char::from_u32).filter(|c| is_char(*c)) {
                Some(c) => Ok(Ok(c)),
                None => Err(self.input.error("character reference to a character that is not allowed")),
            };
        }
        let Some(name) = self.input.name() else { return Err(self.input.error("entity reference without a name")); };
        if !self.input.eat(";") { return Err(self.input.error("entity reference without ';'")); }
        Ok(match name {
            "amp" => Ok('&'),
            "lt" => Ok('<'),
            "gt" => Ok('>'),
            "apos" => Ok('\''),
            "quot" => Ok('"'),
            _ if self.external || self.declared.contains(name) => Err(name),
            _ => return Err(self.input.error(format!("entity \"{name}\" not defined"))),
        })
    }

    /// Text up to the next `<`.
    fn characters(&mut self, document: bool) -> Result<(), Error> {
        let rest = self.input.rest();
        let n = rest.find('<').unwrap_or(rest.len());
        let chunk = rest.get(..n).unwrap_or(rest);
        if document && self.top_level() {
            if !chunk.chars().all(is_space) {
                return Err(self.input.error(if self.rooted { "extra content at the end of the document" } else { "start tag expected" }));
            }
            self.input.skip(n);
            return Ok(());
        }
        let end = self.input.at.saturating_add(n);
        let mut value = String::new();
        while self.input.at < end {
            let part = self.input.text.get(self.input.at..end).unwrap_or("");
            let n = part.find('&').unwrap_or(part.len());
            let plain = part.get(..n).unwrap_or(part);
            if plain.contains("]]>") { return Err(self.input.error("sequence ']]>' not allowed in content")); }
            value.push_str(&lines(plain));
            self.input.skip(n);
            if n == part.len() { break; }
            match self.reference()? {
                Ok(c) => value.push(c),
                Err(name) => {
                    if !value.is_empty() { self.add(Kind::Text, "", std::mem::take(&mut value)); }
                    self.add(Kind::Entity, name, String::new());
                    self.tree.entities = true;
                }
            }
        }
        if !value.is_empty() { self.add(Kind::Text, "", value); }
        Ok(())
    }

    /// An attribute value, with references resolved and white space normalized.
    fn attribute_value(&mut self) -> Result<String, Error> {
        let quote = match self.input.peek() {
            Some(q @ ('"' | '\'')) => q,
            _ => return Err(self.input.error("attribute value must be quoted")),
        };
        self.input.skip(1);
        let mut value = String::new();
        loop {
            let rest = self.input.rest();
            let Some(n) = rest.find(|c: char| c == quote || c == '&' || c == '<') else {
                return Err(self.input.error("unterminated attribute value"));
            };
            for c in lines(rest.get(..n).unwrap_or("")).chars() { value.push(if is_space(c) { ' ' } else { c }); }
            self.input.skip(n);
            match self.input.peek() {
                Some('&') => match self.reference()? {
                    Ok(c) => value.push(c),
                    Err(_) => self.tree.entities = true,
                },
                Some('<') => return Err(self.input.error("'<' not allowed in attribute values")),
                _ => {
                    self.input.skip(1);
                    return Ok(value);
                }
            }
        }
    }

    fn start_tag(&mut self, document: bool, depth: usize) -> Result<(), Error> {
        self.input.skip(1);
        let Some(name) = self.input.name() else { return Err(self.input.error("invalid element name")); };
        if document && self.top_level() {
            if self.rooted { return Err(self.input.error("extra content at the end of the document")); }
            self.rooted = true;
        }
        if self.open.len() > depth { return Err(self.input.error("elements nested too deeply")); }
        let node = self.add(Kind::Element, name, String::new());
        let mut names = BTreeSet::new();
        let mut attributes = Vec::new();
        let empty = loop {
            let spaced = self.input.space();
            if self.input.eat("/>") { break true; }
            if self.input.eat(">") { break false; }
            if self.input.done() { return Err(self.input.error("unterminated start tag")); }
            if !spaced { return Err(self.input.error("space required between attributes")); }
            let Some(attribute) = self.input.name() else { return Err(self.input.error("invalid attribute name")); };
            self.input.space();
            if !self.input.eat("=") { return Err(self.input.error("'=' expected after an attribute name")); }
            self.input.space();
            let value = self.attribute_value()?;
            if !names.insert(attribute) { return Err(self.input.error(format!("attribute \"{attribute}\" redefined"))); }
            attributes.push(Attribute { name: attribute.to_string(), value });
        };
        if self.keep { if let Some(n) = self.tree.nodes.get_mut(node) { n.attributes = attributes; } }
        if !empty { self.open.push((node, name)); }
        Ok(())
    }

    fn end_tag(&mut self) -> Result<(), Error> {
        self.input.skip(2);
        let Some(name) = self.input.name() else { return Err(self.input.error("invalid end tag")); };
        self.input.space();
        if !self.input.eat(">") { return Err(self.input.error("unterminated end tag")); }
        let matches = !self.top_level() && self.open.last().is_some_and(|o| o.1 == name);
        if !matches { return Err(self.input.error("opening and ending tag mismatch")); }
        self.close();
        Ok(())
    }

    /// The document type declaration: read over, keeping only the names of the
    /// entities that it declares. The declarations themselves are not checked.
    fn doctype(&mut self) -> Result<(), Error> {
        self.input.skip(9);
        let bad = "invalid document type declaration";
        if !self.input.space() || self.input.name().is_none() { return Err(self.input.error(bad)); }
        self.input.space();
        let literals = if self.input.eat("SYSTEM") { 1 } else if self.input.eat("PUBLIC") { 2 } else { 0 };
        for _ in 0..literals {
            if !self.input.space() || self.input.quoted().is_none() { return Err(self.input.error(bad)); }
            self.external = true;
        }
        self.input.space();
        if self.input.eat("[") {
            loop {
                self.input.space();
                if self.input.eat("]") { break; }
                if self.input.starts("<!--") {
                    self.input.skip(4);
                    if self.input.until("-->").is_none() { return Err(self.input.error(bad)); }
                } else if self.input.eat("<?") {
                    if self.input.until("?>").is_none() { return Err(self.input.error(bad)); }
                } else if self.input.eat("<!ENTITY") {
                    if !self.input.space() { return Err(self.input.error(bad)); }
                    let parameter = self.input.eat("%");
                    self.input.space();
                    let Some(name) = self.input.name() else { return Err(self.input.error(bad)); };
                    if !parameter { self.declared.insert(name); }
                    self.declaration_rest()?;
                } else if self.input.eat("<!ELEMENT") || self.input.eat("<!ATTLIST") || self.input.eat("<!NOTATION") {
                    self.declaration_rest()?;
                } else {
                    return Err(self.input.error(bad));
                }
            }
            self.input.space();
        }
        if !self.input.eat(">") { return Err(self.input.error(bad)); }
        Ok(())
    }

    /// Up to the `>` of a declaration, stepping over quoted literals.
    fn declaration_rest(&mut self) -> Result<(), Error> {
        loop {
            let rest = self.input.rest();
            let Some(n) = rest.find(['>', '<', '"', '\'']) else {
                return Err(self.input.error("unterminated declaration"));
            };
            self.input.skip(n);
            match self.input.peek() {
                Some('>') => {
                    self.input.skip(1);
                    return Ok(());
                }
                Some('<') => return Err(self.input.error("unterminated declaration")),
                _ => if self.input.quoted().is_none() { return Err(self.input.error("unterminated declaration")); },
            }
        }
    }

    fn body(&mut self, document: bool) -> Result<(), Error> {
        let depth = if document { DOCUMENT_DEPTH } else { CONTENT_DEPTH };
        while !self.input.done() {
            if self.input.starts("<!--") {
                self.comment()?;
            } else if self.input.starts("<![CDATA[") && !(document && self.top_level()) {
                self.input.skip(9);
                let Some(body) = self.input.until("]]>") else { return Err(self.input.error("unterminated CDATA section")); };
                self.add(Kind::CData, "", lines(body));
            } else if self.input.starts("<!DOCTYPE") && document && !self.doctype && !self.rooted {
                self.doctype = true;
                self.doctype()?;
            } else if self.input.starts("<?") {
                self.instruction()?;
            } else if self.input.starts("</") {
                self.end_tag()?;
            } else if self.input.starts("<") {
                self.start_tag(document, depth)?;
            } else {
                self.characters(document)?;
            }
        }
        if !self.top_level() { return Err(self.input.error("premature end of data: an element is not closed")); }
        if document && !self.rooted { return Err(self.input.error("start tag expected")); }
        self.close();
        Ok(())
    }
}

/// Whether a DOCTYPE follows the white space, comments and processing
/// instructions at the start.
fn doctype_ahead(text: &str) -> bool {
    let mut input = Cursor { text, at: 0 };
    loop {
        input.space();
        let end = if input.starts("<!--") { "-->" } else if input.starts("<?") { "?>" } else { break };
        input.skip(2);
        if input.until(end).is_none() { return false; }
    }
    input.starts("<!DOCTYPE")
}

/// The tree of well-formed text.
pub fn parse(text: &str, mode: Mode) -> Result<Tree, Error> { read(text, mode, true) }

/// Whether the text is well formed, without the memory that its tree takes.
pub fn check(text: &str, mode: Mode) -> Result<(), Error> { read(text, mode, false).map(|_| ()) }

fn read(text: &str, mode: Mode, keep: bool) -> Result<Tree, Error> {
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    if let Some((at, c)) = text.char_indices().find(|(_, c)| !is_char(*c)) {
        return Err(Cursor { text, at }.error(format!("character U+{:04X} is not allowed", u32::from(c))));
    }
    let start = match declaration(text) {
        Ok(found) => found.map_or(0, |d| d.length),
        Err(reason) => return Err(Error { line: 1, reason: reason.to_string() }),
    };
    let document = mode == Mode::Document || doctype_ahead(text.get(start..).unwrap_or(""));
    let root = Node { kind: Kind::Root, parent: 0, end: 1, name: String::new(), value: String::new(), attributes: Vec::new() };
    let mut parser = Parser {
        input: Cursor { text, at: start },
        tree: Tree { nodes: vec![root], entities: false, document },
        open: vec![(0, "")],
        keep,
        declared: BTreeSet::new(),
        external: false,
        doctype: false,
        rooted: false,
    };
    parser.body(document)?;
    Ok(parser.tree)
}
