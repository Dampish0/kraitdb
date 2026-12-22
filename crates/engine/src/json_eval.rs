//! Running the SQL/JSON forms: constructors, predicates and the queries, whose
//! behaviors JSON_TABLE's columns share.
use super::*;
use json_sql::{textual, Output, Words};

/// Nesting that `WITH UNIQUE KEYS` follows.
const MAX_DEPTH: u32 = 1000;

fn duplicate(key: Option<&str>) -> SqlError {
    let message = match key {
        Some(key) => format!("duplicate JSON object key value: {}", key),
        None => "duplicate JSON object key value".to_string(),
    };
    SqlError::new("22030", message)
}

/// The text of a string or bytea document.
fn source(v: &Value) -> Result<std::borrow::Cow<'_, str>, SqlError> {
    Ok(match v {
        Value::Text(s) | Value::Bpchar(s) => s.as_str().into(),
        Value::Json(j) => j.as_str().into(),
        Value::Jsonb(j) => j.to_string().into(),
        Value::Bytea(b) => std::str::from_utf8(b).map_err(|_|
            SqlError::new("22021", "invalid byte sequence for encoding \"UTF8\"".to_string()))?.into(),
        _ => return Err(scalar::bad()),
    })
}

fn unique(doc: &json::Json, depth: u32) -> Result<bool, SqlError> {
    if depth > MAX_DEPTH { return Err(SqlError::new("54001", "stack depth limit exceeded".to_string())); }
    let next = depth.saturating_add(1);
    match doc.kind() {
        "object" => {
            let mut seen = std::collections::BTreeSet::new();
            for (key, value) in doc.each()? {
                if !seen.insert(key) || !unique(&value, next)? { return Ok(false); }
            }
        }
        "array" => {
            for value in doc.elements()? {
                if !unique(&value, next)? { return Ok(false); }
            }
        }
        _ => {}
    }
    Ok(true)
}

impl Engine {
    /// A constructed document as the RETURNING type.
    fn json_output(&self, doc: json::Json, out: Output) -> Result<Value, SqlError> {
        let mut value = match out.ty {
            Type::Json => Value::Json(doc),
            Type::Jsonb => Value::Jsonb(json::Jsonb::parse(doc.as_str())?),
            Type::Bytea => Value::Bytea(doc.as_str().as_bytes().to_vec()),
            Type::Bpchar => Value::Bpchar(doc.as_str().to_string()),
            _ => Value::Text(doc.as_str().to_string()),
        };
        apply_modifier(&mut value, out.modifier)?;
        self.check_domain(out.domain, &value)?;
        Ok(value)
    }

    fn constructor(&self, words: Words<'_>, values: &[Value], out: Output) -> Result<Value, SqlError> {
        let mut data = Vec::new();
        for v in values { data.push(self.datum(v)?); }
        let inputs: Vec<json::Input<'_>> = data.iter().zip(values).map(|(d, v)| d.input(v)).collect();
        let doc = match words.form() {
            "object" => {
                let mut kept = Vec::new();
                let mut seen = std::collections::BTreeSet::new();
                for pair in inputs.chunks(2) {
                    let (Some(&key), Some(&value)) = (pair.first(), pair.get(1)) else { return Err(scalar::bad()); };
                    if matches!(key, json::Input::Null) && out.ty == Type::Jsonb {
                        json::Jsonb::build_object(&[key, value])?;
                    }
                    if words.has("unique") {
                        // The key as an object writes it, so that 1 and '1' clash.
                        let written = json::Json::build_object(&[key, json::Input::Null])?.as_str().to_string();
                        let quoted = written.strip_prefix('{').and_then(|s| s.strip_suffix(" : null}")).unwrap_or("").to_string();
                        if !seen.insert(quoted.clone()) { return Err(duplicate(Some(&quoted))); }
                    }
                    if words.has("absent") && matches!(value, json::Input::Null) && !matches!(key, json::Input::Null) { continue; }
                    kept.push(key);
                    kept.push(value);
                }
                json::Json::build_object(&kept)?
            }
            _ => {
                let kept: Vec<_> = inputs.into_iter()
                    .filter(|v| words.has("null") || !matches!(v, json::Input::Null)).collect();
                json::Json::build_array(&kept)?
            }
        };
        self.json_output(doc, out)
    }

