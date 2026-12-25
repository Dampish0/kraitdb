//! Extensions outside `public` across a reopen of the directory.

use engine::{Engine, QueryResult};
use types::SqlError;

fn run(db: &mut Engine, text: &str) -> Result<QueryResult, SqlError> {
    let mut last = Err(SqlError::new("XX000", "no statement".to_string()));
    for s in &sql::parse(text)? {
        last = db.execute(s);
        if last.is_err() { return last; }
    }
    last
}

fn rows(db: &mut Engine, text: &str) -> Vec<String> {
    match run(db, text) {
        Ok(r) => r.rows.iter().map(|r| r.iter().map(|v| v.clone().unwrap_or_else(|| "NULL".to_string()))
            .collect::<Vec<_>>().join("|")).collect(),
        Err(e) => panic!("{} failed: {} {}", text, e.code, e.message),
    }
}

fn open(path: &str) -> Engine {
    match Engine::open(path, store::Options { frames: 16, ..store::Options::default() }) {
        Ok(e) => e,
        Err(e) => panic!("open failed: {:?}", e),
    }
}

/// The schema of an extension is read back, and with it the row types of
/// tablefunc and what a view over it was written against.
#[test]
fn placed_extensions_reopen() {
    let path = match std::env::var("TEST_TMPDIR") {
        Ok(d) => format!("{}/placed_extensions", d),
        Err(_) => panic!("missing TEST_TMPDIR"),
    };
    {
        let mut db = open(&path);
        rows(&mut db, "create schema xs; create schema ys");
        rows(&mut db, "create extension tablefunc schema xs; create extension citext schema xs");
        rows(&mut db, "create table t (a xs.citext); insert into t values ('A')");
        rows(&mut db, "create view v as select * from xs.crosstab2('select 1::text,2,3::text')");
        rows(&mut db, "alter extension citext set schema ys");
    }
    let mut db = open(&path);
    let placed = "select extname, nspname from pg_extension e join pg_namespace n on n.oid = extnamespace \
        where extname <> 'plpgsql' order by 1";
    assert!(rows(&mut db, placed) == vec!["citext|ys", "tablefunc|xs"]);
    assert!(rows(&mut db, "select row_name, category_1 from v") == vec!["1|3"]);
    assert!(rows(&mut db, "select pg_typeof(a) from t") == vec!["ys.citext"]);
    assert!(run(&mut db, "select 'a'::citext").err().map_or("", |e| e.code) == "42704");
    assert!(rows(&mut db, "select pg_typeof(x) from xs.crosstab2('select 1::text,2,3::text') x")
        == vec!["xs.tablefunc_crosstab_2"]);
    // Back in public, no record is left to read.
    rows(&mut db, "alter extension citext set schema public");
    drop(db);
    let mut db = open(&path);
    assert!(rows(&mut db, placed) == vec!["citext|public", "tablefunc|xs"]);
}
