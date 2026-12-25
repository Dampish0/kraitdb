//! The procedural languages, which are a fixed set: COMMENT ON LANGUAGE, and
//! what CREATE LANGUAGE with a HANDLER and DROP LANGUAGE answer. CREATE
//! LANGUAGE without a HANDLER is CREATE EXTENSION, as the parser has it.
use super::*;
use functions_user::qualified;
use plpgsql::LanguageDef;

/// `pg_language`'s OID in the catalogs.
pub(super) const CLASS: u32 = 2612;

/// Each language's OID, name and built-in comment.
pub(super) const LANGUAGES: [(u32, &str, &str); 4] = [(12, "internal", "built-in functions"),
    (13, "c", "dynamically-loaded C functions"), (14, "sql", "SQL-language functions"),
    (13671, "plpgsql", "PL/pgSQL procedural language")];

fn known(name: &str) -> Option<u32> { LANGUAGES.iter().find(|l| l.1 == name).map(|l| l.0) }

fn missing(name: &str) -> SqlError { SqlError::new("42704", format!("language \"{}\" does not exist", name)) }

/// The function's name as messages show it, and whether it is PL/pgSQL's own.
fn written(raw: &str, own: &str) -> (String, bool) {
    let name = raw.replace('\0', ".");
    let found = name.strip_prefix("pg_catalog.").unwrap_or(&name) == own;
    (name, found)
}

fn no_function(name: &str, args: &str) -> SqlError {
    SqlError::new("42883", format!("function {}({}) does not exist", name, args))
}

impl Engine {
    /// COMMENT ON LANGUAGE.
    pub(super) fn comment_on_language(&mut self, name: &str, value: &str) -> Result<(), SqlError> {
        let id = known(name).ok_or_else(|| missing(name))?;
        if !self.superuser() { return Err(roles::denied(format!("must be owner of language {}", name))); }
        // A NUL hides the built-in comment.
        self.set_comment((CLASS, id, 0), if value.is_empty() { "\0" } else { value })
    }

    /// CREATE LANGUAGE with a HANDLER. Only PL/pgSQL as it is can be "created".
    pub(super) fn create_language(&mut self, d: LanguageDef) -> Result<QueryResult, SqlError> {
        if !self.superuser() {
            return Err(roles::denied("must be superuser to create custom procedural language".to_string()));
        }
        let (handler, own_handler) = written(&d.handler, "plpgsql_call_handler");
        if !own_handler {
            let ids = self.candidates(&d.handler)?;
            if self.objects.functions.iter().any(|(id, f)| ids.contains(id) && f.args.is_empty()) {
                return Err(SqlError::new("42P17", format!("function {} must return type language_handler", handler)));
            }
            return Err(no_function(&handler, ""));
        }
        let inline = d.inline.as_deref().map(|raw| written(raw, "plpgsql_inline_handler"));
        if let Some((name, false)) = &inline { return Err(no_function(name, "internal")); }
        let validator = d.validator.as_deref().map(|raw| written(raw, "plpgsql_validator"));
        if let Some((name, false)) = &validator { return Err(no_function(name, "oid")); }
        if known(&d.name).is_some() && !d.replace {
            return Err(SqlError::new("42710", format!("language \"{}\" already exists", d.name)));
        }
        if d.name == "plpgsql" && d.trusted && inline.is_some() && validator.is_some() {
            return Ok(QueryResult::command("CREATE LANGUAGE".to_string()));
        }
        Err(SqlError::new("0A000", "procedural languages other than the built-in PL/pgSQL are not supported".to_string()))
    }

    /// DROP LANGUAGE, which no language there is allows.
    pub(super) fn drop_languages(&mut self, skip: bool, names: Vec<String>) -> Result<QueryResult, SqlError> {
        let mut result = QueryResult::command("DROP LANGUAGE".to_string());
        let mut found = Vec::new();
        for name in &names {
            let name = qualified(name).name;
            if known(&name).is_some() {
                found.push(name);
            } else if skip {
                result = result.with_notice("NOTICE",
                    SqlError::new("00000", format!("language \"{}\" does not exist, skipping", name)));
            } else {
                return Err(missing(&name));
            }
        }
        let Some(name) = found.first() else { return Ok(result); };
        if !self.superuser() { return Err(roles::denied(format!("must be owner of language {}", name))); }
        Err(if name == "plpgsql" {
            SqlError::new("2BP01", "cannot drop language plpgsql because extension plpgsql requires it".to_string())
                .with_hint("You can drop extension plpgsql instead.".to_string())
        } else {
            SqlError::new("2BP01", format!("cannot drop language {} because it is required by the database system", name))
        })
    }
}
