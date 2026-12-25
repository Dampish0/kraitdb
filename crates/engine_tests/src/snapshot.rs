use engine::{Engine, QueryResult};
use store::{Budget, Options};
use types::SqlError;

fn run(db: &mut Engine, text: &str) -> Result<QueryResult,SqlError> {
    let mut last = Err(SqlError::new("XX000", "no statement".to_string()));
    for s in sql::parse(text)? {
        last = db.execute(&s);
        if last.is_err() { return last; }
    }
    last
}

fn count(db: &mut Engine) -> Vec<Vec<Option<String>>> {
    match run(db, "select count(*) from t") { Ok(r) => r.rows, Err(e) => panic!("{:?}", e) }
}

/// A handler that swallows a denied reader write must not turn the
/// skipped write into a successful statement.
#[test]
fn caught_reader_write_is_void() {
    let dir = match std::env::var("TEST_TMPDIR") {
        Ok(d) => format!("{}/caught_reader_write", d),
        Err(_) => panic!("missing TEST_TMPDIR"),
    };
    let mut db = match Engine::open(&dir, Options { frames: 2, ..Options::default() }) {
        Ok(e) => e,
        Err(e) => panic!("open failed: {:?}", e),
    };
    assert!(run(&mut db, "create table t(i int); create function f() returns int language plpgsql as \
        $$ begin insert into t values (1); return 1; exception when others then return 0; end $$").is_ok());
    let budget = Budget::new(1 << 24);
    assert!(db.begin_batch().is_ok());
    let image = match db.candidate(None,&budget,1,1) { Ok(Some(i)) => i, _ => panic!("no image") };
    assert!(db.end_batch(true).is_ok());
    assert!(db.pin(image).is_ok());
    let select = match sql::parse("select f()") { Ok(s) => s, Err(e) => panic!("{:?}", e) };
    let Some(stmt) = select.first() else { panic!("no statement") };
    assert!(db.execute(stmt).err().map_or(false, |e| e.code == "25006"));
    assert!(db.snapshot_denied());
    assert!(db.end_batch(false).is_ok());
    assert!(!db.snapshot_denied());
    assert!(count(&mut db) == vec![vec![Some("0".to_string())]]);
    assert!(run(&mut db, "select f()").is_ok());
    assert!(count(&mut db) == vec![vec![Some("1".to_string())]]);
}

#[test]
fn effects_follow_routines_views_and_domains() {
    let dir = match std::env::var("TEST_TMPDIR") {
        Ok(d) => format!("{}/effects_follow", d),
        Err(_) => panic!("missing TEST_TMPDIR"),
    };
    let mut db = match Engine::open(&dir, Options { frames: 2, ..Options::default() }) {
        Ok(e) => e,
        Err(e) => panic!("open failed: {:?}", e),
    };
    assert!(run(&mut db, "create table t(i int); create sequence s; \
        create function g(x int) returns boolean language sql as $$ select nextval('s') > 0 $$; \
        create function pure(x int) returns int language sql as $$ select x + 1 $$; \
        create function outer_call() returns boolean language sql as $$ select g(1) $$; \
        create domain d as int check (nextval('s') > 0); \
        create view v as select 1::d as x; create view w as select i as comment from t").is_ok());
    let effects = db.schema().effects();
    for safe in ["select i from t", "select pure(i) from t", "select * from w", "select 1::int",
        "select i as comment from t", "select \"call\", t.cluster from t", "with copy as (select 1) select * from copy",
        "explain (costs off) select i as comment from t", "explain verbose select i as comment from t"] {
        assert!(effects.read_safe(safe));
    }
    for private in ["insert into t(comment) values (1)", "update t set call = 1", "select comment from t for update",
        "explain analyze insert into t(comment) values (1)", "with x as (delete from t returning comment) select * from x",
        "lock t", "copy t(comment) from stdin"] {
        assert!(!effects.read_safe(private));
        assert!(effects.private_safe(private));
    }
    for serialized in ["select g(1) as comment", "insert into t(comment) select 1::d", "explain analyze execute p"] {
        assert!(!effects.private_safe(serialized));
    }
    for unsafe_text in ["", " ", "select g(1)", "select outer_call()", "select 1::d", "select * from v",
        "lock t", "select i from t for share", "refresh materialized view w", "comment on table t is 'x'",
        "vacuum", "analyze t", "select 'unterminated"] {
        assert!(!effects.read_safe(unsafe_text));
    }
}
