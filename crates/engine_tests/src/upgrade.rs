//! Catalogs written by earlier versions still open. Each is encoded here
//! independently of the current writer.
use engine::Engine;
use types::{SqlError, Type};

/// The catalog encoding's length-prefixed text and counts.
struct Writer(Vec<u8>);

impl Writer {
    fn short(&mut self, n: usize) -> Result<(), SqlError> {
        let n = u16::try_from(n).map_err(|_| SqlError::new("54000", "too long".to_string()))?;
        self.0.extend_from_slice(&n.to_le_bytes());
        Ok(())
    }

    fn text(&mut self, s: &str) -> Result<(), SqlError> {
        self.short(s.len())?;
        self.0.extend_from_slice(s.as_bytes());
        Ok(())
    }
}

/// The database that takes over a directory from before databases existed.
const UPGRADED: u32 = 16384;

/// The first row of a query, its values joined with `|`.
fn row(db: &mut Engine, text: &str) -> String {
    let r = db.execute(sql::parse(text).unwrap().first().unwrap()).unwrap();
    r.rows.first().unwrap().iter().map(|v| v.clone().unwrap_or_default()).collect::<Vec<_>>().join("|")
}

/// A pre-databases directory's objects move to database `rattledb`.
fn open_upgraded(dir: &str) -> Engine {
    let db = Engine::open(dir, store::Options::default()).unwrap();
    Engine::from_store(db.store().unwrap().in_space(UPGRADED), None).unwrap()
}

#[test]
fn version_one_catalog() {
    // t(x int4), no default or primary key.
    let b = [1,1,0,b't',0,0,1,0,1,0,b'x',23,0,255,255,255,255,0,0,0,0];
    let dir = format!("{}/upgrade-one",std::env::var("TEST_TMPDIR").unwrap());
    let store = store::Store::open(&dir, store::Options::default()).unwrap();
    let mut tx = store.begin().unwrap();
    let oid = tx.create_relation().unwrap();
    tx.insert(oid,&[types::Value::Int4(7)]).unwrap();
    tx.catalog_put(oid,&b).unwrap();
    tx.commit().unwrap();
    store.close().unwrap();
    let mut db = open_upgraded(&dir);
    assert!(row(&mut db,"select x, pg_typeof(x) from t") == "7|integer");
    db.close().unwrap();
}

/// Encode the common legacy prefix independently of the current
/// writer, including a real heap row and, for index-v2, its tree.
fn legacy(dir: &str, version: u8, indexed: bool, numeric: bool, routines: bool) -> Result<u32, SqlError> {
    let store = store::Store::open(dir, store::Options::default())?;
    let mut tx = store.begin()?;
    let oid = tx.create_relation()?;
    let (ty,raw) = if version == 4 && numeric { (Type::Numeric.array(),"{1.00}") }
        else if numeric { (Type::Numeric,"1.00") }
        else if version >= 3 && !routines { (Type::Array(25),"{one,NULL}") }
        else { (Type::Int4,"1") };
    let row = vec![types::parse_text(ty,raw)?];
    let tid = tx.insert(oid, &row)?;
    let mut w = Writer(vec![version]);
    w.text("t")?;
    w.text("pk")?;
    w.short(1)?;
    w.text("x")?;
    w.short(ty.oid() as usize)?;
    if version==5 { w.short(0)?; }
    let typmod: i32 = if numeric { (8 << 16) + 2 + 4 } else { -1 };
    w.0.extend_from_slice(&typmod.to_le_bytes());
    w.0.extend_from_slice(&[1, 0, 1, 0, 0, 0]); // NOT NULL, no default, PK (x)
    let mut tree = 0;
    if indexed {
        let spec = btree::Spec { name: "pk".to_string(), unique: true,
            columns: vec![btree::Column::new(ty, false)] };
        tree = tx.build_index(spec, &[(row, tid)])?;
        w.0.extend_from_slice(&[1, 0, 1]);
        w.text("pk")?;
        w.0.extend_from_slice(&oid.to_le_bytes());
        w.0.extend_from_slice(&tree.to_le_bytes());
        w.0.extend_from_slice(&[1, 1, 1, 0, 0, 0, 0, 0]);
    }
    if version==5 {
        w.0.extend_from_slice(&2200u32.to_le_bytes());
        w.text("krait")?; // as the pre-rename build wrote it
        w.short(0)?;
    }
    if version==4 && !numeric && !routines {
        // The namespace tag shares the heap with the competing v4 layout.
        let schema = tx.create_relation()?;
        let mut space = Writer(vec![83]);
        for value in ["archive","krait","prior"] { space.text(value)?; }
        tx.catalog_put(schema,&space.0)?;
        w.0.extend_from_slice(&schema.to_le_bytes());
        w.text("owner")?;
        w.short(1)?;
        w.0.extend_from_slice(&oid.to_le_bytes());
        w.short(0)?;
        w.text("legacy")?;
    }
    tx.catalog_put(oid, &w.0)?;
    if routines {
        for (kind, sql) in [
            (241, "create function bump() returns trigger language plpgsql as $$begin new.x:=new.x+1; return new; end$$"),
            (242, "create trigger inc before insert on t for each row execute function bump()"),
            (243, "create trigger off_inc before insert on t for each row execute function bump()"),
        ] {
            let mut bytes = vec![kind, 1];
            bytes.extend_from_slice(sql.as_bytes());
            let id = tx.catalog_oid()?;
            tx.catalog_put(id, &bytes)?;
        }
    }
    tx.commit()?;
    store.close()?;
    Ok(tree)
}

