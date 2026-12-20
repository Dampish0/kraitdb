//! Krait's M1 engine: an in-memory catalog and tables, and execution of parsed statements.
//!
//! One `Engine` holds all data. M1 shares it between sessions behind a mutex and runs one
//! Query message at a time; later milestones replace this with MVCC storage.
//!
//! Every change a statement makes is recorded in an undo log, so a failed statement leaves no
//! trace. The statements of one Query message form a batch, PostgreSQL's implicit transaction:
//! when one fails, the server ends the batch without committing and the earlier ones are undone.

mod bind;
mod params;
mod copy;
pub use params::{parameter_type, parameter_oid, Description, Schema};
pub use copy::CopyTarget;
mod catalog;
mod eval;
mod query;
mod alter;
mod functions;
mod md5;
mod join;
use query::Execution;

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use sql::{
    CreateTable, Delete, DropTable, ExprKind, Insert, InsertSource, QualifiedName, Select, SelectItem, Statement,
    Update,
};
use types::{codes, format_text, SqlError, Type, Value};

use bind::{column_name, leftmost, resolve_type, Binder, Bound, Coercion, Kind};
use join::Scope;
use catalog::{display, ColumnDef, Row, Table};
use eval::{eval, AggState};

/// The `server_version` reported to clients: the PostgreSQL version Krait speaks, then Krait's own.
pub const SERVER_VERSION: &str = "17.0 (Krait 0.0.0)";

/// PostgreSQL's limit on the columns of a table.
const MAX_COLUMNS: usize = 1600;

/// The first OID PostgreSQL gives to user objects.
const FIRST_USER_OID: u32 = 16384;

/// A result column, as a `RowDescription` describes it.
#[derive(Debug, Clone, PartialEq)]
pub struct Column {
    pub name: String,
    pub type_oid: u32,
    pub type_size: i16,
    pub type_modifier: i32,
    /// The table's OID and the column's number if the column comes straight from a table, else 0.
    pub table_oid: u32,
    pub column_number: i16,
}

/// A warning or notice to send before the statement's result.
#[derive(Debug, Clone, PartialEq)]
pub struct Notice {
    /// "WARNING" or "NOTICE".
    pub severity: &'static str,
    pub error: SqlError,
}

/// What one statement produced.
#[derive(Debug, Clone, PartialEq)]
pub struct QueryResult {
    /// `Some` for statements that return rows (a `RowDescription` is sent even with no rows).
    pub columns: Option<Vec<Column>>,
    /// Each value in text format; `None` is SQL `NULL`.
    pub rows: Vec<Vec<Option<String>>>,
    /// The `CommandComplete` tag, such as `SELECT 3` or `INSERT 0 1`.
    pub tag: String,
    pub notices: Vec<Notice>,
}

impl QueryResult {
    fn command(tag: String) -> QueryResult {
        QueryResult { columns: None, rows: Vec::new(), tag, notices: Vec::new() }
    }

    fn with_notice(mut self, severity: &'static str, error: SqlError) -> QueryResult {
        self.notices.push(Notice { severity, error });
        self
    }
}

/// How to take back one change.
enum Undo {
    Created(String),
    Dropped(Table),
    /// Rows were appended to the table, which had `len` rows before.
    Appended { table: String, len: usize },
    /// The table's rows and keys were replaced; these are the old ones.
    Replaced { table: String, rows: Vec<Row>, keys: BTreeSet<Vec<u8>> },
}

pub struct Engine {
    tables: BTreeMap<String, Table>,
    next_oid: u32,
    /// The undo log of the batch in progress, if any.
    batch: Option<Vec<Undo>>,
    params: Option<params::Parameters>,
    cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
}

/// A column of a `SELECT`'s result.
#[derive(Debug, Clone, PartialEq)]
struct Target {
    bound: Bound,
    name: String,
    /// The table's OID and the column's number, for a column taken straight from a table.
    origin: Option<(u32, i16)>,
}

#[derive(Debug, Clone, PartialEq)]
struct SortKey {
    bound: Bound,
    descending: bool,
    nulls_first: bool,
}

fn column_number(index: usize) -> i16 {
    index.checked_add(1).and_then(|n| i16::try_from(n).ok()).unwrap_or(0)
}

fn is_true(value: &Value) -> bool {
    matches!(value, Value::Bool(true))
}

/// Checks that a schema-qualified name is in `public`, the only schema M1 has.
fn check_relation_schema(name: &QualifiedName) -> Result<(), SqlError> {
    match &name.schema {
        Some(schema) if schema != "public" => Err(SqlError::at(
            codes::UNDEFINED_TABLE,
            format!("relation \"{}.{}\" does not exist", schema, name.name),
            name.position,
        )),
        _ => Ok(()),
    }
}

