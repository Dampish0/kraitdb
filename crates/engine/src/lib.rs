//! Krait's M1 engine: an in-memory catalog and tables, and execution of parsed statements.
//!
//! One `Engine` holds all data. M1 shares it between sessions behind a mutex and runs one
//! Query message at a time; later milestones replace this with MVCC storage.
//!
//! Every change a statement makes is recorded in an undo log, so a failed statement leaves no
//! trace. The statements of one Query message form a batch, PostgreSQL's implicit transaction:
//! when one fails, the server ends the batch without committing and the earlier ones are undone.

mod bind;
mod catalog;
mod eval;

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use sql::{
    CreateTable, Delete, DropTable, ExprKind, Insert, InsertSource, QualifiedName, Select, SelectItem, Statement,
    Update,
};
use types::{codes, format_text, SqlError, Type, Value};

use bind::{column_name, leftmost, resolve_type, Binder, Bound, Coercion, Kind, Scope};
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
}

/// A column of a `SELECT`'s result.
struct Target {
    bound: Bound,
    name: String,
    /// The table's OID and the column's number, for a column taken straight from a table.
    origin: Option<(u32, i16)>,
}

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
fn bind_limit(e: &sql::Expr, clause: &'static str) -> Result<Bound, SqlError> {
    let mut binder = Binder::new(None, clause);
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
fn eval_limit(b: &Option<Bound>, clause: &str) -> Result<Option<usize>, SqlError> {
    let b = match b {
        Some(b) => b,
        None => return Ok(None),
    };
    match eval(b, &[], &[])? {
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
        Engine { tables: BTreeMap::new(), next_oid: FIRST_USER_OID, batch: None }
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
            Statement::CreateTable(s) => self.create_table(s, undo),
            Statement::DropTable(s) => self.drop_table(s, undo),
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

    fn select(&self, s: &Select) -> Result<QueryResult, SqlError> {
        let table = match &s.from {
            Some(r) => Some((self.lookup(&r.name)?, r.alias.as_deref())),
            None => None,
        };
        let scope = table.map(|(t, alias)| Scope {
            name: alias.unwrap_or(t.name.as_str()),
            table_name: t.name.as_str(),
            aliased: alias.is_some(),
            columns: t.columns.as_slice(),
        });
        let table_oid = table.map_or(0, |(t, _)| t.oid);

        let mut binder = Binder::new(scope, "SELECT");
        binder.aggregates_allowed = true;
        let mut targets: Vec<Target> = Vec::new();
        for item in &s.items {
            match item {
                SelectItem::Wildcard { position } | SelectItem::TableWildcard { position, .. } => {
                    let scope = match scope {
                        Some(scope) => scope,
                        None => {
                            return Err(match item {
                                SelectItem::TableWildcard { table, .. } => SqlError::at(
                                    codes::UNDEFINED_TABLE,
                                    format!("missing FROM-clause entry for table \"{}\"", table),
                                    *position,
                                ),
                                _ => SqlError::at(
                                    codes::SYNTAX_ERROR,
                                    String::from("SELECT * with no tables specified is not valid"),
                                    *position,
                                ),
                            })
                        }
                    };
                    if let SelectItem::TableWildcard { table, .. } = item {
                        if table != scope.name {
                            let message = if scope.aliased && table == scope.table_name {
                                format!("invalid reference to FROM-clause entry for table \"{}\"", table)
                            } else {
                                format!("missing FROM-clause entry for table \"{}\"", table)
                            };
                            return Err(SqlError::at(codes::UNDEFINED_TABLE, message, *position));
                        }
                    }
                    for (i, column) in scope.columns.iter().enumerate() {
                        let bound = binder.column_at(i, *position)?;
                        targets.push(Target {
                            bound,
                            name: column.name.clone(),
                            origin: Some((table_oid, column_number(i))),
                        });
                    }
                }
                SelectItem::Expr { expr, alias } => {
                    let bound = binder.bind(expr)?;
                    let bound = if bound.ty == Type::Unknown { binder.coerce_implicit(bound, Type::Text)? } else { bound };
                    let origin = match bound.kind {
                        Kind::Column(i) => Some((table_oid, column_number(i))),
                        _ => None,
                    };
                    let name = match alias {
                        Some(a) => a.clone(),
                        None => column_name(expr),
                    };
                    targets.push(Target { bound, name, origin });
                }
            }
        }

        let filter = match &s.filter {
            Some(e) => {
                let mut where_binder = Binder::new(scope, "WHERE");
                let b = where_binder.bind(e)?;
                Some(where_binder.require_bool(b, "WHERE")?)
            }
            None => None,
        };

        binder.clause = "ORDER BY";
        let mut sort_keys: Vec<SortKey> = Vec::new();
        for item in &s.order_by {
            let e = &item.expr;
            let by_position = match &e.kind {
                ExprKind::Number(text) => text.parse::<i32>().ok(),
                _ => None,
            };
            let bound = if let Some(n) = by_position {
                let target = usize::try_from(n).ok().and_then(|n| n.checked_sub(1)).and_then(|i| targets.get(i));
                match target {
                    Some(t) => t.bound.clone(),
                    None => {
                        return Err(SqlError::at(
                            codes::INVALID_COLUMN_REFERENCE,
                            format!("ORDER BY position {} is not in select list", n),
                            e.position,
                        ))
                    }
                }
            } else {
                let mut by_name: Option<&Target> = None;
                if let ExprKind::Column { table: None, name } = &e.kind {
                    for t in targets.iter().filter(|t| &t.name == name) {
                        match by_name {
                            None => by_name = Some(t),
                            Some(first) => {
                                let same = match (&first.bound.kind, &t.bound.kind) {
                                    (Kind::Column(a), Kind::Column(b)) => a == b,
                                    _ => false,
                                };
                                if !same {
                                    return Err(SqlError::at(
                                        codes::AMBIGUOUS_COLUMN,
                                        format!("ORDER BY \"{}\" is ambiguous", name),
                                        e.position,
                                    ));
                                }
                            }
                        }
                    }
                }
                match by_name {
                    Some(t) => t.bound.clone(),
                    None => {
                        let b = binder.bind(e)?;
                        if b.ty == Type::Unknown {
                            binder.coerce_implicit(b, Type::Text)?
                        } else {
                            b
                        }
                    }
                }
            };
            sort_keys.push(SortKey {
                bound,
                descending: item.descending,
                nulls_first: item.nulls_first.unwrap_or(item.descending),
            });
        }

        let offset = match &s.offset {
            Some(e) => Some(bind_limit(e, "OFFSET")?),
            None => None,
        };
        let limit = match &s.limit {
            Some(e) => Some(bind_limit(e, "LIMIT")?),
            None => None,
        };

        let aggregates = std::mem::take(&mut binder.aggregates);
        if !aggregates.is_empty() {
            if let Some((name, position)) = binder.bare_column.take() {
                return Err(SqlError::at(
                    codes::GROUPING_ERROR,
                    format!("column \"{}\" must appear in the GROUP BY clause or be used in an aggregate function", name),
                    position,
                ));
            }
        }

        // Execution.
        let offset = eval_limit(&offset, "OFFSET")?.unwrap_or(0);
        let limit = eval_limit(&limit, "LIMIT")?;
        let empty_row: Vec<Value> = Vec::new();
        let one_empty_row = [empty_row];
        let source: &[Row] = match table {
            Some((t, _)) => t.rows.as_slice(),
            None => &one_empty_row,
        };
        // Without ORDER BY, the scan can stop once the rows that will be returned are found.
        let enough = match limit {
            Some(l) if sort_keys.is_empty() && aggregates.is_empty() => Some(offset.saturating_add(l)),
            _ => None,
        };
        let mut states: Vec<AggState> = aggregates.iter().map(AggState::new).collect();
        let mut output: Vec<(Vec<Value>, Vec<Value>)> = Vec::new();
        for row in source {
            if enough.map_or(false, |n| output.len() >= n) {
                break;
            }
            if let Some(f) = &filter {
                if !is_true(&eval(f, row, &[])?) {
                    continue;
                }
            }
            if !aggregates.is_empty() {
                for (spec, state) in aggregates.iter().zip(states.iter_mut()) {
                    let value = match &spec.arg {
                        Some(arg) => eval(arg, row, &[])?,
                        None => Value::Null,
                    };
                    state.add(spec.func, value)?;
                }
                continue;
            }
            let mut values = Vec::new();
            for t in &targets {
                values.push(eval(&t.bound, row, &[])?);
            }
            let mut keys = Vec::new();
            for k in &sort_keys {
                keys.push(eval(&k.bound, row, &[])?);
            }
            output.push((values, keys));
        }
        if !aggregates.is_empty() {
            let finished: Vec<Value> = states.into_iter().map(AggState::finish).collect();
            let mut values = Vec::new();
            for t in &targets {
                values.push(eval(&t.bound, &[], &finished)?);
            }
            let mut keys = Vec::new();
            for k in &sort_keys {
                keys.push(eval(&k.bound, &[], &finished)?);
            }
            output.push((values, keys));
        }
        if !sort_keys.is_empty() {
            output.sort_by(|a, b| compare_keys(&a.1, &b.1, &sort_keys));
        }
        let rows: Vec<Vec<Option<String>>> = output
            .iter()
            .skip(offset)
            .take(limit.unwrap_or(usize::MAX))
            .map(|(values, _)| format_row(values))
            .collect();

        let columns = targets
            .iter()
            .map(|t| Column {
                name: t.name.clone(),
                type_oid: t.bound.ty.oid(),
                type_size: t.bound.ty.size(),
                type_modifier: t.bound.typmod,
                table_oid: t.origin.map_or(0, |o| o.0),
                column_number: t.origin.map_or(0, |o| o.1),
            })
            .collect();
        let tag = format!("SELECT {}", rows.len());
        Ok(QueryResult { columns: Some(columns), rows, tag, notices: Vec::new() })
    }

    fn insert(&mut self, s: &Insert, undo: &mut Vec<Undo>) -> Result<QueryResult, SqlError> {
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
                    let mut binder = Binder::new(None, "VALUES");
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

        let name = table.name.clone();
        let table = match self.tables.get_mut(&name) {
            Some(t) => t,
            None => return Err(SqlError::new(codes::INTERNAL_ERROR, String::from("table disappeared"))),
        };
        undo.push(Undo::Appended { table: name, len: table.rows.len() });
        let mut count: u64 = 0;
        for bound in &bound_rows {
            let mut row = Vec::new();
            for b in bound {
                row.push(eval(b, &[], &[])?);
            }
            let row = check_row(table, row)?;
            if let Some(key) = table.key_of(&row) {
                if table.keys.contains(&key) {
                    return Err(duplicate_key(table, &row));
                }
                table.keys.insert(key);
            }
            table.rows.push(row);
            count += 1;
        }
        Ok(QueryResult::command(format!("INSERT 0 {}", count)))
    }

    fn update(&mut self, s: &Update, undo: &mut Vec<Undo>) -> Result<QueryResult, SqlError> {
        let table = self.lookup(&s.table.name)?;
        let alias = s.table.alias.as_deref();
        let scope = Scope {
            name: alias.unwrap_or(table.name.as_str()),
            table_name: table.name.as_str(),
            aliased: alias.is_some(),
            columns: table.columns.as_slice(),
        };
        let filter = match &s.filter {
            Some(e) => {
                let mut binder = Binder::new(Some(scope), "WHERE");
                let b = binder.bind(e)?;
                Some(binder.require_bool(b, "WHERE")?)
            }
            None => None,
        };
        let mut binder = Binder::new(Some(scope), "UPDATE");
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

        let name = table.name.clone();
        let table = match self.tables.get_mut(&name) {
            Some(t) => t,
            None => return Err(SqlError::new(codes::INTERNAL_ERROR, String::from("table disappeared"))),
        };
        let mut new_rows: Vec<Row> = Vec::new();
        let mut keys = table.keys.clone();
        let mut count: u64 = 0;
        for old in &table.rows {
            if let Some(f) = &filter {
                if !is_true(&eval(f, old, &[])?) {
                    new_rows.push(old.clone());
                    continue;
                }
            }
            let mut row = old.clone();
            for (index, b) in &assignments {
                let value = eval(b, old, &[])?;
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
        let old_rows = std::mem::replace(&mut table.rows, new_rows);
        let old_keys = std::mem::replace(&mut table.keys, keys);
        undo.push(Undo::Replaced { table: name, rows: old_rows, keys: old_keys });
        Ok(QueryResult::command(format!("UPDATE {}", count)))
    }

    fn delete(&mut self, s: &Delete, undo: &mut Vec<Undo>) -> Result<QueryResult, SqlError> {
        let table = self.lookup(&s.table.name)?;
        let alias = s.table.alias.as_deref();
        let scope = Scope {
            name: alias.unwrap_or(table.name.as_str()),
            table_name: table.name.as_str(),
            aliased: alias.is_some(),
            columns: table.columns.as_slice(),
        };
        let filter = match &s.filter {
            Some(e) => {
                let mut binder = Binder::new(Some(scope), "WHERE");
                let b = binder.bind(e)?;
                Some(binder.require_bool(b, "WHERE")?)
            }
            None => None,
        };
        let mut kept: Vec<Row> = Vec::new();
        let mut count: u64 = 0;
        for row in &table.rows {
            let matches = match &filter {
                Some(f) => is_true(&eval(f, row, &[])?),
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
        let old_rows = std::mem::replace(&mut table.rows, kept);
        let old_keys = table.keys.clone();
        table.rebuild_keys();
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
            if let Some(e) = &column.default {
                let mut binder = default_binder();
                let b = binder.bind(e)?;
                let (from, pos) = (b.ty, b.pos);
                if binder.try_coerce(b, column.ty, column.max_length, Coercion::Assignment, pos)?.is_none() {
                    return Err(SqlError::at(
                        codes::DATATYPE_MISMATCH,
                        format!(
                            "column \"{}\" is of type {} but default expression is of type {}",
                            column.name,
                            column.ty.name(),
                            from.name()
                        ),
                        pos,
                    ));
                }
            }
        }

        let oid = self.next_oid;
        self.next_oid = self.next_oid.checked_add(1).unwrap_or(FIRST_USER_OID);
        let table = Table { name: name.clone(), oid, columns, primary_key, rows: Vec::new(), keys: BTreeSet::new() };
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
}
