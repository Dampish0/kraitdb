//! Cursor errors that the recorded SQL cases can't compare.
use engine::{Engine, QueryResult};
use store::Options;
use types::{codes, SqlError};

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
    let mut last = Err(SqlError::new(codes::INTERNAL_ERROR, String::from("no statement")));
    for statement in &sql::parse(text)? {
        last = Ok(engine.execute(statement)?);
    }
    last
}

/// PostgreSQL reports these when it compiles the block, with a position into
/// the body; here they are raised when the statement runs, without one.
#[test]
fn plpgsql_cursor_mistakes() {
    let mut db = database("cursor_mistakes");
    for (body, code, message) in [
        ("declare c cursor (p int) for select p; begin open c; end", "42601", "cursor \"c\" has arguments"),
        ("declare c cursor for select 1; begin open c(1); end", "42601", "cursor \"c\" has no arguments"),
        ("declare c cursor (p int) for select p; begin open c(1, 2); end", "42601", "too many arguments for cursor \"c\""),
        ("declare c cursor (p int) for select p; begin open c(q := 1); end", "42601", "cursor \"c\" has no argument named \"q\""),
        ("declare c cursor (p int, r int) for select p; begin open c(p := 1, p => 2); end", "42601",
         "value for parameter \"p\" of cursor \"c\" specified more than once"),
        ("declare c cursor for select 1; x int; begin fetch all from c into x; end", "0A000", "FETCH statement cannot return multiple rows"),
        ("declare x int; begin open x for select 1; end", "42804", "variable \"x\" must be of type cursor or refcursor"),
        ("begin close nosuch; end", "42601", "\"nosuch\" is not a known variable"),
    ] {
        let result = run(&mut db, &format!("do $$ {} $$", body)).err();
        assert!(result.map_or(false, |e| e.code == code && e.message == message));
    }
    assert!(db.close().is_ok());
}

/// A cursor `WITH HOLD` outlives its transaction, temporary rows and all.
#[test]
fn held_cursor_outlives_its_rows() {
    let mut db = database("cursor_hold");
    assert!(run(&mut db, "create temp table gone(i int) on commit drop; select 1").is_ok());
    assert!(run(&mut db, "begin; create temp table t(i int) on commit drop; insert into t values (1),(2); \
        declare h cursor with hold for select i from t order by i; commit").is_ok());
    assert!(run(&mut db, "fetch all h").map_or(false, |r| r.rows.len() == 2 && r.tag == "FETCH 2"));
    assert!(run(&mut db, "update pg_cursors set name='x'").is_err());
    // The table went with its transaction; the cursor did not.
    assert!(run(&mut db, "delete from gone where current of h").err().map_or(false, |e| e.code == "42P01"));
    assert!(db.close().is_ok());
}
