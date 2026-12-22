//! Extended statistics: `CREATE`, `ALTER`, `DROP` and `COMMENT ON
//! STATISTICS` and their catalog records. `statistics_show` has what ANALYZE
//! counts for them and what the catalogs show. The planner doesn't use them.
use super::*;
use functions_user::invalid;
use sql::{StatisticsChange, StatisticsStmt};
use std::collections::BTreeSet;

/// The record tag of a statistics object, and the one layout so far:
/// `[152, 1, table, owner, schema, target, kinds, analyzed, "name\0item..."]`,
/// the numbers in four little-endian bytes each. An item is `c<column>`,
/// `e<expression>` or, after ANALYZE, `d<mask of items>:<distinct values>`.
pub(super) const TAG: u8 = 152;
const VERSION: u8 = 1;
pub(super) const CLASS: u32 = 3381;

pub(super) const NDISTINCT: u8 = 1;
const DEPENDENCIES: u8 = 2;
const MCV: u8 = 4;
/// Each kind's bit, its name in SQL and its letter in `stxkind`.
pub(super) fn all_kinds() -> [(u8, &'static str, &'static str); 3] {
    [(NDISTINCT, "ndistinct", "d"), (DEPENDENCIES, "dependencies", "f"), (MCV, "mcv", "m")]
}
/// As many columns and expressions as PostgreSQL allows.
pub(super) const MOST_ITEMS: usize = 8;

#[derive(Clone, PartialEq)]
pub(super) enum Item {
    Column(String),
    /// The source of an expression.
    Expression(String),
}

#[derive(Clone)]
pub(super) struct StatisticsObject {
    pub oid: u32,
    pub schema: u32,
    pub name: String,
    pub table: u32,
    pub owner: u32,
    /// -1 for the default.
    pub target: i32,
    pub kinds: u8,
    /// The columns in the table's order, then the expressions as written.
    pub items: Vec<Item>,
    /// What ANALYZE counted, by the mask of the items.
    pub distinct: Option<Vec<(u8, u64)>>,
}

/// By `namespace::key` of schema and name.
pub(super) type StatisticsObjects = BTreeMap<String, StatisticsObject>;

pub(super) fn load(all: &mut StatisticsObjects, oid: u32, bytes: &[u8]) -> Result<bool, SqlError> {
    let [TAG, rest @ ..] = bytes else { return Ok(false); };
    let [VERSION, a, b, c, d, e, f, g, h, i, j, k, l, m, n, o, p, kinds, analyzed, text @ ..] = rest else {
        return Err(invalid());
    };
    let mut parts = std::str::from_utf8(text).map_err(|_| invalid())?.split('\0');
    let name = parts.next().ok_or_else(invalid)?.to_string();
    let mut items = Vec::new();
    let mut distinct = Vec::new();
    for part in parts {
        let mut chars = part.chars();
        let kind = chars.next();
        let body = chars.as_str();
        match kind {
            Some('c') => items.push(Item::Column(body.to_string())),
            Some('e') => items.push(Item::Expression(body.to_string())),
            Some('d') => {
                let (mask, count) = body.split_once(':').ok_or_else(invalid)?;
                distinct.push((mask.parse().map_err(|_| invalid())?, count.parse().map_err(|_| invalid())?));
            }
            _ => return Err(invalid()),
        }
    }
    let schema = u32::from_le_bytes([*i, *j, *k, *l]);
    all.insert(namespace::key(schema, &name), StatisticsObject { oid, schema, name,
        table: u32::from_le_bytes([*a, *b, *c, *d]), owner: u32::from_le_bytes([*e, *f, *g, *h]),
        target: i32::from_le_bytes([*m, *n, *o, *p]), kinds: *kinds, items,
        distinct: if *analyzed != 0 { Some(distinct) } else { None } });
    Ok(true)
}

fn exists(name: &str) -> SqlError { SqlError::new("42710", format!("statistics object \"{}\" already exists", name)) }
fn missing(n: &QualifiedName) -> SqlError {
    SqlError::new("42704", format!("statistics object \"{}\" does not exist", namespace::display_name(n)))
}
fn unsupported_type(what: String, ty: Type) -> SqlError {
    SqlError::new("0A000", format!("{} cannot be used in {} because its type {} has no default btree operator class",
        what, if what.starts_with("column") { "statistics" } else { "multivariate statistics" }, ty.name()))
}

