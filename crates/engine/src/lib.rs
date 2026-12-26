//! SQL execution over a single durable store transaction. A Query message
//! commits as a unit unless SQL ends it or BEGIN extends it across messages.

mod access_methods;
mod advance;
mod cascades;
mod dispatch;
mod event_changes;
mod event_objects;
mod event_triggers;
mod json_deparse;
mod json_eval;
mod json_sql;
mod xml_sql;
mod json_table;
mod dml;
mod sample;
mod statistics_objects;
mod statistics_show;
mod lifecycle;
mod like;
mod like_range;
#[doc(hidden)]
pub mod memory;
mod builtin_domains;
mod large_objects;
mod lo_catalog;
mod lo_functions;
mod random;
mod parameters;
mod tables;
mod visibility;
mod object_visibility;
mod conflict;
mod changes;
mod commands;
mod settle;
mod transition;
mod current_of;
mod sequence;
mod constraints;
mod correlated;
mod constraint_triggers;
mod definition;
mod views;
mod literals;
mod named;
mod rows;
mod record_call;
mod regtype;
mod convalidated;
mod statements;
pub use prepared_list::{PreparedList, PreparedRow};
mod vectors;
pub use convalidated::sets_convalidated;
mod builtin_names;
mod table_map;
mod temporary;
pub use temporary::Temporary;
pub use procedures::Turn;
mod rules;
mod roles;
mod databases;
pub use roles::{Admission, DatabaseTarget};
mod grants;
mod policies;
mod functions_user;
mod procedures;
mod trigger;
mod key_triggers;
use std::cell::{RefCell, Ref};
pub use functions_user::{Plans, SESSION_STACK};
mod namespace;
mod depend;
mod system;
mod builtin;
mod builtin_rows;
mod stat_io;
mod index;
mod index_ddl;
mod system_columns;
mod partitions;
mod persistence;
mod methods;
mod exclusion;
mod stored;
mod stored_types;
mod access;
mod explain;
mod explained;
use store::{Options, Store, Txn, locks};
use statistics::counters;
use syscat::{builtin_objects, metadata};
mod bind;
mod params;
mod places;
mod snapshot;
mod prepared;
mod private_ddl;
pub use private_ddl::may_define;
mod copy;
pub use params::{parameter_type, Description, Schema};
pub use builtin_domains::{converted_parameter,element_parameter};
pub use builtins::encoding;
pub use snapshot::Effects;

/// Exclusion constraint keys announced by transactions in progress; zero
/// once every session has ended. Reported at shutdown for leak checks.
pub fn exclusion_announcements() -> usize { am::registry::len() }
pub use copy::CopyTarget;
mod catalog;
mod comments;
mod objects;
mod aggregates;
mod aggregate_call;
mod operators;
mod operator_call;
mod operator_dependencies;
mod row_compare;
mod casts;
mod collations;
mod languages;
mod eval;
mod query;
mod window;
mod stats;
mod alter;
mod attach;
mod inherit;
mod inherit_ddl;
mod maintain;
pub use maintain::{Sample as AnalyzeSample, Target as AnalyzeTarget};
mod merge;
mod cursors;
pub use cursors::Cursors;
mod signals;
pub use signals::Signals;
mod prepared_list;
mod functions;
mod scalar;
mod search;
mod search_configs;
mod search_documents;
mod typed_tables;
mod search_triggers;
mod extensions;
mod tablefunc;
mod extension_schemas;
mod geometry;
mod ranges_user;
mod held;
mod in_list;
mod hstore_ext;
mod ltree_ext;
mod extras;
mod arrays;
mod settings;
mod call_names;
mod polymorphic;
mod routine_alter;
mod routine_options;
mod signature;
mod srf;
pub use settings::{Settings, TRANSACTION_TIMEOUT, micros};
mod join;
use query::Execution;
use dml::InsertPlan;
use visibility::{check_row, Visibility};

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

/// The `server_version` reported to clients: the PostgreSQL version rattleDB speaks, then rattleDB's own.
pub const SERVER_VERSION: &str = "17.11 (rattleDB 0.3.0-alpha)";

/// PostgreSQL's limit on the columns of a table.
const MAX_COLUMNS: usize = 1600;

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
    /// Retain the source for binary portals so formatting settings cannot
    /// alter a timestamp, interval or JSON payload.
    pub typed_rows: Vec<Vec<Value>>,
    /// The `CommandComplete` tag, such as `SELECT 3` or `INSERT 0 1`.
    pub tag: String,
    pub notices: Vec<Notice>,
}

