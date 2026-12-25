//! The built-in trigger functions. Two keep a `tsvector` column up to date:
//! `tsvector_update_trigger(column, configuration, text...)`, and the `_column` form whose
//! configuration is read from a column of the row. `suppress_redundant_updates_trigger()`
//! skips an update that changes nothing.

use super::*;
use plpgsql::Var;

/// `pg_proc`'s OIDs of the functions.
pub(crate) const UPDATE: u32 = 3752;
pub(crate) const UPDATE_COLUMN: u32 = 3753;
pub(crate) const REDUNDANT: u32 = 1291;

/// The OID of the built-in trigger function that a name stands for.
pub(crate) fn function(name: &str) -> Option<u32> {
    // A trigger's function has its schema before a zero byte.
    let local = name.strip_prefix("pg_catalog\0").or_else(|| name.strip_prefix("pg_catalog.")).unwrap_or(name);
    match local {
        "tsvector_update_trigger" => Some(UPDATE),
        "tsvector_update_trigger_column" => Some(UPDATE_COLUMN),
        "suppress_redundant_updates_trigger" => Some(REDUNDANT),
        _ => None,
    }
}

/// The name of a built-in trigger function.
pub(crate) fn name(oid: u32) -> Option<&'static str> {
    match oid {
        UPDATE => Some("tsvector_update_trigger"),
        UPDATE_COLUMN => Some("tsvector_update_trigger_column"),
        REDUNDANT => Some("suppress_redundant_updates_trigger"),
        _ => None,
    }
}

fn wrong(code: &'static str, message: String) -> SqlError {
    SqlError::new(code, message)
}

fn text(var: &Var) -> Option<&str> {
    match &var.value {
        Value::Text(s) => Some(s),
        _ => None,
    }
}

fn column<'a>(row: &'a [Var], name: &str) -> Result<(usize, &'a Var), SqlError> {
    row.iter().enumerate().find(|(_, v)| v.name == name)
        .ok_or_else(|| wrong("42703", format!("column \"{name}\" does not exist")))
}

/// Runs a trigger over the variables that a trigger function is given, and returns the new row,
/// or none to skip it.
pub(crate) fn run(db: &Engine, function: u32, vars: &[Var]) -> Result<Vec<Row>, SqlError> {
    let variable = |name: &str| vars.iter().find(|v| v.name == name);
    let is = |name: &str, wanted: &str| variable(name).and_then(text) == Some(wanted);
    if function == REDUNDANT {
        let must = |what: &str| wrong("39P01", format!("suppress_redundant_updates_trigger: must be called {what}"));
        if !is("tg_op", "UPDATE") {
            return Err(must("on update"));
        }
        if !is("tg_when", "BEFORE") {
            return Err(must("before update"));
        }
        if !is("tg_level", "ROW") {
            return Err(must("for each row"));
        }
        let row = |name: &str| variable(name).and_then(|v| v.fields.as_deref()).ok_or_else(scalar::bad);
        let (old, new) = (row("old")?, row("new")?);
        // Equal values such as 1.0 and 1.00 can still differ.
        let same = |a: &Value, b: &Value| a == b && types::format_text(a) == types::format_text(b);
        if old.len() == new.len() && old.iter().zip(new).all(|(a, b)| same(&a.value, &b.value)) {
            return Ok(Vec::new());
        }
        return Ok(vec![new.iter().map(|v| v.value.clone()).collect()]);
    }
    let name = if function == UPDATE { "tsvector_update_trigger" } else { "tsvector_update_trigger_column" };
    let fired = |what: &str| wrong("XX000", format!("{name}: must be fired {what}"));
    if !is("tg_level", "ROW") {
        return Err(fired("for row"));
    }
    if !is("tg_when", "BEFORE") {
        return Err(fired("BEFORE event"));
    }
    if !is("tg_op", "INSERT") && !is("tg_op", "UPDATE") {
        return Err(fired("for INSERT or UPDATE"));
    }
    let arguments: Vec<String> = match variable("tg_argv").map(|v| &v.value) {
        Some(Value::Array(_, a)) => a.unnest().filter_map(|v| v.as_ref().and_then(types::format_text)).collect(),
        _ => Vec::new(),
    };
    let [target, configuration, sources @ ..] = arguments.as_slice() else { return Err(arity(name)) };
    if sources.is_empty() {
        return Err(arity(name));
    }
    let row = variable("new").and_then(|v| v.fields.as_deref()).ok_or_else(scalar::bad)?;
    let (at, target_column) = column(row, target)
        .map_err(|_| wrong("42703", format!("tsvector column \"{target}\" does not exist")))?;
    if target_column.ty != Type::TsVector {
        return Err(wrong("42804", format!("column \"{target}\" is not of tsvector type")));
    }
    let config = if function == UPDATE_COLUMN {
        let (_, found) = column(row, configuration)?;
        if found.ty != Type::Regconfig {
            return Err(wrong("42804", format!("column \"{configuration}\" is not of regconfig type")));
        }
        match &found.value {
            Value::Enum(_, oid, _) => db.configuration_of(*oid)?,
            _ => {
                let message = format!("configuration column \"{configuration}\" must not be null");
                return Err(wrong("22004", message));
            }
        }
    } else {
        if !configuration.contains('.') {
            let message = format!("text search configuration name \"{configuration}\" must be schema-qualified");
            return Err(wrong("22023", message));
        }
        db.configuration_of(db.configuration_written(configuration)?)?
    };
    let mut strings = Vec::new();
    for source in sources {
        let (_, found) = column(row, source)?;
        if !found.ty.is_text() {
            return Err(wrong("42804", format!("column \"{source}\" is not of a character type")));
        }
        strings.extend(types::format_text(&found.value).filter(|_| !found.value.is_null()));
    }
    let strings: Vec<&str> = strings.iter().map(String::as_str).collect();
    let mut notices = Vec::new();
    let vector = fts::config::columns_to_tsvector(config, &strings, &mut notices);
    crate::search::report(db, notices);
    let mut out: Row = row.iter().map(|v| v.value.clone()).collect();
    if let Some(slot) = out.get_mut(at) {
        *slot = Value::TsVector(Box::new(vector));
    }
    Ok(vec![out])
}

fn arity(name: &str) -> SqlError {
    let message = format!("{name}: arguments must be tsvector_field, ts_config, text_field1, ...)");
    wrong("XX000", message)
}