/// The columns that a stored expression reads.
fn columns_of(source: &str) -> Vec<String> {
    let Ok(mut e) = policies::stored_expression(source) else { return Vec::new(); };
    let mut names = Vec::new();
    let mut pending = vec![&mut e];
    while let Some(e) = pending.pop() {
        if let ExprKind::Column { name, .. } = &e.kind { names.push(name.clone()); }
        views::children(e, &mut pending, &mut Vec::new());
    }
    names
}

/// Expressions are kept without the table's name, which may change.
fn unqualify(e: &mut sql::Expr) {
    let mut pending = vec![e];
    while let Some(e) = pending.pop() {
        if let ExprKind::Column { table, .. } = &mut e.kind { *table = None; }
        views::children(e, &mut pending, &mut Vec::new());
    }
}

impl StatisticsObject {
    fn uses(&self, column: &str) -> bool {
        self.items.iter().any(|item| match item {
            Item::Column(name) => name == column,
            Item::Expression(source) => columns_of(source).iter().any(|name| name == column),
        })
    }

    pub(super) fn expressions(&self) -> Vec<&str> {
        self.items.iter().filter_map(|i| match i { Item::Expression(s) => Some(s.as_str()), _ => None }).collect()
    }

    pub(super) fn columns(&self) -> Vec<&str> {
        self.items.iter().filter_map(|i| match i { Item::Column(s) => Some(s.as_str()), _ => None }).collect()
    }

    /// `a, b, (c + 1)`.
    pub(super) fn definition(&self) -> String {
        self.items.iter().map(|i| match i {
            Item::Column(name) => system::quote(name),
            Item::Expression(source) => source.clone(),
        }).collect::<Vec<_>>().join(", ")
    }

    /// The letters of `stxkind`.
    pub(super) fn letters(&self) -> Vec<&'static str> {
        let mut all: Vec<_> = all_kinds().into_iter().filter(|k| self.kinds & k.0 != 0).map(|k| k.2).collect();
        if !self.expressions().is_empty() { all.push("e"); }
        all
    }

    /// What `attnum` each item has: a column's place, or -1, -2 .. for an expression.
    pub(super) fn numbers(&self, table: &Table) -> Vec<i64> {
        let mut expression = 0i64;
        self.items.iter().map(|i| match i {
            Item::Column(name) => table.column_index(name)
                .map_or(0, |n| i64::try_from(n).map_or(0, |n| n.saturating_add(1))),
            Item::Expression(_) => { expression = expression.saturating_sub(1); expression }
        }).collect()
    }

    /// `pg_ndistinct` as PostgreSQL writes it.
    pub(super) fn ndistinct(&self, table: &Table) -> Option<String> {
        if self.kinds & NDISTINCT == 0 { return None; }
        let numbers = self.numbers(table);
        let all = self.distinct.as_ref()?.iter().map(|(mask, count)| {
            let of: Vec<String> = numbers.iter().enumerate()
                .filter(|(i, _)| u32::try_from(*i).ok().and_then(|i| mask.checked_shr(i)).map_or(false, |m| m & 1 == 1))
                .map(|(_, n)| n.to_string()).collect();
            format!("\"{}\": {}", of.join(", "), count)
        }).collect::<Vec<_>>();
        Some(format!("{{{}}}", all.join(", ")))
    }
}

pub(super) fn text_array(items: &[String], ty: Type) -> Value {
    let n = i32::try_from(items.len()).unwrap_or(0);
    types::Array::new(vec![(n, 1)], items.iter().map(|s| Some(Value::Text(s.clone()))).collect())
        .map_or(Value::Null, |a| Value::Array(ty, Box::new(a)))
}