    fn array_query(&self, words: Words<'_>, value: &Value, out: Output) -> Result<Value, SqlError> {
        let Value::Array(_, array) = value else { return Ok(Value::Null); };
        let mut items = Vec::new();
        let mut any = false;
        for item in array.unnest() {
            any = true;
            let Some(item) = item else { continue; };
            items.push(if words.has("format") { Value::Json(json::Json::parse(&source(item)?)?) } else { item.clone() });
        }
        if !any { return Ok(Value::Null); }
        self.constructor(Words::read("#json array").ok_or_else(scalar::bad)?, &items, out)
    }

    /// Every form but the queries, over evaluated arguments.
    fn json_form(&self, words: Words<'_>, values: &[Value], ty: Type) -> Result<Value, SqlError> {
        let out = Output::of(words, ty);
        let first = values.first().unwrap_or(&Value::Null);
        match words.form() {
            "object" | "array" => return self.constructor(words, values, out),
            "arrayquery" => return self.array_query(words, first, out),
            _ => {}
        }
        if first.is_null() { return Ok(Value::Null); }
        match words.form() {
            "format" => Ok(Value::Json(json::Json::parse(&source(first)?)?)),
            "parse" => {
                let doc = json::Json::parse(&source(first)?)?;
                if words.has("unique") && !unique(&doc, 0)? { return Err(duplicate(None)); }
                Ok(Value::Json(doc))
            }
            "scalar" => {
                let data = self.datum(first)?;
                Ok(Value::Json(data.input(first).to_json()?))
            }
            "serialize" => {
                let text = source(first)?;
                json::Json::parse(&text)?;
                if out.ty == Type::Bytea { return self.json_output(json::Json::parse(&text)?, out); }
                let mut value = if out.ty == Type::Bpchar { Value::Bpchar(text.into_owned()) } else { Value::Text(text.into_owned()) };
                apply_modifier(&mut value, out.modifier)?;
                self.check_domain(out.domain, &value)?;
                Ok(value)
            }
            "is" => {
                let Ok(doc) = source(first).and_then(|s| Ok(json::Json::parse(&s)?)) else { return Ok(Value::Bool(false)); };
                let kind = doc.kind();
                let of_type = match words.get("type") {
                    Some("scalar") => !matches!(kind, "array" | "object"),
                    Some(wanted) => kind == wanted,
                    None => true,
                };
                Ok(Value::Bool(of_type && (!words.has("unique") || unique(&doc, 0)?)))
            }
            "agg" => {
                let doc = json::Json::parse(&source(first)?)?;
                self.json_output(doc, out)
            }
            _ => Err(scalar::bad()),
        }
    }
}

/// What a JSON query does where it finds nothing or fails.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Behavior { Error, Null, True, False, EmptyArray, EmptyObject, Default }

impl Behavior {
    fn read(word: &str) -> Behavior {
        match word {
            "error" => Behavior::Error, "true" => Behavior::True, "false" => Behavior::False,
            "emptyarray" => Behavior::EmptyArray, "emptyobject" => Behavior::EmptyObject,
            "default" => Behavior::Default, _ => Behavior::Null,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Form { Exists, Value, Query }

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Wrap { None, Conditional, Always }

/// One query's clauses. JSON_TABLE makes one per column.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Query {
    pub form: Form,
    pub out: Output,
    pub wrap: Wrap,
    pub omit: bool,
    pub on_empty: Option<Behavior>,
    pub on_error: Behavior,
    /// The JSON_TABLE column, for messages.
    pub column: Option<String>,
}

impl Query {
    pub fn read(form: Form, words: Words<'_>, out: Output, column: Option<String>) -> Query {
        let wrap = match words.get("wrap") { Some("cond") => Wrap::Conditional, Some(_) => Wrap::Always, None => Wrap::None };
        let fallback = if form == Form::Exists { Behavior::False } else { Behavior::Null };
        Query { form, out, wrap, omit: words.has("quotes=omit"), on_empty: words.get("empty").map(Behavior::read),
            on_error: words.get("error").map_or(fallback, Behavior::read), column }
    }

    fn name(&self) -> &'static str {
        match self.form { Form::Exists => "JSON_EXISTS", Form::Value => "JSON_VALUE", Form::Query => "JSON_QUERY" }
    }
}

/// Errors a behavior may stand in for: bad data, not a canceled statement.
fn soft(e: &SqlError) -> bool { e.code.starts_with("22") || e.code.starts_with("23") }

impl Engine {
    /// The value for a behavior other than ERROR. `default` evaluates the
    /// DEFAULT expression of ON EMPTY (`true`) or ON ERROR.
    fn behave(&self, q: &Query, behavior: Behavior, empty: bool,
        default: &dyn Fn(bool) -> Result<Value, SqlError>) -> Result<Value, SqlError> {
        let value = match behavior {
            Behavior::Default => default(empty)?,
            Behavior::True | Behavior::False => return self.json_truth(q, behavior == Behavior::True),
            Behavior::EmptyArray => self.json_item(q, &json::Jsonb::parse("[]")?)?,
            Behavior::EmptyObject => self.json_item(q, &json::Jsonb::parse("{}")?)?,
            _ => Value::Null,
        };
        self.check_domain(q.out.domain, &value)?;
        Ok(value)
    }

