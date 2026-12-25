//! Event triggers: their catalog records, the statements on them,
//! `pg_event_trigger`, and firing them around the DDL statements that
//! PostgreSQL fires them for. What a statement created and dropped is worked
//! out in `event_objects`.
use super::*;
use event_objects::{Command, Dropped};
use functions_user::{invalid, qualified};
use plpgsql::{EventTriggerChange, EventTriggerDef, Var};
use std::sync::Arc;

/// The record tag of an event trigger, and the one layout so far:
/// `[150, 1, enabled, owner, function, "name\0event\0tag\0..."]`, the OIDs in
/// four little-endian bytes each.
pub(super) const TAG: u8 = 150;
const VERSION: u8 = 1;
pub(super) const CLASS: u32 = 3466;

pub(super) const START: &str = "ddl_command_start";
pub(super) const END: &str = "ddl_command_end";
pub(super) const DROP: &str = "sql_drop";
pub(super) const REWRITE: &str = "table_rewrite";

#[derive(Clone)]
pub(super) struct EventTrigger {
    pub oid: u32,
    pub event: String,
    pub function: u32,
    pub owner: u32,
    /// `O`, `D`, `R` or `A`, as `pg_event_trigger.evtenabled` has it.
    pub enabled: char,
    /// The command tags of the WHEN clause, in capitals; empty for all.
    pub tags: Vec<String>,
}

/// By name, which is the order they fire in.
pub(super) type EventTriggers = BTreeMap<String, EventTrigger>;

/// What the functions of the trigger that is running may ask about.
pub(crate) struct Context {
    pub event: &'static str,
    pub commands: Vec<Command>,
    pub dropped: Vec<Dropped>,
    /// The table being rewritten and PostgreSQL's reason bits.
    pub rewrite: Option<(u32, i32)>,
}

pub(super) fn load(all: &mut EventTriggers, oid: u32, bytes: &[u8]) -> Result<bool, SqlError> {
    let [TAG, rest @ ..] = bytes else { return Ok(false); };
    let [VERSION, enabled, a, b, c, d, e, f, g, h, text @ ..] = rest else { return Err(invalid()); };
    let mut parts = std::str::from_utf8(text).map_err(|_| invalid())?.split('\0');
    let (Some(name), Some(event)) = (parts.next(), parts.next()) else { return Err(invalid()); };
    all.insert(name.to_string(), EventTrigger { oid, event: event.to_string(), enabled: char::from(*enabled),
        owner: u32::from_le_bytes([*a, *b, *c, *d]), function: u32::from_le_bytes([*e, *f, *g, *h]),
        tags: parts.map(str::to_string).collect() });
    Ok(true)
}

const KINDS: &[&str] = &["ACCESS METHOD", "AGGREGATE", "CAST", "COLLATION", "CONSTRAINT", "CONVERSION", "DOMAIN",
    "EXTENSION", "FOREIGN DATA WRAPPER", "FOREIGN TABLE", "FUNCTION", "INDEX", "LANGUAGE", "MATERIALIZED VIEW",
    "OPERATOR", "OPERATOR CLASS", "OPERATOR FAMILY", "POLICY", "PROCEDURE", "PUBLICATION", "ROUTINE", "RULE",
    "SCHEMA", "SEQUENCE", "SERVER", "STATISTICS", "SUBSCRIPTION", "TABLE", "TEXT SEARCH CONFIGURATION",
    "TEXT SEARCH DICTIONARY", "TEXT SEARCH PARSER", "TEXT SEARCH TEMPLATE", "TRANSFORM", "TRIGGER", "TYPE",
    "USER MAPPING", "VIEW"];
const OTHERS: &[&str] = &["ALTER LARGE OBJECT", "ALTER DEFAULT PRIVILEGES", "COMMENT", "CREATE TABLE AS", "DROP OWNED",
    "GRANT", "IMPORT FOREIGN SCHEMA", "REFRESH MATERIALIZED VIEW", "REINDEX", "REVOKE", "SECURITY LABEL",
    "SELECT INTO", "LOGIN"];
