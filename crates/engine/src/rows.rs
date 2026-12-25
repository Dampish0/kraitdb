//! Rows as values: how the binder spells a whole-row reference, how composite
//! and array values become JSON, and how JSON objects become rows.
//!
//! A whole row is bound as a call named `#whole`, then the FROM item's name,
//! then its column names, separated by NUL (which no name can hold). The first
//! argument says whether the item is there, as the padded side of an outer
//! join isn't; the rest are its columns.

use super::*;

/// How deep a JSON conversion follows values inside values.
const MAX_DEPTH: u32 = 64;

pub(crate) fn whole_name(entry: &str, names: &[String]) -> String {
    let mut call = format!("#whole\0{}", entry);
    for name in names {
        call.push('\0');
        call.push_str(name);
    }
    call
}

/// The FROM item and column names of a `#whole` call.
pub(crate) fn whole_parts(call: &str) -> Option<(&str, std::str::Split<'_, char>)> {
    let mut parts = call.strip_prefix("#whole\0")?.split('\0');
    let entry = parts.next()?;
    Some((entry, parts))
}

/// The name of the field at `i` of a record that has none: `f1`, `f2`, ...
pub(crate) fn positional(i: usize) -> String { format!("f{}", i.saturating_add(1)) }

/// The value of a `#whole` call of type `ty`, from its evaluated arguments.
pub(crate) fn whole_value(call: &str, ty: Type, values: Vec<Value>, types: impl Iterator<Item = Type>) -> Value {
    if values.first() != Some(&Value::Bool(true)) { return Value::Null; }
    let oid = ty.oid();
    let names = match whole_parts(call) {
        Some((_, names)) if oid == 2249 => Some(names.map(String::from).collect::<Vec<_>>().into()),
        _ => None,
    };
    Value::Record(oid, types.zip(values).skip(1).collect(), names)
}

fn too_deep() -> SqlError { SqlError::new("54001", "stack depth limit exceeded".to_string()) }

/// A value as a JSON builder or aggregate takes it: composites and arrays are
/// converted here, scalars keep their text.
pub(crate) enum Datum {
    Scalar(String),
    Document(json::Json),
}

impl Datum {
    pub fn input<'a>(&'a self, value: &'a Value) -> json::Input<'a> {
        match self {
            Datum::Scalar(s) => scalar::input(value, s),
            Datum::Document(j) => json::Input::Json(j),
        }
    }
}

/// Whether `json_agg` starts a new line before this value.
pub(crate) fn composite_value(v: &Value) -> bool {
    matches!(v, Value::Record(..) | Value::SearchRecord(_) | Value::Array(..))
}

impl Engine {
    pub(super) fn datum(&self, v: &Value) -> Result<Datum, SqlError> {
        if composite_value(v) { return Ok(Datum::Document(self.json_value(v, false)?)); }
        Ok(Datum::Scalar(types::format_json(v, self.settings.zone).unwrap_or_default()))
    }

    /// `to_json`, `row_to_json` and `array_to_json`. `pretty` breaks the lines
    /// of the outermost row or array only.
    pub(super) fn json_value(&self, v: &Value, pretty: bool) -> Result<json::Json, SqlError> {
        let mut out = String::new();
        self.write_json(v, pretty, 0, &mut out)?;
        Ok(json::Json::parse(&out)?)
    }

    fn write_json(&self, v: &Value, pretty: bool, depth: u32, out: &mut String) -> Result<(), SqlError> {
        if depth > MAX_DEPTH { return Err(too_deep()); }
        types::within(out.len())?;
        let next = depth.saturating_add(1);
        match v {
            Value::Null => out.push_str("null"),
            Value::Hstore(h) => out.push_str(&h.json(false)),
            Value::Record(oid, fields, names) => {
                let declared = if *oid == 2249 { None } else { self.row_fields(*oid) };
                out.push('{');
                for (i, (_, field)) in fields.iter().enumerate() {
                    if i > 0 { out.push_str(if pretty { ",\n " } else { "," }); }
                    let name = declared.as_ref().and_then(|f| f.get(i)).map(|f| f.0.clone())
                        .or_else(|| names.as_ref().and_then(|n| n.get(i)).cloned())
                        .unwrap_or_else(|| positional(i));
                    out.push_str(json::Input::Text(&name).to_json()?.as_str());
                    out.push(':');
                    self.write_json(field, false, next, out)?;
                }
                out.push('}');
            }
            Value::SearchRecord(fields) => {
                out.push('{');
                for (i, field) in fields.iter().enumerate() {
                    if i > 0 { out.push(','); }
                    out.push_str(&format!("\"{}\":", positional(i)));
                    self.write_json(field, false, next, out)?;
                }
                out.push('}');
            }
            Value::Array(_, a) => {
                let shape: Vec<usize> = a.shape().iter().map(|d| usize::try_from(d.0).unwrap_or(0)).collect();
                self.write_json_array(&shape, &mut a.unnest(), pretty, next, out)?;
            }
            Value::Json(j) => out.push_str(j.as_str()),
            Value::Jsonb(j) => out.push_str(&j.to_string()),
            _ => {
                let s = types::format_json(v, self.settings.zone).unwrap_or_default();
                out.push_str(scalar::input(v, &s).to_json()?.as_str());
            }
        }
        Ok(())
    }