impl QueryResult {
    fn command(tag: String) -> QueryResult {
        QueryResult { columns: None, rows: Vec::new(), typed_rows: Vec::new(), tag, notices: Vec::new() }
    }

    fn with_notice(mut self, severity: &'static str, error: SqlError) -> QueryResult {
        self.notices.push(Notice { severity, error });
        self
    }
}

pub struct Engine {
    pub settings: Settings,
    patterns: std::sync::Mutex<regex::Cache>,
    /// The last zone named in timezone() or date_trunc() this statement.
    zone_memo: std::sync::Mutex<Option<(String,types::Zone)>>,
    tx_start: i64,
    stmt_start: i64,
    temporary: Temporary,
    /// Temporary state that a called routine changed (see `take_back`).
    returned: RefCell<Option<temporary::Returned>>,
    /// The CHECK constraints that only bind with the database, so that the
    /// attempt without it isn't made again for every row.
    engine_checks: RefCell<std::collections::BTreeSet<u32>>,
    /// The count of `Runtime::edits` that the definitions here include.
    edits: usize,
    /// Which commits the statements of the routine that runs here see.
    reading: advance::Reading,
    view_depth: std::cell::Cell<usize>,
    /// While EXPLAIN ANALYZE runs: the rows that each arm of a set operation returned.
    tallies: std::cell::RefCell<Option<std::collections::BTreeMap<(usize,usize),usize>>>,
    view_role: std::cell::Cell<Option<u32>>,
    /// The right to read what is being planned was checked before.
    cleared: std::cell::Cell<bool>,
    /// The search path of the text that is being bound, if not the session's.
    path: RefCell<sql::SearchPath>,
    defining_view: std::cell::Cell<bool>,
    /// The error of a concurrent index build, raised once its invalid index is committed.
    failed_build: Option<SqlError>,
    bindings: RefCell<Option<views::Bindings>>,
    literals: RefCell<Option<literals::Literals>>,
    reach: RefCell<query::Reach>,
    subplans: std::cell::Cell<u64>,
    spaces: namespace::Spaces,
    virtuals: std::sync::Arc<BTreeMap<String,Table>>,
    started: i64,
    tables: table_map::Tables,
    store: Option<Store>,
    replication: Option<std::sync::Arc<repl::Node>>,
    admin: bool,
    changed_catalog: bool,
    counters: counters::Counters,
    reserved: BTreeSet<String>,
    batch: RefCell<Option<Txn>>,
    objects: functions_user::Catalog,
    runtime: functions_user::Runtime,
    stack: functions_user::CallStack,
    locals: Vec<String>,
    sql_arguments: bool,
    plans: Plans,
    explicit: bool,
    /// The statement is one of several in a simple Query message.
    implicit_block: bool,
    changes: RefCell<changes::Changes>,
    images: RefCell<changes::Images>,
    journal: commands::Journal,
    /// The transition tables of the trigger function that this engine runs.
    transitions: transition::Relations,
    /// What the event trigger functions may ask about, while one runs.
    event: Option<std::sync::Arc<event_triggers::Context>>,
    timing: constraints::Timing,
    savepoints: Vec<(String, store::Mark, Settings, constraints::Moment, (u64, signals::Mark, u64))>,
    /// Rebuild the derived catalog before another statement after undo.
    stale: bool,
    dirty: bool,
    params: Option<params::Parameters>,
    cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    /// What the statement in progress holds in memory.
    memory: std::sync::Arc<memory::Meter>,
}

fn no_transaction() -> SqlError {
    SqlError::new(codes::INTERNAL_ERROR, "missing store transaction".to_string())
}

/// A column of a `SELECT`'s result.
#[derive(Debug, Clone, PartialEq)]
struct Target {
    /// Preserve catalog wire aliases through scalar subqueries and set operations.
    wire: Option<(u32,i16)>,
    bound: Bound,
    name: String,
    /// The table's OID and the column's number, for a column taken straight from a table.
    origin: Option<(u32, i16)>,
    /// The collation that a view or `CREATE TABLE AS` column of this gets, or 0.
    collation: u32,
}