/// Orders two rows' sort keys.
fn compare_keys(a: &[Value], b: &[Value], keys: &[SortKey]) -> Ordering {
    for (i, key) in keys.iter().enumerate() {
        let (x, y) = match (a.get(i), b.get(i)) {
            (Some(x), Some(y)) => (x, y),
            _ => return Ordering::Equal,
        };
        let ordering = match (x.is_null(), y.is_null()) {
            (true, true) => Ordering::Equal,
            (true, false) => {
                if key.nulls_first {
                    Ordering::Less
                } else {
                    Ordering::Greater
                }
            }
            (false, true) => {
                if key.nulls_first {
                    Ordering::Greater
                } else {
                    Ordering::Less
                }
            }
            (false, false) => {
                let o = types::compare(x, y).ok().flatten().unwrap_or(Ordering::Equal);
                if key.descending {
                    o.reverse()
                } else {
                    o
                }
            }
        };
        if ordering != Ordering::Equal {
            return ordering;
        }
    }
    Ordering::Equal
}

/// Binds `LIMIT` or `OFFSET`, which must be a `bigint` that uses no columns.
fn bind_limit(engine: &Engine, scope: &Scope, e: &sql::Expr, clause: &'static str) -> Result<Bound, SqlError> {
    let mut binder = Binder::query(engine, Some(scope), clause);
    binder.column_ban = Some((
        codes::INVALID_COLUMN_REFERENCE,
        if clause == "LIMIT" {
            "argument of LIMIT must not contain variables"
        } else {
            "argument of OFFSET must not contain variables"
        },
    ));
    let b = binder.bind(e)?;
    let (from, pos) = (b.ty, b.pos);
    match binder.try_coerce(b, Type::Int8, None, Coercion::Assignment, pos)? {
        Some(b) => Ok(b),
        None => Err(SqlError::at(
            codes::DATATYPE_MISMATCH,
            format!("argument of {} must be type bigint, not type {}", clause, from.name()),
            pos,
        )),
    }
}

/// Evaluates a bound `LIMIT` or `OFFSET`; `None` means no limit.
fn eval_limit(engine: &Execution, b: &Option<Bound>, clause: &str) -> Result<Option<usize>, SqlError> {
    let b = match b {
        Some(b) => b,
        None => return Ok(None),
    };
    match eval(engine, b, &[], &[])? {
        Value::Int8(n) if n < 0 => Err(SqlError::new(
            if clause == "LIMIT" { codes::INVALID_ROW_COUNT_IN_LIMIT_CLAUSE } else { codes::INVALID_ROW_COUNT_IN_RESULT_OFFSET_CLAUSE },
            format!("{} must not be negative", clause),
        )),
        Value::Int8(n) => Ok(Some(usize::try_from(n).unwrap_or(usize::MAX))),
        _ => Ok(None),
    }
}

/// Binds a column's default for `INSERT` or `UPDATE`, or a typed `NULL` if it has none.
fn bind_default(column: &ColumnDef) -> Result<Bound, SqlError> {
    match &column.default {
        Some(e) => {
            let mut binder = default_binder();
            let b = binder.bind(e)?;
            binder.assign(b, column)
        }
        None => Ok(Bound { kind: Kind::Const(Value::Null), ty: column.ty, typmod: column.typmod(), pos: 0 }),
    }
}

fn default_binder() -> Binder<'static> {
    let mut binder = Binder::new(None, "DEFAULT expressions");
    binder.column_ban = Some((codes::FEATURE_NOT_SUPPORTED, "cannot use column reference in DEFAULT expression"));
    binder
}

/// Applies a column's length limit and the table's `NOT NULL` constraints to a new row.
fn check_row(table: &Table, mut row: Row) -> Result<Row, SqlError> {
    for (i, column) in table.columns.iter().enumerate() {
        if let (Some(n), Some(v)) = (column.max_length, row.get_mut(i)) {
            if let Value::Bpchar(s) = v { *v = types::bpchar(s, n, false)?; }
        }
        if let (Some(n), Some(Value::Text(s))) = (column.max_length, row.get_mut(i)) {
            if s.chars().count() > n {
                if s.chars().skip(n).all(|c| c == ' ') {
                    let cut: String = s.chars().take(n).collect();
                    *s = cut;
                } else {
                    return Err(SqlError::new(
                        codes::STRING_DATA_RIGHT_TRUNCATION,
                        format!("value too long for type character varying({})", n),
                    ));
                }
            }
        }
    }
    for (i, column) in table.columns.iter().enumerate() {
        if column.not_null && row.get(i).map_or(true, |v| v.is_null()) {
            let values: Vec<String> = row.iter().map(display).collect();
            return Err(SqlError::new(
                codes::NOT_NULL_VIOLATION,
                format!(
                    "null value in column \"{}\" of relation \"{}\" violates not-null constraint",
                    column.name, table.name
                ),
            )
            .with_detail(format!("Failing row contains ({}).", values.join(", "))));
        }
    }
    Ok(row)
}

fn duplicate_key(table: &Table, row: &[Value]) -> SqlError {
    SqlError::new(
        codes::UNIQUE_VIOLATION,
        format!("duplicate key value violates unique constraint \"{}\"", table.primary_key_name()),
    )
    .with_detail(table.duplicate_detail(row))
}

fn format_row(values: &[Value]) -> Vec<Option<String>> {
    values.iter().map(format_text).collect()
}

impl Engine {
    pub fn new() -> Engine {
        Engine { tables: BTreeMap::new(), next_oid: FIRST_USER_OID, batch: None, params: None, cancel: None }
    }

