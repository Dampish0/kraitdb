//! What a drop leaves behind in stored definitions, across restarts, and the
//! details and hints that the e2e runner doesn't compare.
use engine::Engine;
use types::SqlError;

fn open(name: &str) -> Engine {
    let path = match std::env::var("TEST_TMPDIR") {
        Ok(d) => format!("{}/{}", d, name),
        Err(_) => panic!("missing TEST_TMPDIR"),
    };
    match Engine::open(&path, store::Options { frames: 4, ..store::Options::default() }) {
        Ok(e) => e,
        Err(e) => panic!("open failed: {:?}", e),
    }
}

fn run(db: &mut Engine, text: &str) -> Result<Vec<String>, SqlError> {
    let mut rows = Vec::new();
    for s in &sql::parse(text)? {
        rows = db.execute(s)?.rows.iter().map(|r| r.iter().map(|v| v.clone().unwrap_or_else(|| "NULL".to_string()))
            .collect::<Vec<_>>().join("|")).collect();
    }
    Ok(rows)
}

fn ok(db: &mut Engine, text: &str) -> Vec<String> {
    match run(db, text) {
        Ok(rows) => rows,
        Err(e) => panic!("{} failed: {} {}", text, e.code, e.message),
    }
}

/// The SQLSTATE, detail and hint of the error `text` raises.
fn refused(db: &mut Engine, text: &str) -> (&'static str, String, String) {
    match run(db, text) {
        Ok(_) => panic!("{} succeeded", text),
        Err(e) => (e.code, e.detail.unwrap_or_default(), e.hint.unwrap_or_default()),
    }
}

#[test]
fn cascade_survives_restart() {
    let mut db = open("sequence_cascade");
    ok(&mut db, "create sequence s; create sequence c; create sequence d; create sequence p");
    ok(&mut db, "create table t(k int, a int default nextval('s') check (a <> 's'::regclass::oid::int))");
    ok(&mut db, "create domain dc as int check (value > 'c'::regclass::oid::int)");
    ok(&mut db, "create domain dd as int default nextval('d')");
    ok(&mut db, "create table u(k int, x dc, y dd)");
    ok(&mut db, "create policy pol on t using (k > nextval('p'))");
    assert!(refused(&mut db, "drop sequence s") == ("2BP01",
        "default value for column a of table t depends on sequence s\nconstraint t_a_check on table t depends on sequence s".to_string(),
        "Use DROP ... CASCADE to drop the dependent objects too.".to_string()));
    assert!(refused(&mut db, "drop sequence d").1
        == "type dd depends on sequence d\ncolumn y of table u depends on type dd");
    ok(&mut db, "drop sequence s, c, d, p cascade");
    drop(db);
    let mut db = open("sequence_cascade");
    ok(&mut db, "insert into t(k) values (1); insert into u values (1, -5)");
    assert!(ok(&mut db, "select k, a from t") == vec!["1|NULL"]);
    assert!(ok(&mut db, "select * from u") == vec!["1|-5"]);
    assert!(refused(&mut db, "drop policy pol on t").0 == "42704");
}

/// A temporary sequence that a permanent default names doesn't outlive the
/// server, so loading the database drops the default.
#[test]
fn abandoned_temporary_reference_is_dropped_on_load() {
    let mut db = open("sequence_temporary");
    ok(&mut db, "create temp sequence s");
    ok(&mut db, "create table t(k int, a int default nextval('s'), b int default 7)");
    drop(db);
    let mut db = open("sequence_temporary");
    ok(&mut db, "insert into t(k) values (1)");
    assert!(ok(&mut db, "select * from t") == vec!["1|NULL|7"]);
}

/// Older versions could leave a default that names a sequence that's gone;
/// such a database still opens, and the default can be replaced.
#[test]
fn broken_default_still_opens() {
    let mut db = open("sequence_broken");
    ok(&mut db, "create table t(k int, a int default nextval('999999'))");
    drop(db);
    let mut db = open("sequence_broken");
    assert!(run(&mut db, "insert into t(k) values (1)").is_err());
    ok(&mut db, "alter table t alter a drop default; insert into t(k) values (2)");
    assert!(ok(&mut db, "select * from t") == vec!["2|NULL"]);
}

#[test]
fn builtin_domain_columns_survive_restart() {
    let mut db = open("builtin_domains");
    ok(&mut db, "create table t(id oid primary key, n name, r regclass, a oid[], b name[])");
    ok(&mut db, "insert into t values ('4294967295', 'first', 't', '{1,2}', '{x,y}'), (7, 'second', 'pg_class', null, null)");
    drop(db);
    let mut db = open("builtin_domains");
    assert!(ok(&mut db, "select id, n, r, a, b from t order by id")
        == vec!["7|second|pg_class|NULL|NULL", "4294967295|first|t|{1,2}|{x,y}"]);
    assert!(refused(&mut db, "insert into t(id) values (4294967296)").0 == "22003");
    assert!(ok(&mut db, "select format_type(atttypid, atttypmod) from pg_attribute where attrelid = 't'::regclass and attnum > 0 order by attnum")
        == vec!["oid", "name", "regclass", "oid[]", "name[]"]);
}
