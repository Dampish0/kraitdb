//! Binding of the SQL/JSON forms, which the parser writes as calls named
//! `#json <form> [flag | key=value]...` (`sql` `parser/json.rs`). The bound
//! call keeps those words and adds `mod=` and `dom=` of the result type;
//! `json_eval.rs` runs it.
use super::*;
use bind::{Binder, Coercion};

/// The words of a call's name after `#json`.
#[derive(Clone, Copy)]
pub(crate) struct Words<'a>(&'a str);

impl<'a> Words<'a> {
    pub fn read(name: &'a str) -> Option<Words<'a>> { name.strip_prefix("#json ").map(Words) }
    pub fn form(self) -> &'a str { self.0.split(' ').next().unwrap_or("") }
    pub fn has(self, flag: &str) -> bool { self.0.split(' ').skip(1).any(|w| w == flag) }
    pub fn get(self, key: &str) -> Option<&'a str> {
        self.0.split(' ').skip(1).find_map(|w| w.strip_prefix(key)?.strip_prefix('='))
    }
    pub fn number(self, key: &str) -> Option<usize> { self.get(key)?.parse().ok() }
}

/// The output column name PostgreSQL gives the form; `None` leaves `?column?`.
pub(crate) fn label(name: &str) -> Option<&'static str> {
    let words = Words::read(name)?;
    Some(match words.form() {
        "object" => "json_object",
        "array" | "arrayquery" => "json_array",
        "parse" => "json",
        "scalar" => "json_scalar",
        "serialize" => "json_serialize",
        "json_arrayagg" => "json_arrayagg",
        "json_objectagg" => "json_objectagg",
        "exists" => "json_exists",
        "value" => "json_value",
        "query" => "json_query",
        "table" => "json_table",
        _ => return None,
    })
}