/// Command tags that exist but that no event trigger fires for.
const UNSUPPORTED: &[&str] = &["ALTER SYSTEM", "REASSIGN OWNED", "TRUNCATE TABLE", "VACUUM", "ANALYZE", "CLUSTER",
    "SELECT", "INSERT", "UPDATE", "DELETE", "MERGE", "SET", "SHOW", "BEGIN", "COMMIT", "ROLLBACK", "COPY",
    "EXPLAIN", "LOCK TABLE", "DO", "CALL", "CHECKPOINT", "LISTEN", "NOTIFY", "PREPARE", "EXECUTE", "DEALLOCATE",
    "FETCH", "MOVE", "DECLARE CURSOR"];
const GLOBAL: &[&str] = &["DATABASE", "EVENT TRIGGER", "ROLE", "TABLESPACE"];

/// Check one value of `WHEN tag IN`, and give its stored spelling.
fn filter_tag(event: &str, written: &str) -> Result<String, SqlError> {
    let tag = written.to_ascii_uppercase();
    let verb = tag.split_once(' ');
    let supported = OTHERS.contains(&tag.as_str())
        || verb.map_or(false, |(v, kind)| matches!(v, "CREATE" | "ALTER" | "DROP") && KINDS.contains(&kind));
    let known = supported || UNSUPPORTED.contains(&tag.as_str())
        || verb.map_or(false, |(v, kind)| matches!(v, "CREATE" | "ALTER" | "DROP") && GLOBAL.contains(&kind));
    if !known {
        return Err(SqlError::new("42601", format!("filter value \"{}\" not recognized for filter variable \"tag\"", written)));
    }
    if !supported || event == REWRITE && !matches!(tag.as_str(), "ALTER TABLE" | "ALTER TYPE" | "ALTER MATERIALIZED VIEW") {
        return Err(SqlError::new("0A000", format!("event triggers are not supported for {}", written)));
    }
    Ok(tag)
}

fn missing(name: &str) -> SqlError { SqlError::new("42704", format!("event trigger \"{}\" does not exist", name)) }
fn duplicate(name: &str) -> SqlError { SqlError::new("42710", format!("event trigger \"{}\" already exists", name)) }

/// Only a superuser may own an event trigger.
fn require_superuser_owner(superuser: bool, name: &str) -> Result<(), SqlError> {
    if superuser { return Ok(()); }
    Err(roles::denied(format!("permission denied to change owner of event trigger \"{}\"", name))
        .with_hint("The owner of an event trigger must be a superuser.".to_string()))
}

impl Engine {
    fn save_event_trigger(&mut self, name: &str, t: EventTrigger) -> Result<(), SqlError> {
        let mut bytes = vec![TAG, VERSION, u8::try_from(t.enabled).map_err(|_| invalid())?];
        bytes.extend_from_slice(&t.owner.to_le_bytes());
        bytes.extend_from_slice(&t.function.to_le_bytes());
        let mut parts = vec![name, t.event.as_str()];
        parts.extend(t.tags.iter().map(String::as_str));
        bytes.extend_from_slice(parts.join("\0").as_bytes());
        self.batch.get_mut().as_mut().ok_or_else(no_transaction)?.catalog_put(t.oid, &bytes)?;
        self.objects.events.insert(name.to_string(), t);
        Ok(())
    }

    pub(super) fn delete_event_trigger(&mut self, name: &str) -> Result<(), SqlError> {
        let Some(t) = self.objects.events.remove(name) else { return Ok(()); };
        self.set_comment((CLASS, t.oid, 0), "")?;
        self.batch.get_mut().as_mut().ok_or_else(no_transaction)?.catalog_delete(t.oid)
    }

    /// The event trigger of that name, which only its owner may change.
    pub(super) fn owned_event_trigger(&self, name: &str) -> Result<&EventTrigger, SqlError> {
        let t = self.objects.events.get(name).ok_or_else(|| missing(name))?;
        if !self.sec().has(self.uid(), t.owner, "usage") {
            return Err(roles::denied(format!("must be owner of event trigger {}", name)));
        }
        Ok(t)
    }