    /// Starts a batch: the statements of one Query message, which commit or roll back together.
    pub fn begin_batch(&mut self) {
        self.batch = Some(Vec::new());
    }

    /// Ends the batch, keeping its changes if `commit`, else undoing them.
    pub fn end_batch(&mut self, commit: bool) {
        if let Some(log) = self.batch.take() {
            if !commit {
                self.rollback(log);
            }
        }
    }

    /// Runs one statement. An error leaves the data as it was before the statement.
    pub fn execute(&mut self, statement: &Statement) -> Result<QueryResult, SqlError> {
        let mut undo = Vec::new();
        match self.run(statement, &mut undo) {
            Ok(result) => {
                if let Some(log) = &mut self.batch {
                    log.append(&mut undo);
                }
                Ok(result)
            }
            Err(e) => {
                self.rollback(undo);
                Err(e)
            }
        }
    }

    fn rollback(&mut self, log: Vec<Undo>) {
        for undo in log.into_iter().rev() {
            match undo {
                Undo::Created(name) => {
                    self.tables.remove(&name);
                }
                Undo::Dropped(table) => {
                    self.tables.insert(table.name.clone(), table);
                }
                Undo::Appended { table, len } => {
                    if let Some(t) = self.tables.get_mut(&table) {
                        t.rows.truncate(len);
                        t.rebuild_keys();
                    }
                }
                Undo::Replaced { table, rows, keys } => {
                    if let Some(t) = self.tables.get_mut(&table) {
                        t.rows = rows;
                        t.keys = keys;
                    }
                }
            }
        }
    }

    fn run(&mut self, statement: &Statement, undo: &mut Vec<Undo>) -> Result<QueryResult, SqlError> {
        match statement {
            Statement::Select(s) => self.select(s),
            Statement::Insert(s) => self.insert(s, undo),
            Statement::Update(s) => self.update(s, undo),
            Statement::Delete(s) => self.delete(s, undo),
            Statement::Alter(name, action) => self.alter(name, action, undo),
            Statement::Truncate(names) => self.truncate(names, undo),
            Statement::Maintenance { vacuum, table } => {
                if let Some(name) = table { self.ddl_table(name)?; }
                Ok(QueryResult::command(String::from(if *vacuum { "VACUUM" } else { "ANALYZE" })))
            }
            Statement::CreateTable(s) => self.create_table(s, undo),
            Statement::DropTable(s) => self.drop_table(s, undo),
            Statement::Prepare(..) | Statement::Execute(..) | Statement::Deallocate(_) | Statement::Copy(_) =>
                Err(SqlError::new("0A000", String::from("statement needs a session"))),
            Statement::Begin => Err(SqlError::new(
                codes::FEATURE_NOT_SUPPORTED,
                String::from("transaction blocks are not supported yet: each statement commits on its own"),
            )),
            Statement::Commit | Statement::Rollback => {
                let commit = matches!(statement, Statement::Commit);
                // Inside a batch, COMMIT ends PostgreSQL's implicit transaction and ROLLBACK
                // aborts it, so the statements before them are kept or undone.
                if let Some(log) = self.batch.take() {
                    if !commit {
                        self.rollback(log);
                    }
                    self.batch = Some(Vec::new());
                }
                let tag = String::from(if commit { "COMMIT" } else { "ROLLBACK" });
                Ok(QueryResult::command(tag).with_notice(
                    "WARNING",
                    SqlError::new(codes::NO_ACTIVE_SQL_TRANSACTION, String::from("there is no transaction in progress")),
                ))
            }
        }
    }

    fn lookup(&self, name: &QualifiedName) -> Result<&Table, SqlError> {
        check_relation_schema(name)?;
        match self.tables.get(&name.name) {
            Some(t) => Ok(t),
            None => Err(SqlError::at(
                codes::UNDEFINED_TABLE,
                format!("relation \"{}\" does not exist", name.name),
                name.position,
            )),
        }
    }

