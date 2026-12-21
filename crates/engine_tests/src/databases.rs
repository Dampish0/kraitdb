use engine::{Engine, QueryResult};
use types::SqlError;

/// The connected database, as the server passes it to the parser.
fn name(db: &mut Engine) -> String {
    let stmts = sql::parse("select current_database()").unwrap_or_default();
    stmts.first().and_then(|s| db.execute(s).ok()).and_then(|r| r.rows.into_iter().flatten().next().flatten()).unwrap_or_default()
}

fn database_id(db: &mut Engine, name: &str) -> Result<u32, SqlError> {
    let r = run(db, &format!("select oid from pg_database where datname = '{}'", name))?;
    r.rows.into_iter().flatten().next().flatten().and_then(|s| s.parse().ok())
        .ok_or_else(|| SqlError::new("3D000", "no such database".to_string()))
}

fn run(db: &mut Engine, text: &str) -> Result<QueryResult, SqlError> {
    let mut last = Err(SqlError::new("XX000", "no statement".to_string()));
    let current = name(db);
    for s in &sql::parse_in(text, Some(&current))? {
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

fn code(db: &mut Engine, text: &str) -> &'static str {
    run(db, text).err().map_or("", |e| e.code)
}

fn dir(name: &str) -> String {
    match std::env::var("TEST_TMPDIR") {
        Ok(d) => format!("{}/{}", d, name),
        Err(_) => panic!("missing TEST_TMPDIR"),
    }
}

fn open(path: &str) -> Engine {
    match Engine::open(path, store::Options { frames: 4, ..store::Options::default() }) {
        Ok(e) => e,
        Err(e) => panic!("open failed: {:?}", e),
    }
}

fn space(db: &Engine, id: u32) -> Engine {
    let store = match db.store() { Ok(s) => s.in_space(id), Err(e) => panic!("{:?}", e) };
    match Engine::from_store(store, None) {
        Ok(e) => e,
        Err(e) => panic!("open space failed: {:?}", e),
    }
}

/// A fresh cluster has the four PostgreSQL databases; a copy carries
/// the template's rows and nothing else; drop removes only its own.
#[test]
fn create_copy_alter_drop() {
    let path = dir("databases_lifecycle");
    let mut db = open(&path);
    assert!(rows(&mut db, "select oid, datname, datistemplate, datallowconn from pg_database order by oid")
        == vec!["1|template1|t|t", "4|template0|t|f", "5|postgres|f|t", "16384|rattledb|f|t"]);
    assert!(rows(&mut db, "select current_database()") == vec!["postgres"]);
    // Fill a template, then copy it.
    assert!(code(&mut db, "create database tpl is_template true") == "");
    let tpl = match database_id(&mut db, "tpl") { Ok(id) => id, Err(e) => panic!("{:?}", e) };
    {
        let mut t = space(&db, tpl);
        assert!(rows(&mut t, "select current_database()") == vec!["tpl"]);
        assert!(code(&mut t, "create table seed(k int primary key, v text)") == "");
        assert!(code(&mut t, "insert into seed values (1,'one'),(2,'two')") == "");
        // PostgreSQL checks the template flag before the open database.
        assert!(code(&mut t, "drop database tpl") == "42809");
    }
    assert!(code(&mut db, "create database copy template tpl") == "");
    let copy = match database_id(&mut db, "copy") { Ok(id) => id, Err(e) => panic!("{:?}", e) };
    {
        let mut c = space(&db, copy);
        assert!(rows(&mut c, "select k, v from seed order by k") == vec!["1|one", "2|two"]);
        assert!(code(&mut c, "insert into seed values (3,'three')") == "");
        assert!(code(&mut c, "select * from tpl.public.seed") == "0A000");
        assert!(rows(&mut c, "select count(*) from copy.public.seed") == vec!["3"]);
    }
    {
        let mut t = space(&db, tpl);
        assert!(rows(&mut t, "select count(*) from seed") == vec!["2"]);
    }
    assert!(code(&mut db, "select * from seed") == "42P01");
    // Cluster-wide rows are visible everywhere.
    assert!(code(&mut db, "create role reader login") == "");
    assert!(code(&mut db, "alter database copy set search_path = a, b") == "");
    assert!(code(&mut db, "alter role reader in database copy set extra_float_digits = 2") == "");
    assert!(code(&mut db, "grant connect on database copy to reader") == "");
    {
        let mut c = space(&db, copy);
        assert!(rows(&mut c, "select rolname from pg_roles where rolname = 'reader'") == vec!["reader"]);
        assert!(rows(&mut c, "select count(*) from pg_db_role_setting") == vec!["2"]);
    }
    assert!(code(&mut db, "alter database copy rename to copied") == "");
    assert!(code(&mut db, "alter database postgres rename to x") == "0A000");
    assert!(code(&mut db, "drop database tpl") == "42809");
    assert!(code(&mut db, "drop database postgres") == "55006");
    assert!(code(&mut db, "begin") == "");
    assert!(code(&mut db, "drop database copied") == "25001");
    assert!(code(&mut db, "rollback") == "");
    // ROLLBACK leaves a fresh batch open, as for a multi-statement
    // Query; the server ends it, so does the test.
    assert!(db.end_batch(true).is_ok());
    assert!(code(&mut db, "drop database copied") == "");
    assert!(code(&mut db, "drop database copied") == "3D000");
    assert!(rows(&mut db, "select count(*) from pg_db_role_setting") == vec!["0"]);
    assert!(db.close().is_ok());
    // Reopen: entries persist, the template keeps its rows.
    let mut db = open(&path);
    let names = rows(&mut db, "select oid, datname from pg_database order by oid");
    if names.len() != 5 { panic!("after reopen: {}", names.join(",")); }
    assert!(names.iter().map(|r| r.split('|').nth(1).unwrap_or("").to_string()).collect::<Vec<_>>()
        == vec!["template1", "template0", "postgres", "rattledb", "tpl"]);
    {
        let mut t = space(&db, tpl);
        assert!(rows(&mut t, "select count(*) from seed") == vec!["2"]);
    }
    assert!(db.close().is_ok());
}

/// DROP ROLE sees what the role owns or may use in other databases,
/// as PostgreSQL's shared dependencies do.
#[test]
fn drop_role_checks_other_databases() {
    let path = dir("databases_drop_role");
    let mut db = open(&path);
    assert!(code(&mut db, "create role depper") == "");
    assert!(code(&mut db, "create database depdb") == "");
    let id = match database_id(&mut db, "depdb") { Ok(id) => id, Err(e) => panic!("{:?}", e) };
    {
        let mut d = space(&db, id);
        assert!(code(&mut d, "create table dt(i int)") == "");
        assert!(code(&mut d, "alter table dt owner to depper") == "");
        assert!(code(&mut d, "create table dt2(i int)") == "");
        assert!(code(&mut d, "grant select on dt2 to depper") == "");
    }
    let detail = match run(&mut db, "drop role depper") {
        Err(e) => { assert!(e.code == "2BP01"); e.detail.unwrap_or_default() }
        Ok(_) => panic!("drop role succeeded"),
    };
    assert!(detail == "2 objects in database depdb");
    {
        let mut d = space(&db, id);
        assert!(code(&mut d, "drop table dt") == "");
    }
    let detail = run(&mut db, "drop role depper").err().and_then(|e| e.detail).unwrap_or_default();
    assert!(detail == "1 object in database depdb");
    {
        let mut d = space(&db, id);
        assert!(code(&mut d, "revoke select on dt2 from depper") == "");
    }
    assert!(code(&mut db, "drop role depper") == "");
    assert!(db.close().is_ok());
}
