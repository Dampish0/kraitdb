//! SQL execution over a single durable store transaction. A Query message
//! commits as a unit unless SQL ends it or BEGIN extends it across messages.

mod conflict;
mod changes;
mod sequence;
mod constraints;
mod definition;
mod views;
mod named;
mod temporary;
pub use temporary::Temporary;
mod roles;
mod databases;
pub use roles::{Admission, DatabaseTarget};
mod grants;
mod policies;
mod functions_user;
mod trigger;
use std::cell::{RefCell, Ref};
pub use functions_user::{Plans, SESSION_STACK};
mod namespace;
mod system;
mod builtin;
mod metadata;
mod index;
mod methods;
mod opclasses;
mod exclusion;
mod stored;
mod access;
mod explain;
use store::{Options, Store, Txn, locks};
mod bind;
mod params;
mod snapshot;
mod copy;
pub use params::{parameter_type, parameter_oid, Description, Schema};
pub use snapshot::Effects;

/// Exclusion constraint keys announced by transactions in progress; zero
/// once every session has ended. Reported at shutdown for leak checks.
pub fn exclusion_announcements() -> usize { am::registry::len() }
pub use copy::CopyTarget;
mod catalog;
mod eval;
mod query;
mod window;
mod stats;
mod alter;
mod statistics;
mod analyze;
mod maintain;
mod counters;
mod statements;
mod functions;
mod scalar;
mod extras;
mod arrays;
mod settings;
mod srf;
pub use settings::{Settings, micros};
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

/// The `server_version` reported to clients: the PostgreSQL version rattleDB speaks, then rattleDB's own.
pub const SERVER_VERSION: &str = "17.11 (rattleDB 0.0.0)";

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
    view_depth: std::cell::Cell<usize>,
    view_role: std::cell::Cell<Option<u32>>,
    defining_view: std::cell::Cell<bool>,
    bindings: RefCell<Option<views::Bindings>>,
    spaces: namespace::Spaces,
    virtuals: std::sync::Arc<BTreeMap<String,Table>>,
    started: i64,
    tables: BTreeMap<String, Table>,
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
    timing: constraints::Timing,
    savepoints: Vec<(String, store::Mark, Settings, constraints::Timing)>,
    /// Rebuild the derived catalog before another statement after undo.
    stale: bool,
    dirty: bool,
    params: Option<params::Parameters>,
    cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
}

/// SELECT produces typed rows before assignments, defaults and index edits.
enum InsertPlan {
    Values(Vec<Vec<Bound>>),
    Select(query::Plan, Vec<Bound>),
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

fn default_binder() -> Binder<'static> {
    let mut binder = Binder::new(None, "DEFAULT expressions");
    binder.column_ban = Some((codes::FEATURE_NOT_SUPPORTED, "cannot use column reference in DEFAULT expression"));
    binder
}

/// Enforce assignment modifiers in table rows, NEW fields and PL locals.
fn apply_modifier(value: &mut Value, modifier: Option<usize>) -> Result<(), SqlError> {
    let Some(n) = modifier else { return Ok(()); };
    match value {
        Value::Array(t,a) => *value = arrays::typmod(*t,a,n,false)?,
        Value::Number(x) => {
            let (p,s) = bind::precision(n);
            *x = x.coerce(p,s)?;
        }
        Value::Bpchar(s) => *value = types::bpchar(s, n, false)?,
        Value::Text(s) if s.chars().count() > n => {
            if !s.chars().skip(n).all(|c| c == ' ') {
                return Err(SqlError::new(codes::STRING_DATA_RIGHT_TRUNCATION,
                    format!("value too long for type character varying({})", n)));
            }
            *s = s.chars().take(n).collect();
        }
        _ => {}
    }
    Ok(())
}

/// Only caller-visible columns may appear in an error. For a failing
/// row PostgreSQL also includes columns targeted by this write. A unique
/// key, in contrast, must be readable in its entirety.
#[derive(Default)]
pub(crate) struct Visibility {
    all: bool,
    readable: BTreeSet<usize>,
    written: BTreeSet<usize>,
}

impl Engine {
    fn visibility(&self,t:&Table,written:&[String]) -> Visibility {
        if self.protected(t) { return Visibility::default(); }
        let mut v=Visibility::default();
        v.all=self.allowed(self.uid(),t.oid,"table","select","",false);
        if !v.all {
            for (i,c) in t.columns.iter().enumerate() {
                if self.allowed(self.uid(),t.oid,"table","select",&c.name,false) { v.readable.insert(i); }
                if written.contains(&c.name) { v.written.insert(i); }
            }
        }
        v
    }
}

impl Visibility {
    fn key(&self,keys:&[usize]) -> bool {
        self.all || keys.iter().all(|i|self.readable.contains(i))
    }

    fn failure(&self,error:SqlError,t:&Table,row:&[Value]) -> SqlError {
        let mut names=Vec::new();
        let mut values=Vec::new();
        for (i,(c,v)) in t.columns.iter().zip(row).enumerate() {
            if self.all || self.readable.contains(&i) || self.written.contains(&i) {
                names.push(c.name.clone());
                values.push(display(v));
            }
        }
        if values.is_empty() { return error; }
        let prefix=if self.all { String::new() } else { format!("({}) = ",names.join(", ")) };
        error.with_detail(format!("Failing row contains {}({}).",prefix,values.join(", ")))
    }
}

/// Applies a column's length limit and the table's `NOT NULL` constraints to a new row.
fn check_row(table: &Table, mut row: Row, visible:&Visibility) -> Result<Row, SqlError> {
    for (column, value) in table.columns.iter().zip(&mut row) {
        apply_modifier(value, column.max_length)?;
        if column.small && matches!(value, Value::Int4(n) if i16::try_from(*n).is_err()) {
            return Err(SqlError::new("22003","smallint out of range".to_string()));
        }
    }
    for (i, column) in table.columns.iter().enumerate() {
        if column.not_null && row.get(i).map_or(true, |v| v.is_null()) {
            return Err(visible.failure(SqlError::new(
                codes::NOT_NULL_VIOLATION,
                format!(
                    "null value in column \"{}\" of relation \"{}\" violates not-null constraint",
                    column.name, table.name
                ),
            ),table,&row));
        }
    }
    Ok(row)
}

fn format_row(values: &[Value], settings: &Settings) -> Vec<Option<String>> {
    values.iter().map(|v| settings.format(v)).collect()
}

impl Engine {
    /// Store::open completes recovery before we inspect any definitions or keys.
    pub fn open(dir: &str, options: Options) -> Result<Engine, SqlError> {
        Engine::from_store(Store::open(dir, options)?, None)
    }

    pub fn from_store(store: Store, replication: Option<std::sync::Arc<repl::Node>>) -> Result<Engine, SqlError> {
        Self::with_logins(store,replication,BTreeSet::new())
    }