/// The JSON aggregates: jsonb, object, strict and unique.
pub(crate) fn aggregate(name: &str) -> Option<(bool, bool, bool, bool)> {
    let (jsonb, rest) = match name.strip_prefix("jsonb_") {
        Some(rest) => (true, rest),
        None => (false, name.strip_prefix("json_")?),
    };
    Some(match rest {
        "agg" => (jsonb, false, false, false),
        "agg_strict" => (jsonb, false, true, false),
        "object_agg" => (jsonb, true, false, false),
        "object_agg_strict" => (jsonb, true, true, false),
        "object_agg_unique" => (jsonb, true, false, true),
        "object_agg_unique_strict" => (jsonb, true, true, true),
        _ => return None,
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Output {
    pub ty: Type,
    pub modifier: Option<usize>,
    pub domain: u32,
}

impl Output {
    pub fn plain(ty: Type) -> Output { Output { ty, modifier: None, domain: 0 } }
    pub fn words(self) -> String {
        let mut s = String::new();
        if let Some(m) = self.modifier { s.push_str(&format!(" mod={}", m)); }
        if self.domain != 0 { s.push_str(&format!(" dom={}", self.domain)); }
        s
    }
    pub fn of(words: Words<'_>, ty: Type) -> Output {
        Output { ty, modifier: words.number("mod"), domain: words.get("dom").and_then(|d| d.parse().ok()).unwrap_or(0) }
    }
}

pub(crate) fn textual(ty: Type) -> bool { matches!(ty, Type::Text | Type::Varchar | Type::Bpchar) }

pub(crate) fn call(name: String, args: Vec<Bound>, ty: Type, pos: usize) -> Bound { Bound::new(Kind::Call(name, args), ty, pos) }

impl Binder<'_> {
    pub(crate) fn json_type(&self, expr: &sql::Expr) -> Result<Output, SqlError> {
        let sql::ExprKind::Cast { type_name, .. } = &expr.kind else { return Err(scalar::bad()); };
        if matches!(type_name.name.as_str(), "record" | "anyelement" | "anyarray" | "cstring" | "void") {
            return Err(SqlError::new("0A000", "returning pseudo-types is not supported in SQL/JSON functions".to_string()));
        }
        let (ty, modifier, domain) = match self.engine {
            Some(db) => db.expression_type(type_name)?,
            None => { let (ty, m) = bind::resolve_type(type_name)?; (ty, m, 0) }
        };
        Ok(Output { ty, modifier, domain })
    }

    /// An argument whose literals and parameters default to `to`.
    fn json_arg(&mut self, expr: &sql::Expr, to: Type) -> Result<Bound, SqlError> {
        let b = self.bind(expr)?;
        if b.ty == Type::Unknown { return self.coerce_implicit(b, to); }
        Ok(b)
    }

    /// A document for `JSON()` and `JSON_SERIALIZE`: text, bytea or JSON.
    fn json_document(&mut self, expr: &sql::Expr, target: &str) -> Result<Bound, SqlError> {
        let b = self.json_arg(expr, Type::Text)?;
        if textual(b.ty) || matches!(b.ty, Type::Json | Type::Jsonb | Type::Bytea) { return Ok(b); }
        Err(SqlError::at("42846", format!("cannot cast type {} to {}", b.ty.name(), target), b.pos))
    }

    pub(crate) fn sql_json(&mut self, name: &str, args: &[sql::Expr], at: usize, pos: usize) -> Result<Bound, SqlError> {
        let words = Words::read(name).ok_or_else(scalar::bad)?;
        let form = words.form();
        let mut rest = args.iter();
        let returning = if words.has("returning") {
            Some(self.json_type(rest.next().ok_or_else(scalar::bad)?)?)
        } else { None };
        let rest: Vec<&sql::Expr> = rest.collect();
        match form {
            "object" | "array" | "arrayquery" => {
                let mut bound = Vec::new();
                for expr in rest { bound.push(self.json_arg(expr, Type::Text)?); }
                // Without RETURNING a jsonb value makes the result jsonb.
                let jsonb = bound.iter().any(|b| b.ty == Type::Jsonb || b.ty == Type::Array(Type::Jsonb.oid()));
                let out = self.constructed(returning.or_else(|| jsonb.then(|| Output::plain(Type::Jsonb))))?;
                Ok(call(format!("{}{}", name, out.words()), bound, out.ty, pos))
            }
            "format" => {
                let b = self.json_arg(rest.first().ok_or_else(scalar::bad)?, Type::Text)?;
                if words.get("encoding").is_some() && b.ty != Type::Bytea {
                    return Err(SqlError::at("42804", "JSON ENCODING clause is only allowed for bytea input type".to_string(), at));
                }
                if words.has("encoding=wide") { return Err(SqlError::at("0A000", "unsupported JSON encoding".to_string(), at)); }
                if !(textual(b.ty) || matches!(b.ty, Type::Json | Type::Jsonb | Type::Bytea)) {
                    return Err(SqlError::at("42804", "cannot use non-string types with explicit FORMAT JSON clause".to_string(), at));
                }
                Ok(call(name.to_string(), vec![b], Type::Json, pos))
            }
            "parse" => {
                let b = self.json_document(rest.first().ok_or_else(scalar::bad)?, "json")?;
                Ok(call(name.to_string(), vec![b], Type::Json, pos))
            }
            "scalar" => {
                let b = self.json_arg(rest.first().ok_or_else(scalar::bad)?, Type::Text)?;
                Ok(call(name.to_string(), vec![b], Type::Json, pos))
            }
            "serialize" => {
                let out = returning.unwrap_or_else(|| Output::plain(Type::Text));
                if !(textual(out.ty) || out.ty == Type::Bytea) {
                    let mut e = SqlError::new("42804", format!("cannot use type {} in RETURNING clause of JSON_SERIALIZE()", out.ty.name()));
                    e.hint = Some("Try returning a string type or bytea.".to_string());
                    return Err(e);
                }
                let b = self.json_document(rest.first().ok_or_else(scalar::bad)?, "json")?;
                Ok(call(format!("{}{}", name, out.words()), vec![b], out.ty, pos))
            }
            "is" => {
                let b = self.json_arg(rest.first().ok_or_else(scalar::bad)?, Type::Text)?;
                if !(textual(b.ty) || matches!(b.ty, Type::Json | Type::Jsonb | Type::Bytea)) {
                    return Err(SqlError::new("42804", format!("cannot use type {} in IS JSON predicate", b.ty.name())));
                }
                Ok(call(name.to_string(), vec![b], Type::Bool, pos))
            }
            "json_arrayagg" | "json_objectagg" => {
                let out = match returning { Some(out) => Some(self.constructed(Some(out))?), None => None };
                let b = self.bind(rest.first().ok_or_else(scalar::bad)?)?;
                match out {
                    Some(out) if out.ty != b.ty || out.domain != 0 => Ok(call(format!("#json agg{}", out.words()), vec![b], out.ty, pos)),
                    _ => Ok(b),
                }
            }
            "exists" | "value" | "query" => {
                let default = match form { "exists" => Type::Bool, "value" => Type::Text, _ => Type::Jsonb };
                let out = returning.unwrap_or_else(|| Output::plain(default));
                let mut items = rest.into_iter();
                let mut bound = vec![self.json_context(items.next().ok_or_else(scalar::bad)?)?,
                    self.json_path(items.next().ok_or_else(scalar::bad)?)?];
                for _ in 0..words.number("vars").unwrap_or(0) {
                    bound.push(self.json_arg(items.next().ok_or_else(scalar::bad)?, Type::Text)?);
                    bound.push(self.json_arg(items.next().ok_or_else(scalar::bad)?, Type::Text)?);
                }
                for expr in items { bound.push(self.json_default(expr, out)?); }
                Ok(call(format!("{}{}", name, out.words()), bound, out.ty, pos))
            }
            _ => Err(SqlError::at("42601", format!("{} is only allowed in FROM", form.to_ascii_uppercase()), at)),
        }
    }

    /// What a constructor may return: JSON, jsonb, a string type or bytea.
    fn constructed(&self, returning: Option<Output>) -> Result<Output, SqlError> {
        let out = returning.unwrap_or_else(|| Output::plain(Type::Json));
        if textual(out.ty) || matches!(out.ty, Type::Json | Type::Jsonb | Type::Bytea) { return Ok(out); }
        Err(SqlError::new("42846", format!("cannot cast type json to {}", out.ty.name())))
    }

    pub(crate) fn json_context(&mut self, expr: &sql::Expr) -> Result<Bound, SqlError> {
        // `x FORMAT JSON` says no more than the argument's type does.
        let expr = match &expr.kind {
            sql::ExprKind::Function { name, args, .. } if name.starts_with("#json format") => args.first().ok_or_else(scalar::bad)?,
            _ => expr,
        };
        let b = self.json_arg(expr, Type::Jsonb)?;
        if textual(b.ty) || matches!(b.ty, Type::Json | Type::Jsonb | Type::Bytea) { return Ok(b); }
        Err(SqlError::at("42846", format!("cannot cast type {} to jsonb", b.ty.name()), b.pos))
    }

    fn json_path(&mut self, expr: &sql::Expr) -> Result<Bound, SqlError> {
        let b = self.json_arg(expr, Type::JsonPath)?;
        if b.ty == Type::JsonPath { return Ok(b); }
        let (from, at) = (b.ty, b.pos);
        let found = if textual(from) { self.try_coerce(b, Type::JsonPath, None, Coercion::Explicit, at)? } else { None };
        found.ok_or_else(|| SqlError::at("42804", format!("JSON path expression must be of type jsonpath, not of type {}", from.name()), at))
    }

    /// `DEFAULT expr ON ...`, coerced to the result type.
    pub(crate) fn json_default(&mut self, expr: &sql::Expr, out: Output) -> Result<Bound, SqlError> {
        let b = self.bind(expr)?;
        let mut stack = vec![&b];
        while let Some(node) = stack.pop() {
            if matches!(node.kind, Kind::Column(_) | Kind::WireColumn(..) | Kind::Agg(_) | Kind::Scalar(_) | Kind::Exists(_)) {
                return Err(SqlError::at("42804", "can only specify a constant, non-aggregate function, or operator expression for DEFAULT".to_string(), b.pos));
            }
            stack.extend(node.children());
        }
        let (from, at) = (b.ty, b.pos);
        self.try_coerce(b, out.ty, out.modifier, Coercion::Explicit, at)?.ok_or_else(||
            SqlError::at("42846", format!("cannot cast behavior expression of type {} to {}", from.name(), out.ty.name()), at))
    }
}