    fn write_json_array(&self, shape: &[usize], items: &mut std::slice::Iter<'_, Option<Value>>,
        pretty: bool, depth: u32, out: &mut String) -> Result<(), SqlError> {
        out.push('[');
        if let Some((&n, inner)) = shape.split_first() {
            for i in 0..n {
                self.check_cancel()?;
                if i > 0 { out.push_str(if pretty { ",\n " } else { "," }); }
                if inner.is_empty() {
                    match items.next() {
                        Some(Some(item)) => self.write_json(item, false, depth, out)?,
                        _ => out.push_str("null"),
                    }
                } else {
                    self.write_json_array(inner, items, false, depth, out)?;
                }
            }
        }
        out.push(']');
        Ok(())
    }
}

/// A column that JSON fills: of a row type, or of a column definition list.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Field {
    pub name: String,
    pub ty: Type,
    pub modifier: Option<usize>,
    pub domain: u32,
}

fn bad_call(message: String) -> SqlError { SqlError::new("22023", message) }

/// The members of a JSON object that fills a row.
fn members(doc: &json::Json) -> Result<Vec<(String, json::Json)>, SqlError> {
    match doc.kind() {
        "object" => Ok(doc.each()?),
        "array" => Err(bad_call("cannot call populate_composite on an array".to_string())),
        _ => Err(bad_call("cannot call populate_composite on a scalar".to_string())),
    }
}

/// The objects of the array that `function`, one of the `..._recordset`s, takes.
pub(crate) fn recordset(function: &str, doc: &json::Json) -> Result<Vec<json::Json>, SqlError> {
    let kind = doc.kind();
    if kind != "array" {
        let what = if function.starts_with("jsonb") { "a non-array" }
            else if kind == "object" { "an object" }
            else { "a scalar" };
        return Err(bad_call(format!("cannot call {} on {}", function, what)));
    }
    let items = doc.elements()?;
    if items.iter().any(|i| i.kind() != "object") {
        return Err(bad_call(format!("argument of {} must be an array of objects", function)));
    }
    Ok(items)
}

impl Engine {
    /// The columns of the row type `oid`, as JSON fills them.
    pub(super) fn row_columns(&self, oid: u32) -> Option<Vec<Field>> {
        let table = self.tables.values().find(|t| oid != 0 && system::relations::row_type(t.oid) == oid);
        if let Some(t) = table {
            return Some(t.columns.iter().map(|c|
                Field { name: c.name.clone(), ty: c.ty, modifier: c.max_length, domain: c.domain }).collect());
        }
        let domains = self.objects.types.get(&oid).map(|t| t.domains.as_slice()).unwrap_or_default();
        let modifiers = self.objects.types.get(&oid).map(|t| t.modifiers.as_slice()).unwrap_or_default();
        Some(self.row_fields(oid)?.into_iter().enumerate().map(|(i, (name, ty))|
            Field { name, ty, modifier: modifiers.get(i).copied().flatten(), domain: domains.get(i).copied().unwrap_or(0) }).collect())
    }

    /// One row from the object `doc`: a column it lacks keeps its value in
    /// `base`, or is NULL.
    pub(super) fn populate_row(&self, doc: &json::Json, fields: &[Field], base: Option<&[(Type, Value)]>)
        -> Result<Vec<Value>, SqlError> {
        self.populate_at(doc, fields, base, 0)
    }