impl Target {
    /// The type a query around this one sees, where that isn't the one the values have.
    fn seen(&self) -> Option<u32> {
        self.bound.wire().or_else(|| self.wire.map(|w| w.0).filter(|&oid| oid == 2204 || builtin_domains::is_wire(oid)))
    }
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

/// Binds `LIMIT` or `OFFSET`, which must be a `bigint` that uses no columns
/// but those of outer queries.
fn bind_limit(engine: &Engine, scope: &Scope, e: &sql::Expr, clause: &'static str) -> Result<Bound, SqlError> {
    let scope = scope.barring(clause);
    let mut binder = Binder::query(engine, Some(&scope), clause);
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

/// Evaluates a bound `LIMIT` or `OFFSET`; `None` means no limit. Only the
/// outer part of `row` counts.
fn eval_limit(engine: &Execution, b: &Option<Bound>, row: &[Value], clause: &str) -> Result<Option<usize>, SqlError> {
    let b = match b {
        Some(b) => b,
        None => return Ok(None),
    };
    match eval(engine, b, row, &[])? {
        Value::Int8(n) if n < 0 => Err(SqlError::new(
            if clause == "LIMIT" { codes::INVALID_ROW_COUNT_IN_LIMIT_CLAUSE } else { codes::INVALID_ROW_COUNT_IN_RESULT_OFFSET_CLAUSE },
            format!("{} must not be negative", clause),
        )),
        Value::Int8(n) => Ok(Some(usize::try_from(n).unwrap_or(usize::MAX))),
        _ => Ok(None),
    }
}

/// Binds a column's default for `INSERT` or `UPDATE`, or a typed `NULL` if it has none.
fn bind_default(column: &ColumnDef, db: literals::Session) -> Result<Bound, SqlError> {
    match &column.default {
        Some(e) => {
            let mut binder = default_binder(db);
            let mut b = binder.bind(e)?;
            if column.identity.is_some() {
                if let Kind::Call(name,_) = &mut b.kind {
                    if name=="nextval" { *name="#identity".to_string(); }
                }
            }
            binder.assign(b, column)
        }
        None => Ok(Bound { kind: Kind::Const(Value::Null), ty: column.ty, typmod: column.typmod(), pos: 0 }),
    }
}

fn default_binder(db: literals::Session<'_>) -> Binder<'_> {
    let mut binder = Binder::new(None, "DEFAULT expressions");
    binder.engine = db;
    binder.column_ban = Some((codes::FEATURE_NOT_SUPPORTED, "cannot use column reference in DEFAULT expression"));
    binder
}

/// Enforce assignment modifiers in table rows, NEW fields and PL locals.
fn apply_modifier(value: &mut Value, modifier: Option<usize>) -> Result<(), SqlError> {
    fit_modifier(value, modifier, false)
}

/// As `apply_modifier`; an `explicit` cast cuts a string that is too long.
fn fit_modifier(value: &mut Value, modifier: Option<usize>, explicit: bool) -> Result<(), SqlError> {
    let Some(n) = modifier else { return Ok(()); };
    match value {
        Value::Array(t,a) => *value = arrays::typmod(*t,a,n,explicit)?,
        Value::Number(x) => {
            let (p,s) = bind::precision(n);
            *x = x.coerce(p,s)?;
        }
        Value::Bpchar(s) => *value = types::bpchar(s, n, explicit)?,
        Value::Bit(s) => *s = types::fit_bits(s, n, false, explicit)?,
        Value::Varbit(s) => *s = types::fit_bits(s, n, true, explicit)?,
        Value::Timetz(t,_) => *t = types::temporal_modify(t, i32::try_from(n).unwrap_or(-1))?,
        Value::Temporal(t) => *t = types::temporal_modify(t, i32::try_from(n).unwrap_or(-1))?,
        Value::Text(s) if s.chars().count() > n => {
            if !explicit && !s.chars().skip(n).all(|c| c == ' ') {
                return Err(SqlError::new(codes::STRING_DATA_RIGHT_TRUNCATION,
                    format!("value too long for type character varying({})", n)));
            }
            *s = s.chars().take(n).collect();
        }
        _ => {}
    }
    Ok(())
}

fn format_row(values: &[Value], settings: &Settings) -> Vec<Option<String>> {
    values.iter().map(|v| settings.format(v)).collect()
}
