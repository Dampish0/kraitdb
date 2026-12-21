//! SQL execution over a single durable store transaction. A Query message
//! commits as a unit unless SQL ends it or BEGIN extends it across messages.

mod dispatch;
mod dml;
mod lifecycle;
mod tables;
mod visibility;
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

fn format_row(values: &[Value], settings: &Settings) -> Vec<Option<String>> {
    values.iter().map(|v| settings.format(v)).collect()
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
