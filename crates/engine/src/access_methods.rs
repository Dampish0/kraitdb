//! Access methods that a user made: `CREATE` and `DROP ACCESS METHOD`, and
//! which tables were made `USING` one. A table access method can only be
//! another name for heap: the rows are stored as every table's are.
use super::*;
use syscat::methods;

/// The record tag and the one layout so far: `[157, 1, 0, kind, handler OID,
/// name]` is an access method, `[157, 1, 1, relation OID, method OID]` a
/// relation that was made using one. Numbers are little-endian u32.
pub(super) const TAG: u8 = 157;
const VERSION: u8 = 1;
const METHOD: u8 = 0;
const USING: u8 = 1;
/// The storage parameter as which the parser passes on a `USING` clause.
pub(super) const CLAUSE: &str = sql::ACCESS_METHOD;
/// pg_am's row of heap.
const HEAP: u32 = 2;

#[derive(Clone)]
pub(super) struct Method {
    pub name: String,
    pub handler: u32,
    /// `t` for tables, `i` for indexes.
    pub kind: char,
}

#[derive(Default, Clone)]
pub(super) struct AccessMethods {
    pub methods: BTreeMap<u32, Method>,
    /// By relation: the record that says so, and the access method.
    pub using: BTreeMap<u32, (u32, u32)>,
}

fn invalid() -> SqlError { SqlError::new("XX001", "invalid access method catalog entry".to_string()) }

fn number(bytes: &[u8]) -> Result<u32, SqlError> {
    let field: [u8;4] = bytes.try_into().map_err(|_| invalid())?;
    Ok(u32::from_le_bytes(field))
}

pub(super) fn load(all: &mut AccessMethods, oid: u32, bytes: &[u8]) -> Result<bool, SqlError> {
    let [TAG, rest @ ..] = bytes else { return Ok(false); };
    match rest {
        [VERSION, METHOD, kind @ (b't' | b'i'), a, b, c, d, name @ ..] => {
            let name = String::from_utf8(name.to_vec()).map_err(|_| invalid())?;
            let method = Method { name, handler: u32::from_le_bytes([*a, *b, *c, *d]), kind: char::from(*kind) };
            all.methods.insert(oid, method);
        }
        [VERSION, USING, rest @ ..] => {
            let relation = number(rest.get(..4).ok_or_else(invalid)?)?;
            let method = number(rest.get(4..).ok_or_else(invalid)?)?;
            all.using.insert(relation, (oid, method));
        }
        _ => return Err(invalid()),
    }
    Ok(true)
}

/// The access methods that need no making, by name.
fn built_in(name: &str) -> Option<char> {
    match name { "heap" => Some('t'), "btree" | "hash" | "gist" | "gin" => Some('i'), _ => None }
}

fn missing(name: &str) -> SqlError {
    SqlError::new("42704", format!("access method \"{}\" does not exist", name))
}

impl Engine {
    /// The rows of `pg_am` for the methods that users made.
    pub(super) fn access_method_rows(&self, rows: &mut system::Rows) {
        for (&oid, m) in &self.objects.access_methods.methods {
            rows.push(&[("oid", system::id(oid)), ("amname", system::text(&m.name)),
                ("amhandler", system::text(methods::handler_name(m.handler).unwrap_or_default())),
                ("amtype", system::text(&m.kind.to_string()))]);
        }
    }

    fn access_method_named(&self, name: &str) -> Option<u32> {
        self.objects.access_methods.methods.iter().find(|(_, m)| m.name == name).map(|(&oid, _)| oid)
    }

    /// The access method that `pg_class.relam` shows for a table that has rows.
    pub(super) fn table_method(&self, relation: u32) -> u32 {
        self.objects.access_methods.using.get(&relation).map_or(HEAP, |u| u.1)
    }

