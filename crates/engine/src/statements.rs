//! CREATE EXTENSION and DROP EXTENSION (catalog record 247), and what a session
//! records into the statement table of `pg_stat_statements`.
use super::*;
use statistics::statements::{hash, normalize, rows_of, available, NAME};
use std::sync::Arc;

fn hinted(mut e: SqlError, hint: &str) -> SqlError {
    e.hint = Some(hint.to_string());
    e
}

impl Engine {
    pub fn extension_installed(&self, name: &str) -> bool { self.objects.statistics.extensions.contains_key(name) }

    /// The installed extensions that add index operator classes.
    pub(super) fn class_extensions(&self) -> crate::methods::Installed {
        crate::methods::Installed { btree_gist: self.extension_installed("btree_gist"),
            citext: self.extension_installed("citext"), trgm: self.extension_installed("pg_trgm"),
            hstore: self.extension_installed("hstore"), bloom: self.extension_installed("bloom"),
            btree_gin: self.extension_installed("btree_gin"), ltree: self.extension_installed("ltree") }
    }

    /// Whether the statement table is collecting.
    pub fn statements_active(&self) -> bool {
        self.extension_installed(NAME) && self.settings.value("pg_stat_statements.track") != Some("none")
    }

    /// Records one successful statement; `tag` is its command tag.
    pub fn record_statement(&self, text: &str, executing: bool, tag: &str, ms: f64) {
        let n = normalize(text, executing);
        let on = |k: &str| self.settings.value(k) != Some("off");
        if n.skip || n.text.is_empty() || (n.utility && !on("pg_stat_statements.track_utility")) { return; }
        let max = self.settings.value("pg_stat_statements.max").and_then(|s| s.parse().ok()).unwrap_or(5000);
        let now = settings::micros().unwrap_or(0);
        self.counters.statements.record(self.uid(), self.counters.database(), hash(&n.key), &n.text, rows_of(tag), ms, now, max);
    }

    /// `pg_stat_statements_reset(userid, dbid, queryid, minmax_only)`.
    pub(super) fn statements_reset(&self, args: &[Value]) -> Result<Value, SqlError> {
        if !self.extension_installed(NAME) {
            return Err(SqlError::new("42883", "function pg_stat_statements_reset() does not exist".to_string()));
        }
        if !self.superuser() {
            return Err(SqlError::new("42501", "permission denied for function pg_stat_statements_reset".to_string()));
        }
        let num = |i: usize| match args.get(i) { Some(Value::Int8(n)) => *n, Some(Value::Int4(n)) => i64::from(*n), _ => 0 };
        let minmax = matches!(args.get(3), Some(Value::Bool(true)));
        let now = settings::micros()?;
        self.counters.statements.clear(u32::try_from(num(0)).unwrap_or(0), u32::try_from(num(1)).unwrap_or(0), num(2), minmax, now);
        types::Temporal::recv(types::TimeKind::Timestamptz, &now.to_be_bytes()).map(Value::Temporal)
    }