    /// Reserve configured login names before any SQL session can create or
    /// rename a role. A standby only consumes identities from primary WAL.
    pub fn with_logins(store:Store,replication:Option<std::sync::Arc<repl::Node>>,reserved:BTreeSet<String>) -> Result<Engine,SqlError> {
        let tx = store.begin()?;
        let (tables, spaces, objects) = definition::load(&tx, None)?;
        let mut engine = Engine { temporary: Temporary::default(),view_depth: std::cell::Cell::new(0),view_role: std::cell::Cell::new(None),
            defining_view: std::cell::Cell::new(false),bindings: RefCell::new(None),settings: Settings::new(""), tx_start: 0, stmt_start: 0,
            patterns: std::sync::Mutex::new(regex::Cache::new(32)), zone_memo: std::sync::Mutex::new(None), replication, reserved, admin: false, changed_catalog:false, counters: counters::Counters::default(),
            tables, spaces, virtuals: std::sync::Arc::new(system::definitions()), started: micros()?, objects, runtime: functions_user::Runtime::default(), stack: functions_user::CallStack::default(),
            locals: Vec::new(), sql_arguments: false, plans: Plans::default(), store: Some(store), batch: RefCell::new(Some(tx)), changes:RefCell::new(changes::Changes::default()),timing:constraints::Timing::default(),savepoints: Vec::new(), explicit: false, implicit_block: false, stale: false, dirty: false, params: None, cancel: None };
        engine.counters.set_database(engine.store()?.space());
        // Cluster-wide entries move to the shared partition before any
        // upgrade below rewrites a role.
        let moved = engine.bootstrap_databases()?;
        engine.upgrade_owners()?;
        engine.upgrade_triggers()?;
        engine.upgrade_keys()?;
        // Upgrade M2 and types-v2 primary keys once. A v3 definition always
        // specifies its backing tree, so normal startup reads no heap rows.
        let legacy: Vec<_> = engine.tables.values().filter(|t| !t.primary_key.is_empty() && t.indexes.is_empty()).cloned().collect();
        for mut table in legacy {
            engine.primary(&mut table,None)?;
            table.save(engine.batch.get_mut().as_mut().ok_or_else(no_transaction)?)?;
            engine.tables.insert(table.key(), table);
        }
        if std::env::var("RATTLEDB_CHECK_INDEX").is_ok() {
            for table in engine.tables.values() {
                for index in &table.indexes { index.check(table, &engine.tx()?,&engine)?; }
            }
        }
        // The upgraded objects belong to `rattledb`; `postgres` starts empty.
        if let Some(id) = moved {
            engine.batch.get_mut().as_mut().ok_or_else(no_transaction)?.move_space(store::DEFAULT_SPACE, id)?;
        }
        engine.end_batch(true)?;
        if moved.is_some() { engine.reload()?; }
        Ok(engine)
    }

    pub fn store(&self) -> Result<&Store, SqlError> {
        self.store.as_ref().ok_or_else(no_transaction)
    }

    pub fn set_admin(&mut self, admin: bool) { self.admin = admin; }

    /// The caller excludes readers until both the catalog and tree handles
    /// reflect the same replay boundary. Failed reloads remain stale.
    pub fn reload(&mut self) -> Result<(), SqlError> {
        self.stale = true;
        let tx = self.store()?.begin()?;
        let (tables, spaces, objects) = definition::load(&tx, None)?;
        self.tables = tables;
        self.spaces = spaces;
        self.objects = objects;
        self.restore_counters();
        self.invalidate();
        self.stale = false;
        Ok(())
    }

    pub fn close(&mut self) -> Result<(), SqlError> {
        self.end_batch(false)?;
        if let Some(store) = self.store.take() { store.close()?; }
        Ok(())
    }