    pub(super) fn create_event_trigger(&mut self, d: EventTriggerDef) -> Result<QueryResult, SqlError> {
        if !self.superuser() {
            return Err(roles::denied(format!("permission denied to create event trigger \"{}\"", d.name))
                .with_hint("Must be superuser to create an event trigger.".to_string()));
        }
        if !matches!(d.event.as_str(), "ddl_command_start" | "ddl_command_end" | "sql_drop" | "table_rewrite" | "login") {
            return Err(SqlError::new("42601", format!("unrecognized event name \"{}\"", d.event)));
        }
        let mut filter = None;
        for (variable, values) in &d.filters {
            if variable != "tag" {
                return Err(SqlError::new("42601", format!("unrecognized filter variable \"{}\"", variable)));
            }
            if filter.replace(values).is_some() {
                return Err(SqlError::new("42601", format!("filter variable \"{}\" specified more than once", variable)));
            }
        }
        if d.event == "login" {
            return Err(SqlError::new("0A000", if filter.is_some() {
                "tag filtering is not supported for login event triggers" } else {
                "login event triggers are not supported" }.to_string()));
        }
        let mut tags = Vec::new();
        for value in filter.into_iter().flatten() { tags.push(filter_tag(&d.event, value)?); }
        if self.objects.events.contains_key(&d.name) { return Err(duplicate(&d.name)); }
        let ids = self.candidates(&d.function)?;
        let found = self.objects.functions.iter().find(|(oid, f)| ids.contains(oid) && f.args.is_empty());
        let Some((&function, f)) = found else {
            return Err(SqlError::new("42883", format!("function {}() does not exist",
                namespace::display_name(&qualified(&d.function)))));
        };
        if !f.event {
            return Err(SqlError::new("42P17", format!("function {} must return type event_trigger", f.name)));
        }
        let oid = self.batch.get_mut().as_mut().ok_or_else(no_transaction)?.catalog_oid()?;
        let owner = self.uid();
        self.save_event_trigger(&d.name, EventTrigger { oid, event: d.event, function, owner, enabled: 'O', tags })?;
        Ok(QueryResult::command("CREATE EVENT TRIGGER".to_string()))
    }

    pub(super) fn alter_event_trigger(&mut self, name: String, change: EventTriggerChange) -> Result<QueryResult, SqlError> {
        let mut t = self.owned_event_trigger(&name)?.clone();
        match change {
            EventTriggerChange::Enable(state) => {
                t.enabled = state;
                self.save_event_trigger(&name, t)?;
            }
            EventTriggerChange::Owner(role) => {
                let new = self.role_id(&role)?;
                require_superuser_owner(self.sec().admin(new), &name)?;
                t.owner = new;
                self.save_event_trigger(&name, t)?;
            }
            EventTriggerChange::Rename(to) => {
                if self.objects.events.contains_key(&to) { return Err(duplicate(&to)); }
                self.objects.events.remove(&name);
                self.save_event_trigger(&to, t)?;
            }
        }
        Ok(QueryResult::command("ALTER EVENT TRIGGER".to_string()))
    }

    /// What `DROP ROLE`'s DETAIL says of the event triggers that `owner` owns.
    pub(super) fn event_trigger_dependencies(&self, owner: u32) -> Vec<(u32, String)> {
        self.objects.events.iter().filter(|(_, t)| t.owner == owner)
            .map(|(name, t)| (t.oid, format!("owner of event trigger {}", name))).collect()
    }

    /// `REASSIGN OWNED` hands the event triggers of `old` to `new`, and `DROP
    /// OWNED`, where `new` is 0, removes them.
    pub(super) fn event_triggers_owned(&mut self, old: u32, new: u32) -> Result<(), SqlError> {
        let owned: Vec<String> = self.objects.events.iter().filter(|(_, t)| t.owner == old)
            .map(|(name, _)| name.clone()).collect();
        for name in owned {
            if new == 0 {
                self.delete_event_trigger(&name)?;
            } else if let Some(mut t) = self.objects.events.get(&name).cloned() {
                require_superuser_owner(self.sec().admin(new), &name)?;
                t.owner = new;
                self.save_event_trigger(&name, t)?;
            }
        }
        Ok(())
    }

