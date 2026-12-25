//! `regconfig` and `regdictionary` values: a full-text search object by its OID, printed by name.
//!
//! They are enum values whose type is the `reg` type and whose rank is the OID, so that they
//! compare and store as other names do.

use fts::{Config, Dictionary};

use crate::{codes, SqlError, Type, Value};

/// The value for an OID as far as no catalog is needed: a built-in object prints by its name, any
/// other as the number. Objects are numbered per database, so the engine names a user's
/// configuration where it reads or makes the value.
pub fn reg_value(ty: Type, oid: u32) -> Value {
    let name = match ty {
        Type::Regconfig => Config::of_oid(oid).map(|c| c.name().to_string()),
        _ => Dictionary::of_oid(oid).map(|d| d.name().to_string()),
    };
    let label = match name {
        Some(name) => name,
        None if oid == 0 => "-".to_string(),
        None => oid.to_string(),
    };
    Value::Enum(ty.oid(), oid, label)
}

/// A written name's parts, in lower case unless quoted.
pub fn name_parts(input: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut part = String::new();
    let mut quoted = false;
    for c in input.trim().chars() {
        match c {
            '"' => quoted = !quoted,
            '.' if !quoted => parts.push(std::mem::take(&mut part)),
            c if quoted => part.push(c),
            c => part.push(c.to_ascii_lowercase()),
        }
    }
    parts.push(part);
    parts
}

/// The name as PostgreSQL reads it: without `pg_catalog.`.
fn object_name(input: &str) -> Option<String> {
    match name_parts(input).as_slice() {
        [name] => Some(name.clone()),
        [schema, name] if schema == "pg_catalog" => Some(name.clone()),
        _ => None,
    }
}

/// A name as SQL writes it, quoted where it has to be.
pub fn quoted(name: &str) -> String {
    let plain = !name.starts_with(|c: char| c.is_ascii_digit())
        && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    if plain { name.to_string() } else { format!("\"{}\"", name.replace('"', "\"\"")) }
}

/// The form in which `default_text_search_config` keeps a name: a built-in configuration as
/// `pg_catalog.x`, any other well formed name as written. None for what can name nothing.
/// Whether the database has it is for the engine to say.
pub fn config_setting(input: &str) -> Option<String> {
    if let Ok(config) = config(input) {
        return Some(format!("pg_catalog.{}", config.name()));
    }
    match name_parts(input).as_slice() {
        [name] if !name.is_empty() => Some(quoted(name)),
        [schema, name] if !schema.is_empty() && !name.is_empty() && schema != "pg_catalog" =>
            Some(format!("{}.{}", quoted(schema), quoted(name))),
        _ => None,
    }
}

/// Finds a configuration by the name that SQL gives it.
pub fn config(input: &str) -> Result<Config, SqlError> {
    object_name(input).and_then(|name| Config::named(&name)).ok_or_else(|| {
        let message = format!("text search configuration \"{input}\" does not exist");
        SqlError::new(codes::UNDEFINED_OBJECT, message)
    })
}

/// Finds a dictionary by the name that SQL gives it.
pub fn dictionary(input: &str) -> Result<Dictionary, SqlError> {
    object_name(input).and_then(|name| Dictionary::named(&name)).ok_or_else(|| {
        let message = format!("text search dictionary \"{input}\" does not exist");
        SqlError::new(codes::UNDEFINED_OBJECT, message)
    })
}

/// The input of `regconfig` and `regdictionary`: a name, a number or `-`.
pub fn reg_parse(ty: Type, input: &str) -> Result<Value, SqlError> {
    let text = input.trim();
    if text == "-" {
        return Ok(reg_value(ty, 0));
    }
    if let Ok(oid) = text.parse::<u32>() {
        return Ok(reg_value(ty, oid));
    }
    let oid = match ty {
        Type::Regconfig => config(input)?.oid(),
        _ => dictionary(input)?.oid(),
    };
    Ok(reg_value(ty, oid))
}
