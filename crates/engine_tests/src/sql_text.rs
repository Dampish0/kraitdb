use engine::{Engine, QueryResult, SESSION_STACK};
use store::Options;
use types::{codes, SqlError};

/// The catalog tag of an object's ACL record.
const ACL: u8 = 142;

/// Delete every ACL record; returns how many there were.
fn strip_acls(db: &Engine) -> Result<usize,SqlError> {
    let mut tx = db.store()?.begin()?;
    let mut n = 0;
    for (id,record) in tx.catalog_scan()? {
        if record.first()==Some(&ACL) { tx.catalog_delete(id)?; n += 1; }
    }
    tx.commit()?;
    Ok(n)
}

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
fn merge_plans_and_index_probe() {
    let mut e = database("merge_plans");
    assert!(run(&mut e, "CREATE TABLE a(i int,j int); CREATE TABLE b(i int PRIMARY KEY,j int);
        INSERT INTO a VALUES (1,10),(NULL,0),(4,40); INSERT INTO b VALUES(1,8),(2,9)").is_ok());
    let plan = rows(&mut e, "EXPLAIN MERGE INTO b USING a ON b.i=a.i WHEN MATCHED THEN DELETE");
    assert!(plan.first() == Some(&vec![s("Merge on b")]));
    assert!(plan.contains(&vec![s("        ->  Index Scan using b_pkey on b")]));
    let plan = rows(&mut e, "EXPLAIN MERGE INTO b USING a ON b.i=a.i
        WHEN NOT MATCHED THEN INSERT VALUES (a.i,a.j) WHEN NOT MATCHED BY SOURCE THEN DELETE");
    assert!(plan.contains(&vec![s("  ->  Nested Loop Full Join")]));
    // EXPLAIN wrote nothing; the probe finds the row an index holds.
    assert!(rows(&mut e, "SELECT i,j FROM b ORDER BY i") == vec![vec![s("1"),s("8")], vec![s("2"),s("9")]]);
    assert!(run(&mut e, "MERGE INTO b USING a ON a.i=b.i WHEN MATCHED THEN UPDATE SET j=a.j
        WHEN NOT MATCHED AND a.i IS NOT NULL THEN INSERT VALUES (a.i,a.j)").is_ok());
    assert!(rows(&mut e, "SELECT i,j FROM b ORDER BY i")
        == vec![vec![s("1"),s("10")], vec![s("2"),s("9")], vec![s("4"),s("40")]]);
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

#[test]
fn legacy_security() {
    let mut db=database("legacy_acl");
    assert!(run(&mut db,"create role guest; create table old_t(i int); create function old_f() returns text language sql security definer as 'select current_user::text'").is_ok());
    // Strip ACL records to simulate the pre-role catalog format.
    assert!(strip_acls(&db).map_or(false,|n| n==2));
    assert!(db.close().is_ok());
    for _ in 0..2 {
        let mut db=database("legacy_acl");
        assert!(rows(&mut db,"select relowner::int from pg_class where relname='old_t' union all \
            select proowner::int from pg_proc where proname='old_f'")==vec![vec![s("10")],vec![s("10")]]);
        assert!(run(&mut db,"set role guest").is_ok());
        assert!(run(&mut db,"select old_f()").err().map_or(false,|e|e.code=="42501"));
        assert!(db.close().is_ok());
    }
}

/// EXCLUDE around row 3, whose peers are rows 2 to 4: ties keep the current
/// row only inside the frame, and an empty frame stays empty.
#[test]
fn window_exclusion() {
    let mut e = database("window_exclusion");
    let mut frame = |f: &str| rows(&mut e, &format!("select a from (select n, array_agg(n) over (order by k rows between {}) as a \
        from (values (0,0),(1,1),(2,2),(3,2),(4,2),(5,5),(6,6)) v(n,k)) w where n=3", f));
    assert!(frame("unbounded preceding and unbounded following exclude ties") == vec![vec![s("{0,1,3,5,6}")]]);
    assert!(frame("unbounded preceding and 1 preceding exclude ties") == vec![vec![s("{0,1}")]]);
    assert!(frame("4 following and 5 following exclude group") == vec![vec![None]]);
}

/// The tag of an access method record; its third byte is 1 for a relation's.
const ACCESS_METHOD: u8 = 157;

fn bound_relations(db: &Engine) -> Result<usize,SqlError> {
    let mut tx = db.store()?.begin()?;
    let n = tx.catalog_scan()?.into_iter()
        .filter(|(_,r)| r.first()==Some(&ACCESS_METHOD) && r.get(2)==Some(&1)).count();
    tx.commit()?;
    Ok(n)
}

#[test]
fn dropped_relations_leave_no_access_method_record() {
    let mut db = database("access_method_records");
    assert!(run(&mut db,"create access method other type table handler heap_tableam_handler;
        create schema s; create table a(i int) using other; create table s.b(i int) using other;
        create materialized view m using other as select 1 as i;
        create table p(i int) partition by range(i) using other;
        create table p1 partition of p for values from (0) to (1);
        create temp table t(i int) using other").is_ok());
    assert!(db.end_batch(true).is_ok());
    assert!(bound_relations(&db).is_ok_and(|n| n==6));
    assert!(run(&mut db,"drop table a, p, t; drop materialized view m; drop schema s cascade").is_ok());
    assert!(db.end_batch(true).is_ok());
    assert!(bound_relations(&db).is_ok_and(|n| n==0));
    assert!(db.close().is_ok());
}

/// Stored definitions name functions and types by OID. Text that a user
/// writes may not, wherever it's read: that would go past a schema's USAGE.
#[test]
fn stored_names_are_refused() {
    let mut db=database("reserved");
    assert!(run(&mut db,"create role caller; create schema hidden; create schema open;
        create type hidden.pair as (a int, b int);
        create function hidden.f(int) returns int language sql as 'select $1+1';
        create view open.v as select hidden.f(1) as x;
        create table open.t(a int default hidden.f(2), check (hidden.f(a) > 0));
        grant usage, create on schema open to caller; grant select on open.v to caller").is_ok());
    let id=rows(&mut db,"select 'hidden.f(int)'::regprocedure::oid::int").concat().into_iter().flatten().collect::<String>();
    let ty=rows(&mut db,"select 'hidden.pair'::regtype::oid::int").concat().into_iter().flatten().collect::<String>();
    let (f,t)=(format!("\"#user:{}:23:23:\"(1)",id),format!("\"#type:{}\"",ty));
    // What is stored by OID still works.
    assert!(rows(&mut db,"select x from open.v")==vec![vec![s("2")]]);
    assert!(run(&mut db,"insert into open.t default values").is_ok());
    assert!(run(&mut db,"set role caller").is_ok());
    assert!(code(&mut db,"select hidden.f(1)")=="42501");
    let escaped=f.replace("\"#user","U&\"\\0023user");
    for text in [format!("select {}",f),format!("select {}",escaped),format!("select null::{}",t),
        format!("create view open.w as select {} as x",f),
        format!("create table open.w(a int default {})",f),
        format!("create function open.g(a {}) returns int language sql as 'select 1'",t),
        format!("create function open.g() returns int language sql as $$ select {} $$",f),
        format!("create function open.g() returns int language plpgsql as $$ begin return {}; end $$",f),
        format!("do $$ declare x {}; begin end $$",t),
        format!("do $$ begin perform {}; end $$",f),
        format!("do $$ begin execute 'select {}'; end $$",f),
        format!("select * from ts_stat('select to_tsvector({}::text)')",f)] {
        assert!(code(&mut db,&text)=="42939");
    }
    assert!(code(&mut db,&format!("select '{}'::regtype",t))=="42704");
    // A body that wasn't checked when it was created is refused when it runs.
    assert!(run(&mut db,&format!("set check_function_bodies = off;
        create function open.a() returns int language sql as $$ select {} $$;
        create function open.b() returns int language plpgsql as $$ begin return {}; end $$",f,f)).is_ok());
    assert!(code(&mut db,"select open.a()")=="42939");
    assert!(code(&mut db,"select open.b()")=="42939");
    assert!(db.close().is_ok());
}
