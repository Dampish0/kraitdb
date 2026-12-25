//! The SQL/XML forms, which the parser writes as calls named `#xml...`
//! (`sql` `parser/xml.rs`): their binding, their evaluation and the XML text of
//! an SQL value. The XML rules themselves are in the `xml` crate.
use super::*;
use bind::{Binder, Coercion};
use types::xml;
use sql::{Expr, ExprKind};

fn call(name: &str, args: Vec<Bound>, ty: Type, pos: usize) -> Bound { Bound::new(Kind::Call(name.to_string(), args), ty, pos) }

fn constant(value: Value, ty: Type, pos: usize) -> Bound { Bound::new(Kind::Const(value), ty, pos) }

fn syntax(message: String, pos: usize) -> SqlError { SqlError::at("42601", message, pos) }

fn must_be(form: &str, want: Type, found: Type, pos: usize) -> SqlError {
    SqlError::at("42804", format!("argument of {} must be type {}, not type {}", form, want.name(), found.name()), pos)
}

impl<'a> Binder<'a> {
    /// An argument of an SQL/XML form, as `text` or as `xml`.
    fn xml_operand(&mut self, e: &Expr, want: Type, form: &str) -> Result<Bound, SqlError> {
        let b = self.bind(e)?;
        let (found, pos) = (b.ty, b.pos);
        if found == want { return Ok(b); }
        if found == Type::Unknown { return self.coerce_implicit(b, want); }
        if want == Type::Text {
            if let Some(b) = self.try_coerce(b, want, None, Coercion::Assignment, pos)? { return Ok(b); }
        }
        Err(must_be(form, want, found, pos))
    }

    /// The name of an element, attribute or forest member: the one written, or
    /// that of the column that the value is.
    fn xml_name(name: &Expr, value: &Expr, what: &str) -> Result<String, SqlError> {
        if let ExprKind::String(name) = &name.kind { return Ok(xml::name_from_sql(name, false)); }
        match &value.kind {
            ExprKind::Column { name, .. } if name != sql::WHOLE_ROW => Ok(xml::name_from_sql(name, true)),
            _ => Err(syntax(format!("unnamed XML {} value must be a column reference", what), value.position)),
        }
    }

    /// A value that becomes XML: anything, with a literal read as text.
    fn xml_content(&mut self, e: &Expr) -> Result<Bound, SqlError> {
        let b = self.bind(e)?;
        if b.ty == Type::Unknown { return self.coerce_implicit(b, Type::Text); }
        Ok(b)
    }

