//! PostgreSQL JSON values. SQL NULL is always outside the value, as None.
use numeric::Numeric;
use sqlbase::SqlError;
use std::cmp::Ordering;
use std::hash::{Hash, Hasher};

mod parse;
mod binary;
mod ops;
mod build;
mod path;
mod subscript;
mod gin;
pub use gin::fnv64;
pub use build::{Input, ArrayAgg, ObjectAgg};
pub use path::JsonPath;
#[cfg(test)]
mod tests;

type Res<T> = Result<T, SqlError>;
const LIMIT: usize = 96;

fn err(code: &'static str, message: &str) -> SqlError {
    SqlError::new(code, message.to_string())
}

fn invalid(message: &str) -> SqlError {
    err("22023", message)
}

fn depth(n: usize) -> Res<()> {
    if n > LIMIT { Err(err("54001", "stack depth limit exceeded")) } else { Ok(()) }
}

/// Validated JSON with the original spelling, whitespace and duplicate fields.
#[derive(Clone, Debug, PartialEq)]
pub struct Json {
    text: String,
    kind: &'static str,
}

/// Normalized JSON. The private tree bounds recursion and keeps object keys unique.
/// Spans are only used by the text reader, never serialized or compared.
#[derive(Clone, Debug)]
pub struct Jsonb {
    v: Value,
    span: (usize, usize),
}

#[derive(Clone, Debug)]
enum Value {
    Null,
    Bool(bool),
    Num(Numeric),
    Str(String),
    Arr(Vec<Jsonb>),
    Obj(Vec<(String, Jsonb)>),
}
use Value::*;

fn held(j: &Jsonb, depth: usize) -> usize {
    // Parsing bounds how deep a value nests.
    if depth > 128 { return 0; }
    let below = depth.saturating_add(1);
    match &j.v {
        Null | Bool(_) => 0,
        Num(n) => n.digit_count().saturating_mul(2).saturating_add(80),
        Str(s) => s.len().saturating_add(32),
        Arr(items) => items.iter().fold(32,|n,v| n.saturating_add(std::mem::size_of::<Jsonb>())
            .saturating_add(held(v,below))),
        Obj(pairs) => pairs.iter().fold(32,|n,(k,v)| n.saturating_add(std::mem::size_of::<(String,Jsonb)>())
            .saturating_add(k.len()).saturating_add(32).saturating_add(held(v,below))),
    }
}

fn node(v: Value) -> Jsonb {
    Jsonb { v, span: (0, 0) }
}

fn key_cmp(a: &str, b: &str) -> Ordering {
    a.len().cmp(&b.len()).then_with(|| a.cmp(b))
}

// Stable sort after reversal leaves the last occurrence first in each run.
fn normalize(fields: &mut Vec<(String, Jsonb)>) {
    fields.reverse();
    fields.sort_by(|a, b| key_cmp(&a.0, &b.0));
    fields.dedup_by(|a, b| a.0 == b.0);
}

/// Appends `s` as a JSON string.
pub fn quote(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\x08' => out.push_str("\\b"),
            '\x0c' => out.push_str("\\f"),
            c if c < ' ' => out.push_str(&format!("\\u{:04x}", c as u32)),
            _ => out.push(c),
        }
    }
    out.push('"');
}

fn separator(out: &mut String, level: usize, first: bool, closing: bool) {
    if !first && !closing { out.push(','); }
    if level != 0 {
        out.push('\n');
        for _ in 1..level { out.push_str("    "); }
    } else if !first && !closing {
        out.push(' ');
    }
}

impl Json {
    /// Original text, including any leading and trailing whitespace.
    pub fn as_str(&self) -> &str { &self.text }

    /// json_typeof.
    pub fn kind(&self) -> &'static str { self.kind }
}

impl Jsonb {
    /// An estimate of the memory that the value holds besides itself.
    pub fn heap_bytes(&self) -> usize { held(self,0) }

    /// jsonb_typeof.
    pub fn kind(&self) -> &'static str {
        match &self.v {
            Null => "null",
            Bool(_) => "boolean",
            Num(_) => "number",
            Str(_) => "string",
            Arr(_) => "array",
            Obj(_) => "object",
        }
    }

    fn check(&self, n: usize) -> Res<()> {
        depth(n)?;
        match &self.v {
            Arr(a) => for v in a { v.check(n + 1)?; },
            Obj(o) => for (_, v) in o { v.check(n + 1)?; },
            _ => {}
        }
        Ok(())
    }

    fn checked(self) -> Res<Self> {
        self.check(0)?;
        Ok(self)
    }

    fn render(&self, out: &mut String, level: usize) {
        let next = if level == 0 { 0 } else { level + 1 };
        match &self.v {
            Null => out.push_str("null"),
            Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Num(n) => out.push_str(&n.to_string()),
            Str(s) => quote(out, s),
            Arr(a) => {
                out.push('[');
                for (i, v) in a.iter().enumerate() {
                    separator(out, next, i == 0, false);
                    v.render(out, next);
                }
                separator(out, level, false, true);
                out.push(']');
            }
            Obj(o) => {
                out.push('{');
                for (i, (k, v)) in o.iter().enumerate() {
                    separator(out, next, i == 0, false);
                    quote(out, k);
                    out.push_str(": ");
                    v.render(out, next);
                }
                separator(out, level, false, true);
                out.push('}');
            }
        }
    }

    /// jsonb_out.
    pub fn to_string(&self) -> String {
        let mut out = String::new();
        self.render(&mut out, 0);
        out
    }

    /// jsonb_pretty.
    pub fn pretty(&self) -> String {
        let mut out = String::new();
        self.render(&mut out, 1);
        out
    }

    /// Text extraction unquotes strings and maps JSON null to SQL NULL.
    pub fn text(&self) -> Option<String> {
        match &self.v {
            Null => None,
            Str(s) => Some(s.clone()),
            _ => Some(self.to_string()),
        }
    }
}
#[cfg(test)]
mod fixtures;
mod pattern;