/// Reproduce the DML fork's column flags, CHECK tree and tag 244 v1
/// independently of the current writer. Consume the counter across reopen.
#[test]
fn upgrade_dml_v4() {
    use types::Value::*;
    let dir = format!("{}/upgrade-dml",std::env::var("TEST_TMPDIR").unwrap());
    let store = store::Store::open(&dir, store::Options::default()).unwrap();
    let mut tx = store.begin().unwrap();
    let oid = tx.create_relation().unwrap();
    let id = tx.catalog_oid().unwrap();
    let heap = tx.create_relation().unwrap();
    tx.insert(heap,&[Int8(8),Bool(true)]).unwrap();
    let mut bytes = vec![244,1];
    bytes.extend(store::encode_row(&[Text("t_i_seq".to_string()),Int8(i64::from(heap)),Int4(2),
        Int8(1),Int8(1),Int8(32767),Int8(1),Bool(false),Int8(1),
        Text("t".to_string()),Text("i".to_string())]).unwrap());
    tx.catalog_put(id,&bytes).unwrap();
    let mut w = Writer(vec![4]);
    for s in ["t",""] { w.text(s).unwrap(); }
    w.short(1).unwrap();
    w.text("i").unwrap();
    w.short(23).unwrap();
    w.0.extend_from_slice(&[255,255,255,255,1,1,1,1,13]);
    w.text("nextval").unwrap();
    w.0.extend_from_slice(&[0,0,1,0,3]);
    w.text("t_i_seq").unwrap();
    w.0.extend_from_slice(&[0,0,0,0,1,0]);
    w.text("positive").unwrap();
    w.0.extend_from_slice(&[1,0,5]);
    w.text(">").unwrap();
    w.0.push(15);
    w.text("").unwrap();
    w.text("i").unwrap();
    w.0.push(2);
    w.text("0").unwrap();
    tx.catalog_put(oid,&w.0).unwrap();
    tx.insert(oid,&[Int4(8)]).unwrap();
    tx.commit().unwrap();
    store.close().unwrap();
    for n in [9,10] {
        let mut db = open_upgraded(&dir);
        assert!(row(&mut db,"select attname, attidentity, atttypid::int from pg_attribute where attrelid='t'::regclass and attnum=1")=="i|d|21");
        let select = sql::parse("select i from t where i=8").unwrap();
        assert!(db.execute(select.first().unwrap()).unwrap().rows==vec![vec![Some("8".to_string())]]);
        let insert = sql::parse("insert into t default values returning i").unwrap();
        assert!(db.execute(insert.first().unwrap()).unwrap().rows==vec![vec![Some(n.to_string())]]);
        let bad = sql::parse("insert into t values(-1)").unwrap();
        assert!(db.execute(bad.first().unwrap()).unwrap_err().code=="23514");
        if n==9 {
            for stmt in sql::parse("create index ix on t(i); alter sequence t_i_seq cache 1").unwrap() {
                db.execute(&stmt).unwrap();
            }
        }
        db.close().unwrap();
    }
}

const PK: &str = "select indexrelid::int from pg_index where indrelid='t'::regclass and indisprimary";

/// The namespace, owner and comment of the competing v4 layout survive, and
/// the owner becomes an ordinary role.
fn owned(db: &mut Engine) {
    assert!(row(db,"select n.nspname, r.rolname, r.oid::int8 >= 16384, r.rolsuper, obj_description(c.oid,'pg_class') \
        from pg_class c join pg_namespace n on n.oid=c.relnamespace join pg_roles r on r.oid=c.relowner \
        where c.oid='t'::regclass") == "archive|owner|t|f|legacy");
}