    pub(super) fn sql_xml(&mut self, name: &str, args: &[Expr], at: usize, pos: usize) -> Result<Bound, SqlError> {
        let word = |i: usize| match args.get(i).map(|a| &a.kind) { Some(ExprKind::String(s)) => Some(s.as_str()), _ => None };
        let text = |s: &str| constant(Value::Text(s.to_string()), Type::Text, pos);
        let arg = |i: usize| args.get(i).ok_or_else(crate::scalar::bad);
        match name {
            "#xmlparse" => {
                let mode = text(word(0).ok_or_else(crate::scalar::bad)?);
                let value = self.xml_operand(arg(1)?, Type::Text, "XMLPARSE")?;
                Ok(call(name, vec![mode, value], Type::Xml, pos))
            }
            "#xmlserialize" => {
                let mode = text(word(0).ok_or_else(crate::scalar::bad)?);
                let value = self.xml_operand(arg(1)?, Type::Xml, "XMLSERIALIZE")?;
                Ok(call(name, vec![mode, value], Type::Text, pos))
            }
            "#xmlconcat" => {
                if args.is_empty() { return Err(syntax("syntax error at or near \")\"".to_string(), at)); }
                let mut values = Vec::new();
                for a in args { values.push(self.xml_operand(a, Type::Xml, "XMLCONCAT")?); }
                Ok(call(name, values, Type::Xml, pos))
            }
            "#xmlisdocument" => {
                let value = self.xml_operand(arg(0)?, Type::Xml, "IS DOCUMENT")?;
                Ok(call(name, vec![value], Type::Bool, pos))
            }
            "#xmlforest" => {
                let mut bound = Vec::new();
                for pair in args.chunks(2) {
                    let [n, v] = pair else { return Err(crate::scalar::bad()); };
                    bound.push(text(&Self::xml_name(n, v, "element")?));
                    bound.push(self.xml_content(v)?);
                }
                Ok(call(name, bound, Type::Xml, pos))
            }
            "#xmlelement" => {
                let element = xml::name_from_sql(word(0).ok_or_else(crate::scalar::bad)?, false);
                let count = match args.get(1).map(|a| &a.kind) {
                    Some(ExprKind::Number(n)) => n.parse::<usize>().map_err(|_| crate::scalar::bad())?,
                    _ => return Err(crate::scalar::bad()),
                };
                let split = count.saturating_mul(2).saturating_add(2);
                let pairs = args.get(2..split).ok_or_else(crate::scalar::bad)?;
                let content = args.get(split..).ok_or_else(crate::scalar::bad)?;
                let mut bound = vec![text(&element),
                    constant(Value::Int4(i32::try_from(count).map_err(|_| crate::scalar::bad())?), Type::Int4, pos)];
                let mut names = std::collections::BTreeSet::new();
                for pair in pairs.chunks(2) {
                    let [n, v] = pair else { return Err(crate::scalar::bad()); };
                    let attribute = Self::xml_name(n, v, "attribute")?;
                    if !names.insert(attribute.clone()) {
                        return Err(syntax(format!("XML attribute name \"{}\" appears more than once", attribute), v.position));
                    }
                    bound.push(text(&attribute));
                    bound.push(self.xml_content(v)?);
                }
                for c in content { bound.push(self.xml_content(c)?); }
                Ok(call(name, bound, Type::Xml, pos))
            }
            "#xmlpi" => {
                let target = word(0).ok_or_else(crate::scalar::bad)?;
                if target.eq_ignore_ascii_case("xml") {
                    return Err(SqlError::new("42601", "invalid XML processing instruction".to_string())
                        .with_detail(format!("XML processing instruction target name cannot be \"{}\".", target)));
                }
                let mut bound = vec![text(target)];
                if let Some(a) = args.get(1) { bound.push(self.xml_operand(a, Type::Text, "XMLPI")?); }
                Ok(call(name, bound, Type::Xml, pos))
            }
            "#xmlroot" => {
                let value = self.xml_operand(arg(0)?, Type::Xml, "XMLROOT")?;
                let version = self.xml_operand(arg(1)?, Type::Text, "XMLROOT")?;
                let standalone = text(word(2).ok_or_else(crate::scalar::bad)?);
                Ok(call(name, vec![value, version, standalone], Type::Xml, pos))
            }
            "#xmlexists" => {
                let path = self.xml_operand(arg(0)?, Type::Text, "XMLEXISTS")?;
                let document = self.xml_operand(arg(1)?, Type::Xml, "XMLEXISTS")?;
                Ok(call(name, vec![path, document], Type::Bool, pos))
            }
            _ => Err(crate::scalar::bad()),
        }
    }

    /// `XMLSERIALIZE(... AS type)`: only to a string type, as an assignment would.
    pub(super) fn xml_serialize(&mut self, operand: &Expr, to: Type, max_length: Option<usize>, at: usize, pos: usize)
        -> Result<Bound, SqlError> {
        let b = self.bind(operand)?;
        let refused = || SqlError::at("42846", format!("cannot cast XMLSERIALIZE result to {}", to.name()), at);
        if !to.is_text() && to != Type::Citext { return Err(refused()); }
        let out = self.try_coerce(b, to, max_length, Coercion::Assignment, pos)?.ok_or_else(refused)?;
        let Some(length) = max_length.and_then(|n| i32::try_from(n).ok()).filter(|_| matches!(to, Type::Varchar | Type::Bpchar))
        else { return Ok(out); };
        let typmod = out.typmod;
        let fitted = call("#xmlfit", vec![out, constant(Value::Int4(length), Type::Int4, pos)], to, pos);
        Ok(Bound { typmod, ..fitted })
    }
}

/// A string as `character varying(n)` or, padded, `character(n)` takes it:
/// only spaces may be cut off.
fn fit(s: &str, length: i32, padded: bool) -> Result<String, SqlError> {
    let length = usize::try_from(length).unwrap_or(0);
    let mut chars = s.chars();
    let mut out: String = chars.by_ref().take(length).collect();
    if chars.any(|c| c != ' ') {
        let name = if padded { "character" } else { "character varying" };
        return Err(SqlError::new("22001", format!("value too long for type {}({})", name, length)));
    }
    if padded {
        let short = length.saturating_sub(out.chars().count()).min(10_485_760);
        out.extend(std::iter::repeat(' ').take(short));
    }
    Ok(out)
}

