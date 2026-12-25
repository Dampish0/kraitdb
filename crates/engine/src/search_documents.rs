//! The full-text functions that walk a JSON document (`ts_headline`, `json_to_tsvector`,
//! `jsonb_to_tsvector`) and `ts_rewrite` with a query of the caller's.

use super::*;
use fts::{Config, Query, Vector};
use types::Value;

/// How deep a document is walked.
const DEPTH: usize = 1000;

fn too_deep() -> SqlError {
    SqlError::new("54001", "stack depth limit exceeded".to_string())
}

/// What of a document `json_to_tsvector` indexes.
#[derive(Clone, Copy, Default)]
pub(crate) struct Wanted {
    key: bool,
    string: bool,
    number: bool,
    boolean: bool,
}

/// `to_tsvector` reads the strings alone.
pub(crate) const STRINGS: Wanted = Wanted { key: false, string: true, number: false, boolean: false };

const FLAGS: &str = "Possible values are: \"string\", \"numeric\", \"boolean\", \"key\", and \"all\".";

fn flag_error(message: String) -> SqlError {
    let mut error = SqlError::new("22023", message);
    error.hint = Some(FLAGS.to_string());
    error
}

/// The `jsonb` argument of `json_to_tsvector`: a string or an array of strings.
fn wanted(filter: &types::Jsonb) -> Result<Wanted, SqlError> {
    let list: Vec<&types::Jsonb> = match filter.kind() {
        "array" => filter.elements()?.iter().collect(),
        "object" => {
            let message = "wrong flag type, only arrays and scalars are allowed".to_string();
            return Err(SqlError::new("22023", message));
        }
        _ => vec![filter],
    };
    let mut wanted = Wanted::default();
    for item in list {
        match item.kind() {
            "string" => {}
            "array" | "object" => return Err(SqlError::new("XX000", "unexpected end of flag array".to_string())),
            _ => return Err(flag_error("flag array element is not a string".to_string())),
        }
        let name = item.text().unwrap_or_default();
        match name.to_ascii_lowercase().as_str() {
            "all" => wanted = Wanted { key: true, string: true, number: true, boolean: true },
            "key" => wanted.key = true,
            "string" => wanted.string = true,
            "numeric" => wanted.number = true,
            "boolean" => wanted.boolean = true,
            _ => return Err(flag_error(format!("wrong flag in flag array: \"{name}\""))),
        }
    }
    Ok(wanted)
}

/// The wanted texts of a `jsonb` document, in its order.
fn normalized_texts(doc: &types::Jsonb, what: Wanted, out: &mut Vec<String>, depth: usize) -> Result<(), SqlError> {
    let depth = depth.checked_sub(1).ok_or_else(too_deep)?;
    match doc.kind() {
        "string" if what.string => out.extend(doc.text()),
        "number" if what.number => out.push(doc.to_string()),
        "boolean" if what.boolean => out.push(doc.to_string()),
        "array" => for item in doc.elements()? {
            normalized_texts(item, what, out, depth)?;
        },
        "object" => for (key, item) in doc.each()? {
            if what.key {
                out.push(key.clone());
            }
            normalized_texts(item, what, out, depth)?;
        },
        _ => {}
    }
    Ok(())
}

/// The same for `json`, which keeps the order and repeated keys of its text.
fn original_texts(doc: &types::Json, what: Wanted, out: &mut Vec<String>, depth: usize) -> Result<(), SqlError> {
    let depth = depth.checked_sub(1).ok_or_else(too_deep)?;
    match doc.kind() {
        "string" if what.string => out.extend(doc.text()?),
        "number" if what.number => out.push(doc.as_str().trim().to_string()),
        "boolean" if what.boolean => out.push(doc.as_str().trim().to_string()),
        "array" => for item in doc.elements()? {
            original_texts(&item, what, out, depth)?;
        },
        "object" => for (key, item) in doc.each()? {
            if what.key {
                out.push(key);
            }
            original_texts(&item, what, out, depth)?;
        },
        _ => {}
    }
    Ok(())
}

/// The vector of the wanted parts of a document, or of a string.
pub(crate) fn vector(db: &Engine, config: Config, value: &Value, what: Wanted) -> Result<Vector, SqlError> {
    let mut list = Vec::new();
    match value {
        Value::Json(j) => original_texts(j, what, &mut list, DEPTH)?,
        Value::Jsonb(j) => normalized_texts(j, what, &mut list, DEPTH)?,
        other => list.push(types::format_text(other).ok_or_else(scalar::bad)?),
    }
    let mut notices = Vec::new();
    let texts: Vec<&str> = list.iter().map(String::as_str).collect();
    let vector = fts::config::to_tsvector(config, &texts, &mut notices);
    search::report(db, notices);
    Ok(vector)
}

/// `json_to_tsvector` and `jsonb_to_tsvector`.
pub(crate) fn filtered(db: &Engine, config: Config, doc: &Value, filter: &Value) -> Result<Vector, SqlError> {
    let Value::Jsonb(filter) = filter else { return Err(scalar::bad()) };
    vector(db, config, doc, wanted(filter)?)
}

/// A headline of each string of a document, written as compact JSON.
struct Headlines<'a> {
    db: &'a Engine,
    config: Config,
    query: &'a Query,
    options: &'a fts::headline::Options,
    out: String,
    /// What `out` is already counted for.
    counted: usize,
}

