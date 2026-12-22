//! `regconfig` and `regdictionary` values: a full-text search object by its OID, printed by name.
//!
//! They are enum values whose type is the `reg` type and whose rank is the OID, so that they
//! compare and store as other names do.

use fts::{Config, Dictionary};

use crate::{codes, SqlError, Type, Value};

/// The value for an OID, which prints as the number if nothing has it.
pub fn reg_value(ty: Type, oid: u32) -> Value {
    let name = match ty {
        Type::Regconfig => Config::of_oid(oid).map(Config::name),
        _ => Dictionary::of_oid(oid).map(Dictionary::name),
    };
    let label = match name {
        Some(name) => name.to_string(),
        None if oid == 0 => "-".to_string(),
        None => oid.to_string(),
    };
    Value::Enum(ty.oid(), oid, label)
}

/// The name as PostgreSQL reads it: without `pg_catalog.`, and in lower case unless quoted.
fn object_name(input: &str) -> Option<String> {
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
    match parts.as_slice() {
        [name] => Some(name.clone()),
        [schema, name] if schema == "pg_catalog" => Some(name.clone()),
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