    fn bind_insert(&self, s: &Insert) -> Result<Vec<Vec<Bound>>, SqlError> {
        let table = self.lookup(&s.table)?;
        // The columns given values, in the order the values come.
        let mut targets: Vec<usize> = Vec::new();
        match &s.columns {
            Some(columns) => {
                for ident in columns {
                    let index = match table.column_index(&ident.name) {
                        Some(i) => i,
                        None => {
                            return Err(SqlError::at(
                                codes::UNDEFINED_COLUMN,
                                format!("column \"{}\" of relation \"{}\" does not exist", ident.name, table.name),
                                ident.position,
                            ))
                        }
                    };
                    if targets.contains(&index) {
                        return Err(SqlError::at(
                            codes::DUPLICATE_COLUMN,
                            format!("column \"{}\" specified more than once", ident.name),
                            ident.position,
                        ));
                    }
                    targets.push(index);
                }
            }
            None => targets.extend(0..table.columns.len()),
        }

        // Bind every row before inserting any, as PostgreSQL analyzes the whole statement first.
        let mut bound_rows: Vec<Vec<Bound>> = Vec::new();
        match &s.source {
            InsertSource::DefaultValues => {
                let mut row = Vec::new();
                for column in &table.columns {
                    row.push(bind_default(column)?);
                }
                bound_rows.push(row);
            }
            InsertSource::Values(rows) => {
                let first_len = rows.first().map_or(0, |r| r.len());
                for values in rows {
                    if values.len() != first_len {
                        let position = values.first().map_or(0, leftmost);
                        return Err(SqlError::at(
                            codes::SYNTAX_ERROR,
                            String::from("VALUES lists must all be the same length"),
                            position,
                        ));
                    }
                    let mut binder = Binder::query(self, None, "VALUES");
                    let mut exprs: Vec<Option<Bound>> = Vec::new();
                    for e in values {
                        if matches!(e.kind, ExprKind::Default) {
                            exprs.push(None);
                        } else {
                            exprs.push(Some(binder.bind(e)?));
                        }
                    }
                    if let Some(extra) = values.get(targets.len()) {
                        return Err(SqlError::at(
                            codes::SYNTAX_ERROR,
                            String::from("INSERT has more expressions than target columns"),
                            leftmost(extra),
                        ));
                    }
                    if let Some(columns) = &s.columns {
                        if let Some(ident) = columns.get(values.len()) {
                            return Err(SqlError::at(
                                codes::SYNTAX_ERROR,
                                String::from("INSERT has more target columns than expressions"),
                                ident.position,
                            ));
                        }
                    }
                    let mut given: Vec<Option<Bound>> = vec![None; table.columns.len()];
                    for (expr, &index) in exprs.into_iter().zip(targets.iter()) {
                        let column = match table.columns.get(index) {
                            Some(c) => c,
                            None => continue,
                        };
                        let b = match expr {
                            Some(b) => binder.assign(b, column)?,
                            None => bind_default(column)?,
                        };
                        if let Some(slot) = given.get_mut(index) {
                            *slot = Some(b);
                        }
                    }
                    let mut row = Vec::new();
                    for (index, slot) in given.into_iter().enumerate() {
                        match slot {
                            Some(b) => row.push(b),
                            None => match table.columns.get(index) {
                                Some(column) => row.push(bind_default(column)?),
                                None => {}
                            },
                        }
                    }
                    bound_rows.push(row);
                }
            }
        }

        Ok(bound_rows)
    }

    fn insert(&mut self, s: &Insert, undo: &mut Vec<Undo>) -> Result<QueryResult, SqlError> {
        let bound_rows = self.bind_insert(s)?;
        let table = self.lookup(&s.table)?;
        let mut pending = Vec::new();
        for bound in &bound_rows {
            self.check_cancel()?;
            let mut row = Vec::new();
            for b in bound { row.push(eval(&Execution::new(self), b, &[], &[])?); }
            pending.push(row);
        }
        let name = table.name.clone();
        let table = match self.tables.get_mut(&name) {
            Some(t) => t,
            None => return Err(SqlError::new(codes::INTERNAL_ERROR, String::from("table disappeared"))),
        };
        undo.push(Undo::Appended { table: name, len: table.scan().len() });
        let mut count: u64 = 0;
        for row in pending {
            let row = check_row(table, row)?;
            table.insert(row)?;
            count += 1;
        }
        Ok(QueryResult::command(format!("INSERT 0 {}", count)))
    }

    fn bind_update(&self, s: &Update) -> Result<(Option<Bound>, Vec<(usize, Bound)>), SqlError> {
        let table = self.lookup(&s.table.name)?;
        let scope = Scope::table(table, &s.table)?;
        let filter = match &s.filter {
            Some(e) => {
                let mut binder = Binder::query(self, Some(&scope), "WHERE");
                let b = binder.bind(e)?;
                Some(binder.require_bool(b, "WHERE")?)
            }
            None => None,
        };
        let mut binder = Binder::query(self, Some(&scope), "UPDATE");
        let mut values: Vec<Option<Bound>> = Vec::new();
        for assignment in &s.assignments {
            if matches!(assignment.value.kind, ExprKind::Default) {
                values.push(None);
            } else {
                values.push(Some(binder.bind(&assignment.value)?));
            }
        }
        let mut assignments: Vec<(usize, Bound)> = Vec::new();
        for (assignment, value) in s.assignments.iter().zip(values) {
            let column = &assignment.column;
            let (index, def) = match table.column_index(&column.name).and_then(|i| table.columns.get(i).map(|c| (i, c))) {
                Some(found) => found,
                None => {
                    return Err(SqlError::at(
                        codes::UNDEFINED_COLUMN,
                        format!("column \"{}\" of relation \"{}\" does not exist", column.name, table.name),
                        column.position,
                    ))
                }
            };
            let b = match value {
                Some(b) => binder.assign(b, def)?,
                None => bind_default(def)?,
            };
            assignments.push((index, b));
        }
        for (i, (index, _)) in assignments.iter().enumerate() {
            if assignments.iter().take(i).any(|(other, _)| other == index) {
                let name = table.columns.get(*index).map_or("", |c| c.name.as_str());
                return Err(SqlError::new(
                    codes::SYNTAX_ERROR,
                    format!("multiple assignments to same column \"{}\"", name),
                ));
            }
        }

        Ok((filter, assignments))
    }

