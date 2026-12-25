//! PostgreSQL's handling of XML as text: the declaration, the functions that
//! build values and the escaping of names and values.

use crate::{is_char, is_name_char, is_name_start, Cursor};

/// The XML declaration at the start of a value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Declaration<'a> {
    pub version: &'a str,
    pub encoding: Option<&'a str>,
    pub standalone: Option<bool>,
    /// Bytes of the declaration.
    pub length: usize,
}

/// PostgreSQL's own reading of the declaration (`parse_xml_decl`). `Err` says
/// what is wrong with one.
pub fn declaration(text: &str) -> Result<Option<Declaration<'_>>, &'static str> {
    let mut input = Cursor { text, at: 0 };
    if !input.eat("<?xml") || input.peek().is_some_and(is_name_char) { return Ok(None); }
    let spaced = input.space();
    if !spaced || !input.eat("version") { return Err("malformed declaration: missing version"); }
    fn value<'a>(input: &mut Cursor<'a>) -> Result<&'a str, &'static str> {
        input.space();
        if !input.eat("=") { return Err("malformed declaration: '=' expected"); }
        input.space();
        input.quoted().filter(|v| v.is_ascii()).ok_or("malformed declaration: quoted value expected")
    }
    let version = value(&mut input)?;
    let mut spaced = input.space();
    let mut encoding = None;
    if spaced && input.eat("encoding") {
        encoding = Some(value(&mut input)?);
        spaced = input.space();
    }
    let mut standalone = None;
    if spaced && input.eat("standalone") {
        standalone = match value(&mut input)? {
            "yes" => Some(true),
            "no" => Some(false),
            _ => return Err("malformed declaration: standalone must be yes or no"),
        };
        input.space();
    }
    if !input.eat("?>") { return Err("malformed declaration: '?>' expected"); }
    Ok(Some(Declaration { version, encoding, standalone, length: input.at }))
}

/// The declaration that PostgreSQL writes; nothing when it says nothing new.
fn print_declaration(version: Option<&str>, encoding: Option<&str>, standalone: Option<bool>) -> String {
    if !version.is_some_and(|v| v != "1.0") && encoding.is_none() && standalone.is_none() { return String::new(); }
    let mut out = format!("<?xml version=\"{}\"", version.unwrap_or("1.0"));
    if let Some(name) = encoding { out.push_str(&format!(" encoding=\"{}\"", name)); }
    if let Some(yes) = standalone { out.push_str(if yes { " standalone=\"yes\"" } else { " standalone=\"no\"" }); }
    out.push_str("?>");
    out
}

/// The declaration, if the value has one that can be read, and what follows.
fn split(text: &str) -> (Option<Declaration<'_>>, &str) {
    match declaration(text) {
        Ok(Some(d)) => {
            let rest = text.get(d.length..).unwrap_or("");
            (Some(d), rest)
        }
        _ => (None, text),
    }
}

/// `xml_out`: the text as written, without the encoding in its declaration.
pub fn output(text: &str) -> String {
    let (Some(d), rest) = split(text) else { return text.to_string(); };
    let mut out = print_declaration(Some(d.version), None, d.standalone);
    out.push_str(if out.is_empty() { rest.strip_prefix('\n').unwrap_or(rest) } else { rest });
    out
}

/// A value that is about to be sent in `encoding`, declared so.
pub fn labelled(text: &str, encoding: &str) -> String {
    let (d, rest) = split(text);
    let mut out = print_declaration(d.as_ref().map(|d| d.version), Some(encoding), d.as_ref().and_then(|d| d.standalone));
    out.push_str(rest);
    out
}