    /// Removes the record of a dropped relation's access method.
    pub(super) fn forget_access_method(&mut self, relation: u32) -> Result<(), SqlError> {
        let Some((record, _)) = self.objects.access_methods.using.remove(&relation) else { return Ok(()); };
        self.batch.get_mut().as_mut().ok_or_else(no_transaction)?.catalog_delete(record)
    }

    /// The same for a partitioned table, which has none unless one was named.
    pub(super) fn named_method(&self, relation: u32) -> u32 {
        self.objects.access_methods.using.get(&relation).map_or(0, |u| u.1)
    }

    /// The method that a `USING` clause names; `None` for heap itself.
    fn table_clause(&self, name: &str) -> Result<Option<u32>, SqlError> {
        if name == "heap" { return Ok(None); }
        let id = self.access_method_named(name);
        let kind = id.and_then(|id| self.objects.access_methods.methods.get(&id)).map(|m| m.kind).or_else(|| built_in(name));
        match (id, kind) {
            (Some(id), Some('t')) => Ok(Some(id)),
            (_, Some(_)) => Err(SqlError::new("55000", format!("access method \"{}\" is not of type TABLE", name))),
            _ => Err(missing(name)),
        }
    }

    fn put_access_record(&mut self, body: Vec<u8>) -> Result<u32, SqlError> {
        let tx = self.batch.get_mut().as_mut().ok_or_else(no_transaction)?;
        let id = tx.catalog_oid()?;
        tx.catalog_put(id, &body)?;
        Ok(id)
    }

    /// Runs `create`, which makes the relation `name`, and records the access
    /// method that it is to have: the one `USING` names, or else its
    /// partitioned parent's.
    pub(super) fn with_access_method(&mut self, name: &QualifiedName, parameters: &[(String, String)],
        parent: Option<&QualifiedName>, create: impl FnOnce(&mut Engine) -> Result<QueryResult, SqlError>)
        -> Result<QueryResult, SqlError> {
        let clause = parameters.iter().find(|p| p.0 == CLAUSE).map(|p| p.1.clone());
        let method = match &clause {
            Some(named) => self.table_clause(named)?,
            None => parent.and_then(|p| self.tables.get(&namespace::key(self.resolve_schema(p), &p.name)))
                .and_then(|t| self.objects.access_methods.using.get(&t.oid)).map(|u| u.1),
        };
        let Some(method) = method else { return create(self); };
        // The new relation is the one of this name that wasn't there before:
        // a temporary one isn't in the schema that the name alone gives.
        let before: Vec<u32> = self.tables.values().filter(|t| t.name == name.name).map(|t| t.oid).collect();
        let result = create(self)?;
        let made = self.tables.values().find(|t| t.name == name.name && !before.contains(&t.oid)).map(|t| t.oid);
        let Some(relation) = made else { return Ok(result); };
        let mut body = vec![TAG, VERSION, USING];
        body.extend_from_slice(&relation.to_le_bytes());
        body.extend_from_slice(&method.to_le_bytes());
        let id = self.put_access_record(body)?;
        self.objects.access_methods.using.insert(relation, (id, method));
        self.invalidate();
        Ok(result)
    }

    pub(super) fn create_access_method(&mut self, name: String, index: bool, handler: &str)
        -> Result<QueryResult, SqlError> {
        if !self.superuser() {
            return Err(SqlError::new("42501", format!("permission denied to create access method \"{}\"", name))
                .with_hint("Must be superuser to create an access method.".to_string()));
        }
        if built_in(&name).is_some() || self.access_method_named(&name).is_some() {
            return Err(SqlError::new("42710", format!("access method \"{}\" already exists", name)));
        }
        let bare = handler.strip_prefix("pg_catalog.").unwrap_or(handler);
        let oid = methods::handler_oid(bare).ok_or_else(|| SqlError::new("42883",
            format!("function {}(internal) does not exist", handler)))?;
        // Only heap's handler is a table access method's.
        if index == (bare == "heap_tableam_handler") {
            return Err(SqlError::new("42809", format!("function {} must return type {}", handler,
                if index { "index_am_handler" } else { "table_am_handler" })));
        }
        let kind = if index { 'i' } else { 't' };
        let mut body = vec![TAG, VERSION, METHOD, if index { b'i' } else { b't' }];
        body.extend_from_slice(&oid.to_le_bytes());
        body.extend_from_slice(name.as_bytes());
        let id = self.put_access_record(body)?;
        self.objects.access_methods.methods.insert(id, Method { name, handler: oid, kind });
        self.invalidate();
        Ok(QueryResult::command("CREATE ACCESS METHOD".to_string()))
    }