    fn update(&mut self, s: &Update, undo: &mut Vec<Undo>) -> Result<QueryResult, SqlError> {
        let (filter, assignments) = self.bind_update(s)?;
        let table = self.lookup(&s.table.name)?;
        let name = table.name.clone();
        let mut new_rows: Vec<Row> = Vec::new();
        let mut keys = table.keys.clone();
        let mut count: u64 = 0;
        for old in table.scan() {
            self.check_cancel()?;
            if let Some(f) = &filter {
                if !is_true(&eval(&Execution::new(self), f, old, &[])?) {
                    new_rows.push(old.clone());
                    continue;
                }
            }
            let mut row = old.clone();
            for (index, b) in &assignments {
                let value = eval(&Execution::new(self), b, old, &[])?;
                if let Some(slot) = row.get_mut(*index) {
                    *slot = value;
                }
            }
            let row = check_row(table, row)?;
            let old_key = table.key_of(old);
            let new_key = table.key_of(&row);
            if old_key != new_key {
                if let Some(k) = old_key {
                    keys.remove(&k);
                }
                if let Some(k) = new_key {
                    if !keys.insert(k) {
                        return Err(duplicate_key(table, &row));
                    }
                }
            }
            new_rows.push(row);
            count += 1;
        }
        let table = match self.tables.get_mut(&name) {
            Some(t) => t,
            None => return Err(SqlError::new(codes::INTERNAL_ERROR, String::from("table disappeared"))),
        };
        let old_rows = table.replace(new_rows);
        let old_keys = std::mem::replace(&mut table.keys, keys);
        undo.push(Undo::Replaced { table: name, rows: old_rows, keys: old_keys });
        Ok(QueryResult::command(format!("UPDATE {}", count)))
    }

    fn bind_delete(&self, s: &Delete) -> Result<Option<Bound>, SqlError> {
        let table = self.lookup(&s.table.name)?;
        let scope = Scope::table(table, &s.table)?;
        let filter = match &s.filter {
            Some(e) => {
                let mut binder = Binder::query(self, Some(&scope), "WHERE");
                let b = binder.bind(e)?;
                Some(binder.require_bool(b, "WHERE")?)
            }
            None => None,
        };
        Ok(filter)
    }

    fn delete(&mut self, s: &Delete, undo: &mut Vec<Undo>) -> Result<QueryResult, SqlError> {
        let filter = self.bind_delete(s)?;
        let table = self.lookup(&s.table.name)?;
        let mut kept: Vec<Row> = Vec::new();
        let mut count: u64 = 0;
        for row in table.scan() {
            self.check_cancel()?;
            let matches = match &filter {
                Some(f) => is_true(&eval(&Execution::new(self), f, row, &[])?),
                None => true,
            };
            if matches {
                count += 1;
            } else {
                kept.push(row.clone());
            }
        }
        let name = table.name.clone();
        let table = match self.tables.get_mut(&name) {
            Some(t) => t,
            None => return Err(SqlError::new(codes::INTERNAL_ERROR, String::from("table disappeared"))),
        };
        let old_keys = table.keys.clone();
        let old_rows = table.delete(kept);
        undo.push(Undo::Replaced { table: name, rows: old_rows, keys: old_keys });
        Ok(QueryResult::command(format!("DELETE {}", count)))
    }

    fn create_table(&mut self, s: &CreateTable, undo: &mut Vec<Undo>) -> Result<QueryResult, SqlError> {
        if let Some(schema) = &s.name.schema {
            if schema != "public" {
                return Err(SqlError::at(
                    codes::INVALID_SCHEMA_NAME,
                    format!("schema \"{}\" does not exist", schema),
                    s.name.position,
                ));
            }
        }
        let name = s.name.name.clone();
        let exists = self.tables.contains_key(&name);
        if exists && s.if_not_exists {
            return Ok(QueryResult::command(String::from("CREATE TABLE")).with_notice(
                "NOTICE",
                SqlError::new(codes::DUPLICATE_OBJECT_NOTICE, format!("relation \"{}\" already exists, skipping", name)),
            ));
        }

        if let Some(n) = s.fillfactor {
            if n < 10 || n > 100 {
                return Err(SqlError::new(codes::INVALID_PARAMETER_VALUE,
                    format!("value {} out of bounds for option \"fillfactor\"", n))
                    .with_detail(String::from("Valid values are between \"10\" and \"100\".")));
            }
        }

        // The primary key, from a column constraint or a table constraint.
        let mut primary_key: Vec<usize> = Vec::new();
        for (i, c) in s.columns.iter().enumerate() {
            if c.primary_key {
                primary_key.push(i);
            }
        }
        if let Some(key) = &s.primary_key {
            for ident in key {
                let index = match s.columns.iter().position(|c| c.name.name == ident.name) {
                    Some(i) => i,
                    None => {
                        return Err(SqlError::at(
                            codes::UNDEFINED_COLUMN,
                            format!("column \"{}\" named in key does not exist", ident.name),
                            ident.position,
                        ))
                    }
                };
                if primary_key.contains(&index) {
                    return Err(SqlError::at(
                        codes::DUPLICATE_COLUMN,
                        format!("column \"{}\" appears twice in primary key constraint", ident.name),
                        ident.position,
                    ));
                }
                primary_key.push(index);
            }
        }

        if s.columns.len() > MAX_COLUMNS {
            return Err(SqlError::new(
                codes::TOO_MANY_COLUMNS,
                format!("tables can have at most {} columns", MAX_COLUMNS),
            ));
        }
        for (i, c) in s.columns.iter().enumerate() {
            if s.columns.iter().take(i).any(|other| other.name.name == c.name.name) {
                return Err(SqlError::new(
                    codes::DUPLICATE_COLUMN,
                    format!("column \"{}\" specified more than once", c.name.name),
                ));
            }
        }
        let mut columns: Vec<ColumnDef> = Vec::new();
        for (i, c) in s.columns.iter().enumerate() {
            let (ty, max_length) = resolve_type(&c.type_name)?;
            columns.push(ColumnDef {
                name: c.name.name.clone(),
                ty,
                max_length,
                not_null: c.not_null || primary_key.contains(&i),
                default: c.default.clone(),
            });
        }
        if exists {
            return Err(SqlError::new(codes::DUPLICATE_TABLE, format!("relation \"{}\" already exists", name)));
        }
        for column in &columns {
            alter::validate_default(column)?;
        }

        let oid = self.next_oid;
        self.next_oid = self.next_oid.checked_add(1).unwrap_or(FIRST_USER_OID);
        let table = Table { key_name: None, name: name.clone(), oid, columns, primary_key, rows: Vec::new(), keys: BTreeSet::new() };
        self.tables.insert(name.clone(), table);
        undo.push(Undo::Created(name));
        Ok(QueryResult::command(String::from("CREATE TABLE")))
    }