    fn populate_at(&self, doc: &json::Json, fields: &[Field], base: Option<&[(Type, Value)]>, depth: u32)
        -> Result<Vec<Value>, SqlError> {
        let members = members(doc)?;
        let mut row = Vec::with_capacity(fields.len());
        for (i, field) in fields.iter().enumerate() {
            self.check_cancel()?;
            // The last of repeated keys wins.
            let value = match members.iter().rev().find(|m| m.0 == field.name) {
                Some((_, v)) => self.from_json(v, field, depth)?,
                None => {
                    let value = base.and_then(|b| b.get(i)).map_or(Value::Null, |p| p.1.clone());
                    self.check_domain(field.domain, &value)?;
                    value
                }
            };
            row.push(value);
        }
        Ok(row)
    }

    pub(crate) fn from_json(&self, doc: &json::Json, field: &Field, depth: u32) -> Result<Value, SqlError> {
        if depth > MAX_DEPTH { return Err(too_deep()); }
        let ty = field.ty;
        let value = if doc.kind() == "null" {
            Value::Null
        } else if ty == Type::Json {
            Value::Json(doc.clone())
        } else if ty == Type::Jsonb {
            Value::Jsonb(json::Jsonb::parse(doc.as_str())?)
        } else if let Some(element) = ty.element() {
            match doc.kind() {
                "array" => self.array_from_json(doc, element, field, depth)?,
                "string" => self.from_text(doc, field)?,
                _ => {
                    let mut e = SqlError::new("22P02", "expected JSON array".to_string());
                    e.hint = Some(format!("See the value of key \"{}\".", field.name));
                    return Err(e);
                }
            }
        } else {
            match (self.row_columns(ty.oid()), doc.kind()) {
                (Some(columns), "object") if matches!(ty, Type::Named(_)) => {
                    let values = self.populate_at(doc, &columns, None, depth.saturating_add(1))?;
                    Value::Record(ty.oid(), columns.iter().map(|c| c.ty).zip(values).collect(), None)
                }
                _ => self.from_text(doc, field)?,
            }
        };
        let mut value = value;
        apply_modifier(&mut value, field.modifier)?;
        self.check_domain(field.domain, &value)?;
        Ok(value)
    }

    /// The type's input function, on a string's contents or other JSON's text.
    fn from_text(&self, doc: &json::Json, field: &Field) -> Result<Value, SqlError> {
        let text = match doc.kind() {
            "string" => doc.text()?.unwrap_or_default(),
            _ => doc.as_str().to_string(),
        };
        if builtin_domains::is(field.domain) {
            let array = doc.kind() == "string" && field.ty.element().is_some();
            return self.builtin_value(field.domain,array,&Value::Text(text));
        }
        if matches!(field.ty.element().unwrap_or(field.ty), Type::Named(_)) {
            return self.named_value(field.ty, &Value::Text(text));
        }
        Ok(types::parse_in(field.ty, &text, self.clock()?)?)
    }

    /// A JSON array as a SQL array. The first element of each level gives the
    /// number of dimensions, unless the elements are themselves JSON.
    fn array_from_json(&self, doc: &json::Json, element: Type, field: &Field, depth: u32) -> Result<Value, SqlError> {
        let mut shape = Vec::new();
        let mut level = Some(doc.clone());
        while let Some(doc) = level.take() {
            if doc.kind() != "array" || shape.len() >= 6 { break; }
            let items = doc.elements()?;
            shape.push(items.len());
            level = items.into_iter().next();
            if matches!(element, Type::Json | Type::Jsonb) { break; }
        }
        let item = Field { name: field.name.clone(), ty: element, modifier: None, domain: 0 };
        let mut data = Vec::new();
        self.array_items(doc, &shape, &item, depth.saturating_add(1), &mut data)?;
        let dims = shape.iter().map(|&n| Ok((i32::try_from(n).map_err(|_| too_deep())?, 1)))
            .collect::<Result<Vec<_>, SqlError>>()?;
        Ok(Value::Array(element, Box::new(array::Array::new(dims, data)?)))
    }

    fn array_items(&self, doc: &json::Json, shape: &[usize], item: &Field, depth: u32, data: &mut Vec<Option<Value>>)
        -> Result<(), SqlError> {
        let Some((&n, inner)) = shape.split_first() else { return Ok(()); };
        let items = if doc.kind() == "array" { Some(doc.elements()?) } else { None };
        let Some(items) = items.filter(|i| i.len() == n) else {
            return Err(SqlError::new("22P02", "malformed JSON array".to_string())
                .with_detail("Multidimensional arrays must have sub-arrays with matching dimensions.".to_string()));
        };
        for doc in &items {
            self.check_cancel()?;
            if inner.is_empty() {
                data.push(types::arrays::item(self.from_json(doc, item, depth)?));
            } else {
                self.array_items(doc, inner, item, depth, data)?;
            }
        }
        Ok(())
    }
}