    pub(super) fn drop_access_method(&mut self, missing_ok: bool, name: &str, cascade: bool)
        -> Result<QueryResult, SqlError> {
        let mut result = QueryResult::command("DROP ACCESS METHOD".to_string());
        if !self.superuser() {
            return Err(SqlError::new("42501", "must be superuser".to_string()));
        }
        if built_in(name).is_some() {
            return Err(SqlError::new("2BP01", format!(
                "cannot drop access method {} because it is required by the database system", name)));
        }
        let Some(id) = self.access_method_named(name) else {
            if !missing_ok { return Err(missing(name)); }
            return Ok(result.with_notice("NOTICE",
                SqlError::new("00000", format!("access method \"{}\" does not exist, skipping", name))));
        };
        // The relations that use it, in the order they were made.
        let mut bound: Vec<(u32, u32)> = self.objects.access_methods.using.iter()
            .filter(|(_, u)| u.1 == id).map(|(&relation, u)| (relation, u.0)).collect();
        bound.sort();
        let mut dependents = Vec::new();
        for &(relation, _) in &bound {
            let Some(table) = self.tables.values().find(|t| t.oid == relation) else { continue; };
            // A partition goes with its parent, which is reported.
            if table.part.parent.is_some() && self.above(table).into_iter().any(|p| bound.iter().any(|b| b.0 == p.oid)) {
                continue;
            }
            let schema = self.space_name(table.schema).to_string();
            let qualified = QualifiedName { schema: Some(schema), name: table.name.clone(), position: 0 };
            let shown = if self.visible(relation) { table.name.clone() } else {
                format!("{}.{}", self.space_name(table.schema), table.name)
            };
            dependents.push((table.kind(), shown, qualified));
        }
        if !cascade && !dependents.is_empty() {
            let detail: Vec<String> = dependents.iter()
                .map(|(kind, shown, _)| format!("{} {} depends on access method {}", kind, shown, name)).collect();
            return Err(SqlError::new("2BP01", format!("cannot drop access method {} because other objects depend on it", name))
                .with_detail(detail.join("\n"))
                .with_hint("Use DROP ... CASCADE to drop the dependent objects too.".to_string()));
        }
        let lines: Vec<String> = dependents.iter().map(|(kind, shown, _)| format!("drop cascades to {} {}", kind, shown)).collect();
        match lines.as_slice() {
            [] => {}
            [line] => result = result.with_notice("NOTICE", SqlError::new("00000", line.clone())),
            _ => result = result.with_notice("NOTICE", SqlError::new("00000",
                format!("drop cascades to {} other objects", lines.len())).with_detail(lines.join("\n"))),
        }
        for (kind, _, qualified) in dependents {
            // A partition may have gone with its parent.
            if !self.tables.contains_key(&namespace::key(self.resolve_schema(&qualified), &qualified.name)) { continue; }
            let dropped = sql::DropTable { names: vec![qualified], if_exists: false, cascade: true };
            let done = self.drop_relations(&dropped, kind)?;
            result.notices.extend(done.notices);
        }
        for &(relation, _) in &bound { self.forget_access_method(relation)?; }
        self.batch.get_mut().as_mut().ok_or_else(no_transaction)?.catalog_delete(id)?;
        self.objects.access_methods.methods.remove(&id);
        self.invalidate();
        Ok(result)
    }
}