impl Engine {
    pub(super) fn save_statistics(&mut self, s: StatisticsObject) -> Result<(), SqlError> {
        let mut bytes = vec![TAG, VERSION];
        for n in [s.table, s.owner, s.schema] { bytes.extend_from_slice(&n.to_le_bytes()); }
        bytes.extend_from_slice(&s.target.to_le_bytes());
        bytes.push(s.kinds);
        bytes.push(u8::from(s.distinct.is_some()));
        let mut parts = vec![s.name.clone()];
        parts.extend(s.items.iter().map(|i| match i {
            Item::Column(name) => format!("c{}", name),
            Item::Expression(source) => format!("e{}", source),
        }));
        parts.extend(s.distinct.iter().flatten().map(|(mask, count)| format!("d{}:{}", mask, count)));
        bytes.extend_from_slice(parts.join("\0").as_bytes());
        self.batch.get_mut().as_mut().ok_or_else(no_transaction)?.catalog_put(s.oid, &bytes)?;
        self.objects.extended.insert(namespace::key(s.schema, &s.name), s);
        Ok(())
    }

    pub(super) fn delete_statistics(&mut self, key: &str) -> Result<(), SqlError> {
        let Some(s) = self.objects.extended.remove(key) else { return Ok(()); };
        self.set_comment((CLASS, s.oid, 0), "")?;
        self.batch.get_mut().as_mut().ok_or_else(no_transaction)?.catalog_delete(s.oid)
    }

    /// The statistics objects on a table.
    pub(super) fn statistics_on(&self, table: u32) -> Vec<String> {
        self.objects.extended.iter().filter(|(_, s)| s.table == table).map(|(k, _)| k.clone()).collect()
    }

    pub(super) fn statistics_label(&self, s: &StatisticsObject) -> String {
        format!("{}.{}", system::quote(self.space_name(s.schema)), system::quote(&s.name))
    }

    /// The key of the statistics object that a name means.
    fn statistics_key(&self, n: &QualifiedName) -> Option<String> {
        let schemas = match &n.schema {
            Some(s) => vec![self.space_id(s)?],
            None => self.path_ids(true),
        };
        schemas.into_iter().map(|id| namespace::key(id, &n.name)).find(|k| self.objects.extended.contains_key(k))
    }

    /// The same, for a statement that changes it: only its owner may.
    pub(super) fn owned_statistics(&self, n: &QualifiedName) -> Result<&StatisticsObject, SqlError> {
        let s = self.statistics_key(n).and_then(|k| self.objects.extended.get(&k)).ok_or_else(|| missing(n))?;
        if !self.sec().has(self.uid(), s.owner, "usage") {
            return Err(roles::denied(format!("must be owner of statistics object {}", namespace::display_name(n))));
        }
        Ok(s)
    }

    pub(super) fn statistics_statement(&mut self, statement: &StatisticsStmt) -> Result<QueryResult, SqlError> {
        match statement {
            StatisticsStmt::Create { name, if_not_exists, kinds, items, from } =>
                self.create_statistics(name.as_ref(), *if_not_exists, kinds, items, from),
            StatisticsStmt::Alter { name, if_exists, change } => {
                let result = QueryResult::command("ALTER STATISTICS".to_string());
                if *if_exists && self.statistics_key(name).is_none() {
                    return Ok(result.with_notice("NOTICE", SqlError::new("00000",
                        format!("statistics object \"{}\" does not exist, skipping", namespace::display_name(name)))));
                }
                self.alter_statistics(name, change, result)
            }
            StatisticsStmt::Drop { names, if_exists, .. } => {
                let mut result = QueryResult::command("DROP STATISTICS".to_string());
                let mut keys = BTreeSet::new();
                for n in names {
                    if self.statistics_key(n).is_none() && *if_exists {
                        result = result.with_notice("NOTICE", SqlError::new("00000",
                            format!("statistics object \"{}\" does not exist, skipping", namespace::display_name(n))));
                        continue;
                    }
                    let s = self.owned_statistics(n)?;
                    keys.insert(namespace::key(s.schema, &s.name));
                }
                for key in keys { self.delete_statistics(&key)?; }
                Ok(result)
            }
        }
    }