    pub(super) fn drop_event_triggers(&mut self, skip: bool, names: Vec<String>) -> Result<QueryResult, SqlError> {
        let mut result = QueryResult::command("DROP EVENT TRIGGER".to_string());
        for name in names {
            if !self.objects.events.contains_key(&name) && skip {
                result = result.with_notice("NOTICE",
                    SqlError::new("00000", format!("event trigger \"{}\" does not exist, skipping", name)));
                continue;
            }
            self.owned_event_trigger(&name)?;
            self.delete_event_trigger(&name)?;
        }
        Ok(result)
    }

    /// `pg_event_trigger`.
    pub(super) fn event_trigger_rows(&self, rows: &mut system::Rows) {
        for (name, t) in &self.objects.events {
            let enabled = t.enabled.to_string();
            let tags = if t.tags.is_empty() { Value::Null } else {
                let items: Vec<_> = t.tags.iter().map(|s| Some(Value::Text(s.clone()))).collect();
                let n = i32::try_from(items.len()).unwrap_or(0);
                types::Array::new(vec![(n, 1)], items).map_or(Value::Null, |a| Value::Array(Type::Text, Box::new(a)))
            };
            rows.push(&[("oid", system::id(t.oid)), ("evtname", system::text(name)), ("evtevent", system::text(&t.event)),
                ("evtowner", system::id(t.owner)), ("evtfoid", system::id(t.function)),
                ("evtenabled", system::text(&enabled)), ("evttags", tags)]);
        }
    }

    /// Whether `event_triggers` lets them fire.
    fn event_triggers_on(&self) -> Result<bool, SqlError> {
        Ok(self.settings.current("event_triggers")?.as_deref() != Some("off"))
    }

    /// The functions of the triggers that `event` and `tag` fire.
    fn event_functions(&self, event: &str, tag: &str) -> Result<Vec<u32>, SqlError> {
        let replica = self.replica()?;
        Ok(self.objects.events.values().filter(|t| t.event == event
            && (t.enabled == 'A' || t.enabled == if replica { 'R' } else { 'O' })
            && (t.tags.is_empty() || t.tags.iter().any(|x| x == tag))).map(|t| t.function).collect())
    }

    /// Run the functions of an event. What they change in the catalog is seen
    /// by the rest of the statement.
    fn fire(&mut self, context: Context, tag: &str) -> Result<(), SqlError> {
        let functions = self.event_functions(context.event, tag)?;
        if functions.is_empty() { return Ok(()); }
        let event = context.event;
        let outer = self.event.replace(Arc::new(context));
        // Tell a function's change of definitions from the statement's own.
        let changed = self.runtime.changed();
        let mut result = Ok(());
        for function in functions {
            let vars = vec![Var::text("tg_event", event), Var::text("tg_tag", tag)];
            result = self.invoke_with(function, Vec::new(), Vec::new(), vars, Default::default()).map(drop);
            if result.is_err() { break; }
        }
        self.event = outer;
        let by_function = self.runtime.changed();
        if by_function && result.is_ok() { self.reload_transaction()?; }
        if changed || by_function { self.invalidate(); }
        result
    }

    /// Both ends of a statement that finds nothing to do.
    pub(super) fn fire_start(&mut self, statement: &Statement) -> Result<(), SqlError> {
        if self.objects.events.is_empty() || !self.event_triggers_on()? { return Ok(()); }
        let Some(tag) = self.event_tag(statement) else { return Ok(()); };
        for event in [START, END] {
            self.fire(Context { event, commands: Vec::new(), dropped: Vec::new(), rewrite: None }, &tag)?;
        }
        Ok(())
    }