fn base64(bytes: &[u8]) -> String {
    const DIGITS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let digit = |n: u32| char::from(DIGITS.get((n & 63) as usize).copied().unwrap_or(b'='));
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let at = |i: usize| chunk.get(i).map_or(0, |b| u32::from(*b));
        let n = (at(0) << 16) | (at(1) << 8) | at(2);
        out.push(digit(n >> 18));
        out.push(digit(n >> 12));
        out.push(if chunk.len() > 1 { digit(n >> 6) } else { '=' });
        out.push(if chunk.len() > 2 { digit(n) } else { '=' });
    }
    out
}

/// A date or time in XML Schema's form, whatever DateStyle says.
fn schema_time(value: &Value, zone: types::Zone) -> Result<String, SqlError> {
    let plain = zone.styled(types::Style { dates: types::Dates::Iso, ..zone.style() });
    let mut out = types::format_in(value, plain).unwrap_or_default();
    let ty = types::type_of(value);
    if out.ends_with("infinity") {
        let what = if ty == Type::Date { "date" } else { "timestamp" };
        return Err(SqlError::new("22008", format!("{} out of range", what))
            .with_detail(format!("XML does not support infinite {} values.", what)));
    }
    if matches!(ty, Type::Timestamp | Type::Timestamptz) { out = out.replacen(' ', "T", 1); }
    if ty == Type::Timestamptz {
        let whole_hours = out.len().checked_sub(3).and_then(|i| out.get(i..))
            .is_some_and(|tail| tail.starts_with('+') || tail.starts_with('-'));
        if whole_hours { out.push_str(":00"); }
    }
    Ok(out)
}

/// The XML text of a value that isn't NULL (`map_sql_value_to_xml_value`):
/// an `xml` value as it is, anything else escaped as element content unless
/// `raw`. An array is one `element` for each of its items.
fn mapped(value: &Value, zone: types::Zone, raw: bool) -> Result<String, SqlError> {
    let out = match value {
        Value::Xml(s) => return Ok(xml::output(s)),
        Value::Array(_, items) => {
            let mut out = String::new();
            for item in items.unnest() {
                let Some(item) = item.as_ref().filter(|v| !v.is_null()) else { continue; };
                let inner = mapped(item, zone, false)?;
                out.push_str("<element>");
                out.push_str(&inner);
                out.push_str("</element>");
                types::within(out.len())?;
            }
            return Ok(out);
        }
        Value::Bool(b) => String::from(if *b { "true" } else { "false" }),
        Value::Bytea(b) if zone.style().xml_hex => b.iter().map(|b| format!("{:02X}", b)).collect(),
        Value::Bytea(b) => base64(b),
        Value::Temporal(_) if matches!(types::type_of(value), Type::Date | Type::Timestamp | Type::Timestamptz) =>
            schema_time(value, zone)?,
        other => types::format_in(other, zone).unwrap_or_default(),
    };
    if let Some(c) = xml::forbidden(&out) {
        return Err(SqlError::new("2200N", "invalid XML content".to_string())
            .with_detail(format!("Character U+{:04X} is not allowed in XML.", u32::from(c))));
    }
    Ok(if raw { out } else { xml::escape(&out) })
}

fn element(out: &mut String, name: &str, attributes: &str, content: Option<&str>) -> Result<(), SqlError> {
    out.push('<');
    out.push_str(name);
    out.push_str(attributes);
    match content {
        Some(content) => {
            out.push('>');
            out.push_str(content);
            out.push_str("</");
            out.push_str(name);
            out.push('>');
        }
        None => out.push_str("/>"),
    }
    types::within(out.len())?;
    Ok(())
}