    fn json_truth(&self, q: &Query, found: bool) -> Result<Value, SqlError> {
        let value = match q.out.ty {
            Type::Bool => Value::Bool(found),
            Type::Int4 => Value::Int4(i32::from(found)),
            Type::Jsonb => Value::Jsonb(json::Jsonb::parse(if found { "true" } else { "false" })?),
            ty => types::parse_in(ty, if found { "true" } else { "false" }, self.clock()?)?,
        };
        self.check_domain(q.out.domain, &value)?;
        Ok(value)
    }

    /// One item as the result type.
    fn json_item(&self, q: &Query, item: &json::Jsonb) -> Result<Value, SqlError> {
        let Output { ty, modifier, domain } = q.out;
        let string = item.kind() == "string";
        let container = ty.element().is_some() || matches!(ty, Type::Named(_)) && self.row_columns(ty.oid()).is_some();
        let omit = q.omit && string;
        let mut value = if item.kind() == "null" && (q.form == Form::Value || !matches!(ty, Type::Json | Type::Jsonb)) {
            Value::Null
        } else if ty == Type::Jsonb && !omit {
            Value::Jsonb(item.clone())
        } else if ty == Type::Json && !omit {
            Value::Json(json::Json::parse(&item.to_string())?)
        } else if container && !omit && !string {
            let doc = json::Json::parse(&item.to_string())?;
            let name = q.column.clone().unwrap_or_default();
            return self.from_json(&doc, &rows::Field { name, ty, modifier, domain }, 0);
        } else {
            let text = match item.text() {
                // As boolean output spells it, where JSON_VALUE gives text.
                Some(s) if q.form == Form::Value && item.kind() == "boolean" && textual(ty) => s.chars().take(1).collect(),
                Some(s) if string && (q.form == Form::Value || q.omit) => s,
                _ => item.to_string(),
            };
            if matches!(ty.element().unwrap_or(ty), Type::Named(_)) {
                self.named_value(ty, &Value::Text(text))?
            } else if ty == Type::Text || ty == Type::Varchar {
                Value::Text(text)
            } else {
                types::parse_in(ty, &text, self.clock()?)?
            }
        };
        apply_modifier(&mut value, modifier)?;
        self.check_domain(domain, &value)?;
        Ok(value)
    }

    /// The result for the items the path found.
    fn json_found(&self, q: &Query, items: &[json::Jsonb]) -> Result<Value, SqlError> {
        if q.form == Form::Exists { return self.json_truth(q, !items.is_empty()); }
        if q.form == Form::Value {
            let message = "JSON path expression in JSON_VALUE must return single scalar item";
            let [item] = items else { return Err(SqlError::new("22034", message.to_string())); };
            if matches!(item.kind(), "array" | "object") { return Err(SqlError::new("2203F", message.to_string())); }
            return self.json_item(q, item);
        }
        let wrap = q.wrap == Wrap::Always || q.wrap == Wrap::Conditional && items.len() > 1;
        if wrap {
            let parts: Vec<json::Input<'_>> = items.iter().map(json::Input::Jsonb).collect();
            return self.json_item(q, &json::Jsonb::build_array(&parts)?);
        }
        let [item] = items else {
            let mut e = SqlError::new("22034", format!("JSON path expression in {} must return single item when no wrapper is requested", q.name()));
            e.hint = Some("Use the WITH WRAPPER clause to wrap SQL/JSON items into an array.".to_string());
            return Err(e);
        };
        self.json_item(q, item)
    }