#[test]
fn upgrade_catalogs() {
    let root = std::env::var("TEST_TMPDIR").unwrap();
    for (name, version, indexed, numeric) in [
        ("m2", 1, false, false), ("index", 2, true, false), ("types", 2, false, true),
        ("plpgsql", 2, true, false), ("pl-v3", 3, true, false), ("types-v4", 4, true, true),
        ("trunk", 3, true, true), ("text-array", 3, true, false),
        ("w8",4,true,false), ("catalog",4,true,false), ("v5",5,true,true),
    ] {
        let dir = format!("{}/upgrade-{}", root, name);
        let routines = matches!(name, "plpgsql" | "pl-v3" | "w8");
        let tree = legacy(&dir, version, indexed, numeric, routines).unwrap();
        let mut db = open_upgraded(&dir);
        if name=="catalog" {
            db.execute(sql::parse("set search_path=archive").unwrap().first().unwrap()).unwrap();
        }
        if name=="catalog" { owned(&mut db); }
        let pk = row(&mut db,PK);
        let array = name == "text-array" || name=="catalog";
        assert!(!indexed || (pk != tree.to_string()) == array);
        let sql = "create index second on t(x desc)";
        db.execute(sql::parse(sql).unwrap().first().unwrap()).unwrap();
        if version == 3 && !array && !routines {
            for stmt in sql::parse("alter table t add constraint positive check (x>0); create sequence upgraded; select nextval('upgraded')").unwrap() {
                db.execute(&stmt).unwrap();
            }
        }
        db.close().unwrap();
        let mut db = open_upgraded(&dir);
        if name=="catalog" {
            db.execute(sql::parse("set search_path=archive").unwrap().first().unwrap()).unwrap();
        }
        if name=="catalog" { owned(&mut db); }
        assert!(row(&mut db,"select count(*) from pg_index where indrelid='t'::regclass") == "2" && row(&mut db,PK) == pk);
        let select = sql::parse(if array { "select x from t where x = '{one,NULL}'" }
            else if version == 4 && numeric { "select x from t where x = '{1}'" }
            else { "select x from t where x = 1" }).unwrap();
        let result = db.execute(select.first().unwrap()).unwrap();
        assert!(result.rows == vec![vec![Some(if array { "{one,NULL}" } else if version == 4 && numeric { "{1.00}" } else if numeric { "1.00" } else { "1" }.to_string())]]);
        if version == 3 && !array && !routines {
            let statements = sql::parse("select nextval('upgraded'); insert into t values(-1)").unwrap();
            let mut stmts = statements.iter();
            assert!(db.execute(stmts.next().unwrap()).unwrap().rows == vec![vec![Some("2".to_string())]]);
            assert!(db.execute(stmts.next().unwrap()).unwrap_err().code == "23514");
        }
        if routines {
            let insert = sql::parse("insert into t values(3) returning x").unwrap();
            let result = db.execute(insert.first().unwrap()).unwrap();
            assert!(result.rows == vec![vec![Some("4".to_string())]]);
        }
        let insert = if routines { "insert into t values(0)" }
            else if array { "insert into t values('{one,NULL}')" }
            else if version == 4 && numeric { "insert into t values('{1.004}')" }
            else if numeric { "insert into t values(1.004)" } else { "insert into t values(1)" };
        let error = db.execute(sql::parse(insert).unwrap().first().unwrap()).unwrap_err();
        assert!(error.code == "23505");
        db.close().unwrap();
    }
}

/// Trigger records from before ENABLE REPLICA and ALWAYS open as ordinary or
/// disabled ones, and the new states survive a restart.
#[test]
fn triggers_of_an_old_catalog() {
    // t(x int4), no default or primary key.
    let table = [1,1,0,b't',0,0,1,0,1,0,b'x',23,0,255,255,255,255,0,0,0,0];
    let dir = format!("{}/upgrade-triggers",std::env::var("TEST_TMPDIR").unwrap());
    let store = store::Store::open(&dir, store::Options::default()).unwrap();
    let mut tx = store.begin().unwrap();
    let t = tx.create_relation().unwrap();
    tx.insert(t,&[types::Value::Int4(7)]).unwrap();
    tx.catalog_put(t,&table).unwrap();
    for (tag,name,body) in [(0xf2u8,"skip","return null"),(0xf3u8,"fail","raise exception 'ran'")] {
        let function = tx.create_relation().unwrap();
        let mut routine = vec![0xf1,1];
        routine.extend_from_slice(format!(
            "create function {name}() returns trigger language plpgsql as 'begin {}; end'",body.replace('\'',"''")).as_bytes());
        tx.catalog_put(function,&routine).unwrap();
        let trigger = tx.create_relation().unwrap();
        let mut record = vec![tag,2];
        record.extend_from_slice(&t.to_le_bytes());
        record.extend_from_slice(&function.to_le_bytes());
        record.extend_from_slice(format!(
            "create trigger {name} before insert on t for each row execute function {name}()").as_bytes());
        tx.catalog_put(trigger,&record).unwrap();
    }
    tx.commit().unwrap();
    store.close().unwrap();
    let mut db = open_upgraded(&dir);
    let states = "select string_agg(tgname || tgenabled::text, ',' order by tgname) from pg_trigger";
    assert!(row(&mut db,states) == "failD,skipO");
    for s in sql::parse("insert into t values (8)").unwrap() { db.execute(&s).unwrap(); }
    assert!(row(&mut db,"select count(*) from t") == "1");
    for s in sql::parse("alter table t enable always trigger skip; alter table t enable replica trigger fail").unwrap() {
        db.execute(&s).unwrap();
    }
    db.close().unwrap();
    let mut db = open_upgraded(&dir);
    assert!(row(&mut db,states) == "failR,skipA");
    db.close().unwrap();
}