impl Headlines<'_> {
    fn string(&mut self, text: &str) -> Result<(), SqlError> {
        self.db.check_cancel()?;
        let mut notices = Vec::new();
        let headline = fts::headline::headline(self.config, text, self.query, self.options, &mut notices);
        search::report(self.db, notices);
        json::quote(&mut self.out, &headline);
        self.count()
    }

    /// Long markers can make the result far larger than the document.
    fn count(&mut self) -> Result<(), SqlError> {
        let more = self.out.len().saturating_sub(self.counted);
        self.counted = self.out.len();
        self.db.memory.add(more)
    }

    fn normalized(&mut self, doc: &types::Jsonb, depth: usize) -> Result<(), SqlError> {
        let depth = depth.checked_sub(1).ok_or_else(too_deep)?;
        match doc.kind() {
            "string" => self.string(&doc.text().unwrap_or_default())?,
            "array" => {
                self.out.push('[');
                for (n, item) in doc.elements()?.iter().enumerate() {
                    if n > 0 {
                        self.out.push(',');
                    }
                    self.normalized(item, depth)?;
                }
                self.out.push(']');
            }
            "object" => {
                self.out.push('{');
                for (n, (key, item)) in doc.each()?.iter().enumerate() {
                    if n > 0 {
                        self.out.push(',');
                    }
                    json::quote(&mut self.out, key);
                    self.out.push(':');
                    self.normalized(item, depth)?;
                }
                self.out.push('}');
            }
            _ => self.out.push_str(&doc.to_string()),
        }
        Ok(())
    }

    fn original(&mut self, doc: &types::Json, depth: usize) -> Result<(), SqlError> {
        let depth = depth.checked_sub(1).ok_or_else(too_deep)?;
        match doc.kind() {
            "string" => self.string(&doc.text()?.unwrap_or_default())?,
            "array" => {
                self.out.push('[');
                for (n, item) in doc.elements()?.iter().enumerate() {
                    if n > 0 {
                        self.out.push(',');
                    }
                    self.original(item, depth)?;
                }
                self.out.push(']');
            }
            "object" => {
                self.out.push('{');
                for (n, (key, item)) in doc.each()?.iter().enumerate() {
                    if n > 0 {
                        self.out.push(',');
                    }
                    json::quote(&mut self.out, key);
                    self.out.push(':');
                    self.original(item, depth)?;
                }
                self.out.push('}');
            }
            _ => self.out.push_str(doc.as_str().trim()),
        }
        Ok(())
    }
}

/// `ts_headline` of a `json` or `jsonb` document.
pub(crate) fn headline(db: &Engine, config: Config, doc: &Value, query: &Query,
    options: &fts::headline::Options) -> Result<Value, SqlError> {
    let mut walk = Headlines { db, config, query, options, out: String::new(), counted: 0 };
    let ty = match doc {
        Value::Json(j) => {
            walk.original(j, DEPTH)?;
            types::Type::Json
        }
        Value::Jsonb(j) => {
            walk.normalized(j, DEPTH)?;
            types::Type::Jsonb
        }
        _ => return Err(scalar::bad()),
    };
    walk.count()?;
    Ok(types::parse_in(ty, &walk.out, db.clock()?)?)
}

/// The two `tsquery` columns of a query of the caller's, which runs with their rights.
fn substitutions(db: &Engine, text: &str) -> Result<Vec<Row>, SqlError> {
    let mut statements = sql::parse(text).map_err(unplaced)?;
    let (Some(statement), true) = (statements.pop(), statements.is_empty()) else {
        return Err(SqlError::new("42P11", "cannot open multi-query plan as cursor".to_string()));
    };
    let refused = |tag: &str| SqlError::new("0A000", format!("{tag} is not allowed in a non-volatile function"));
    let select = match statement {
        sql::Statement::Select(select) => select,
        // Only a data-modifying CTE makes a query parse as this.
        sql::Statement::With(..) => return Err(refused("SELECT")),
        _ => {
            let mut words = text.split_whitespace().map(str::to_ascii_uppercase);
            let first = words.next().unwrap_or_default();
            if matches!(first.as_str(), "INSERT" | "UPDATE" | "DELETE" | "MERGE") {
                return Err(refused(&first));
            }
            let tag = match words.next() {
                Some(second) if matches!(first.as_str(), "CREATE" | "ALTER" | "DROP") => format!("{first} {second}"),
                _ => first,
            };
            return Err(SqlError::new("42P11", format!("cannot open {tag} query as cursor")));
        }
    };
    if select.ctes.iter().any(|c| c.change.is_some()) {
        return Err(refused("SELECT"));
    }
    let before = db.notice_count();
    let plan = db.plan(&select, None, None);
    // A position would count into the statement, not into this text.
    db.unplace_notices(before);
    let plan = plan.map_err(unplaced)?;
    let columns = db.result_columns(&plan);
    if columns.len() != 2 || columns.iter().any(|c| c.type_oid != types::Type::TsQuery.oid()) {
        return Err(SqlError::new("22023", "ts_rewrite query must return two tsquery columns".to_string()));
    }
    plan.execute(&Execution::new(db), &[]).map_err(unplaced)
}

fn unplaced(mut e: SqlError) -> SqlError {
    e.position = None;
    e
}

/// `ts_rewrite(query, text)`: each row of the text's result replaces a target by a substitute.
pub(crate) fn rewrite(db: &Engine, query: &Query, text: &str) -> Result<Query, SqlError> {
    if query.is_empty() {
        return Ok(query.clone());
    }
    // The text can call a function that calls this again.
    db.stack.check()?;
    let mut result = query.sorted()?;
    for row in substitutions(db, text)? {
        db.check_cancel()?;
        if let [Value::TsQuery(target), Value::TsQuery(substitute), ..] = row.as_slice() {
            result = result.rewrite(target, substitute)?.sorted()?;
        }
    }
    Ok(result)
}