    fn tx(&self) -> Result<Ref<'_, Txn>, SqlError> {
        let slot = self.batch.try_borrow().map_err(|_| no_transaction())?;
        Ref::filter_map(slot, |s| s.as_ref()).map_err(|_| no_transaction())
    }

    fn reload_transaction(&mut self) -> Result<(), SqlError> {
        // Exception blocks can rewind a read-only SPI frame too. Its
        // definitions are already the ones pinned with the caller's cut.
        if self.tx()?.read_view() {
            self.stale = false;
            return Ok(());
        }
        let (tables, spaces, objects) = definition::load(&self.tx()?, self.cancel.as_deref())?;
        self.tables = tables;
        self.spaces = spaces;
        self.objects = objects;
        self.restore_counters();
        self.invalidate();
        self.stale = false;
        Ok(())
    }

    fn writer(&self,name:&str) -> Result<(&Table,std::cell::RefMut<'_,Option<Txn>>),SqlError> {
        let table = self.tables.get(name).ok_or_else(no_transaction)?;
        let slot = self.batch.try_borrow_mut().map_err(|_|no_transaction())?;
        Ok((table,slot))
    }

    pub fn in_block(&self) -> bool {
        self.explicit
    }

    /// Whether the open transaction changed a cluster-wide catalog row.
    pub fn wrote_shared(&self) -> bool { self.tx().map_or(false, |t| t.wrote_shared()) }
    /// Whether this database's own catalog partition or relations changed.
    pub fn wrote_local(&self) -> bool { self.tx().map_or(true, |t| t.wrote_local()) }

    /// The server marks statements of a multi-statement Query message.
    pub fn set_implicit_block(&mut self, on: bool) { self.implicit_block = on; }

    /// Reuse a transaction across Query messages in an explicit block.
    pub fn begin_batch(&mut self) -> Result<(), SqlError> {
        if self.batch.get_mut().is_none() {
            let store = self.store.as_ref().ok_or_else(|| SqlError::new("57P01", "server is shutting down".to_string()))?;
            self.tx_start = micros()?;
            self.settings.begin(self.replication.as_ref().map_or(false, |node| node.standby()));
            let mut tx = store.begin()?;
            tx.temp = std::mem::take(&mut self.temporary.data);
            *self.batch.get_mut() = Some(tx);
        }
        if self.stale {
            self.reload_transaction()?;
        }
        Ok(())
    }

    /// Final success waits for the synchronous commit barrier. Exclusion
    /// announcements are dropped only after the outcome is published.
    pub fn end_batch(&mut self, commit: bool) -> Result<(), SqlError> {
        let result = self.end_transaction(commit);
        exclusion::finish(self);
        result
    }

    fn end_transaction(&mut self, commit: bool) -> Result<(), SqlError> {
        if commit {
            if let Err(e) = self.recheck(true) {
                self.end_batch(false)?;
                return Err(e);
            }
        }
        self.timing = constraints::Timing::default();
        self.savepoints.clear();
        self.explicit = false;
        if let Some(mut tx) = self.batch.get_mut().take() {
            let dirty = std::mem::take(&mut self.dirty);
            let data = std::mem::take(&mut tx.temp);
            if !commit {
                self.counters.flush(false);
                self.finish_temporary(data,false)?;
                self.stale |= dirty;
                return tx.abort();
            }
            if let Err(e) = tx.commit() {
                self.counters.flush(false);
                self.finish_temporary(data,false)?;
                self.stale |= dirty;
                // After a failed sync only recovery can resolve the decision.
                if e.code != "08007" { tx.abort()?; }
                return Err(e);
            }
            self.counters.flush(true);
            self.finish_temporary(data,true)?;
        }
        Ok(())
    }

    /// A mark covers heap, registry and catalog edits together. After rollback
    /// the next statement sees the restored table and index definitions.
    pub fn execute(&mut self, statement: &Statement) -> Result<QueryResult, SqlError> {
        self.runtime.take_notices();
        self.stmt_start = micros()?;
        self.patterns = std::sync::Mutex::new(regex::Cache::new(32));
        self.zone_memo = std::sync::Mutex::new(None);
        let standalone = self.batch.get_mut().is_none();
        self.begin_batch()?;
        // A successful rollback invalidates the statement-start mark.
        if let Statement::RollbackTo(name) = statement {
            let result = self.savepoint(name, "ROLLBACK TO SAVEPOINT");
            if standalone && !self.explicit { self.end_batch(false)?; }
            return result;
        }
        let mark = self.tx()?.mark();
        let announced = exclusion::mark(self);
        if matches!(statement, Statement::Commit | Statement::Rollback) {
            let commit = matches!(statement, Statement::Commit);
            let explicit = self.explicit;
            self.end_batch(commit)?;
            if !standalone { self.begin_batch()?; }
            let result = QueryResult::command(String::from(if commit { "COMMIT" } else { "ROLLBACK" }));
            if explicit { return Ok(result); }
            return Ok(result.with_notice("WARNING",
                SqlError::new(codes::NO_ACTIVE_SQL_TRANSACTION, "there is no transaction in progress".to_string())));
        }
        let writes = !matches!(statement, Statement::Select(_) | Statement::LockTable(..) | Statement::Setting { .. } | Statement::Explain(_) | Statement::Start(_) | Statement::Begin | Statement::BeginReadOnly | Statement::BeginReadWrite);
        self.dirty |= writes;
        let mut result = self.run(statement).and_then(|result| {
            self.check_cancel()?;
            Ok(result)
        });
        // A procedural handler may have caught a denied reader write. The
        // statement's outcome is void either way; the session reruns it.
        if self.snapshot_denied() {
            result = Err(SqlError::new("25006", "cannot execute a write in a snapshot reader".to_string()));
        }
        if self.runtime.changed() {
            self.dirty = true;
            if result.is_ok() {
                if let Err(e) = self.reload_transaction() { result = Err(e); }
            }
            if result.is_err() { self.stale = true; }
        }
        if let Ok(q) = &mut result { q.notices.extend(self.runtime.take_notices()); }
        if result.is_err() {
            self.stale |= writes && !self.tx()?.read_view();
            if let Err(e) = self.batch.get_mut().as_mut().ok_or_else(no_transaction)?.rollback_to(mark) {
                self.end_batch(false)?;
                return Err(e);
            }
            exclusion::rewind(self,announced);
        }
        if standalone && !self.explicit { self.end_batch(result.is_ok())?; }
        result
    }

    /// A failed statement has no QueryResult. Drain diagnostics before
    /// releasing the writer so they cannot reach the next client.
    pub fn error_notices(&self) -> Vec<Notice> { self.runtime.take_notices() }

    /// Cached SPI plans skip run(), so check permissions again at execution.
    fn check_write(&self, name: &str) -> Result<(), SqlError> {
        let private = matches!(name,"INSERT"|"UPDATE"|"DELETE"|"nextval()"|"setval()") && self.tx()?.private_writer();
        if !name.is_empty() && !private { self.tx()?.deny(); }
        if !name.is_empty() && ((!private && self.tx()?.read_view()) || self.settings.read_only() || self.replication.as_ref().map_or(false, |n| n.standby())) {
            return Err(SqlError::new("25006", format!("cannot execute {} in a read-only transaction", name)));
        }
        Ok(())
    }

    /// The newest matching name shadows earlier marks. ROLLBACK TO
    /// keeps its own mark live, while RELEASE discards it and all children.
    pub fn has_savepoints(&self) -> bool { !self.savepoints.is_empty() }

    fn savepoint(&mut self, name: &str, command: &str) -> Result<QueryResult, SqlError> {
        if !self.explicit {
            return Err(SqlError::new("25P01", format!("{} can only be used in transaction blocks", command)));
        }
        if command == "SAVEPOINT" {
            let mark = self.tx()?.mark();
            let mut timing = self.timing.clone();
            timing.entered = exclusion::enter(self);
            self.savepoints.push((name.to_string(), mark, self.settings.clone(),timing));
            return Ok(QueryResult::command("SAVEPOINT".to_string()));
        }
        let i = self.savepoints.iter().rposition(|(n,_,_,_)| n == name)
            .ok_or_else(|| SqlError::new("3B001", format!("savepoint \"{}\" does not exist", name)))?;
        if command == "RELEASE SAVEPOINT" {
            self.savepoints.truncate(i);
            return Ok(QueryResult::command("RELEASE".to_string()));
        }
        let (_, mark, settings,timing) = self.savepoints.get(i).ok_or_else(no_transaction)?.clone();
        self.batch.get_mut().as_mut().ok_or_else(no_transaction)?.rollback_to(mark)?;
        self.savepoints.truncate(i.saturating_add(1));
        let entered = timing.entered;
        self.timing = timing;
        // Work after ROLLBACK TO is still inside the savepoint.
        exclusion::leave(self,entered,None);
        self.settings = settings;
        self.settings.start()?;
        self.stale = true;
        self.reload_transaction()?;
        Ok(QueryResult::command("ROLLBACK".to_string()))
    }

    fn run(&mut self, statement: &Statement) -> Result<QueryResult, SqlError> {
        if matches!(statement, Statement::ViewOwner(..) | Statement::ViewSecurity(..) | Statement::Owner(..) | Statement::TypeDdl(..) | Statement::DropType(..) | Statement::View(_) | Statement::Refresh(..) | Statement::AlterView(..) | Statement::DropView(..) | Statement::Temporary(..) | Statement::TableAs(..) | Statement::CreateSchema(..) | Statement::DropSchema(..) | Statement::RenameSchema(..) | Statement::Comment(..) | Statement::Routine(_) | Statement::CreateTable(_) | Statement::DropTable(_)
            | Statement::Alter(..) | Statement::Sequence { .. } | Statement::DropSequence(_) | Statement::CreateIndex(_) | Statement::DropIndex(_)) {
            self.invalidate();
        }
        let standby = self.replication.as_ref().map_or(false, |node| node.standby());
        self.check_write(match statement {
            Statement::Start(Some(false)) | Statement::BeginReadWrite if standby => return Err(SqlError::new("0A000",
                "cannot set transaction read-write mode during recovery".to_string())),
            Statement::Insert(_) => "INSERT",
            Statement::Update(_) => "UPDATE",
            Statement::Delete(_) => "DELETE",
            Statement::ViewOwner(..) | Statement::ViewSecurity(..) => "ALTER VIEW",
            Statement::Owner(_,schema,_) => if *schema { "ALTER SCHEMA" } else { "ALTER TABLE" },
            Statement::CreateSchema(..) => "CREATE SCHEMA",
            Statement::DropSchema(..) => "DROP SCHEMA",
            Statement::RenameSchema(..) => "ALTER SCHEMA",
            Statement::Comment(..) => "COMMENT",
            Statement::TypeDdl(..) => "CREATE TYPE",
            Statement::DropType(..) => "DROP TYPE",
            Statement::View(v) => if v.materialized { "CREATE MATERIALIZED VIEW" } else { "CREATE VIEW" },
            Statement::Refresh(..) => "REFRESH MATERIALIZED VIEW",
            Statement::AlterView(..) => "ALTER VIEW",
            Statement::DropView(..) => "DROP VIEW",
            Statement::Temporary(..) | Statement::TableAs(..) | Statement::CreateTable(_) => "CREATE TABLE",
            Statement::DropTable(_) => "DROP TABLE",
            Statement::CreateIndex(_) => "CREATE INDEX",
            Statement::DropIndex(_) => "DROP INDEX",
            Statement::Alter(..) => "ALTER TABLE",
            Statement::Sequence { alter, .. } => if *alter { "ALTER SEQUENCE" } else { "CREATE SEQUENCE" },
            Statement::DropSequence(_) => "DROP SEQUENCE",
            Statement::Truncate(..) => "TRUNCATE TABLE",
            Statement::Maintenance { vacuum, .. } if standby => if *vacuum { "VACUUM" } else { "ANALYZE" },
            Statement::Extension { create, .. } => if *create { "CREATE EXTENSION" } else { "DROP EXTENSION" },
            _ => "",
        })?;
        if matches!(statement, Statement::Select(_) | Statement::Explain(_) | Statement::Insert(_)
            | Statement::Update(_) | Statement::Delete(_) | Statement::Call(_) | Statement::Routine(_)) {
            self.settings.note_query();
        }
        match statement {
            Statement::Setting { command, name, value } => self.settings.run(command, name, value.as_deref()),
            Statement::Routine(src) => self.utility(src),
            Statement::Call(expr) => self.call(expr),
            Statement::LockTable(names,mode,nowait) => {
                if !self.explicit { return Err(SqlError::new("25P01","LOCK TABLE can only be used in transaction blocks".to_string())); }
                for n in names {
                    let t = self.lookup(n)?;
                    self.table_right(t,if *mode == 0 { "select" } else { "update" },&[])?;
                    self.tx()?.relation(t.oid,*mode,u8::from(*nowait),&t.name)?;
                }
                Ok(QueryResult::command("LOCK TABLE".to_string()))
            }
            Statement::ViewOwner(n,materialized,role) => {
                let t=self.ddl_table(n)?;
                let kind=if *materialized { "materialized view" } else { "view" };
                if t.kind()!=kind { return Err(SqlError::new("42809",format!("\"{}\" is not a {}",n.name,kind))); }
                self.require_owner(t.oid,kind,&n.name)?;
                self.change_owner(t.oid,"table",&n.name,role,t.schema)?;
                Ok(QueryResult::command(format!("ALTER {}",kind.to_ascii_uppercase())))
            }
            Statement::ViewSecurity(n,invoker) => {
                let mut t=self.ddl_table(n)?.clone();
                self.require_owner(t.oid,"view",&t.name)?;
                let v=t.view.as_mut().filter(|v|!v.materialized)
                    .ok_or_else(||SqlError::new("42809",format!("\"{}\" is not a view",n.name)))?;
                v.invoker=*invoker;
                t.save(self.batch.get_mut().as_mut().ok_or_else(no_transaction)?)?;
                self.tables.insert(t.key(),t);
                Ok(QueryResult::command("ALTER VIEW".to_string()))
            }
            Statement::Owner(n,schema,role) => {
                if *schema {
                    let oid = self.required_schema(&n.name)?;
                    namespace::allow(oid)?;
                    self.change_owner(oid,"schema",&n.name,role,0)?;
                } else if let Some(seq) = self.objects.sequences.get(&namespace::key(self.resolve_schema(n),&n.name)) {
                    self.change_owner(seq.id,"sequence",&n.name,role,seq.schema)?;
                } else {
                    let t = self.ddl_table(n)?;
                    self.change_owner(t.oid,"table",&n.name,role,t.schema)?;
                }
                Ok(QueryResult::command(if *schema { "ALTER SCHEMA" } else { "ALTER TABLE" }.to_string()))
            }
            Statement::CreateSchema(n,skip,role) => self.create_schema(n,*skip,role.as_deref()),
            Statement::DropSchema(names,skip,cascade) => self.drop_schema(names,*skip,*cascade),
            Statement::RenameSchema(old,new) => self.rename_schema(old,new),
            Statement::Comment(kind,name,col,value) => self.comment(kind,name,col.as_deref(),value.as_deref()),
            Statement::Select(s) => {
                let result = self.select(s)?;
                // set_config is supported as a single session command.
                if s.from.is_empty() && s.items.len() == 1 && !result.rows.is_empty() {
                    if let Some(SelectItem::Expr { expr,.. }) = s.items.first() {
                        if let ExprKind::Function {name,args,..} = &expr.kind {
                            if name == "set_config" {
                                if let [key,value,local] = args.as_slice() {
                                    if let (ExprKind::String(k),ExprKind::String(v),ExprKind::Bool(false)) =
                                        (&key.kind,&value.kind,&local.kind) {
                                        self.settings.run("set",k,Some(v))?;
                                    }
                                }
                            }
                        }
                    }
                }
                Ok(result)
            }
            Statement::Insert(s) => self.insert(s),
            Statement::Update(s) => self.update(s),
            Statement::Delete(s) => self.delete(s),
            Statement::Alter(name, action) => self.alter(name, action),
            Statement::With(ctes,body) => self.with_changes(ctes,body),
            Statement::SetConstraints(ids,mode) => self.set_constraints(ids,*mode),
            Statement::Savepoint(name) => self.savepoint(name,"SAVEPOINT"),
            Statement::Release(name) => self.savepoint(name,"RELEASE SAVEPOINT"),
            Statement::RollbackTo(name) => self.savepoint(name,"ROLLBACK TO SAVEPOINT"),
            Statement::Sequence { name, alter, missing_ok, options } => self.sequence(name,*alter,*missing_ok,options),
            Statement::DropSequence(s) => self.drop_sequence(s),
            Statement::Truncate(names, restart, cascade) => self.truncate(names,*restart,*cascade),
            Statement::Maintenance { vacuum, spec, .. } => self.maintenance(*vacuum, spec),
            Statement::Extension { create, names, skip, schema, cascade } => self.extension(*create, names, *skip, schema.as_deref(), *cascade),
            Statement::Prepare(..) | Statement::Execute(..) | Statement::Deallocate(_) | Statement::Copy(_) =>
                Err(SqlError::new("0A000", String::from("statement needs a session"))),
            Statement::Explain(inner) => self.explain(inner),
            Statement::CreateIndex(s) => self.create_index(s),
            Statement::DropIndex(s) => self.drop_index(s),
            Statement::TypeDdl(n,a,src) => self.type_ddl(n,a,src),
            Statement::DropType(d,domain) => self.drop_type(d,*domain),
            Statement::View(v) => self.create_view(v),
            Statement::Refresh(n,c,data) => self.refresh_view(n,*c,*data),
            Statement::DropView(d,m) => self.drop_relations(d,if *m { "materialized view" } else { "view" }),
            Statement::AlterView(n,a) => self.alter_view(n,a),
            Statement::Temporary(t,a) => self.create_from(t,Some(*a),&[],None,false),
            Statement::TableAs(t,a,cols,q,data) => self.create_from(t,*a,cols,Some(q),*data),
            Statement::CreateTable(s) => self.create_table(s),
            Statement::DropTable(s) => self.drop_table(s),
            Statement::Start(_) | Statement::Begin | Statement::BeginReadOnly | Statement::BeginReadWrite => {
                let result = QueryResult::command(if matches!(statement, Statement::Start(_)) { "START TRANSACTION" } else { "BEGIN" }.to_string());
                if self.explicit {
                    return Ok(result.with_notice("WARNING",
                        SqlError::new("25001", "there is already a transaction in progress".to_string())));
                }
                if !matches!(statement, Statement::Begin | Statement::Start(None)) {
                    let mode = if matches!(statement, Statement::BeginReadOnly | Statement::Start(Some(true))) { "on" } else { "off" };
                    self.settings.run("set", "transaction_read_only", Some(mode))?;
                }
                self.explicit = true;
                Ok(result)
            }
            Statement::Commit | Statement::Rollback => Err(no_transaction()),
        }
    }

    fn input_table(&self,id:u32) -> Result<&Table,SqlError> {
        self.tables.values().chain(self.virtuals.values()).find(|t|t.oid==id).ok_or_else(no_transaction)
    }

    fn lookup(&self, name: &QualifiedName) -> Result<&Table, SqlError> {
        if let Some(s)=&name.schema {
            // Stored view inputs were resolved to OIDs at definition time.
            if let Some(id)=self.space_id(s).filter(|_|self.view_role.get().is_none()) { self.require(id,"schema",s,"usage").map_err(|e|e.or_at(name.position))?; }
        }
        let key = namespace::key(self.resolve_schema(name),&name.name);
        match self.tables.get(&key).or_else(|| self.virtuals.get(&key).filter(|t| !self.extension_hidden(&t.name))) {
            Some(t) => Ok(t),
            None => Err(SqlError::at(
                codes::UNDEFINED_TABLE,
                format!("relation \"{}\" does not exist", namespace::display_name(name)),
                name.position,
            )),
        }
    }

    fn bind_insert(&self, s: &Insert) -> Result<InsertPlan, SqlError> {
        let table = self.writable(&s.table)?;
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

        let n=match &s.source {
            InsertSource::Values(rows)=>rows.first().map_or(0,|r|r.len()),
            InsertSource::DefaultValues=>0,
            _=>targets.len(),
        };
        if !matches!(s.source,InsertSource::Select(_)) {
            self.table_right(table,"insert",targets.get(..n).unwrap_or(&targets))?;
        }
        // Bind every row before inserting any, as PostgreSQL analyzes the whole statement first.
        let mut bound_rows: Vec<Vec<Bound>> = Vec::new();
        match &s.source {
            InsertSource::Select(select) => {
                let mut plan = self.plan_branch(select, None, None, false)?;
                self.table_right(table,"insert",targets.get(..plan.targets.len()).unwrap_or(&targets))?;
                if let Some(extra) = plan.targets.get(targets.len()) {
                    return Err(SqlError::at(codes::SYNTAX_ERROR,
                        String::from("INSERT has more expressions than target columns"), extra.bound.pos));
                }
                if let Some(id) = s.columns.as_ref().and_then(|cols| cols.get(plan.targets.len())) {
                    return Err(SqlError::at(codes::SYNTAX_ERROR,
                        String::from("INSERT has more target columns than expressions"), id.position));
                }
                let mut binder = Binder::query(self, None, "INSERT");
                let mut projection = Vec::new();
                for (i, column) in table.columns.iter().enumerate() {
                    let source = targets.iter().position(|&slot| slot == i)
                        .and_then(|n| plan.targets.get_mut(n).map(|t| (n, t)));
                    if source.is_some() && self.override_identity(column, s.overriding)? {
                        projection.push(bind_default(column)?);
                    } else if let Some((n, target)) = source {
                        // Only unknown literals and parameters borrow the destination
                        // type. Other coercions must happen after DISTINCT and LIMIT.
                        let b = &mut target.bound;
                        if b.ty == Type::Unknown { *b = binder.assign(b.clone(), column)?; }
                        projection.push(binder.assign(Bound::new(Kind::Column(n), b.ty, b.pos), column)?);
                    } else {
                        projection.push(self.column_default(column)?);
                    }
                }
                return Ok(InsertPlan::Select(plan, projection));
            }
            InsertSource::DefaultValues => {
                let mut row = Vec::new();
                for column in &table.columns {
                    row.push(self.column_default(column)?);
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
                            Some(_) if self.override_identity(column, s.overriding)? => bind_default(column)?,
                            Some(b) => binder.assign(b, column)?,
                            None => self.column_default(column)?,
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
                                Some(column) => row.push(self.column_default(column)?),
                                None => {}
                            },
                        }
                    }
                    bound_rows.push(row);
                }
            }
        }

        Ok(InsertPlan::Values(bound_rows))
    }

    /// Materialize the source first, including when reading the target itself.
    fn insert(&mut self, s: &Insert) -> Result<QueryResult, SqlError> {
        self.insert_bound(s, &self.bind_insert(s)?)
    }

    fn insert_bound(&mut self, s: &Insert, plan: &InsertPlan) -> Result<QueryResult, SqlError> {
        let written:Vec<_>=match &s.columns {
            Some(cols)=>cols.iter().map(|c|c.name.clone()).collect(),
            None=>{
                let n=match (&s.source,plan) {
                    (InsertSource::Values(rows),_)=>rows.first().map_or(0,|r|r.len()),
                    (_,InsertPlan::Select(p,_))=>p.targets.len(),
                    _=>0,
                };
                self.writable(&s.table)?.columns.iter().take(n).map(|c|c.name.clone()).collect()
            }
        };
        let conflict = self.bind_conflict(s)?;
        let projection = self.returning(&conflict::target(s),&[],&s.returning)?;
        let mut events = self.projected_events(&s.table,"INSERT",&written,projection,Vec::new(),conflict.as_ref())?;
        let mut update = if let Some(c) = s.conflict.as_ref().filter(|c| !c.assignments.is_empty()) {
            let cols: Vec<_> = c.assignments.iter().map(|a| a.column.name.clone()).collect();
            Some(self.projected_events(&s.table,"UPDATE",&cols,None,Vec::new(),conflict.as_ref())?)
        } else { None };
        let mut affected = BTreeSet::new();
        // SELECT freezes its input before the first write. Evaluate defaults
        // per candidate, so a failed insert consumes only values it reached.
        let mut insert = |db: &mut Engine, bound: &[Bound], input: &[Value]| -> Result<(),SqlError> {
            db.check_cancel()?;
            let execution = Execution::new(db);
            let row = bound.iter().map(|b| eval(&execution,b,input,&[])).collect::<Result<Row,_>>()?;
            events.insert(db,row,conflict.as_ref(),update.as_mut(),&mut affected)
        };
        match plan {
            InsertPlan::Values(rows) => for row in rows { insert(self,row,&[])?; },
            InsertPlan::Select(plan,bound) => {
                for input in plan.execute(&Execution::new(self),&[])? { insert(self,bound,&input)?; }
            }
        }
        events.finish_insert(self,update)
    }

    fn bind_update(&self, s: &Update) -> Result<(Option<Bound>, Vec<(usize, Bound)>), SqlError> {
        let table = self.lookup(&s.table.name)?;
        let scope = self.dml_scope(&s.table,&s.from)?;
        self.assignments(table,&scope,&s.assignments,&s.filter)
    }

    fn dml_scope(&self, target: &sql::TableRef, from: &[sql::FromItem]) -> Result<Scope,SqlError> {
        let mut scope = Scope::table(self.writable(&target.name)?,target)?;
        let (source,_) = join::bind_from(self,&Scope::default(),from,None)?;
        scope.append(source)?;
        Ok(scope)
    }

    fn assignments(&self, table: &Table, scope: &Scope, list: &[sql::Assignment], condition: &Option<sql::Expr>)
        -> Result<(Option<Bound>, Vec<(usize,Bound)>),SqlError> {
        let filter = match condition {
            Some(e) => {
                let mut binder = Binder::query(self, Some(&scope), "WHERE");
                let b = binder.bind(e)?;
                let mut filter = binder.require_bool(b, "WHERE")?;
                access::fold(self,&mut filter);
                Some(filter)
            }
            None => None,
        };
        let mut binder = Binder::query(self, Some(&scope), "UPDATE");
        let mut values: Vec<Option<Bound>> = Vec::new();
        for assignment in list {
            if matches!(assignment.value.kind, ExprKind::Default) {
                values.push(None);
            } else {
                values.push(Some(binder.bind(&assignment.value)?));
            }
        }
        let mut assignments: Vec<(usize, Bound)> = Vec::new();
        for (assignment, value) in list.iter().zip(values) {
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
                Some(_) if def.generated.is_some() => return Err(stored::write_error(def,false)),
                Some(_) if def.identity == Some(true) => return Err(sequence::identity_error(def,false)),
                Some(b) => binder.assign(b, def)?,
                None => self.column_default(def)?,
            };
            assignments.push((index, b));
        }
        let mut assigned = BTreeMap::new();
        for (index, b) in &assignments {
            let partial = matches!(&b.kind,Kind::Call(name,_) if name.starts_with("#ext#set"));
            if assigned.insert(*index,partial).map_or(false, |prev| !prev || !partial) {
                let name = table.columns.get(*index).map_or("", |c| c.name.as_str());
                return Err(SqlError::new(
                    codes::SYNTAX_ERROR,
                    format!("multiple assignments to same column \"{}\"", name),
                ));
            }
        }

        if !assignments.is_empty() {
            self.table_right(table,"update",&assignments.iter().map(|(i,_)|*i).collect::<Vec<_>>())?;
        }
        Ok((filter, assignments))
    }

    fn update(&mut self, s: &Update) -> Result<QueryResult, SqlError> {
        let (filter, assignments) = self.bind_update(s)?;
        self.update_bound(s, &filter, &assignments)
    }

    fn update_bound(&mut self, s: &Update, filter: &Option<Bound>, assignments: &[(usize, Bound)]) -> Result<QueryResult, SqlError> {
        let columns: Vec<_> = s.assignments.iter().map(|a| a.column.name.clone()).collect();
        self.modify(&s.table,&s.from,filter,Some(assignments),&columns,&s.returning)
    }

    /// Materialize both inputs before edits. The first matching source row
    /// supplies SET and RETURNING, and each target TID is visited once.
    fn modify(&mut self, target: &sql::TableRef, from: &[sql::FromItem], filter: &Option<Bound>,
        assignments: Option<&[(usize,Bound)]>, columns: &[String], returning: &[SelectItem]) -> Result<QueryResult,SqlError> {
        let op = if assignments.is_some() { "UPDATE" } else { "DELETE" };
        let projection = self.returning(target,from,returning)?;
        let reads = filter.iter().chain(assignments.into_iter().flatten().map(|(_,b)| b)).collect();
        let mut events = self.projected_events(&target.name,op,columns,projection,reads,None)?;
        let table = self.lookup(&target.name)?;
        let execution = Execution::new(self);
        let (_,inputs) = join::bind_from(self,&Scope::default(),from,None)?;
        let sources = join::scan(&execution,&inputs,&[])?;
        let mut pending = Vec::new();
        let plan = access::Path::choose(&execution,table,filter.as_ref(),&[]);
        let calls = filter.as_ref().map_or(false, Bound::can_call) ||
            assignments.map_or(false, |a| a.iter().any(|(_,b)| b.can_call()));
        let policy = self.row_filter(table,op,false)?;
        let read = if events.reads { self.row_filter(table,"select",false)? } else { None };
        let key_change = assignments.map_or(true,|values|table.indexes.iter().any(|ix|
            ix.unique() && ix.eligible() && values.iter().any(|(i,_)|ix.keys.contains(i))));
        let mode = if key_change { locks::UPDATE } else { locks::NO_KEY };
        let mut collect = |tid,old:Row| -> Result<bool,SqlError> {
            for f in policy.iter().chain(read.iter()) { if !f.passes(self,&old)? { return Ok(true); } }
            self.check_cancel()?;
            for source in &sources {
                self.check_cancel()?;
                let mut input = old.clone();
                input.extend(source.iter().cloned());
                if let Some(f) = filter {
                    if !is_true(&eval(&execution,f,&input,&[])?) { continue; }
                }
                // Keep joined sources and subqueries at the statement cut.
                // Only the target follows the row ID across a blocking wait.
                let mut old = old.clone();
                let mut tid = tid;
                if let Some(t) = tid {
                    let Some((id,replacement)) = self.tx()?.lock_row(table.oid,t,mode,locks::WAIT,&table.name)?
                        else { return Ok(true); };
                    tid = Some(id);
                    if let Some(row) = replacement {
                        old = row;
                        for f in policy.iter().chain(read.iter()) { if !f.passes(self,&old)? { return Ok(true); } }
                        input = old.clone();
                        input.extend(source.iter().cloned());
                        if let Some(f) = filter {
                            if !is_true(&eval(&execution,f,&input,&[])?) { continue; }
                        }
                    }
                }
                let new = if let Some(values) = assignments {
                    let mut row = old.clone();
                    for (i,b) in values {
                        // Only the array base sees earlier assignments. Subscripts
                        // and values still read the old tuple and joined source.
                        let slot = row.get_mut(*i).ok_or_else(no_transaction)?;
                        if let Kind::Call(name,args) = &b.kind {
                            if name.starts_with("#ext#set") {
                                let mut parts = vec![slot.clone()];
                                for a in args.iter().skip(1) { parts.push(eval(&execution,a,&input,&[])?); }
                                *slot = scalar::apply(self,name,&parts,b.ty)?;
                                continue;
                            }
                        }
                        *slot = eval(&execution,b,&input,&[])?;
                    }
                    Some(row)
                } else { None };
                pending.push((tid,old,new,source.clone()));
                break;
            }
            Ok(true)
        };
        if table.view.is_some() {
            for (tid,row) in events.view_rows(self)? { collect(tid,row)?; }
        } else {
            plan.scan(self,table,calls,|tid,row| collect(Some(tid),row))?;
        }
        self.batch.get_mut().as_mut().ok_or_else(no_transaction)?.refresh_write()?;
        for (tid,old,new,source) in pending {
            events.joined(self,tid,Some(old),new,&source)?;
        }
        events.finish(self)
    }

    fn bind_delete(&self, s: &Delete) -> Result<Option<Bound>, SqlError> {
        let scope = self.dml_scope(&s.table,&s.from)?;
        let filter = match &s.filter {
            Some(e) => {
                let mut binder = Binder::query(self, Some(&scope), "WHERE");
                let b = binder.bind(e)?;
                let mut filter = binder.require_bool(b, "WHERE")?;
                access::fold(self,&mut filter);
                Some(filter)
            }
            None => None,
        };
        self.table_right(self.writable(&s.table.name)?,"delete",&[])?;
        Ok(filter)
    }

    fn delete(&mut self, s: &Delete) -> Result<QueryResult, SqlError> {
        self.delete_bound(s, &self.bind_delete(s)?)
    }

    fn delete_bound(&mut self, s: &Delete, filter: &Option<Bound>) -> Result<QueryResult, SqlError> {
        self.modify(&s.table,&s.from,filter,None,&[],&s.returning)
    }

    fn create_table(&mut self, s: &CreateTable) -> Result<QueryResult, SqlError> {
        let schema = self.creation_schema(&s.name)?;
        let name = s.name.name.clone();
        let exists = self.relation_exists(schema,&name);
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
            let mut column = self.make_column(schema,&name, c)?;
            column.not_null |= primary_key.contains(&i);
            columns.push(column);
        }
        if exists {
            return Err(SqlError::new(codes::DUPLICATE_TABLE, format!("relation \"{}\" already exists", name)));
        }
        for column in &columns {
            alter::validate_default(column)?;
        }

        let tx = self.batch.get_mut().as_mut().ok_or_else(no_transaction)?;
        let oid = if schema == temporary::TEMP { tx.temp.create()? } else { tx.create_relation()? };
        let key_name = s.key_name.clone().or_else(|| s.columns.iter().find_map(|c| c.key_name.clone()));
        let mut table = Table { generated:Vec::new(), rules: Vec::new(), view: None, schema, owner: self.sec().name(self.uid()).to_string(), comments: BTreeMap::new(), key_name, name: name.clone(), oid, columns, primary_key, indexes: Vec::new() };
        table.bind_generated()?;
        for (_,b) in &table.generated {
            if constraints::references(b).is_empty() { eval(&Execution::new(self),b,&[],&[])?; }
        }
        if !table.primary_key.is_empty() {
            self.primary(&mut table,s.primary_mode.or_else(|| s.columns.iter().find_map(|c| c.primary_mode)))?;
        }
        for c in &s.columns {
            if c.unique { self.unique(&mut table, c.unique_name.clone(), &[c.name.clone()],&c.options)?; }
        }
        for (constraint, ids, opts) in &s.unique { self.unique(&mut table, constraint.clone(), ids,opts)?; }
        for rule in s.columns.iter().flat_map(|c| c.constraints.iter()).chain(s.constraints.iter()) {
            self.add_rule(&mut table, rule, false)?;
        }
        table.save(self.batch.get_mut().as_mut().ok_or_else(no_transaction)?)?;
        self.tables.insert(table.key(), table);
        self.initial_acl(oid,"table",schema,self.uid())?;
        Ok(QueryResult::command(String::from("CREATE TABLE")))
    }

    fn drop_table(&mut self, s: &DropTable) -> Result<QueryResult, SqlError> {
        self.drop_relations(s,"table")
    }

    fn drop_relations(&mut self, s: &DropTable, kind: &str) -> Result<QueryResult, SqlError> {
        let mut result = QueryResult::command(format!("DROP {}",kind.to_ascii_uppercase()));
        self.drop_dependencies(s, &mut result)?;
        for name in &s.names {
            if let Some(schema) = &name.schema {
                if self.space_id(schema).is_none() {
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
            let schema = self.resolve_schema(name);
            namespace::allow(schema)?;
            match self.tables.remove(&namespace::key(schema,&name.name)) {
                Some(table) => {
                    if !self.sec().has(self.uid(),self.owner_id(schema),"usage") &&
                        !self.sec().has(self.uid(),self.owner_id(table.oid),"usage") {
                        return Err(roles::denied(format!("must be owner of {} {}",table.kind(),table.name)));
                    }
                    if table.kind() != kind { return Err(SqlError::new("42809",format!("\"{}\" is not a {}",table.name,kind))); }
                    self.dependents(&table,None,s.cascade,&mut result)?;
                    self.remove_acl(table.oid)?;
                    self.drop_owned_sequences(&table.key(),None)?;
                    self.remove_triggers(table.oid, None)?;
                    let tx = self.batch.get_mut().as_mut().ok_or_else(no_transaction)?;
                    let index_ids: Vec<u32> = table.indexes.iter().map(|i| i.oid).collect();
                    for index in table.indexes { tx.drop_relation(index.oid)?; }
                    tx.catalog_delete(table.oid)?;
                    tx.drop_relation(table.oid)?;
                    self.forget_statistics(table.oid,&index_ids)?;
                }
                None if self.relation_exists(schema,&name.name) => {
                    return Err(SqlError::new("42809", format!("\"{}\" is not a table", name.name)));
                }
                None => {
                    if s.if_exists {
                        result = result.with_notice(
                            "NOTICE",
                            SqlError::new(
                                codes::SUCCESSFUL_COMPLETION,
                                format!("{} \"{}\" does not exist, skipping",kind,name.name),
                            ),
                        );
                    } else {
                        return Err(SqlError::new(
                            codes::UNDEFINED_TABLE,
                            format!("{} \"{}\" does not exist",kind,name.name),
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

    #[test]
    fn object_boundaries() {
        let mut db = database("objects");
        assert!(run(&mut db,"create table src(id int primary key,n int); create view v as select id from src").is_ok());
        let err = run(&mut db,"alter table src drop column id").err();
        assert!(err.map_or(false,|e| e.code == "2BP01" && e.detail.as_deref() == Some("view v depends on column id of table src")));
        assert!(run(&mut db,"alter table src drop column n; insert into v values(1)").is_ok());
        assert!(run(&mut db,"create materialized view mv as select id from v; create unique index mv_key on mv(id)").is_ok());
        assert!(run(&mut db,"begin; delete from v; refresh materialized view concurrently mv; rollback").is_ok());
        assert!(rows(&mut db,"table mv") == vec![vec![s("1")]]);
        // ROLLBACK inside a batch starts a fresh implicit transaction.
        // Match ReadyForQuery before the independent session-local writes.
        assert!(db.end_batch(true).is_ok());
        assert!(run(&mut db,"create temp table src(id int primary key); insert into src values(2)").is_ok());
        assert!(rows(&mut db,"table v") == vec![vec![s("1")]]);
        assert!(run(&mut db,"begin; update src set id=3; rollback").is_ok());
        assert!(rows(&mut db,"select id from src where id=2") == vec![vec![s("2")]]);
        assert!(db.close().is_ok());
    }

    #[test]
    fn definer_path() {
        let mut db=database("definer_path");
        assert!(run(&mut db,"create role caller; create table private(i int);
            insert into private values (7); create schema trap authorization caller;
            create function fetch_private() returns int language sql security definer
            as 'select i from private'; create function pinned() returns int language sql
            security definer set search_path=pg_catalog,public as 'select i from private'").is_ok());
        assert!(rows(&mut db,"select fetch_private()")==vec![vec![s("7")]]);
        assert!(run(&mut db,"set role caller; create table trap.private(i int);
            insert into trap.private values(8); set search_path=trap,public").is_ok());
        assert!(code(&mut db,"select fetch_private()")=="42P01");
        assert!(rows(&mut db,"select pinned(),current_user")==vec![vec![s("7"),s("caller")]]);
        assert!(db.close().is_ok());
    }

    #[test]
    fn permission_boundaries() {
        let mut db=database("permissions");
        assert!(run(&mut db,"create role reader; create table private(i int, secret text);
            grant select(i) on private to reader; set role reader").is_ok());
        assert!(run(&mut db,"select i from private").is_ok());
        assert!(code(&mut db,"select i from private where secret='a'")=="42501");
        assert!(code(&mut db,"select * from pg_authid")=="42501");
        assert!(code(&mut db,"alter role reader with superuser")=="42501");
        assert!(run(&mut db,"reset role; revoke select(i) on private from reader; set role reader").is_ok());
        assert!(code(&mut db,"select i from private")=="42501");
        assert!(db.close().is_ok());
    }

    #[test]
    fn catalog_visibility_and_write_barrier() {
        let mut db = database("namespaces");
        let probe = "select relname from pg_class where relname='uncommitted'";
        assert!(run(&mut db,"begin; create schema work; create table work.uncommitted(i int)").is_ok());
        assert!(run(&mut db,probe).map_or(false,|r| r.rows.len()==1));
        assert!(run(&mut db,"rollback").is_ok());
        assert!(run(&mut db,probe).map_or(false,|r| r.rows.is_empty()));
        for stmt in ["delete from pg_catalog.pg_class", "truncate pg_class",
                     "insert into pg_namespace default values", "alter table pg_type add extra int",
                     "update information_schema.tables set table_name='lost'", "drop table pg_class"] {
            assert!(run(&mut db,stmt).err().map_or(false,|e| e.code=="42501"));
        }
        assert!(db.close().is_ok());
    }

    #[test]
    fn legacy_security() {
        let mut db=database("legacy_acl");
        assert!(run(&mut db,"create role guest; create table old_t(i int); create function old_f() returns text language sql security definer as 'select current_user::text'").is_ok());
        // Strip ACL records to simulate the pre-role catalog format.
        assert!(db.begin_batch().is_ok());
        let ids:Vec<_>=db.sec().acls.keys().copied().collect();
        assert!(ids.len()==2);
        for id in ids { assert!(db.remove_acl(id).is_ok()); }
        assert!(db.end_batch(true).is_ok());
        assert!(db.close().is_ok());
        for _ in 0..2 {
            let mut db=database("legacy_acl");
            assert!(db.sec().acls.len()==2 && db.sec().acls.values().all(|a|a.owner==10 && a.id!=0));
            assert!(run(&mut db,"set role guest").is_ok());
            assert!(run(&mut db,"select old_f()").err().map_or(false,|e|e.code=="42501"));
            assert!(db.close().is_ok());
        }
    }

    fn database(name: &str) -> Engine {
        let dir = match std::env::var("TEST_TMPDIR") {
            Ok(dir) => format!("{}/{}", dir, name),
            Err(_) => panic!("missing TEST_TMPDIR"),
        };
        match Engine::open(&dir, Options { frames: 2, ..Options::default() }) {
            Ok(e) => e,
            Err(e) => panic!("open failed: {:?}", e),
        }
    }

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

    /// Match the server reservation. The test harness itself may have a
    /// much smaller stack. Both paths must unwind and return the writer.
    #[test]
    fn recursion_budget() {
        let thread = std::thread::Builder::new().stack_size(SESSION_STACK).spawn(|| {
            let mut e = database("recursion_budget");
            e.session_stack();
            assert!(run(&mut e, "create function depth(n int) returns int language plpgsql as $$
                begin if n=0 then return 0; end if; return depth(n-1)+1; end $$").is_ok());
            assert!(run(&mut e, "create function sql_depth(n int) returns int language sql as $$
                select case when n=0 then 0 else sql_depth(n-1)+1 end $$").is_ok());
            for name in ["depth", "sql_depth"] {
                assert!(rows(&mut e, &format!("select {}(900)",name)) == vec![vec![s("900")]]);
                // Locate adjacent passing and failing depths without assuming
                // identical frame sizes across Rattle builds.
                let mut low = 900usize;
                let mut high = 8192usize;
                assert!(code(&mut e, &format!("select {}({})",name,high)) == "54001");
                while high.saturating_sub(low) > 1 {
                    let mid = low.saturating_add(high) / 2;
                    match run(&mut e, &format!("select {}({})",name,mid)) {
                        Ok(r) => {
                            assert!(r.rows == vec![vec![Some(mid.to_string())]]);
                            low = mid;
                        }
                        Err(err) => {
                            assert!(err.code == "54001" && err.message == "stack depth limit exceeded");
                            high = mid;
                        }
                    }
                }
                println!("{} depth {} passed, {} exceeded stack",name,low,high);
                assert!(rows(&mut e, &format!("select {}(1)",name)) == vec![vec![s("1")]]);
            }
            assert!(e.close().is_ok());
        });
        assert!(thread.map(|t| t.join().is_ok()).unwrap_or(false));
    }

    fn s(v: &str) -> Option<String> {
        Some(String::from(v))
    }

    #[test]
    fn create_insert_select() {
        let mut e = database("create_insert_select");
        assert!(run(&mut e, "CREATE TABLE t (id int PRIMARY KEY, name varchar(5), score float8)").is_ok());
        assert!(run(&mut e, "INSERT INTO t VALUES (2, 'bob', 1.5), (1, 'al', NULL)").map(|r| r.tag) == Ok(String::from("INSERT 0 2")));
        assert!(rows(&mut e, "SELECT id, name FROM t ORDER BY id") == vec![vec![s("1"), s("al")], vec![s("2"), s("bob")]]);
        assert!(rows(&mut e, "SELECT count(*), sum(id), max(name) FROM t") == vec![vec![s("2"), s("3"), s("bob")]]);
        assert!(rows(&mut e, "SELECT name FROM t WHERE score IS NULL") == vec![vec![s("al")]]);
        assert!(rows(&mut e, "SELECT id FROM t ORDER BY score DESC LIMIT 1") == vec![vec![s("1")]]);
    }

    #[test]
    fn constraint_errors_leave_no_trace() {
        let mut e = database("constraint_errors_leave_no_trace");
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
        let mut e = database("batch_rolls_back");
        assert!(run(&mut e, "CREATE TABLE t (id int)").is_ok());
        assert!(e.begin_batch().is_ok());
        assert!(run(&mut e, "INSERT INTO t VALUES (1); DROP TABLE t; CREATE TABLE t (x text)").is_ok());
        assert!(e.end_batch(false).is_ok());
        assert!(rows(&mut e, "SELECT * FROM t") == Vec::<Vec<Option<String>>>::new());
        assert!(code(&mut e, "SELECT x FROM t") == codes::UNDEFINED_COLUMN);
    }

    #[test]
    fn stored_immutability() {
        let mut e = database("stored_immutability");
        assert!(run(&mut e,"CREATE TABLE events(t timestamptz, label text)").is_ok());
        assert!(code(&mut e,"CREATE INDEX local_day ON events ((t::date))") == "42P17");
        assert!(code(&mut e,"CREATE INDEX sample ON events(label) WHERE random() < 0.1") == "42P17");
        assert!(code(&mut e,"ALTER TABLE events ADD COLUMN d date GENERATED ALWAYS AS (t::date) STORED") == "42P17");
        assert!(run(&mut e,"CREATE INDEX event_label ON events (lower(label)) WHERE t IS NULL").is_ok());
    }

    #[test]
    fn binding_errors() {
        let mut e = database("binding_errors");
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
        let mut e = database("groups_and_having");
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
        let mut e = database("joins_keep_qualified_slots");
        assert!(run(&mut e, "CREATE TABLE a(i int); CREATE TABLE b(i int); INSERT INTO a VALUES(1),(2); INSERT INTO b VALUES(2),(3)").is_ok());
        assert!(rows(&mut e, "SELECT *,a.i,b.i FROM a NATURAL FULL JOIN b ORDER BY 1")
            == vec![vec![s("1"),s("1"),None],vec![s("2"),s("2"),s("2")],vec![s("3"),None,s("3")]]);
        assert!(rows(&mut e, "SELECT count(*) FROM a x(j), b WHERE x.j=b.i") == vec![vec![s("1")]]);
        assert!(code(&mut e, "SELECT i FROM a CROSS JOIN b") == "42702");
        assert!(code(&mut e, "SELECT b.* FROM b t") == "42P01");
    }

    #[test]
    fn distinct_before_limit() {
        let mut e = database("distinct_before_limit");
        assert!(run(&mut e, "CREATE TABLE d(i int,j int); INSERT INTO d VALUES(1,1),(1,2),(2,1)").is_ok());
        assert!(rows(&mut e, "SELECT DISTINCT i FROM d ORDER BY 1 LIMIT 1 OFFSET 1") == vec![vec![s("2")]]);
        assert!(rows(&mut e, "SELECT DISTINCT ON (i) j FROM d ORDER BY i,j DESC") == vec![vec![s("2")],vec![s("1")]]);
        assert!(code(&mut e, "SELECT DISTINCT ON (i) * FROM d ORDER BY j") == "42P10");
    }

    #[test]
    fn subqueries_and_nulls() {
        let mut e = database("subqueries_and_nulls");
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
        let mut e = database("set_types_and_multiplicity");
        assert!(rows(&mut e, "SELECT '1' UNION ALL SELECT 1 EXCEPT ALL SELECT 1") == vec![vec![s("1")]]);
        assert!(rows(&mut e, "SELECT 1 UNION SELECT 2 INTERSECT SELECT 3") == vec![vec![s("1")]]);
        assert!(code(&mut e, "SELECT NULL UNION SELECT NULL UNION SELECT 1") == "42804");
        assert!(code(&mut e, "SELECT 1 AS x UNION SELECT 2 ORDER BY x+1") == "0A000");
    }

    #[test]
    fn cte_scope() {
        let mut e = database("cte_scope");
        assert!(rows(&mut e, "WITH q(n) AS (SELECT 1 UNION ALL SELECT 2) SELECT count(*) FROM q a,q b")
            == vec![vec![s("4")]]);
        assert!(rows(&mut e, "WITH q AS (SELECT 1/0) SELECT 42") == vec![vec![s("42")]]);
        assert!(code(&mut e, "WITH q AS (SELECT 1), q AS (SELECT 2) SELECT * FROM q") == "42712");
    }

    #[test]
    fn alter_and_truncate_undo() {
        let mut e = database("alter_and_truncate_undo");
        assert!(run(&mut e, "CREATE TABLE a(i int) WITH(fillfactor=75); INSERT INTO a VALUES(1),(1)").is_ok());
        assert!(code(&mut e, "ALTER TABLE a ADD PRIMARY KEY(i)") == "23505");
        assert!(e.begin_batch().is_ok());
        assert!(run(&mut e, "ALTER TABLE a ADD c char(3) DEFAULT 'x'; ALTER TABLE a RENAME c TO d").is_ok());
        assert!(rows(&mut e, "SELECT d,length(d) FROM a LIMIT 1") == vec![vec![s("x  "),s("1")]]);
        assert!(run(&mut e, "ALTER TABLE a DROP COLUMN i; TRUNCATE a").is_ok());
        assert!(e.end_batch(false).is_ok());
        assert!(rows(&mut e, "SELECT count(i) FROM a") == vec![vec![s("2")]]);
        assert!(run(&mut e, "VACUUM ANALYZE a; ANALYZE a").is_ok());
    }

    #[test]
    fn string_functions() {
        let mut e = database("string_functions");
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
    fn indexed_join_and_target_plans() {
        let mut e = database("paths");
        assert!(run(&mut e, "CREATE TABLE a(i int); CREATE TABLE b(i int PRIMARY KEY,j int);
            INSERT INTO a VALUES (1),(NULL),(4); INSERT INTO b VALUES(1,8),(2,9)").is_ok());
        let plan = rows(&mut e, "EXPLAIN SELECT * FROM a JOIN b ON a.i=b.i");
        assert!(plan.contains(&vec![s("  ->  Index Scan using b_pkey on b")]));
        assert!(rows(&mut e, "SELECT j FROM a LEFT JOIN b USING(i) ORDER BY j")
            == vec![vec![s("8")], vec![None], vec![None]]);
        assert!(rows(&mut e, "EXPLAIN UPDATE b SET i=i+10 WHERE i>=1")
            .contains(&vec![s("  ->  Index Scan using b_pkey on b")]));
        assert!(rows(&mut e, "EXPLAIN DELETE FROM b WHERE i=1")
            .contains(&vec![s("        Index Cond: (i = 1)")]));
        assert!(rows(&mut e, "EXPLAIN SELECT i FROM b ORDER BY i DESC LIMIT 1")
            .contains(&vec![s("  ->  Index Scan Backward using b_pkey on b")]));
        assert!(run(&mut e, "UPDATE b SET i=i+10 WHERE i>=1").is_ok());
        assert!(rows(&mut e, "SELECT i FROM b WHERE i IN (NULL,11,11,12) ORDER BY i")
            == vec![vec![s("11")], vec![s("12")]]);
        assert!(rows(&mut e, "SELECT i FROM b WHERE i>=1 AND EXISTS (SELECT j FROM b x WHERE x.i=11) ORDER BY i LIMIT 1")
            == vec![vec![s("11")]]);
    }

    #[test]
    fn math_functions() {
        let mut e = database("math_functions");
        assert!(rows(&mut e, "SELECT round(2.5),round(2.5::float8),trunc(-129.9,-1),ceil(-1.5),floor(-1.1),sign(-1.0)")
            == vec![vec![s("3"),s("2"),s("-120"),s("-1"),s("-2"),s("-1")]]);
        assert!(rows(&mut e, "SELECT sqrt(4),power(2,3),div(-7,2),mod(1.20,0.5)")
            == vec![vec![s("2"),s("8"),s("-3"),s("0.20")]]);
        assert!(code(&mut e, "SELECT sqrt(-1)") == "2201F");
        assert!(code(&mut e, "SELECT round(1::float8,2)") == "42883");
    }
}