    fn create_statistics(&mut self, name: Option<&QualifiedName>, if_not_exists: bool, kinds: &[String],
        items: &[sql::Expr], from: &[QualifiedName]) -> Result<QueryResult, SqlError> {
        let [relation] = from else {
            return Err(SqlError::new("0A000", "only a single relation is allowed in CREATE STATISTICS".to_string()));
        };
        self.known_schema(relation)?;
        let table = self.lookup(relation).map_err(|mut e| { e.position = None; e })?.clone();
        let detail = match table.kind() {
            "view" => Some("views"),
            _ => None,
        };
        if let Some(what) = detail {
            return Err(SqlError::new("42809", format!("cannot define statistics for relation \"{}\"", table.name))
                .with_detail(format!("This operation is not supported for {}.", what)));
        }
        if table.oid < 16384 {
            return Err(roles::denied(format!("permission denied: \"{}\" is a system catalog", table.name)));
        }
        self.require_owner(table.oid, "table", &table.name)?;
        let schema = match name {
            Some(n) => self.creation_schema(n)?,
            None => table.schema,
        };
        let result = QueryResult::command("CREATE STATISTICS".to_string());
        if let Some(n) = name {
            if self.objects.extended.contains_key(&namespace::key(schema, &n.name)) {
                if !if_not_exists { return Err(exists(&n.name)); }
                return Ok(result.with_notice("NOTICE", SqlError::new("42710",
                    format!("statistics object \"{}\" already exists, skipping", n.name))));
            }
        }
        if items.len() > MOST_ITEMS {
            return Err(SqlError::new("54011", "cannot have more than 8 columns in statistics".to_string()));
        }
        let mut columns: Vec<(usize, String)> = Vec::new();
        let mut expressions = Vec::new();
        // What the name is made of, when none is given.
        let mut words = Vec::new();
        for item in items {
            if let ExprKind::Column { name, .. } = &item.kind {
                if system_columns::is_name(name) {
                    return Err(SqlError::new("0A000", "statistics creation on system columns is not supported".to_string()));
                }
                let n = table.column_index(name).ok_or_else(||
                    SqlError::new("42703", format!("column \"{}\" does not exist", name)))?;
                let ty = table.columns.get(n).ok_or_else(invalid)?.ty;
                if statistics::analyze::lt_operator(ty) == 0 {
                    return Err(unsupported_type(format!("column \"{}\"", name), ty));
                }
                words.push(name.clone());
                columns.push((n, name.clone()));
            } else {
                let (mut e, bound) = self.settled(&table, item, "statistics expressions")?;
                if items.len() > 1 && statistics::analyze::lt_operator(bound.ty) == 0 {
                    return Err(unsupported_type("expression".to_string(), bound.ty));
                }
                unqualify(&mut e);
                let mut source = system::deparse::expression(self, &e).ok_or_else(||
                    SqlError::new("0A000", "this statistics expression is not supported yet".to_string()))?;
                if !matches!(e.kind, ExprKind::Function { .. }) && !source.starts_with('(') {
                    source = format!("({})", source);
                }
                words.push("expr".to_string());
                expressions.push(source);
            }
        }
        let single = items.len() == 1 && expressions.len() == 1;
        if items.len() < 2 && !single {
            return Err(SqlError::new("42P17", "extended statistics require at least 2 columns".to_string()));
        }
        let mut mask = 0u8;
        for kind in kinds {
            let found = all_kinds().into_iter().find(|k| k.1 == kind.as_str()).ok_or_else(||
                SqlError::new("42601", format!("unrecognized statistics kind \"{}\"", kind)))?;
            mask |= found.0;
        }
        if single {
            if mask != 0 {
                return Err(SqlError::new("0A000",
                    "when building statistics on a single expression, statistics kinds may not be specified".to_string()));
            }
        } else if mask == 0 {
            mask = NDISTINCT | DEPENDENCIES | MCV;
        }
        columns.sort_by_key(|c| c.0);
        if columns.windows(2).any(|w| matches!(w, [a, b] if a.0 == b.0)) {
            return Err(SqlError::new("42701", "duplicate column name in statistics definition".to_string()));
        }
        if expressions.iter().enumerate().any(|(i, e)| expressions.iter().skip(i.saturating_add(1)).any(|x| x == e)) {
            return Err(SqlError::new("42701", "duplicate expression in statistics definition".to_string()));
        }
        let name = match name {
            Some(n) => n.name.clone(),
            None => {
                let label = words.join("_");
                let mut n = index::generated(&table.name, &label, "stat");
                let mut serial = 0u32;
                while self.objects.extended.contains_key(&namespace::key(schema, &n)) {
                    serial = serial.checked_add(1).ok_or_else(invalid)?;
                    n = index::generated(&table.name, &label, &format!("stat{}", serial));
                }
                n
            }
        };
        let mut items: Vec<Item> = columns.into_iter().map(|c| Item::Column(c.1)).collect();
        items.extend(expressions.into_iter().map(Item::Expression));
        let oid = self.batch.get_mut().as_mut().ok_or_else(no_transaction)?.catalog_oid()?;
        let owner = self.uid();
        self.save_statistics(StatisticsObject { oid, schema, name, table: table.oid, owner, target: -1,
            kinds: mask, items, distinct: None })?;
        Ok(result)
    }

