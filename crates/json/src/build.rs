//! SQL scalar inputs use the binder's output spelling for numeric and text.
use super::*;

#[derive(Clone, Copy)]
pub enum Input<'a> {
    Null,
    Bool(bool),
    Number(&'a str),
    Text(&'a str),
    Json(&'a Json),
    Jsonb(&'a Jsonb),
}

/// Refuse a document longer than PostgreSQL's longest value.
fn room(body: &str, more: usize) -> Res<()> {
    if body.len().saturating_add(more) > 0x3fff_ffff { return Err(err("54000", "out of memory")); }
    Ok(())
}

fn null_key() -> SqlError { err("22004", "null value not allowed for object key") }

impl Input<'_> {
    fn write(self, out: &mut String, key: bool) -> Res<()> {
        match self {
            Self::Null if key => return Err(null_key()),
            Self::Null => out.push_str("null"),
            Self::Bool(b) => {
                let s = if b { "true" } else { "false" };
                if key { quote(out, s); } else { out.push_str(s); }
            }
            Self::Text(s) => quote(out, s),
            Self::Number(s) => {
                if key || matches!(s, "NaN" | "Infinity" | "-Infinity") {
                    quote(out, s);
                } else {
                    if Json::parse(s)?.kind() != "number" { return Err(invalid("invalid number")); }
                    out.push_str(s);
                }
            }
            _ if key => return Err(invalid("key value must be scalar, not array, composite, or json")),
            Self::Json(j) => out.push_str(j.as_str()),
            Self::Jsonb(j) => j.render(out, 0),
        }
        Ok(())
    }

    /// Convert one datum. Inside a constructor SQL NULL becomes JSON null.
    pub fn to_json(self) -> Res<Json> {
        let mut s = String::new();
        self.write(&mut s, false)?;
        Json::parse(&s)
    }

    /// Convert one datum and normalize to jsonb.
    pub fn to_jsonb(self) -> Res<Jsonb> {
        Jsonb::parse(self.to_json()?.as_str())
    }
}

/// State for both array aggregates. Empty groups finish as SQL NULL.
#[derive(Default)]
pub struct ArrayAgg {
    body: String,
}

impl ArrayAgg {
    /// Append a row, including nulls. `new_line` is set for a composite or
    /// array value, which json_agg starts on a line of its own.
    pub fn add(&mut self, value: Input<'_>, new_line: bool) -> Res<()> {
        let v = value.to_json()?;
        room(&self.body, v.as_str().len())?;
        if !self.body.is_empty() {
            self.body.push_str(", ");
            if new_line { self.body.push_str("\n "); }
        }
        self.body.push_str(v.as_str());
        Ok(())
    }

    /// json_agg.
    pub fn finish(&self) -> Res<Option<Json>> {
        if self.body.is_empty() { return Ok(None); }
        Ok(Some(Json::parse(&format!("[{}]", self.body))?))
    }

    /// jsonb_agg.
    pub fn finish_jsonb(&self) -> Res<Option<Jsonb>> {
        if self.body.is_empty() { return Ok(None); }
        Ok(Some(Jsonb::parse(&format!("[{}]", self.body))?))
    }
}

/// Preserve aggregate input order until the result type is known.
#[derive(Default)]
pub struct ObjectAgg {
    body: String,
}

impl ObjectAgg {
    /// json_object_agg transition.
    pub fn add(&mut self, key: Input<'_>, value: Input<'_>) -> Res<()> {
        let mut pair = String::new();
        key.write(&mut pair, true)?;
        pair.push_str(" : ");
        value.write(&mut pair, false)?;
        room(&self.body, pair.len())?;
        if !self.body.is_empty() { self.body.push_str(", "); }
        self.body.push_str(&pair);
        Ok(())
    }

    /// jsonb_object_agg has a different error for a NULL key.
    pub fn add_jsonb(&mut self, key: Input<'_>, value: Input<'_>) -> Res<()> {
        if matches!(key, Input::Null) { return Err(invalid("field name must not be null")); }
        self.add(key, value)
    }

    /// json_object_agg.
    pub fn finish(&self) -> Res<Option<Json>> {
        if self.body.is_empty() { return Ok(None); }
        Ok(Some(Json::parse(&format!("{{ {} }}", self.body))?))
    }

    /// jsonb_object_agg.
    pub fn finish_jsonb(&self) -> Res<Option<Jsonb>> {
        if self.body.is_empty() { return Ok(None); }
        Ok(Some(Jsonb::parse(&format!("{{{}}}", self.body))?))
    }
}

fn object(args: &[Input<'_>], binary: bool) -> Res<String> {
    if args.len() % 2 != 0 { return Err(invalid("argument list must have even number of elements")); }
    let mut state = ObjectAgg::default();
    for (i, pair) in args.chunks(2).enumerate() {
        if let (Some(k), Some(v)) = (pair.first(), pair.get(1)) {
            if binary && matches!(k, Input::Null) {
                return Err(invalid(&format!("argument {}: key must not be null", i * 2 + 1)));
            }
            state.add(*k, *v)?;
        }
    }
    Ok(format!("{{{}}}", state.body))
}

impl Json {
    /// json_build_array.
    pub fn build_array(args: &[Input<'_>]) -> Res<Self> {
        let mut a = ArrayAgg::default();
        for v in args { a.add(*v, false)?; }
        Json::parse(&format!("[{}]", a.body))
    }

    /// json_build_object accepts alternating keys and values.
    pub fn build_object(args: &[Input<'_>]) -> Res<Self> {
        Self::parse(&object(args, false)?)
    }

    /// json_object with alternating text entries or parallel arrays.
    pub fn object(keys: &[Option<&str>], values: Option<&[Option<&str>]>) -> Res<Self> {
        let mut a = ObjectAgg::default();
        if let Some(vals) = values {
            if keys.len() != vals.len() { return Err(err("2202E", "mismatched array dimensions")); }
            for (k, v) in keys.iter().zip(vals.iter()) {
                a.add(Input::Text(k.ok_or_else(null_key)?), v.map(Input::Text).unwrap_or(Input::Null))?;
            }
        } else {
            if keys.len() % 2 != 0 { return Err(err("2202E", "array must have even number of elements")); }
            for pair in keys.chunks(2) {
                if let (Some(k), Some(v)) = (pair.first(), pair.get(1)) {
                    a.add(Input::Text(k.ok_or_else(null_key)?), v.map(Input::Text).unwrap_or(Input::Null))?;
                }
            }
        }
        Self::parse(&format!("{{{}}}", a.body))
    }
}

impl Jsonb {
    /// jsonb_build_array.
    pub fn build_array(args: &[Input<'_>]) -> Res<Self> {
        Self::parse(Json::build_array(args)?.as_str())
    }

    /// jsonb_build_object.
    pub fn build_object(args: &[Input<'_>]) -> Res<Self> {
        Self::parse(&object(args, true)?)
    }

    /// jsonb_object.
    pub fn object(keys: &[Option<&str>], values: Option<&[Option<&str>]>) -> Res<Self> {
        Self::parse(Json::object(keys, values)?.as_str())
    }
}
