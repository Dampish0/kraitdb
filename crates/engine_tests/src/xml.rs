//! XML values, and views over the SQL/XML forms, are the same after a restart.
use engine::Engine;
use types::SqlError;

fn run(db: &mut Engine, text: &str) -> Result<(), SqlError> {
    for statement in sql::parse(text)? { db.execute(&statement)?; }
    Ok(())
}

/// Every value of a query, the rows joined with `;` and their values with `|`.
fn all(db: &mut Engine, text: &str) -> String {
    let r = db.execute(sql::parse(text).unwrap().first().unwrap()).unwrap();
    r.rows.iter().map(|row| row.iter().map(|v| v.clone().unwrap_or_default()).collect::<Vec<_>>().join("|"))
        .collect::<Vec<_>>().join(";")
}

#[test]
fn xml_survives_a_restart() {
    let dir = format!("{}/xml", std::env::var("TEST_TMPDIR").unwrap());
    let mut db = Engine::open(&dir, store::Options::default()).unwrap();
    run(&mut db, "create table t(id int, doc xml, docs xml[]);
        insert into t values (1, '<a k=\"1\"/>', array['<b/>'::xml, 'c']);
        create view v as select xmlelement(name e, xmlattributes(id), xmlforest(id as n), 'c') as e,
            xmlconcat(doc, xmlpi(name p, 'q'), xmlcomment('z')) as c,
            xmlroot(doc, version '1.1', standalone yes) as r,
            xmlserialize(content doc as varchar(20)) as s,
            xmlparse(document '<a/>' preserve whitespace) as pa,
            doc is document as d, xmlexists('/a[@k=1]' passing doc) as x from t;").unwrap();
    let rows = "select * from v";
    let definition = "select pg_get_viewdef('v')";
    let (before, text) = (all(&mut db, rows), all(&mut db, definition));
    assert!(before.starts_with("<e id=\"1\"><n>1</n>c</e>|<a k=\"1\"/><?p q?><!--z-->|"));
    assert!(text.contains("XMLELEMENT(NAME e, XMLATTRIBUTES(id AS id), XMLFOREST(id AS n), 'c')"));
    db.close().unwrap();
    let mut db = Engine::open(&dir, store::Options::default()).unwrap();
    assert!(all(&mut db, rows) == before);
    assert!(all(&mut db, definition) == text);
    assert!(all(&mut db, "select docs from t") == "{<b/>,c}");
    assert!(all(&mut db, "select xmlserialize(content xmlagg(doc order by id) as text) from t") == "<a k=\"1\"/>");
    db.close().unwrap();
}

/// A column's type is read back from its oid, which the types' own tables must know.
#[test]
fn every_array_type_is_known_by_its_oid() {
    let mut count = 0;
    for oid in 1..16384 {
        let Some(t) = types::Type::scalar(oid) else { continue; };
        count += 1;
        assert!(oid == 2249 || types::Type::extended(t.array().oid()) == Some(t.array()), "{} has the array {}", oid, t.array().oid());
    }
    assert!(count > 50);
}

#[test]
fn ltree_arrays_survive_a_restart() {
    let dir = format!("{}/ltree", std::env::var("TEST_TMPDIR").unwrap());
    let mut db = Engine::open(&dir, store::Options::default()).unwrap();
    run(&mut db, "create extension ltree; create table t(a ltree[], b lquery[], c ltxtquery[], d ltree);
        insert into t values ('{a.b,c}', '{a.*}', '{a & b}', 'x.y')").unwrap();
    let before = all(&mut db, "select a, b, c, d from t");
    db.close().unwrap();
    let mut db = Engine::open(&dir, store::Options::default()).unwrap();
    assert!(all(&mut db, "select a, b, c, d from t") == before);
    assert!(before.starts_with("{a.b,c}|"));
    db.close().unwrap();
}