/// `XMLCONCAT`: one declaration for all, as far as they agree.
pub fn concat(values: &[&str]) -> String {
    let mut standalone = Some(true);
    let mut version = None;
    let mut versions_differ = false;
    let mut body = String::new();
    for value in values {
        let (d, rest) = split(value);
        match d.as_ref().and_then(|d| d.standalone) {
            Some(false) if standalone == Some(true) => standalone = Some(false),
            None => standalone = None,
            _ => {}
        }
        match (d.map(|d| d.version), version) {
            (None, _) => versions_differ = true,
            (Some(v), None) => version = Some(v),
            (Some(v), Some(first)) => versions_differ |= v != first,
        }
        body.push_str(rest);
    }
    let mut out = if !versions_differ || standalone.is_some() {
        print_declaration(version.filter(|_| !versions_differ), None, standalone)
    } else {
        String::new()
    };
    out.push_str(&body);
    out
}

/// What `XMLROOT` does with the standalone property.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standalone {
    /// The clause was left out: the value keeps what it says.
    Keep,
    Yes,
    No,
    /// `STANDALONE NO VALUE`.
    Remove,
}

/// `XMLROOT`: a new declaration. `None` is `VERSION NO VALUE`.
pub fn root(value: &str, version: Option<&str>, standalone: Standalone) -> String {
    let (d, rest) = split(value);
    let standalone = match standalone {
        Standalone::Keep => d.and_then(|d| d.standalone),
        Standalone::Yes => Some(true),
        Standalone::No => Some(false),
        Standalone::Remove => None,
    };
    let mut out = print_declaration(version, None, standalone);
    out.push_str(rest);
    out
}

/// Element content (`escape_xml`).
pub fn escape(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\r' => out.push_str("&#x0d;"),
            c => out.push(c),
        }
    }
    out
}

/// An attribute value between double quotes.
pub fn escape_attribute(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\t' => out.push_str("&#9;"),
            '\n' => out.push_str("&#10;"),
            '\r' => out.push_str("&#13;"),
            c => out.push(c),
        }
    }
    out
}

/// `xmltext`: a text node, escaped as libxml2 writes special characters.
pub fn text_node(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\r' => out.push_str("&#13;"),
            c => out.push(c),
        }
    }
    out
}

/// The first character of `text` that XML cannot hold.
pub fn forbidden(text: &str) -> Option<char> { text.chars().find(|c| !is_char(*c)) }

/// `xmlcomment`. `None`: the text cannot be in a comment.
pub fn comment(text: &str) -> Option<String> {
    (!text.contains("--") && !text.ends_with('-')).then(|| format!("<!--{text}-->"))
}

/// Why `XMLPI` refuses its arguments.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PiError {
    /// The target is `xml`, in any case.
    Target,
    /// The content holds `?>`.
    Content,
}

/// `XMLPI`, from the SQL name of its target.
pub fn instruction(target: &str, content: Option<&str>) -> Result<String, PiError> {
    if target.eq_ignore_ascii_case("xml") { return Err(PiError::Target); }
    let mut out = format!("<?{}", name_from_sql(target, false));
    if let Some(content) = content {
        if content.contains("?>") { return Err(PiError::Content); }
        out.push(' ');
        out.push_str(content.trim_start_matches([' ', '\t', '\n', '\r']));
    }
    out.push_str("?>");
    Ok(out)
}

/// An SQL identifier as an XML name (`map_sql_identifier_to_xml_name`).
/// `full` is how a column's own name is mapped: colons and a leading `xml` too.
pub fn name_from_sql(identifier: &str, full: bool) -> String {
    let mut out = String::new();
    let xml = identifier.get(..3).is_some_and(|p| p.eq_ignore_ascii_case("xml"));
    let mut chars = identifier.chars().peekable();
    let mut first = true;
    while let Some(c) = chars.next() {
        let allowed = if first { is_name_start(c) } else { is_name_char(c) };
        let escaped = (c == ':' && (first || full))
            || (c == '_' && chars.peek() == Some(&'x'))
            || (full && first && xml)
            || !allowed;
        if escaped { out.push_str(&format!("_x{:04X}_", u32::from(c))); } else { out.push(c); }
        first = false;
    }
    out
}