/// Evaluates a form over its already evaluated arguments.
pub(crate) fn apply(name: &str, args: &[Value], zone: types::Zone) -> Result<Value, SqlError> {
    let text = |i: usize| match args.get(i) { Some(Value::Text(s) | Value::Xml(s)) => Some(s.as_str()), _ => None };
    let null = |i: usize| args.get(i).is_none_or(Value::is_null);
    Ok(match name {
        "#xmlparse" => match text(1) {
            Some(s) => Value::Xml(types::xml_value(s, text(0) == Some("document"))?),
            None => Value::Null,
        },
        "#xmlfit" => match (args.first(), args.get(1)) {
            (Some(Value::Text(s)), Some(Value::Int4(n))) => Value::Text(fit(s, *n, false)?),
            (Some(Value::Bpchar(s)), Some(Value::Int4(n))) => Value::Bpchar(fit(s, *n, true)?),
            (value, _) => value.cloned().unwrap_or(Value::Null),
        },
        "#xmlserialize" => match text(1) {
            Some(s) => {
                if text(0) == Some("document") && xml::check(s, xml::Mode::Document).is_err() {
                    return Err(SqlError::new("2200L", "not an XML document".to_string()));
                }
                Value::Text(s.to_string())
            }
            None => Value::Null,
        },
        "#xmlconcat" => {
            let values: Vec<&str> = (0..args.len()).filter_map(text).collect();
            if values.is_empty() { return Ok(Value::Null); }
            types::within(values.iter().fold(0usize, |n, s| n.saturating_add(s.len())))?;
            Value::Xml(xml::concat(&values))
        }
        "#xmlexists" => match (text(0), text(1)) {
            (Some(path), Some(document)) => Value::Bool(xpath_exists(path, document, None)?),
            _ => Value::Null,
        },
        "#xmlisdocument" => text(0).map_or(Value::Null, |s| Value::Bool(xml::check(s, xml::Mode::Document).is_ok())),
        "#xmlforest" => {
            let mut out = String::new();
            let mut any = false;
            for pair in args.chunks(2) {
                let [Value::Text(n), v] = pair else { return Err(crate::scalar::bad()); };
                if v.is_null() { continue; }
                any = true;
                let content = mapped(v, zone, false)?;
                element(&mut out, n, "", Some(&content))?;
            }
            if any { Value::Xml(out) } else { Value::Null }
        }
        "#xmlelement" => {
            let (Some(Value::Text(n)), Some(Value::Int4(count))) = (args.first(), args.get(1)) else { return Err(crate::scalar::bad()); };
            let split = usize::try_from(*count).map_err(|_| crate::scalar::bad())?.saturating_mul(2).saturating_add(2);
            let mut attributes = String::new();
            for pair in args.get(2..split).ok_or_else(crate::scalar::bad)?.chunks(2) {
                let [Value::Text(a), v] = pair else { return Err(crate::scalar::bad()); };
                if v.is_null() { continue; }
                let value = xml::escape_attribute(&mapped(v, zone, true)?);
                attributes.push_str(&format!(" {}=\"{}\"", a, value));
                types::within(attributes.len())?;
            }
            let mut content = None;
            for v in args.get(split..).ok_or_else(crate::scalar::bad)? {
                if v.is_null() { continue; }
                let part = mapped(v, zone, false)?;
                let so_far: &mut String = content.get_or_insert_with(String::new);
                so_far.push_str(&part);
                types::within(so_far.len())?;
            }
            let mut out = String::new();
            element(&mut out, n, &attributes, content.as_deref())?;
            Value::Xml(out)
        }
        "#xmlpi" => {
            let Some(target) = text(0) else { return Err(crate::scalar::bad()); };
            if args.len() > 1 && null(1) { return Ok(Value::Null); }
            Value::Xml(xml::instruction(target, text(1)).map_err(|_| {
                SqlError::new("2200T", "invalid XML processing instruction".to_string())
                    .with_detail("XML processing instruction cannot contain \"?>\".".to_string())
            })?)
        }
        "#xmlroot" => match text(0) {
            Some(value) => {
                let standalone = match text(2) {
                    Some("yes") => xml::Standalone::Yes,
                    Some("no") => xml::Standalone::No,
                    Some("novalue") => xml::Standalone::Remove,
                    _ => xml::Standalone::Keep,
                };
                Value::Xml(xml::root(value, text(1), standalone))
            }
            None => Value::Null,
        },
        _ => return Err(crate::scalar::bad()),
    })
}

/// The bytes of one `xpath` result.
const RESULT_LIMIT: usize = 64 << 20;