    /// A statement of a database that has event triggers: fire them around it.
    pub(super) fn run_watched(&mut self, statement: &Statement) -> Result<QueryResult, SqlError> {
        let tag = if self.event_triggers_on()? { self.event_tag(statement) } else { None };
        let Some(tag) = tag else { return self.run_statement(statement); };
        let quiet = |event| Context { event, commands: Vec::new(), dropped: Vec::new(), rewrite: None };
        self.fire(quiet(START), &tag)?;
        if let Some(rewrite) = self.rewritten(statement)? {
            self.fire(Context { rewrite: Some(rewrite), ..quiet(REWRITE) }, &tag)?;
        }
        let wanted = !self.event_functions(END, &tag)?.is_empty() || !self.event_functions(DROP, &tag)?.is_empty();
        // The names are looked up while what they stand for is still there.
        let before = if wanted {
            let before = self.event_objects()?;
            Some((self.event_targets(statement, &before), before))
        } else { None };
        let result = self.run_statement(statement)?;
        let Some((targets, before)) = before else { return Ok(result); };
        // A trigger on `ddl_command_end` or `sql_drop` that the statement's
        // own cascade removed no longer fires.
        let after = self.event_objects()?;
        let (commands, dropped) = self.event_changes(statement, &tag, targets, &before, &after)?;
        if !dropped.is_empty() { self.fire(Context { dropped, ..quiet(DROP) }, &tag)?; }
        self.fire(Context { commands, ..quiet(END) }, &tag)?;
        Ok(result)
    }

    /// `pg_event_trigger_ddl_commands()`.
    pub(crate) fn event_command_rows(&self) -> Result<Vec<Row>, SqlError> {
        let context = self.event_context("pg_event_trigger_ddl_commands", None)?;
        let text = |s: &Option<String>| s.clone().map_or(Value::Null, Value::Text);
        Ok(context.commands.iter().map(|c| {
            let (class, oid, sub) = c.object.map_or((Value::Null, Value::Null, Value::Null), |(class, oid, sub)|
                (system::id(class), system::id(oid), Value::Int4(i32::try_from(sub).unwrap_or(0))));
            vec![class, oid, sub, system::text(&c.tag), system::text(&c.kind), text(&c.schema), text(&c.identity),
                Value::Bool(false), Value::Null]
        }).collect())
    }

    /// `pg_event_trigger_dropped_objects()`.
    pub(crate) fn event_dropped_rows(&self) -> Result<Vec<Row>, SqlError> {
        let context = self.event_context("pg_event_trigger_dropped_objects", Some(DROP))?;
        let text = |s: &Option<String>| s.clone().map_or(Value::Null, Value::Text);
        let list = |items: &[String]| {
            let n = i32::try_from(items.len()).unwrap_or(0);
            let dims = if n == 0 { Vec::new() } else { vec![(n, 1)] };
            types::Array::new(dims, items.iter().map(|s| Some(Value::Text(s.clone()))).collect())
                .map_or(Value::Null, |a| Value::Array(Type::Text, Box::new(a)))
        };
        Ok(context.dropped.iter().map(|d| {
            let o = &d.object;
            vec![system::id(d.class), system::id(d.oid), Value::Int4(i32::try_from(o.sub).unwrap_or(0)),
                Value::Bool(d.original), Value::Bool(d.normal), Value::Bool(o.schema.as_deref() == Some("pg_temp")),
                system::text(o.kind), text(&o.schema), text(&o.name), system::text(&o.identity),
                list(&o.names), list(&o.args)]
        }).collect())
    }

    /// `pg_event_trigger_table_rewrite_oid()` and `_reason()`.
    pub(crate) fn event_rewrite(&self, name: &str) -> Result<(u32, i32), SqlError> {
        self.event_context(name, Some(REWRITE))?.rewrite.ok_or_else(invalid)
    }

    /// The context of the event trigger in progress, for the function `name`
    /// that only triggers of `event` (any, if `None`) may call.
    pub(crate) fn event_context(&self, name: &str, event: Option<&str>) -> Result<&Context, SqlError> {
        self.event.as_deref().filter(|c| event.map_or(true, |e| e == c.event)).ok_or_else(|| {
            let what = event.map_or_else(|| "an event trigger".to_string(), |e| format!("a {} event trigger", e));
            SqlError::new("39P03", format!("{}() can only be called in {} function", name, what))
        })
    }
}
