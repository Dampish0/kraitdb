//! Stored routines with options, rewritten text and polymorphic or copied
//! types are the same after a restart.
use engine::Engine;
use types::SqlError;

fn run(db: &mut Engine, text: &str) -> Result<(), SqlError> {
    for statement in sql::parse(text)? { db.execute(&statement)?; }
    Ok(())
}

/// The first row of a query, its values joined with `|`.
fn row(db: &mut Engine, text: &str) -> String {
    let r = db.execute(sql::parse(text).unwrap().first().unwrap()).unwrap();
    r.rows.first().unwrap().iter().map(|v| v.clone().unwrap_or_default()).collect::<Vec<_>>().join("|")
}

#[test]
fn routines_survive_a_restart() {
    let dir = format!("{}/routines", std::env::var("TEST_TMPDIR").unwrap());
    let mut db = Engine::open(&dir, store::Options::default()).unwrap();
    run(&mut db, "create table t(id int, name text);
        create function zone() returns text language sql set timezone = 'UTC' as 'select current_setting(''timezone'')';
        create function same(x anyelement) returns anyarray language plpgsql as 'begin return array[x]; end';
        create function copied(x t.id%type, y t.name%type) returns t.id%type language sql as 'select x';
        create function old_name(a int, b int default 2) returns int language sql as 'select a * 10 + b';
        alter function old_name(int, int) rename to renamed;
        alter function renamed(int, int) set search_path = public stable cost 5;
        create view v as select renamed(b => 3, a => 4) as n;
        set check_function_bodies = off;
        create function broken() returns int language plpgsql as 'begin loop end';").unwrap();
    db.close().unwrap();
    let mut db = Engine::open(&dir, store::Options::default()).unwrap();
    assert!(row(&mut db, "select zone(), same(7), copied(3, 'x'), renamed(1)") == "UTC|{7}|3|12");
    assert!(row(&mut db, "select n from v") == "43");
    assert!(row(&mut db, "select count(*) from pg_proc where proname = 'renamed' and provolatile = 's' and procost = 5") == "1");
    let broken = run(&mut db, "select broken()");
    assert!(broken.err().map_or(false, |e| e.code == "42601"));
    db.close().unwrap();
}

#[test]
fn range_types_survive_a_restart() {
    let dir = format!("{}/ranges", std::env::var("TEST_TMPDIR").unwrap());
    let mut db = Engine::open(&dir, store::Options::default()).unwrap();
    run(&mut db, "create type mood as enum ('sad', 'happy');
        create type moodrange as range (subtype = mood);
        create type fr as range (subtype = float8, subtype_diff = float8mi);
        create schema s;
        alter type fr set schema s;
        create table t(id int primary key, r s.fr unique, m fr_multirange, x moodrange[],
            d s.fr default s.fr(1, 2),
            check (r <@ s.fr(0, 100)));
        insert into t(id, r, m, x) values (1, '[1,5)', '{[1,2),[3,4)}', '{\"[sad,happy]\"}')").unwrap();
    db.close().unwrap();
    let mut db = Engine::open(&dir, store::Options::default()).unwrap();
    assert!(row(&mut db, "select r, m, x, d from t") == "[1,5)|{[1,2),[3,4)}|{\"[sad,happy]\"}|[1,2)");
    run(&mut db, "insert into t(id, r) values (7, '[2,3)')").unwrap();
    assert!(row(&mut db, "select d from t where id = 7") == "[1,2)");
    // Undoing the row needs the index's keys, which are of a user's type.
    assert!(run(&mut db, "insert into t(id, r) values (8, '[1,5)')").err().map_or(false, |e| e.code == "23505"));
    assert!(row(&mut db, "select count(*) from t") == "2");
    assert!(run(&mut db, "insert into t(id, r) values (9, '[1,500)')").err().map_or(false, |e| e.code == "23514"));
    assert!(row(&mut db, "select count(*) from pg_range where rngtypid::regtype::text in ('s.fr', 'moodrange')") == "2");
    run(&mut db, "drop table t; drop type s.fr; drop type mood cascade").unwrap();
    db.close().unwrap();
    let mut db = Engine::open(&dir, store::Options::default()).unwrap();
    assert!(row(&mut db, "select count(*) from pg_type where typtype in ('r', 'm') and typnamespace <> 11") == "0");
    db.close().unwrap();
}