    fn drop_table(&mut self, s: &DropTable, undo: &mut Vec<Undo>) -> Result<QueryResult, SqlError> {
        let mut result = QueryResult::command(String::from("DROP TABLE"));
        for name in &s.names {
            if let Some(schema) = &name.schema {
                if schema != "public" {
                    if s.if_exists {
                        result = result.with_notice(
                            "NOTICE",
                            SqlError::new(
                                codes::SUCCESSFUL_COMPLETION,
                                format!("schema \"{}\" does not exist, skipping", schema),
                            ),
                        );
                        continue;
                    }
                    return Err(SqlError::new(codes::INVALID_SCHEMA_NAME, format!("schema \"{}\" does not exist", schema)));
                }
            }
            match self.tables.remove(&name.name) {
                Some(table) => undo.push(Undo::Dropped(table)),
                None => {
                    if s.if_exists {
                        result = result.with_notice(
                            "NOTICE",
                            SqlError::new(
                                codes::SUCCESSFUL_COMPLETION,
                                format!("table \"{}\" does not exist, skipping", name.name),
                            ),
                        );
                    } else {
                        return Err(SqlError::new(
                            codes::UNDEFINED_TABLE,
                            format!("table \"{}\" does not exist", name.name),
                        ));
                    }
                }
            }
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(engine: &mut Engine, text: &str) -> Result<QueryResult, SqlError> {
        let statements = match sql::parse(text) {
            Ok(s) => s,
            Err(e) => return Err(e),
        };
        let mut last = Err(SqlError::new(codes::INTERNAL_ERROR, String::from("no statement")));
        for statement in &statements {
            last = engine.execute(statement);
            if last.is_err() {
                return last;
            }
        }
        last
    }

    fn rows(engine: &mut Engine, text: &str) -> Vec<Vec<Option<String>>> {
        match run(engine, text) {
            Ok(r) => r.rows,
            Err(_) => {
                assert!(false);
                Vec::new()
            }
        }
    }

    fn code(engine: &mut Engine, text: &str) -> &'static str {
        match run(engine, text) {
            Ok(_) => "",
            Err(e) => e.code,
        }
    }

    fn s(v: &str) -> Option<String> {
        Some(String::from(v))
    }

    #[test]
    fn create_insert_select() {
        let mut e = Engine::new();
        assert!(run(&mut e, "CREATE TABLE t (id int PRIMARY KEY, name varchar(5), score float8)").is_ok());
        assert!(run(&mut e, "INSERT INTO t VALUES (2, 'bob', 1.5), (1, 'al', NULL)").map(|r| r.tag) == Ok(String::from("INSERT 0 2")));
        assert!(rows(&mut e, "SELECT id, name FROM t ORDER BY id") == vec![vec![s("1"), s("al")], vec![s("2"), s("bob")]]);
        assert!(rows(&mut e, "SELECT count(*), sum(id), max(name) FROM t") == vec![vec![s("2"), s("3"), s("bob")]]);
        assert!(rows(&mut e, "SELECT name FROM t WHERE score IS NULL") == vec![vec![s("al")]]);
        assert!(rows(&mut e, "SELECT id FROM t ORDER BY score DESC LIMIT 1") == vec![vec![s("1")]]);
    }

    #[test]
    fn constraint_errors_leave_no_trace() {
        let mut e = Engine::new();
        assert!(run(&mut e, "CREATE TABLE t (id int PRIMARY KEY, v varchar(2))").is_ok());
        assert!(code(&mut e, "INSERT INTO t VALUES (1, 'a'), (1, 'b')") == codes::UNIQUE_VIOLATION);
        assert!(code(&mut e, "INSERT INTO t VALUES (NULL, 'a')") == codes::NOT_NULL_VIOLATION);
        assert!(code(&mut e, "INSERT INTO t VALUES (1, 'abc')") == codes::STRING_DATA_RIGHT_TRUNCATION);
        assert!(rows(&mut e, "SELECT count(*) FROM t") == vec![vec![s("0")]]);
        assert!(run(&mut e, "INSERT INTO t VALUES (1, 'ab  '), (2, 'x')").is_ok());
        assert!(code(&mut e, "UPDATE t SET id = id + 1") == codes::UNIQUE_VIOLATION);
        assert!(rows(&mut e, "SELECT id, v FROM t ORDER BY 1") == vec![vec![s("1"), s("ab")], vec![s("2"), s("x")]]);
    }

    #[test]
    fn batch_rolls_back() {
        let mut e = Engine::new();
        assert!(run(&mut e, "CREATE TABLE t (id int)").is_ok());
        e.begin_batch();
        assert!(run(&mut e, "INSERT INTO t VALUES (1); DROP TABLE t; CREATE TABLE t (x text)").is_ok());
        e.end_batch(false);
        assert!(rows(&mut e, "SELECT * FROM t") == Vec::<Vec<Option<String>>>::new());
        assert!(code(&mut e, "SELECT x FROM t") == codes::UNDEFINED_COLUMN);
    }

    #[test]
    fn binding_errors() {
        let mut e = Engine::new();
        assert!(run(&mut e, "CREATE TABLE t (a int, b text)").is_ok());
        assert!(code(&mut e, "SELECT nope FROM t") == codes::UNDEFINED_COLUMN);
        assert!(code(&mut e, "SELECT a, count(*) FROM t") == codes::GROUPING_ERROR);
        assert!(code(&mut e, "SELECT a + b FROM t") == codes::UNDEFINED_FUNCTION);
        assert!(code(&mut e, "SELECT 'x'::int") == codes::INVALID_TEXT_REPRESENTATION);
        assert!(code(&mut e, "SELECT * FROM t WHERE a") == codes::DATATYPE_MISMATCH);
        assert!(code(&mut e, "SELECT 1/0") == codes::DIVISION_BY_ZERO);
        assert!(rows(&mut e, "SELECT 1 + 2.5::float8, 'a' || 1, 7 / 2") == vec![vec![s("3.5"), s("a1"), s("3")]]);
    }

    #[test]
    fn groups_and_having() {
        let mut e = Engine::new();
        assert!(run(&mut e, "CREATE TABLE g(a int,b int); INSERT INTO g VALUES (1,1),(1,1),(2,NULL)").is_ok());
        assert!(rows(&mut e, "SELECT a+1 AS k,count(distinct b),avg(b) FROM g GROUP BY k HAVING count(*)>1")
            == vec![vec![s("2"),s("1"),s("1.00000000000000000000")]]);
        assert!(rows(&mut e, "SELECT bool_and(a=1),bool_or(a=1),string_agg(a::text,',') FROM g")
            == vec![vec![s("f"),s("t"),s("1,1,2")]]);
        assert!(code(&mut e, "SELECT b FROM g GROUP BY a") == "42803");
        assert!(code(&mut e, "SELECT a FROM g GROUP BY 1 HAVING b>0") == "42803");
    }

    #[test]
    fn joins_keep_qualified_slots() {
        let mut e = Engine::new();
        assert!(run(&mut e, "CREATE TABLE a(i int); CREATE TABLE b(i int); INSERT INTO a VALUES(1),(2); INSERT INTO b VALUES(2),(3)").is_ok());
        assert!(rows(&mut e, "SELECT *,a.i,b.i FROM a NATURAL FULL JOIN b ORDER BY 1")
            == vec![vec![s("1"),s("1"),None],vec![s("2"),s("2"),s("2")],vec![s("3"),None,s("3")]]);
        assert!(rows(&mut e, "SELECT count(*) FROM a x(j), b WHERE x.j=b.i") == vec![vec![s("1")]]);
        assert!(code(&mut e, "SELECT i FROM a CROSS JOIN b") == "42702");
        assert!(code(&mut e, "SELECT b.* FROM b t") == "42P01");
    }

    #[test]
    fn distinct_before_limit() {
        let mut e = Engine::new();
        assert!(run(&mut e, "CREATE TABLE d(i int,j int); INSERT INTO d VALUES(1,1),(1,2),(2,1)").is_ok());
        assert!(rows(&mut e, "SELECT DISTINCT i FROM d ORDER BY 1 LIMIT 1 OFFSET 1") == vec![vec![s("2")]]);
        assert!(rows(&mut e, "SELECT DISTINCT ON (i) j FROM d ORDER BY i,j DESC") == vec![vec![s("2")],vec![s("1")]]);
        assert!(code(&mut e, "SELECT DISTINCT ON (i) * FROM d ORDER BY j") == "42P10");
    }

    #[test]
    fn subqueries_and_nulls() {
        let mut e = Engine::new();
        assert!(run(&mut e, "CREATE TABLE z(i int); INSERT INTO z VALUES (1),(NULL)").is_ok());
        assert!(rows(&mut e, "SELECT 2 NOT IN (SELECT i FROM z), 1=ANY(SELECT i FROM z),2>ALL(SELECT i FROM z WHERE false)")
            == vec![vec![None,s("t"),s("t")]]);
        assert!(rows(&mut e, "SELECT (SELECT count(*) FROM z WHERE i=q.j) FROM (SELECT i FROM z) q(j) ORDER BY 1")
            == vec![vec![s("0")],vec![s("1")]]);
        assert!(code(&mut e, "SELECT (SELECT z.i),count(*) FROM z") == "42803");
        assert!(rows(&mut e, "SELECT (SELECT z.i+count(*) FROM z t) FROM z WHERE i=1") == vec![vec![s("3")]]);
        assert!(code(&mut e, "SELECT (SELECT i FROM z)") == "21000");
        assert!(rows(&mut e, "SELECT EXISTS(SELECT 1/0 FROM z)") == vec![vec![s("t")]]);
    }

    #[test]
    fn set_types_and_multiplicity() {
        let mut e = Engine::new();
        assert!(rows(&mut e, "SELECT '1' UNION ALL SELECT 1 EXCEPT ALL SELECT 1") == vec![vec![s("1")]]);
        assert!(rows(&mut e, "SELECT 1 UNION SELECT 2 INTERSECT SELECT 3") == vec![vec![s("1")]]);
        assert!(code(&mut e, "SELECT NULL UNION SELECT NULL UNION SELECT 1") == "42804");
        assert!(code(&mut e, "SELECT 1 AS x UNION SELECT 2 ORDER BY x+1") == "0A000");
    }

    #[test]
    fn cte_scope() {
        let mut e = Engine::new();
        assert!(rows(&mut e, "WITH q(n) AS (SELECT 1 UNION ALL SELECT 2) SELECT count(*) FROM q a,q b")
            == vec![vec![s("4")]]);
        assert!(rows(&mut e, "WITH q AS (SELECT 1/0) SELECT 42") == vec![vec![s("42")]]);
        assert!(code(&mut e, "WITH q AS (SELECT 1), q AS (SELECT 2) SELECT * FROM q") == "42712");
    }

    #[test]
    fn alter_and_truncate_undo() {
        let mut e = Engine::new();
        assert!(run(&mut e, "CREATE TABLE a(i int) WITH(fillfactor=75); INSERT INTO a VALUES(1),(1)").is_ok());
        assert!(code(&mut e, "ALTER TABLE a ADD PRIMARY KEY(i)") == "23505");
        e.begin_batch();
        assert!(run(&mut e, "ALTER TABLE a ADD c char(3) DEFAULT 'x'; ALTER TABLE a RENAME c TO d").is_ok());
        assert!(rows(&mut e, "SELECT d,length(d) FROM a LIMIT 1") == vec![vec![s("x  "),s("1")]]);
        assert!(run(&mut e, "ALTER TABLE a DROP COLUMN i; TRUNCATE a").is_ok());
        e.end_batch(false);
        assert!(rows(&mut e, "SELECT count(i) FROM a") == vec![vec![s("2")]]);
        assert!(run(&mut e, "VACUUM ANALYZE a; ANALYZE a").is_ok());
    }

    #[test]
    fn string_functions() {
        let mut e = Engine::new();
        assert!(rows(&mut e, "SELECT substring('abc' FROM 0 FOR 3),position('b' IN 'abc'),trim(BOTH 'x' FROM 'xax'),replace('abc','b','B')")
            == vec![vec![s("ab"),s("2"),s("a"),s("aBc")]]);
        assert!(rows(&mut e, "SELECT concat(NULL,1,true),concat_ws('-',1,2),left('abc',-1),right('abc',-1),repeat('a',2),reverse('ab')")
            == vec![vec![s("1t"),s("1-2"),s("ab"),s("bc"),s("aa"),s("ba")]]);
        assert!(rows(&mut e, "SELECT initcap('a BC'),lpad('a',3,'-'),rpad('a',2),split_part('x,y',',',-1),md5(NULL)")
            == vec![vec![s("A Bc"),s("--a"),s("a "),s("y"),None]]);
        assert!(code(&mut e, "SELECT substr('x',1,-1)") == "22011");
        assert!(code(&mut e, "SELECT split_part('a',',',0)") == "22023");
    }

    #[test]
    fn math_functions() {
        let mut e = Engine::new();
        assert!(rows(&mut e, "SELECT round(2.5),round(2.5::float8),trunc(-129.9,-1),ceil(-1.5),floor(-1.1),sign(-1.0)")
            == vec![vec![s("3"),s("2"),s("-120"),s("-1"),s("-2"),s("-1")]]);
        assert!(rows(&mut e, "SELECT sqrt(4),power(2,3),div(-7,2),mod(1.20,0.5)")
            == vec![vec![s("2"),s("8"),s("-3"),s("0.20")]]);
        assert!(code(&mut e, "SELECT sqrt(-1)") == "2201F");
        assert!(code(&mut e, "SELECT round(1::float8,2)") == "42883");
    }
}