    /// CREATE EXTENSION and DROP EXTENSION.
    pub(super) fn extension(&mut self, create: bool, names: &[String], skip: bool, schema: Option<&str>, cascade: bool) -> Result<QueryResult, SqlError> {
        let mut result = QueryResult::command(if create { "CREATE EXTENSION" } else { "DROP EXTENSION" }.to_string());
        if create {
            let Some(name) = names.first().map(|n| n.as_str()) else { return Ok(result) };
            let present = name == "plpgsql" || self.extension_installed(name);
            if present {
                if skip {
                    return Ok(result.with_notice("NOTICE", SqlError::new("42710", format!("extension \"{}\" already exists, skipping", name))));
                }
                return Err(SqlError::new("42710", format!("extension \"{}\" already exists", name)));
            }
            let Some(&(_, version, trusted, _)) = available().iter().find(|a| a.0 == name) else {
                return Err(hinted(SqlError::new("0A000", format!("extension \"{}\" is not available", name))
                    .with_detail(format!("Could not open extension control file \"/usr/share/postgresql/17/extension/{}.control\": No such file or directory.", name)),
                    "The extension must first be installed on the system where PostgreSQL is running."));
            };
            if !self.superuser() && !trusted {
                return Err(hinted(SqlError::new("42501", format!("permission denied to create extension \"{}\"", name)),
                    "Must be superuser to create this extension."));
            }
            // A trusted extension needs CREATE on the current database, as in PostgreSQL 13+.
            if !self.superuser() && !self.allowed(self.uid(), self.sec().database, "database", "create", "", false) {
                return Err(hinted(SqlError::new("42501", format!("permission denied to create extension \"{}\"", name)),
                    "Must have CREATE privilege on current database to create this extension."));
            }
            let space = self.extension_target(name, schema)?;
            let id = self.tx_mut()?.catalog_oid()?;
            let bytes = statistics::encode_extension(name, version)?;
            self.tx_mut()?.catalog_put(id, &bytes)?;
            Arc::make_mut(&mut self.objects.statistics.extensions).insert(name.to_string(), (id, version.to_string()));
            self.place_extension(name, space)?;
            if name == crate::tablefunc::NAME { crate::tablefunc::register(&mut self.objects.types, space); }
            if let Some(&(.., about)) = available().iter().find(|a| a.0 == name) {
                self.set_comment((comments::EXTENSION, id, 0), about)?;
            }
        } else {
            // Every name is checked before anything is dropped: one missing name fails the statement.
            let mut doomed: Vec<(String, u32)> = Vec::new();
            for name in names {
                let found = if name == "plpgsql" { None } else { self.objects.statistics.extensions.get(name.as_str()).map(|e| e.0) };
                match found {
                    Some(id) => if !doomed.iter().any(|d| &d.0 == name) { doomed.push((name.clone(), id)); },
                    None if skip => {
                        result = result.with_notice("NOTICE", SqlError::new("00000", format!("extension \"{}\" does not exist, skipping", name)));
                    }
                    None => return Err(SqlError::new("42704", format!("extension \"{}\" does not exist", name))),
                }
            }
            let mut uses = Vec::new();
            for (name, _) in &doomed {
                // Every extension belongs to the bootstrap superuser.
                if !self.superuser() {
                    return Err(SqlError::new("42501", format!("must be owner of extension {}", name)));
                }
                uses.extend(self.extension_dependents(name));
                if name == "unaccent" { uses.extend(self.unaccent_dependents()); }
            }
            if !uses.is_empty() {
                let what = match doomed.as_slice() {
                    [(name, _)] => format!("extension {}", name),
                    _ => "desired object(s)".to_string(),
                };
                if !cascade {
                    let subject = if doomed.len() == 1 { "it" } else { "them" };
                    return Err(hinted(SqlError::new("2BP01", format!("cannot drop {} because other objects depend on {}", what, subject))
                        .with_detail(uses.iter().map(|d| d.line.as_str()).collect::<Vec<_>>().join("\n")),
                        "Use DROP ... CASCADE to drop the dependent objects too."));
                }
                let lines: Vec<String> = uses.iter()
                    .filter_map(|d| d.line.split(" depends on ").next())
                    .map(|object| format!("drop cascades to {}", object))
                    .collect();
                uses.sort_by_key(|d| d.rank);
                // What the drops themselves report is part of this notice.
                for d in &uses {
                    if let Some(id) = d.routine { self.cascade_routine(id)?; }
                    if d.drop.is_empty() { continue; }
                    let Some(statement) = sql::parse(&d.drop)?.pop() else { continue };
                    self.run(&statement)?;
                }
                result = result.with_notice("NOTICE", match lines.as_slice() {
                    [one] => SqlError::new("00000", one.clone()),
                    many => SqlError::new("00000", format!("drop cascades to {} other objects", many.len()))
                        .with_detail(many.join("\n")),
                });
            }
            for (name, id) in doomed {
                self.place_extension(&name, 2200)?;
                self.tx_mut()?.catalog_delete(id)?;
                Arc::make_mut(&mut self.objects.statistics.extensions).remove(name.as_str());
                if name == crate::tablefunc::NAME { crate::tablefunc::unregister(&mut self.objects.types); }
            }
        }
        self.dirty = true;
        self.invalidate();
        Ok(result)
    }

    /// Whether a relation is a `pg_stat_statements` view of an extension that is not installed.
    pub(super) fn extension_hidden(&self, name: &str) -> bool {
        matches!(name, "pg_stat_statements" | "pg_stat_statements_info") && !self.extension_installed(NAME)
    }
}