fn xpath_error(e: xml::XPathError) -> SqlError {
    use xml::XPathError::*;
    let object = |detail: &str| SqlError::new("XX000", "could not create XPath object".to_string()).with_detail(detail.to_string());
    match e {
        Empty => SqlError::new("22000", "empty XPath expression".to_string()),
        Syntax => SqlError::new("XX000", "invalid XPath expression".to_string()).with_detail("Invalid expression".to_string()),
        Unfinished => SqlError::new("XX000", "invalid XPath expression".to_string()).with_detail("Unfinished literal".to_string()),
        UndefinedVariable => object("Undefined variable"),
        InvalidType => object("Invalid type"),
        ArgumentCount => object("Invalid number of arguments"),
        Unsupported(what) => SqlError::new("0A000", format!("{} is not supported yet", what)),
        UnknownFunction => object("Unregistered function"),
        UnknownPrefix => object("Undefined namespace prefix"),
        TooComplex => SqlError::new("54001", "XPath expression or its result is too complex".to_string()),
    }
}

/// The third argument of `xpath`: rows of a prefix and its URI.
fn namespace_pairs(value: Option<&Value>) -> Result<Vec<(String, String)>, SqlError> {
    let Some(Value::Array(_, array)) = value else { return Ok(Vec::new()); };
    if array.cardinality() == 0 { return Ok(Vec::new()); }
    let shape = array.shape();
    if shape.len() != 2 || shape.get(1).map_or(0, |d| d.0) != 2 {
        return Err(SqlError::new("22000", "invalid array for XML namespace mapping".to_string())
            .with_detail("The array must be two-dimensional with length of the second axis equal to 2.".to_string()));
    }
    let mut pairs = Vec::new();
    let mut items = array.unnest();
    while let (Some(prefix), Some(uri)) = (items.next(), items.next()) {
        let (Some(Value::Text(prefix)), Some(Value::Text(uri))) = (prefix, uri) else {
            return Err(SqlError::new("22004", "neither namespace name nor URI may be null".to_string()));
        };
        pairs.push((prefix.clone(), uri.clone()));
    }
    Ok(pairs)
}

/// The document and what `path` finds in it.
fn searched(path: &str, document: &str, namespaces: Option<&Value>) -> Result<(xml::Tree, xml::Outcome), SqlError> {
    let pairs = namespace_pairs(namespaces)?;
    let tree = xml::parse(document, xml::Mode::Document).map_err(|e| {
        SqlError::new("2200M", "could not parse XML document".to_string()).with_detail(format!("line {}: {}", e.line, e.reason))
    })?;
    let compiled = xml::compile(path, &pairs).map_err(xpath_error)?;
    let found = xml::evaluate(&tree, &compiled).map_err(xpath_error)?;
    Ok((tree, found))
}

/// `xpath`: the nodes found, or the one value that the expression computes.
pub(crate) fn xpath(path: &str, document: &str, namespaces: Option<&Value>, zone: types::Zone) -> Result<Value, SqlError> {
    let (tree, found) = searched(path, document, namespaces)?;
    let items = match found {
        xml::Outcome::Nodes(nodes) => xml::render(&tree, &nodes, RESULT_LIMIT).map_err(xpath_error)?,
        xml::Outcome::Text(s) => vec![xml::escape(&s)],
        xml::Outcome::Boolean(b) => vec![b.to_string()],
        xml::Outcome::Number(n) => vec![types::format_in(&Value::Float8(n), zone).unwrap_or_default()],
    };
    let items: Vec<Value> = items.into_iter().map(Value::Xml).collect();
    types::arrays::vector(Type::Xml, items)
}

/// `xpath_exists` and `XMLEXISTS`. Like PostgreSQL, a computed value counts
/// as found, whatever it is.
pub(crate) fn xpath_exists(path: &str, document: &str, namespaces: Option<&Value>) -> Result<bool, SqlError> {
    Ok(match searched(path, document, namespaces)?.1 {
        xml::Outcome::Nodes(nodes) => !nodes.is_empty(),
        _ => true,
    })
}

/// `xmlagg`: the values as `XMLCONCAT` would join them.
pub(crate) fn aggregated(values: &[String]) -> Value {
    if values.is_empty() { return Value::Null; }
    let values: Vec<&str> = values.iter().map(String::as_str).collect();
    Value::Xml(xml::concat(&values))
}