    fn alter_statistics(&mut self, name: &QualifiedName, change: &StatisticsChange, mut result: QueryResult)
        -> Result<QueryResult, SqlError> {
        let mut s = self.owned_statistics(name)?.clone();
        let old = namespace::key(s.schema, &s.name);
        match change {
            StatisticsChange::Target(n) => {
                let n = n.unwrap_or(-1);
                if n < -1 {
                    return Err(SqlError::new("22023", format!("statistics target {} is too low", n)));
                }
                if n > 10000 {
                    result = result.with_notice("WARNING",
                        SqlError::new("22023", "lowering statistics target to 10000".to_string()));
                }
                s.target = i32::try_from(n.min(10000)).map_err(|_| invalid())?;
                return self.save_statistics(s).map(|_| result);
            }
            StatisticsChange::Owner(role) => {
                let new = self.role_id(role)?;
                if new != s.owner {
                    if !self.sec().has(self.uid(), new, "set") {
                        return Err(roles::denied(format!("must be able to SET ROLE \"{}\"", role)));
                    }
                    if !self.superuser() && !self.allowed(new, s.schema, "schema", "create", "", false) {
                        return Err(roles::denied(format!("permission denied for schema {}", self.space_name(s.schema))));
                    }
                }
                s.owner = new;
                return self.save_statistics(s).map(|_| result);
            }
            StatisticsChange::Rename(to) => s.name = to.clone(),
            StatisticsChange::Schema(to) => {
                let id = self.required_schema(to)?;
                namespace::allow(id)?;
                self.require(id, "schema", to, "create")?;
                if id == s.schema { return Ok(result); }
                s.schema = id;
            }
        }
        if self.objects.extended.contains_key(&namespace::key(s.schema, &s.name)) {
            return Err(SqlError::new("42710", format!("statistics object \"{}\" already exists in schema \"{}\"",
                s.name, self.space_name(s.schema))));
        }
        self.objects.extended.remove(&old);
        self.save_statistics(s).map(|_| result)
    }

    /// A dropped column takes the statistics that read it along.
    pub(super) fn statistics_column_dropped(&mut self, table: u32, column: &str) -> Result<(), SqlError> {
        for key in self.statistics_on(table) {
            if self.objects.extended.get(&key).map_or(false, |s| s.uses(column)) { self.delete_statistics(&key)?; }
        }
        Ok(())
    }

    /// Follow a column's new name, or with `to` absent forget what was counted
    /// of a column whose type changes.
    pub(super) fn statistics_column_changed(&mut self, table: u32, column: &str, to: Option<&str>)
        -> Result<(), SqlError> {
        for key in self.statistics_on(table) {
            let Some(mut s) = self.objects.extended.get(&key).filter(|s| s.uses(column)).cloned() else { continue; };
            match to {
                None => s.distinct = None,
                Some(new) => for item in &mut s.items {
                    match item {
                        Item::Column(name) => if name == column { *name = new.to_string(); },
                        Item::Expression(source) => {
                            let mut e = policies::stored_expression(source)?;
                            alter::rename_columns(vec![&mut e], column, new, false);
                            let text = system::deparse::expression(self, &e).ok_or_else(invalid)?;
                            *source = if !matches!(e.kind, ExprKind::Function { .. }) && !text.starts_with('(') {
                                format!("({})", text)
                            } else { text };
                        }
                    }
                },
            }
            self.save_statistics(s)?;
        }
        Ok(())
    }
}