    pub(crate) fn json_query(&self, q: &Query, doc: &json::Jsonb, path: &json::JsonPath, vars: Option<&json::Jsonb>,
        default: &dyn Fn(bool) -> Result<Value, SqlError>) -> Result<Value, SqlError> {
        let result = match path.query(doc, vars, false) {
            Ok(items) if items.is_empty() && q.form != Form::Exists => {
                return match q.on_empty {
                    Some(Behavior::Error) => {
                        let of = q.column.as_ref().map_or_else(String::new, |c| format!(" of column \"{}\"", c));
                        Err(SqlError::new("22035", format!("no SQL/JSON item found for specified path{}", of)))
                    }
                    Some(behavior) => self.behave(q, behavior, true, default),
                    None => self.behave(q, Behavior::Null, true, default),
                };
            }
            Ok(items) => self.json_found(q, &items),
            Err(e) => Err(e),
        };
        match result {
            Err(e) if soft(&e) && q.on_error != Behavior::Error => self.behave(q, q.on_error, false, default),
            other => other,
        }
    }

    /// A context item as jsonb.
    pub(crate) fn json_context_item(&self, v: &Value) -> Result<json::Jsonb, SqlError> {
        match v {
            Value::Jsonb(j) => Ok(j.clone()),
            _ => Ok(json::Jsonb::parse(&source(v)?)?),
        }
    }

    /// The `PASSING` object, from names and values in turn.
    pub(crate) fn json_passing(&self, pairs: &[Value]) -> Result<Option<json::Jsonb>, SqlError> {
        if pairs.is_empty() { return Ok(None); }
        let mut data = Vec::new();
        for v in pairs { data.push(self.datum(v)?); }
        let inputs: Vec<json::Input<'_>> = data.iter().zip(pairs).map(|(d, v)| d.input(v)).collect();
        Ok(Some(json::Jsonb::build_object(&inputs)?))
    }
}

/// Evaluates a `#json` call. A DEFAULT is evaluated only when it is used.
pub(crate) fn eval_call(engine: &Execution, name: &str, args: &[Bound], ty: Type, row: &[Value], aggregates: &[Value])
    -> Result<Value, SqlError> {
    let words = Words::read(name).ok_or_else(scalar::bad)?;
    let db = engine.engine;
    let form = match words.form() {
        "exists" => Form::Exists,
        "value" => Form::Value,
        "query" => Form::Query,
        _ => {
            let mut values = Vec::new();
            for a in args { values.push(eval::eval(engine, a, row, aggregates)?); }
            return db.json_form(words, &values, ty);
        }
    };
    let used = words.number("vars").unwrap_or(0).saturating_mul(2).saturating_add(2);
    let mut values = Vec::new();
    for a in args.iter().take(used) { values.push(eval::eval(engine, a, row, aggregates)?); }
    let (Some(doc), Some(path)) = (values.first(), values.get(1)) else { return Err(scalar::bad()); };
    let Value::JsonPath(path) = path else { return Ok(Value::Null); };
    if doc.is_null() { return Ok(Value::Null); }
    let doc = db.json_context_item(doc)?;
    let vars = db.json_passing(values.get(2..).unwrap_or(&[]))?;
    let q = Query::read(form, words, Output::of(words, ty), None);
    let default = |empty: bool| {
        // ON EMPTY's expression comes before ON ERROR's.
        let skip = usize::from(!empty && q.on_empty == Some(Behavior::Default));
        let arg = args.get(used.saturating_add(skip)).ok_or_else(scalar::bad)?;
        eval::eval(engine, arg, row, aggregates)
    };
    db.json_query(&q, &doc, path, vars.as_ref(), &default)
}
