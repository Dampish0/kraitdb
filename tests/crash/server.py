"""Whole-server restart and SIGKILL tests. Run in the Linux build tree.

TEST_TMPDIR=... python3 -B tests/crash/server.py [restart|crash|audit|analyze|dml|concurrent|writers|readers|bulk|serial|upserts|databases|busy|upgrade|e2e] [iterations]
"""

from contextlib import contextmanager
import os
from pathlib import Path
import random
import select
import signal
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[2]
E2E = ROOT / "tests/e2e"
sys.path.insert(0, str(E2E))
import pgclient
from protocol import bind, done, execute, parse, sync, transcript

PORT = int(os.environ.get("RATTLEDB_PORT", "47361"))
if os.environ.get("RATTLEDB_SEED"):
    random.seed(int(os.environ["RATTLEDB_SEED"]))
ADDR = f"0.0.0.0:{PORT}"
CMD = [str(ROOT / "bazel-bin/crates/rattled/rattled"), "--listen", ADDR,
       "--buffers", "2", "--data"]


def connect(timeout=30):
    return pgclient.connect("127.0.0.1", PORT, timeout=timeout)


@contextmanager
def server(root, stop=signal.SIGTERM, env=None, buffers="2"):
    log = root / "log"
    with log.open("wb") as out:
        cmd = [*CMD[:-3], "--buffers", buffers, "--data"]
        archive = ["--wal-archive", root / "archive"] if os.getenv("RATTLEDB_TEST_ARCHIVE") else []
        proc = subprocess.Popen([*cmd, root / "db", *archive], stdout=out, stderr=out,
                                env=None if env is None else {**os.environ, **env})
        try:
            deadline = time.monotonic() + 60
            while proc.poll() is None and time.monotonic() < deadline:
                if b"listening on" in log.read_bytes():
                    break
                time.sleep(.005)
            else:
                raise RuntimeError("startup failed or timed out")
            yield proc
            if proc.poll() is None:
                if stop == signal.SIGTERM:
                    proc.terminate()
                else:
                    proc.send_signal(stop)
                assert proc.wait(30) == 0
                assert b"clean shutdown" in log.read_bytes()
            else:
                assert proc.returncode == -signal.SIGKILL
            assert b"store recovery" in log.read_bytes()
        except BaseException:
            print(log.read_text(), file=sys.stderr)
            raise
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait()


def query(conn, sql, status="I"):
    response = conn.query(sql)
    for result in response:
        if result.error:
            raise AssertionError((sql[:180], result.error))
    assert response.status == status, (sql[:180], response.status)
    return response[-1]


def error(conn, sql, code, status="I"):
    response = conn.query(sql)
    assert response.status == status and response[-1].error["C"] == code, response


def snapshot(conn):
    error(conn, "select * from gone", "42P01")
    assert query(conn, "select * from emptied").rows == []
    result = query(conn, "select * from items order by id")
    assert result.rows == [["1", "Ab", "X  ", "42"], ["2", "cd", "X  ", "42"]]
    return result.column_info, result.rows


def check_protocol(c):
    # A committed snapshot remains readable during someone else's DDL.
    query(c, "create table shapes(x int); insert into shapes values (1),(2)")
    # One parsed statement must choose a fresh path with the parameter
    # value at Execute, including DDL since the preceding execution.
    assert list(transcript(c, [parse("explain select * from shapes where x=$1", "path"), sync])) == ["1", "Z 49"]

    def check_path(label, status):
        result = list(transcript(c, [bind([b"1"], "path"), execute(), sync]))
        assert label.encode().hex() in result[1] and result[-1] == status, result

    check_path("Seq Scan on shapes", "Z 49")
    query(c, "begin; create index by_x on shapes(x)", "T")
    check_path("Index Scan using by_x on shapes", "Z 54")
    query(c, "rollback")
    check_path("Seq Scan on shapes", "Z 49")
    query(c, "prepare star as select * from shapes")
    with connect() as writer:
        query(writer, "begin; alter table shapes add y text", "T")
        assert list(transcript(c, [parse("select * from shapes", "old"), sync])) == ["1", "Z 49"]
        assert list(transcript(writer, [parse("select y from shapes"), sync])) == ["1", "Z 54"]
        query(writer, "rollback")
        assert query(c, "execute star").rows == [["1"], ["2"]]
        query(writer, "alter table shapes add y text")
    error(c, "execute star", "0A000")
    result = list(transcript(c, [bind(stmt="old"), execute(), sync]))
    assert "'C': '0A000'" in result[0] and result[-1] == "Z 49", result
    query(c, "drop table shapes")
    error(c, "execute star", "42P01")

    # A suspended portal lives across Sync only in an explicit block.
    assert list(transcript(c, [parse("begin"), bind(), execute(), sync]))[-1] == "Z 54"
    result = list(transcript(c, [parse("select id from items where id>=1 order by id limit 2"), bind(portal="p"), execute("p", 1), sync]))
    assert result[-2:] == ["s", "Z 54"], result
    query(c, "commit")
    result = list(transcript(c, [execute("p"), sync]))
    assert "'C': '34000'" in result[0] and result[-1] == "Z 49", result

    # A duplicate in the second record must undo both the first record
    # and the preceding write. Verify the empty heap again after restart.
    result = list(transcript(c, [parse("insert into emptied values(1)"), bind(), execute(),
                                 parse("copy emptied from stdin"), bind(), execute(),
                                 (b"d", b"2\n2\n"), done, sync]))
    assert "'C': '23505'" in result[-2] and result[-1] == "Z 49", result
    assert query(c, "select * from emptied").rows == []


def objects(root):
    """Kill a session with temp state after a committed indexed refresh."""
    base = root / "db/base"
    with server(root) as proc, connect() as c:
        query(c, """create type state as enum ('z','a');
                   create type point_pair as (i int, v text);
                   create domain positive as int check(value>0);
                   create table source(i positive, s state, p point_pair);
                   insert into source values(1,'z',row(1,'one'));
                   create view feed as select * from source;
                   create materialized view snapshot as select * from feed;
                   create unique index snap_pk on snapshot(i);
                   insert into source values(2,'a',row(2,'two'));
                   refresh materialized view concurrently snapshot;
                   create role object_reader;
                   create view caller_feed with (security_invoker=true) as select i from source;
                   create function show_i(i int) returns int language sql as 'select i';
                   create view invoke_feed as select show_i(i) as n from source;
                   create schema shadow authorization object_reader;
                   create function original(i int default show_i(7)) returns int language sql return show_i(i);
                   create table parent(i int primary key);
                   insert into parent values (1);
                   grant references on parent to object_reader;
                   set role object_reader;
                   create table shadow.child(i int references public.parent on delete cascade);
                   create table shadow.deleted(who text);
                   create function shadow.log_del() returns trigger language plpgsql as $$
                       begin insert into shadow.deleted values (current_user); return old; end $$;
                   create trigger log_del after delete on shadow.child for each row execute function shadow.log_del();
                   insert into shadow.child values (1);
                   reset role;
                   revoke references on parent from object_reader;
                   create table audit_input(i int);
                   create function log_i() returns trigger language plpgsql as $$
                       begin new.i := new.i + 1; return new; end $$;
                   create trigger pinned before insert on audit_input for each row
                       when (show_i(new.i::positive) = 7) execute function log_i();
                   alter table audit_input disable trigger pinned;
                   alter table audit_input enable trigger pinned;
                   grant insert,select on audit_input to object_reader;
                   grant select on feed,caller_feed,snapshot,invoke_feed to object_reader;
                   revoke usage on type state,positive,point_pair from public;
                   grant usage on type state to object_reader;
                   create schema lib;
                   create function lib.slug(t text) returns text language sql immutable as $$ select lower(t) $$;
                   create function lib.big(n int) returns boolean language plpgsql immutable as $$ begin return n > 1; end $$;
                   create function lib.next(n int) returns int language plpgsql as $$ begin return n + 1; end $$;
                   create domain public.big as int check (lib.big(value));
                   create table pins(n int default lib.next(4) check (lib.big(n)), name text, b big,
                       low text generated always as (lib.slug(name)) stored);
                   create unique index pins_low on pins (lib.slug(name)) where lib.big(n);
                   create policy pins_read on pins using (lib.slug(name) = 'shown');
                   create table words(word text);
                   insert into words values ('shown'),('hidden');
                   create policy pins_words on pins as restrictive
                       using (exists (select from words where word = lib.slug(pins.name) and word <> 'hidden'));
                   alter table words rename to vocabulary;
                   alter table vocabulary rename column word to term;
                   alter table vocabulary add column word int default 3;
                   grant select on vocabulary to object_reader;
                   alter table pins enable row level security;
                   insert into pins(name) values ('Shown'),('Hidden');
                   grant usage on schema lib to object_reader;
                   grant select on pins to object_reader""")
        # Definitions that follow a renamed column.
        query(c, """create table was(a int, b text, constraint small check(a<100), constraint one unique(a));
                   create table uses(a int references was(a) on update cascade);
                   create view was_v as select *, upper(b) up from was;
                   create function was_f() returns trigger language plpgsql as $$ begin return new; end $$;
                   create trigger was_t before update of a on uses for each row when (old.a is distinct from 0) execute function was_f();
                   insert into was values (1,'x'),(2,'y'),(3,'z');
                   insert into uses values (1);
                   alter table was rename column b to b2;
                   alter table was add column b int default 5;
                   alter table was rename column a to key;
                   alter table uses rename column a to key_id""")
        # Persistence, the clustered index and a constraint taken from an
        # index live in the table record; a row's xmin lives in the row.
        query(c, """create unlogged table loose(i int, v text);
                   create unique index loose_key on loose(i);
                   alter table loose add constraint loose_pkey primary key using index loose_key;
                   alter table loose cluster on loose_pkey;
                   insert into loose values (1,'kept')""")
        # An installed extension and a unique index that ignores case.
        query(c, """create extension citext; create extension "uuid-ossp";
                   create table names(n citext);
                   create unique index names_n on names(n);
                   insert into names values ('Alice')""")
        # A comment, and an aggregate, an operator and a cast of the user's.
        query(c, """create schema own;
                   create type own.pair as (a int, b int);
                   create function own.add(int, int) returns int language sql immutable as 'select $1 + $2';
                   create function own.first(own.pair) returns int language sql immutable as 'select ($1).a';
                   create aggregate own.total(int) (sfunc = own.add, stype = int, initcond = '0');
                   create operator own.+% (leftarg = int, rightarg = int, function = own.add);
                   create cast (own.pair as int) with function own.first(own.pair) as assignment;
                   create table own.kept(i int check (i operator(own.+%) 1 > 0));
                   comment on table own.kept is 'still here';
                   comment on aggregate own.total(int) is 'sum';
                   insert into own.kept values (1), (2)""")
        query(c, """create table tallied(a int, b int);
                   insert into tallied select g % 4, g % 2 from generate_series(1,100) g;
                   create statistics own.tallied_ab on a, b, (a + b) from tallied;
                   analyze tallied""")
        query(c, """create function own.watch() returns event_trigger language plpgsql as $$
                       begin raise exception 'watched %', tg_tag; end $$;
                   create event trigger watch on ddl_command_start when tag in ('CREATE STATISTICS')
                       execute function own.watch()""")
        stamp = query(c, "select xmin::text, ctid::text from loose").rows
        # A stored search vector with a GIN index over it, and one over an expression.
        query(c, """create table articles(id int primary key, body text,
                       search tsvector generated always as (to_tsvector('english', body)) stored);
                   create index articles_search on articles using gin (search);
                   create index articles_body on articles using gin (to_tsvector('simple', body));
                   insert into articles values (1,'The fat cats sat'), (2,'A dog barked'), (3, 'cats and dogs')""")
        # Routines, a composite of a composite and a domain over an enum,
        # before and after the types they use are renamed or moved.
        query(c, """create schema ty;
                   create type ty.mood as enum ('low','high');
                   create domain ty.count as int check(value>0);
                   create type ty.inner_t as (n ty.count, m ty.mood);
                   create type ty.outer_t as (i ty.inner_t, all_m ty.mood[]);
                   create domain ty.calm as ty.mood check(value='low');
                   create table ty.item(id int, m ty.mood, o ty.outer_t);
                   create table ty.seen(id int, m ty.mood, o ty.outer_t);
                   create function ty.pick(m ty.mood, n ty.count, r ty.item) returns ty.mood
                       language plpgsql as $$ begin return m; end $$;
                   create function ty.wrap(v ty.outer_t) returns ty.inner_t language sql as 'select v.i';
                   create function ty.keep() returns trigger language plpgsql as $$
                       begin insert into ty.seen select new.*; return new; end $$;
                   create trigger keep before insert on ty.item for each row execute function ty.keep();
                   insert into ty.item values (1,'high','("(2,low)","{high}")')""")
        query(c, """alter type ty.mood rename to feeling;
                   alter domain ty.count rename to amount;
                   alter type ty.inner_t rename to core;
                   create schema ty2; alter type ty.outer_t set schema ty2""")
        # Partitions, one of them split again, one attached and one detached,
        # with an index, a trigger and foreign keys from and to the parent.
        query(c, """create table keyed(id int primary key); insert into keyed values (1),(2);
                   create table split(id int, k text, r int references keyed, primary key(id,k)) partition by range(id);
                   create table split_low partition of split for values from (minvalue) to (10);
                   create table split_mid partition of split for values from (10) to (20) partition by list(k);
                   create table split_mid_a partition of split_mid for values in ('a','A');
                   create table split_rest partition of split default;
                   create table split_new(id int not null, k text not null, r int);
                   insert into split_new values (30,'new',1);
                   alter table split attach partition split_new for values from (30) to (40);
                   create table folded(k text) partition by list(lower(k));
                   create table folded_a partition of folded for values in ('a',null);
                   create table split_gone partition of split for values from (50) to (60);
                   alter table split detach partition split_gone;
                   create index split_r on split(r);
                   create table refers(id int, k text, foreign key(id,k) references split on delete cascade);
                   create table moves(n text);
                   create function moved() returns trigger language plpgsql as $$
                       begin insert into moves values (tg_table_name); return new; end $$;
                   create trigger split_t after insert on split for each row execute function moved();
                   insert into split values (1,'x',1),(11,'A',2),(99,'z',null);
                   insert into refers values (11,'A'),(1,'x');
                   update split set id = 12, k = 'a' where id = 99""")
        # A trigger with transition tables.
        query(c, """create table moving(i int); create table counted(n bigint);
                   create function count_new() returns trigger language plpgsql as $$
                       begin insert into counted select count(*) from fresh; return null; end $$;
                   create trigger moving_new after insert on moving referencing new table as fresh
                       for each statement execute function count_new();
                   insert into moving values (1),(2)""")
        files = set(base.iterdir())
        query(c, "set role object_reader; create temp table scratch(i int primary key); insert into scratch values (42)")
        query(c, "create temp view scratch_v as select i from scratch")
        assert query(c, "table scratch_v").rows == [["42"]]
        assert query(c, "select pg_get_userbyid(relowner) from pg_class where relname='scratch'").rows == [["object_reader"]]
        with connect() as other:
            query(other, "set role object_reader")
            error(other, "table scratch", "42P01")
            error(other, "table scratch_v", "42P01")
            query(other, "create temp table scratch(i int); insert into scratch values(1)")
            assert query(other, "table scratch").rows == [["1"]]
        assert set(base.iterdir()) == files
        proc.kill()
        assert proc.wait(30) == -signal.SIGKILL
    with server(root), connect() as c:
        error(c, "table scratch", "42P01")
        error(c, "table scratch_v", "42P01")
        assert set(base.iterdir()) == files
        assert query(c, "select xmin::text, ctid::text from loose").rows == stamp
        assert query(c, """select relpersistence from pg_class
            where relname in ('loose','loose_pkey') order by relname""").rows == [["u"], ["u"]]
        assert query(c, """select c.conname, i.indisprimary, i.indisclustered from pg_constraint c
            join pg_index i on i.indexrelid = c.conindid where c.conname = 'loose_pkey'""").rows == [["loose_pkey","t","t"]]
        error(c, "insert into loose values (1,'again')", "23505")
        error(c, "insert into loose values (null,'none')", "23502")
        assert query(c, "select i,v from loose").rows == [["1","kept"]]
        query(c, "insert into ty.item values (2,'low','(\"(3,high)\",\"{low}\")')")
        assert query(c, "select id,m::text,(ty.wrap(o)).n,(ty.wrap(o)).m::text from ty.seen order by id").rows \
            == [["1","high","2","low"],["2","low","3","high"]]
        assert query(c, "select ty.pick(i.m,1,i)::text from ty.item i where id=1").rows == [["high"]]
        error(c, "select ty.pick('low',0,null)", "23514")
        error(c, "select 'high'::ty.calm", "23514")
        assert query(c, "select pg_get_function_arguments('ty.wrap'::regproc)").rows == [["v ty2.outer_t"]]
        assert query(c, "select own.total(i), sum(i operator(own.+%) 1), row(7,0)::own.pair::int from own.kept").rows \
            == [["3","5","7"]]
        assert query(c, """select obj_description('own.kept'::regclass), obj_description(oid, 'pg_proc')
            from pg_proc where proname = 'total'""").rows == [["still here","sum"]]
        error(c, "insert into own.kept values (-1)", "23514")
        assert query(c, """select pg_get_statisticsobjdef(oid), d.stxdndistinct from pg_statistic_ext e
            join pg_statistic_ext_data d on d.stxoid = e.oid where stxname = 'tallied_ab'""").rows == [[
            "CREATE STATISTICS own.tallied_ab ON a, b, (a + b) FROM tallied",
            '{"1, 2": 4, "1, -1": 4, "2, -1": 4, "1, 2, -1": 4}']]
        error(c, "create statistics on a, b from tallied", "P0001")
        query(c, "drop event trigger watch; create statistics own.again on a, b from tallied")
        error(c, "insert into names values ('ALICE')", "23505")
        assert query(c, "select tableoid::regclass::text,id,k,r from split order by id").rows == [
            ["split_low","1","x","1"],["split_mid_a","11","A","2"],["split_mid_a","12","a",None],["split_new","30","new","1"]]
        assert query(c, "select n from moves order by n").rows == [["split_low"],["split_mid_a"],["split_mid_a"],["split_rest"]]
        assert query(c, "select relid::text from pg_partition_tree('split') order by 1").rows == [
            ["split"],["split_low"],["split_mid"],["split_mid_a"],["split_new"],["split_rest"]]
        assert query(c, "select count(*) from pg_inherits where inhparent = 'split_r'::regclass").rows == [["4"]]
        error(c, "insert into split values (13,'b',1)", "23514")
        error(c, "insert into split values (2,'x',9)", "23503")
        assert query(c, "insert into folded values ('A'),(null) returning tableoid::regclass::text").rows == [["folded_a"],["folded_a"]]
        error(c, "insert into folded values ('b')", "23514")
        error(c, "insert into split values (1,'x',1)", "23505")
        error(c, "insert into refers values (30,'gone')", "23503")
        error(c, "drop index split_low_r_idx", "2BP01")
        query(c, "delete from split where id = 11; insert into split_gone values (1,'free',null)")
        error(c, "insert into split_gone values (2,'free',7)", "23503")
        assert query(c, "table refers").rows == [["1","x"]]
        assert query(c, "select n::text from names where n = 'aLiCe'").rows == [["Alice"]]
        query(c, "insert into articles values (4,'Another cat'); set enable_seqscan = off")
        assert query(c, "select id from articles where search @@ to_tsquery('english','cat') order by id").rows \
            == [["1"], ["3"], ["4"]]
        assert query(c, "select id from articles where to_tsvector('simple', body) @@ 'dog | barked' order by id").rows \
            == [["2"]]
        query(c, "reset enable_seqscan")
        query(c, "insert into moving values (3),(4),(5)")
        assert query(c, "select n from counted order by n").rows == [["2"], ["3"]]
        assert query(c, "select uuid_nil()::text").rows == [["00000000-0000-0000-0000-000000000000"]]
        assert query(c, "select extname from pg_extension where extname <> 'plpgsql' order by 1").rows == [["citext"], ["uuid-ossp"]]
        assert query(c, "select i,s::text,(p).v from snapshot order by i").rows == [["1","z","one"],["2","a","two"]]
        # A queued action must never lend the parent's privileges to
        # child trigger code, even after REFERENCES has been revoked.
        query(c, "delete from parent")
        assert query(c, "select who,current_user from shadow.deleted").rows == [["object_reader","rattledb"]]
        error(c, "insert into source(i) values(0)", "23514")
        assert query(c, "insert into pins(name,b) values('Third',2) returning n,low").rows == [["5","third"]]
        error(c, "insert into pins(name) values('SHOWN')", "23505")
        error(c, "insert into pins(name,n) values('x',1)", "23514")
        error(c, "insert into pins(name,b) values('x',1)", "23514")
        query(c, "set role object_reader")
        assert query(c, "select name from pins").rows == [["Shown"]]
        query(c, "reset role")
        error(c, "drop table vocabulary", "2BP01")
        query(c, "update was_v set b='X' where a=1")
        assert query(c, "select * from was_v order by a").rows[0] == ["1","X","X"]
        assert query(c, "select * from was order by key").rows[0] == ["1","X","5"]
        error(c, "update was set key=100 where key=3", "23514")
        error(c, "update uses set key_id=7", "23503")
        query(c, "delete from vocabulary where term='shown'; set role object_reader")
        assert query(c, "select name from pins").rows == []
        assert query(c, "select i from feed order by i").rows == [["1"], ["2"]]
        assert query(c, "select i from snapshot order by i").rows == [["1"], ["2"]]
        assert query(c, "select n from invoke_feed order by n").rows == [["1"], ["2"]]
        query(c, "create function shadow.show_i(i int) returns int language sql as 'select 99'; "
                 "set search_path=shadow,public")
        assert query(c, "select n from invoke_feed order by n").rows == [["1"], ["2"]]
        assert query(c, "select original()").rows == [["7"]]
        query(c, "create domain shadow.positive as int check(value<0)")
        assert query(c, "insert into audit_input values (7),(9) returning i").rows == [["8"], ["9"]]
        query(c, "reset search_path")
        error(c, "table caller_feed", "42501")
        error(c, "table source", "42501")
        assert query(c, """select has_type_privilege('state','usage'),
            has_type_privilege('positive','usage'),has_type_privilege('point_pair','usage')""").rows == [["t","f","f"]]
    print("object crash passed, private temp ACLs, two refreshed rows and recovered grants")


def stored_types(root):
    """Definitions that name user types, read back by a later server."""
    root.mkdir()
    setup = """create type mood as enum ('x','y'); create type pair as (v int);
        create domain code as text default 'q'::text check (value <> 'y'::mood::text);
        create table t(id int, m mood default 'x'::mood check (m <> 'y'::mood), c code,
          p pair default row(1)::pair, a mood[] default array['x']::mood[],
          g mood generated always as ('x'::mood) stored, s text check (s::mood = 'x'));
        create index ti on t (id) where m = 'x'::mood;
        create table parts(m mood) partition by list (m);
        create table px partition of parts for values in ('x'::mood);
        create table ruled(s text); create table ruled_log(s text);
        create rule r1 as on insert to ruled where new.s::mood = 'x'::mood
          do also insert into ruled_log values (new.s::mood::text);
        create statistics st on (s = 'x'::mood::text), id from t;
        create table lk(like t including all);
        create table inh(n int) inherits (t);
        alter type mood rename to feeling;"""
    insert = "insert into t(id,s) values (1,'x')"
    probe = "select m::text, c::text, p::text, a::text, g::text from t"
    row = ["x", "q", "(1)", "{x}", "x"]
    with server(root):
        with connect() as c:
            query(c, "create database second_types")
        for database in ("rattledb", "second_types"):
            with connect_to(database) as c:
                query(c, setup)
                query(c, insert)
    with server(root):
        for database in ("rattledb", "second_types"):
            with connect_to(database) as c:
                assert query(c, probe).rows == [row]
                query(c, insert)
                assert query(c, probe).rows == [row, row]
                error(c, "insert into t(id,s) values (2,'y')", "23514")
                error(c, "insert into t(id,m) values (2,'y')", "23514")
                query(c, "insert into parts values ('x')")
                query(c, "insert into ruled values ('x')")
                assert query(c, "select s from ruled_log").rows == [["x"]]
                for table in ("lk", "inh"):
                    query(c, f"insert into {table}(id,s) values (1,'x')")
                    error(c, f"insert into {table}(id,s,m) values (2,'x','y')", "23514")
                shown = query(c, "select pg_get_ruledef(r.oid), pg_get_statisticsobjdef(s.oid) "
                                 "from pg_rewrite r, pg_statistic_ext s where r.rulename='r1'").rows
                assert all("feeling" in text and "#type" not in text for text in shown[0]), shown
                error(c, "drop type feeling", "2BP01")


def restart(root):
    # Refusal must precede even creation of a lock file or base directory.
    other = root / "other"
    other.mkdir()
    (other / "sentinel").touch()
    refused = subprocess.run([*CMD, other], capture_output=True, timeout=10)
    assert refused.returncode != 0 and b"not a rattleDB cluster" in refused.stderr
    assert list(other.iterdir()) == [other / "sentinel"]
    with server(root), connect() as c:
        query(c, """create table items(id int, v varchar(3) not null, obsolete bool);
                   insert into items values (1,'Ab',true),(2,'cd',null);
                   alter table items add constraint item_key primary key(id);
                   alter table items drop column obsolete;
                   alter table items rename v to label;
                   alter table items add padded char(3) default upper('x');
                   alter table items add n int default (6 * 7);
                   create table emptied(i int primary key); insert into emptied values(1);
                   truncate emptied; create table gone(i int); drop table gone""")
        query(c, "begin; truncate items; drop table items; rollback")
        query(c, """create function increment(x int) returns int language sql return x+1;
                    create table counters(n int);
                    create function bump() returns trigger language plpgsql as $$
                    begin new.n:=increment(new.n); return new; end $$;
                    create trigger bump before insert on counters for each row execute function bump()""")
        query(c, "begin; drop function bump() cascade; rollback")
        query(c, "create table keyed(id int primary key, up int references keyed); "
                 "create table loose(up int references keyed); alter table loose disable trigger all")
        query(c, "create schema old_catalog; create table old_catalog.docs(id int primary key); "
                 "comment on table old_catalog.docs is 'saved'; alter schema old_catalog rename to library")
        probe = ("select 'library.docs'::regclass::oid, 'library.docs_pkey'::regclass::oid, "
                 "'library'::regnamespace::oid, obj_description('library.docs'::regclass,'pg_class')")
        identities = query(c, probe).rows
        assert identities[0][-1] == "saved"
        check_protocol(c)
        query(c, r"""create table typed_restart(k text[] primary key, v numeric(8,2)[],
                    s varchar(3)[], n inet unique, r int4multirange, b bytea, x real, i smallint);
                    insert into typed_restart values ('[0:1]={a,NULL}','{2.345}','{abc}',
                    '10.0.0.1/24','{[1,3),[3,5)}','\x00ff',1.25,7)""")
        typed = "select * from typed_restart where k='[0:1]={a,NULL}'"
        persisted = query(c, typed).rows
        assert persisted == [["[0:1]={a,NULL}", "{2.35}", "{abc}", "10.0.0.1/24",
                              "{[1,5)}", r"\x00ff", "1.25", "7"]]
        before = snapshot(c)
        query(c, "begin; delete from items where id=1", "T")
        error(c, "insert into items(id,label) values(2,'z')", "23505", "E")
        error(c, "select 1", "25P02", "E")
        assert query(c, "commit").tag == "ROLLBACK"
        with connect() as abandoned:
            query(abandoned, "begin; drop table items", "T")
        assert snapshot(c) == before

        # Even before expansion, 256 x 300 bytes takes more than two pages.
        values = ",".join(f"({i},repeat('a',300))" for i in range(256))
        query(c, "create table big(i int primary key,v text)")
        query(c, "insert into big values " + values)
        assert query(c, "update big set v=v || repeat('b',200)").tag == "UPDATE 256"
        query(c, "alter table big add n int not null default 17")
        assert query(c, "delete from big where i%2=0").tag == "DELETE 128"
        check_big(c)
    with server(root, signal.SIGINT), connect() as c:
        assert snapshot(c) == before
        query(c, "insert into counters values(41)")
        query(c, "insert into loose values(9); delete from loose")
        error(c, "insert into keyed values(1,9)", "23503")
        query(c, "alter table loose enable trigger all")
        error(c, "insert into loose values(9)", "23503")
        assert query(c, "select n,increment(n) from counters").rows == [["42","43"]]
        assert query(c, typed).rows == persisted
        error(c, "update typed_restart set s='{abcd}'", "22001")
        query(c, "update typed_restart set v='{3.456}'")
        assert query(c, "select v from typed_restart").rows == [["{3.46}"]]
        assert query(c, probe).rows == identities
        # The startup schema for Parse must come from the recovered catalog.
        assert list(transcript(c, [parse("select label from items"), sync])) == ["1", "Z 49"]
        error(c, "insert into items(id,label) values(1,'x')", "23505")
        error(c, "insert into items(id) values(3)", "23502")
        error(c, "insert into items(id,label) values(3,'abcd')", "22001")
        query(c, "insert into items(id,label) values(3,'abc')")
        assert query(c, "select * from items where id=3").rows == [["3", "abc", "X  ", "42"]]
        query(c, "insert into emptied values(1)")
        check_big(c)
    stored_types(root / "types")
    print("restart passed, SIGTERM and SIGINT, 256 rows updated, 128 retained, 2 frames")


def check_big(c):
    rows = query(c, "select * from big order by i").rows
    assert rows == [[str(i), "a" * 300 + "b" * 200, "17"] for i in range(1, 256, 2)]


def written(proc):
    return int(next(line.split()[1] for line in Path(f"/proc/{proc.pid}/io").read_text().splitlines()
                    if line.startswith("wchar:")))


def extended(c, value):
    """Flush both provisional tags without ending the implicit transaction."""
    for sql, tag in [("insert into ledger values($1)", "INSERT 0 1"),
                     ("update total set n=n+$1", "UPDATE 1")]:
        for message in (parse(sql), bind([str(value).encode()]), execute(), (b"H", b"")):
            c._send(*message)
        for expected in "12C":
            kind, body = c._read_message()
            assert kind == expected, kind
        assert body.cstring() == tag


def ready(c):
    # All expected CommandComplete messages have already been read.
    kind, body = c._read_message()
    assert kind == "Z" and body.body == b"I", kind
    return True


def race(proc, c, implicit):
    if implicit:
        c._send(*sync)
    else:
        c._send(b"Q", b"COMMIT\0")
    time.sleep(random.uniform(0, .002))
    proc.kill()
    assert proc.wait(30) == -signal.SIGKILL
    try:
        if not implicit:
            kind, body = c._read_message()
            assert kind == "C" and body.cstring() == "COMMIT", kind
        return ready(c)
    except pgclient.ProtocolError:
        # Without ReadyForQuery the outcome is unknown until recovery.
        return False


def interrupt_copy(proc, c, batch=None):
    """Kill during a COPY of 96 rows. Without a batch number there is no Sync,
    so nothing may survive, wherever the kill falls. With one, the rows go to
    `copied` and Sync races the kill. Returns whether the commit was answered."""
    name, sent = ("copied", 96) if batch is not None else ("payload", random.choice([95, 96, 96]))
    for message in (parse(f"copy {name} from stdin"), bind(), execute()):
        c._send(*message)
    for expected in "12G":
        kind, _ = c._read_message()
        assert kind == expected, kind
    first = "" if batch is None else f"{batch}\t"
    c._send(b"d", b"".join(f"{first}{-j}\t".encode() + b"y" * 800 + b"\n" for j in range(1, sent + 1)))
    if sent == 96:
        # The server writes the rows after CopyDone.
        c._send(b"c", b"")
    if batch is not None:
        c._send(*sync)
    time.sleep(random.choice([0, random.uniform(0, .01), random.uniform(0, .1)]))
    proc.kill()
    assert proc.wait(30) == -signal.SIGKILL
    tag = received_tag(c)
    assert tag in (None, "COPY 96")
    if batch is None or tag is None:
        return False
    try:
        return ready(c)
    except pgclient.ProtocolError:
        return False


def interrupt(proc, c, statement):
    # Wait until the writer has actually issued writes, then kill it at a
    # random point in the page work. Do not send COMMIT for these attempts.
    threshold = written(proc) + random.randint(1, 32000)
    c._send(b"Q", statement.encode() + b"\0")
    deadline = time.monotonic() + 30
    while written(proc) < threshold:
        assert time.monotonic() < deadline, statement
        if select.select([c.sock], [], [], 0)[0]:
            break
        time.sleep(random.uniform(.0001, .001))
    proc.kill()
    assert proc.wait(30) == -signal.SIGKILL
    return not received_tag(c)


def received_tag(c):
    # Drain after SIGKILL to distinguish an interrupted operation from
    # one that completed within a still uncommitted transaction.
    try:
        kind, body = c._read_message()
    except pgclient.ProtocolError:
        return None
    assert kind == "C", kind
    return body.cstring()


def verify(c, committed, pending, audit=False, copied=()):
    assert query(c, "select has_table_privilege('ledger_reader','ledger','SELECT')").rows == [['t']]
    assert query(c, "select has_table_privilege('ledger_reader','ledger','DELETE')").rows == [['f']]
    assert query(c, "select count(*) from pg_namespace where nspname='abandoned'").rows == [["0"]]
    assert query(c, "select * from durable.marker").rows == [["1"]]
    assert query(c, "select * from typed").rows == [
        ["123456789012345678901234567890123456789.460", "2024-01-01 00:00:00+00", '{"a": 2}']]
    actual = query(c, "select i from ledger order by i").rows
    if audit:
        # Exact equality excludes missing, duplicate and orphan audit rows.
        assert query(c, "select id from audit_log order by id").rows == actual
    expected = [[str(i)] for i in committed]
    if pending is not None and actual == expected + [[str(pending)]]:
        committed.append(pending)
    else:
        assert actual == expected, (actual, expected, pending)
    assert query(c, "select * from total").rows == [[str(sum(committed))]]
    assert query(c, "select * from payload order by i").rows == [
        [str(i), "x" * 800] for i in range(96)]
    # The unfiltered queries above use heap scans. Repeat via indexed
    # ranges that include every provisional ledger key and COPY sentinel.
    assert query(c, "select i from ledger where i>=0 order by i").rows == actual
    assert not query(c, "select i from payload where i<0").rows
    assert not query(c, "select i from payload where v>='y'").rows
    error(c, "select * from transient", "42P01")
    # Each COPY that raced a kill is there with all its rows or none.
    found = query(c, "select n, count(*), sum(i), min(length(v)) from copied group by n order by n").rows
    assert all(row[1:] == ["96", "-4656", "800"] for row in found), found
    assert set(copied) <= {int(row[0]) for row in found}, (copied, found)
    query(c, "set enable_seqscan = off")
    assert query(c, "select count(*) from copied where n >= 0").rows == [[str(96 * len(found))]]
    query(c, "set enable_seqscan = on")


def crash(root, n, audit=False):
    committed = []
    pending = None
    mid = [0, 0, 0]
    copies = before_sync = sync_races = 0
    copied = []
    acks = 0
    with server(root), connect() as c:
        query(c, """create schema durable; create table durable.marker(i int);
                    insert into durable.marker values(1);
                    create table ledger(i int primary key);
                    create table typed(n numeric(44,3), z timestamptz, j jsonb);
                    insert into typed values (123456789012345678901234567890123456789.4599,
                                              '2024-01-01 02:00:00+02','{"a":2}');
                    create table total(n int); insert into total values(0);
                    create table payload(i int primary key, v text);
                    create unique index payload_vi on payload(v,i);
                    create table copied(n int, i int, v text, primary key(n,i));
                    create index ledger_desc on ledger(i desc); create role ledger_reader; grant select on ledger to ledger_reader""")
        if audit:
            query(c, """create table audit_log(id int primary key);
                        create function audit_write() returns trigger language plpgsql as $$
                        begin insert into audit_log values(new.i); return null; end $$;
                        create trigger audit after insert on ledger for each row execute function audit_write()""")
        query(c, "insert into payload values " +
              ",".join(f"({i},repeat('x',800))" for i in range(96)))
    with (root / "acks").open("w") as log:
        for i in range(1, n + 1):
            with server(root) as proc, connect() as c:
                verify(c, committed, pending, audit, copied)
                pending = None
                # Both the ledger and its independent checksum must survive.
                if i % 2:
                    extended(c, 2*i)
                    c._send(*sync)
                    assert ready(c)
                else:
                    query(c, f"begin; insert into ledger values({2*i}); update total set n=n+{2*i}", "T")
                    assert query(c, "commit").tag == "COMMIT"
                print(2*i, file=log, flush=True)
                committed.append(2*i)
                acks += 1
                query(c, f"begin; insert into ledger values(-{i}); delete from total; delete from typed; rollback")
                mode = i % 7
                if mode <= 3:
                    query(c, f"begin; insert into ledger values({2*i+1}); update total set n=n+{2*i+1}", "T")
                elif mode in (4, 5):
                    extended(c, 2*i+1)
                if mode in (3, 4):
                    sync_races += int(mode == 4)
                    if race(proc, c, mode == 4):
                        print(2*i+1, file=log, flush=True)
                        committed.append(2*i+1)
                        acks += 1
                    else:
                        pending = 2*i+1
                elif mode == 5:
                    # Even after both CommandComplete replies, without Sync
                    # neither the ledger entry nor its checksum may survive.
                    proc.kill()
                    assert proc.wait(30) == -signal.SIGKILL
                    before_sync += 1
                elif mode == 6:
                    copies += 1
                    if copies % 2:
                        interrupt_copy(proc, c)
                    elif interrupt_copy(proc, c, i):
                        copied.append(i)
                else:
                    query(c, "create schema abandoned; create table abandoned.docs(x int); create table transient(i int); insert into transient values(1)", "T")
                    if mode == 1:
                        # Until it changes an older object the block keeps its
                        # writes to itself, and the UPDATE would touch no page.
                        query(c, "alter table total add extra int", "T")
                    operations = ["alter table payload add extra int default 7",
                                  "update payload set v=repeat('z',800)", "truncate payload"]
                    mid[mode] += interrupt(proc, c, operations[mode])
            if i % 10 == 0:
                print(i, "kills,", acks, "ACKs, interrupted ALTER/UPDATE/TRUNCATE", mid, flush=True)
        with server(root), connect() as c:
            verify(c, committed, pending, audit, copied)
            error(c, "insert into ledger values(2)", "23505")
    if n >= 7:
        assert copies and before_sync and sync_races
    if n >= 100:
        assert all(mid), mid
    print("pre-Sync kills", before_sync, "Sync races", sync_races, "interrupted COPY", copies, "answered", len(copied))
    print(n, "kills passed,", acks, "ACKs,", len(committed) - acks, "unacknowledged commits")


def dml(root, n):
    """Kill before, during and after commit. Verify every recovered prefix."""
    seen, committed = set(), set()
    acks = 0

    def allocate(c, status):
        value = int(query(c, "select nextval('numbers')", status).rows[0][0])
        assert value not in seen, value
        seen.add(value)
        return value

    def verify(c, possible):
        actual = {int(i) for i, in query(c, "select id from parent").rows}
        assert actual == committed or possible is not None and actual == committed | {possible}
        committed.update(actual)
        children = query(c, "select id,p,n from child order by id").rows
        assert children == [[str(i), str(i), "1"] for i in sorted(actual)]
        assert not query(c, "select c.id from child c left join parent p on c.p=p.id where p.id is null or c.n<=0").rows
        error(c, "select * from discarded", "42P01")
        allocate(c, "I")

    with server(root), connect() as c:
        query(c, """create sequence numbers cache 7;
                 create table parent(id bigint primary key);
                 create table child(id bigint primary key, p bigint references parent on delete cascade
                    on update cascade, n int check(n>0)); create index by_parent on child(p)""")
    for step in range(n):
        possible = None
        with server(root) as proc, connect() as c:
            query(c, "begin", "T")
            i = allocate(c, "T")
            query(c, f"insert into parent values({i}); insert into child values({i},{i},1); savepoint keep", "T")
            allocate(c, "T")
            query(c, f"create table discarded(i int); update parent set id=-id where id={i}", "T")
            assert query(c, f"select p from child where id={i}", "T").rows == [[str(-i)]]
            query(c, "delete from parent", "T")
            assert not query(c, "select * from child", "T").rows
            error(c, "insert into child values(-1,0,0)", "23514", "E")
            query(c, "rollback to keep", "T")
            if step % 3 == 0:
                query(c, "commit")
                committed.add(i)
                acks += 1
                query(c, "begin", "T")
                allocate(c, "T")
                interrupt(proc, c, "delete from parent")
            elif step % 3 == 1:
                if race(proc, c, False):
                    committed.add(i)
                    acks += 1
                else:
                    possible = i
            else:
                allocate(c, "T")
                proc.kill()
                assert proc.wait(30) == -signal.SIGKILL
        with server(root), connect() as c:
            verify(c, possible)
    print(n, "DML crashes passed,", len(seen), "distinct values,", acks, "ACKs,", len(committed), "committed")


def analyze(root, n):
    """Kill during ANALYZE and VACUUM ANALYZE. Statistics are all-or-nothing and acked ones survive.

    A second database `st_db2`, copied from rattledb, has the same relation OIDs
    but its own statistics and toggles btree_gist while the server is killed:
    the opclasses follow the durable extension record of each database."""
    import threading
    acked = 0
    target = None
    # btree_gist in st_db2: True/False once a toggle was acknowledged.
    ext = {"state": None}
    exclusions = [0]

    def verify_ext(c, d):
        # rattledb keeps btree_gist and its exclusion constraint across every kill.
        assert query(c, "select count(*) from pg_extension where extname='btree_gist'").rows == [["1"]]
        assert query(c, "select count(*) from pg_opclass where opcname='gist_int4_ops'").rows == [["1"]]
        k = exclusions[0] = exclusions[0] + 1
        query(c, f"insert into sx values ({k}, '[1,5)')")
        error(c, f"insert into sx values ({k}, '[3,9)')", "23P01")
        query(c, "create index st_gist on st using gist (k); drop index st_gist")
        installed = query(d, "select count(*) from pg_extension where extname='btree_gist'").rows[0][0] == "1"
        if ext["state"] is not None:
            assert installed == ext["state"], (installed, ext)
        opclasses = query(d, "select count(*) from pg_opclass where opcname='gist_int4_ops'").rows
        assert opclasses == [["1" if installed else "0"]], (opclasses, installed)
        if installed:
            query(d, "create index st_gist on st using gist (k); drop index st_gist")
        else:
            error(d, "create index st_gist on st using gist (k)", "42704")
        # st_db2 analyzed its own, different contents: rattledb's pg_stats never shows them.
        assert query(d, "select n_distinct from pg_stats where tablename='st' and attname='k'").rows == [["-1"]]
        return installed

    def verify(c):
        rows = query(c, "select attname, n_distinct, null_frac from pg_stats where tablename='st' order by attname").rows
        if not acked:
            assert len(rows) in (0, 2), rows
            return
        assert rows == [["id", "-1", "0"], ["k", "-0.2", "0"]], rows
        tuples = query(c, "select reltuples from pg_class where relname='st'").rows
        assert tuples == [["100"]], tuples
        # Like PostgreSQL, a crash discards the cumulative counters (they restart at zero),
        # while the statistics themselves (pg_statistic, reltuples) are durable.
        count, stamp = query(c, "select analyze_count, last_analyze is null from pg_stat_user_tables where relname='st'").rows[0]
        assert (count, stamp) == ("0", "t"), (count, stamp)
        if target is not None:
            # Twenty values, five rows each: the default target keeps all 20 as most common,
            # target 7 keeps 7. Statistics from before the SET STATISTICS may still be there.
            got = query(c, "select array_length(most_common_vals::text::int[], 1) from pg_stats where tablename='st' and attname='k'").rows
            assert got in ([["7"]], [["20"]]), got

    with server(root):
        with connect() as c:
            query(c, "create table st(id int primary key, k int); insert into st select g, g % 20 from generate_series(1, 100) g")
            query(c, "create extension btree_gist; create table sx(k int, r int4range, exclude using gist (k with =, r with &&))")
        with connect_to("postgres") as p:
            query(p, "create database st_db2 template rattledb")
        with connect_to("st_db2") as d:
            assert query(d, "select count(*) from pg_extension where extname='btree_gist'").rows == [["1"]]
            query(d, "drop table sx; update st set k = id; analyze st")
    for step in range(n):
        with server(root) as proc, connect() as c, connect_to("st_db2") as d:
            verify(c)
            installed = verify_ext(c, d)
            toggle = "drop extension btree_gist" if installed else "create extension btree_gist"
            toggled = {}

            def flip():
                try:
                    with connect_to("st_db2") as e:
                        response = e.query(toggle)
                        toggled["ok"] = not any(r.error for r in response)
                except Exception:
                    toggled["ok"] = False
            flipper = threading.Thread(target=flip)
            flipper.start()
            statement = "analyze st" if step % 2 else "vacuum analyze st"
            state = {}

            def run():
                try:
                    with connect() as d:
                        response = d.query(statement)
                        state["ok"] = not any(r.error for r in response)
                except Exception:
                    state["ok"] = False
            worker = threading.Thread(target=run)
            worker.start()
            time.sleep(random.random() * .02)
            if step % 3 == 0:
                worker.join()
                if state.get("ok"):
                    acked += 1
                if step % 6 == 0:
                    query(c, "alter table st alter column k set statistics 7")
                    target = 7
            if step % 4 == 0:
                flipper.join()
            proc.kill()
            assert proc.wait(30) == -signal.SIGKILL
            worker.join()
            flipper.join()
            if state.get("ok") and step % 3 != 0:
                acked += 1
            ext["state"] = (not installed) if toggled.get("ok") else None
    with server(root), connect() as c, connect_to("st_db2") as d:
        verify(c)
        verify_ext(c, d)
        query(c, "analyze st")
        rows = query(c, "select attname from pg_stats where tablename='st'").rows
        assert len(rows) == 2, rows
        got = query(c, "select array_length(most_common_vals::text::int[], 1) from pg_stats where tablename='st' and attname='k'").rows
        assert got == [["7" if target else "20"]], (got, target)
    print(n, "ANALYZE crashes passed,", acked, "acked analyses")


def readers(root):
    """Kill with two old guards, a committed transfer and an incomplete one."""
    with server(root) as proc, connect() as w, connect() as r, connect() as s:
        query(w, "create table pair(k int primary key,v int); insert into pair values(1,40),(2,60)")
        read = "select k,v from pair order by k"
        old = query(w, read).rows
        query(r, "begin isolation level repeatable read", "T")
        assert query(r, read, "T").rows == old
        query(w, "begin; update pair set k=3,v=30 where k=1", "T")
        assert query(s, read).rows == old
        query(w, "update pair set k=4,v=70 where k=2; commit")
        query(s, "begin isolation level repeatable read", "T")
        new = query(s, read, "T").rows
        assert new == [["3","30"],["4","70"]]
        query(w, "begin; delete from pair where k=3", "T")
        assert query(r, read, "T").rows == old and query(s, read, "T").rows == new
        proc.kill()
        proc.wait()
    with server(root), connect() as c:
        assert query(c, read).rows == new
        assert query(c, "select v from pair where k=4").rows == [["70"]]
    print("old readers, partial writer, restart and index passed")


def copy_rows(conn, table, data):
    """COPY FROM inside a block."""
    conn._send(b"Q", f"copy {table} from stdin\0".encode())
    kind = conn._read_message()[0]
    assert kind == "G", kind
    conn._send(b"d", data.encode())
    conn._send(b"c", b"")
    while (kind := conn._read_message()[0]) != "Z":
        assert kind == "C", kind


def writers(root):
    """Kill with private writes, blocked waiters and a racing decision."""
    from contextlib import ExitStack
    read = "select k,v from cuts order by k"
    with server(root) as proc, ExitStack() as stack:
        admin = stack.enter_context(connect())
        query(admin, "create table cuts(k int primary key,v int); create index cv on cuts(v); "
                     "insert into cuts select g,0 from generate_series(1,8) g; "
                     "create table loads(n int primary key,w int)")
        writers = [stack.enter_context(connect()) for _ in range(4)]
        waiters = [stack.enter_context(connect()) for _ in writers]
        for i, w in enumerate(writers):
            query(w, f"begin; update cuts set v={i+1} where k in ({i+1},{i+5})", "T")
            base = i*100
            copy_rows(w, "loads", "".join(f"{base+n}\t{i}\n" for n in (1,2,3)))
            query(w, f"merge into loads t using (values({base+1},{i}),({base+50},{i})) s(n,w) on t.n=s.n "
                     "when matched then update set w=t.w+10 when not matched then insert values(s.n,s.w)", "T")
        assert query(admin, read).rows == [[str(k),"0"] for k in range(1,9)]
        query(writers[0], "commit")
        for i, c in enumerate(waiters):
            c._send(b"Q", f"update cuts set v=90 where k={2+i%2}\0".encode())
        deadline = time.monotonic() + 5
        while query(admin, "select count(*) from pg_locks where not granted").rows != [["4"]]:
            assert time.monotonic() < deadline
        writers[3]._send(b"Q", b"commit\0")
        time.sleep(random.uniform(0,.002))
        proc.kill()
        proc.wait()
    for _ in range(2):
        with server(root), connect() as c:
            rows = query(c, read).rows
            outcomes = [[[str(k), str(1 if k in (1,5) else last if k in (4,8) else 0)]
                         for k in range(1,9)] for last in (0,4)]
            assert rows in outcomes, rows
            # The racing writer's COPY and MERGE share the fate of its UPDATE.
            committed = (0,3) if rows == outcomes[1] else (0,)
            loaded = [[str(i*100+n), str(i+10 if n == 1 else i)] for i in committed for n in (1,2,3,50)]
            assert query(c, "select n,w from loads order by n").rows == loaded
            assert query(c, "select k from cuts where v=1 order by k").rows == [["1"],["5"]]
    print("4 writers, 4 blocked updates, durable ACK, atomic racing commit and 2 restarts passed")


def tags(c):
    out = []
    while True:
        kind, body = c._read_message()
        if kind == "Z":
            return out
        if kind == "C":
            out.append(body.cstring())
        if kind == "E":
            out.append(pgclient._fields(body)["C"])


def bulk(root):
    """Private write sets larger than their allowance move to the
    serialized path instead of failing with 53200. The 32 MB budget
    holds the 20,000-row image and its rebuilds, so readers keep their
    snapshot; each bulk change is larger than the 8 MB allowance. A
    normal buffer pool keeps the bulk statements fast."""
    base = "insert into big select g, repeat('a',200) from generate_series(1,8000) g"
    count = "select count(*), sum(id), count(distinct pad) from big"
    big_rows = [["20000", str(20000 * 20001 // 2), "2"]]
    base_rows = [["8000", str(8000 * 8001 // 2), "1"]]
    restore = "delete from big where id > 8000; update big set pad=repeat('a',200)"
    with server(root, env={"RATTLEDB_SNAPSHOT_BYTES": "32000000", "RATTLEDB_SNAPSHOT_CHECK": "1"},
                buffers="1000"), \
            connect() as c, connect() as o:
        query(c, "create table big(id int primary key, pad text); create table small(k int primary key, v int)")
        query(c, base + "; insert into small values (1,0),(2,0)")
        query(c, "vacuum big")
        # Autocommit bulk insert and bulk update.
        query(c, "insert into big select g, repeat('b',200) from generate_series(8001,20000) g")
        assert query(c, count).rows == big_rows
        query(c, restore)
        query(c, "vacuum big")
        query(c, "update big set pad=repeat('c',600)")
        assert query(c, count).rows == base_rows
        query(c, restore)
        query(c, "vacuum big")
        # Inside a block: earlier private changes and savepoints survive
        # the switch, and a later savepoint still rolls back.
        query(c, "begin; update small set v=1 where k=1; savepoint a; update small set v=9 where k=2", "T")
        query(c, "insert into big select g, repeat('d',200) from generate_series(8001,20000) g", "T")
        query(c, "rollback to a", "T")
        assert query(c, count, "T").rows == base_rows
        query(c, "insert into big select g, repeat('d',200) from generate_series(8001,20000) g", "T")
        # A reader still uses the published image (no wait on the writer).
        assert query(o, count).rows == base_rows
        query(c, "savepoint b; update big set pad=repeat('e',600) where id <= 8000", "T")
        assert query(c, "select k,v from small order by k", "T").rows == [["1","1"],["2","0"]]
        query(c, "savepoint z; delete from big where id > 19000; rollback to z; commit")
        assert query(o, count).rows == big_rows
        assert query(o, "select k,v from small order by k").rows == [["1","1"],["2","0"]]
        query(c, restore)
        query(c, "vacuum big")
        query(c, "begin; update small set v=2 where k=2; update big set pad=repeat('f',600); commit")
        assert query(o, count).rows == base_rows
        query(c, restore)
        query(c, "vacuum big")
        # REPEATABLE READ keeps its cut and is not capped.
        query(c, "begin isolation level repeatable read; select count(*) from small", "T")
        query(o, "update small set v=3 where k=1")
        query(c, "insert into big select g, repeat('g',200) from generate_series(8001,20000) g", "T")
        assert query(c, "select v from small where k=1", "T").rows == [["1"]]
        query(c, "commit")
        assert query(o, count).rows == big_rows
        query(c, restore)
        query(c, "vacuum big")
        # Other writers keep working while and after a large set switches.
        query(c, "begin; insert into big select g, repeat('h',200) from generate_series(8001,20000) g", "T")
        o._send(b"Q", b"update small set v=7 where k=1\0")
        query(c, "commit")
        assert tags(o) == ["UPDATE 1"]
        assert query(o, "select v from small where k=1").rows == [["7"]]
        assert query(o, count).rows == big_rows
        # Ordinary small private writes still run after the bulk commits.
        query(c, restore)
        query(c, "vacuum big")
        query(c, "begin; update small set v=8 where k=1", "T")
        query(o, "update small set v=8 where k=2")
        query(c, "commit")
        assert query(o, "select k,v from small order by k").rows == [["1","8"],["2","8"]]
    print("bulk insert/update autocommit, in blocks, savepoints, RR and concurrent writers passed")


def concurrent(root):
    from concurrent.futures import ThreadPoolExecutor
    from threading import Barrier
    clients, rounds, keys = 8, 100, 5
    start = Barrier(clients, timeout=30)

    def worker(_):
        with connect() as c:
            values = []
            error(c, "select currval('numbers')", "55000")
            start.wait()
            for j in range(rounds):
                sql = (f"insert into counters values({j % keys},1) on conflict(k) do update "
                       "set n=counters.n+excluded.n returning nextval('numbers')")
                value = query(c, sql).rows[0][0]
                assert query(c, "select currval('numbers'),lastval()").rows == [[value, value]]
                query(c, f"insert into events values({value},{j % keys})")
                values.append(int(value))
            return values

    def race_fk(worker_id):
        # Either the insert wins and RESTRICT prevents deletion, or the
        # delete wins and the insert must fail. Race four pairs of clients.
        with connect() as c:
            start.wait()
            results = set()
            for j in range(rounds):
                key = (worker_id // 2) * rounds + j
                sql = (f"delete from parents where id={key}" if worker_id % 2
                       else f"insert into children values({key})")
                reply = c.query(sql)
                assert reply.status == "I"
                if reply[-1].error:
                    assert reply[-1].error["C"] == "23503", reply
                else:
                    assert reply[-1].tag in ("DELETE 1", "INSERT 0 1")
                    results.add(key)
            return results

    with server(root), connect() as c, ThreadPoolExecutor(clients) as pool:
        query(c, """create sequence numbers cache 5; create table counters(k int primary key,n int);
                    create table events(id bigint primary key, k int references counters on delete cascade);
                    create index events_by_key on events(k)""")
        values = [v for group in pool.map(worker, range(clients)) for v in group]
        assert sorted(values) == list(range(1, clients * rounds + 1))
        assert query(c, "select * from counters order by k").rows == [
            [str(k), str(clients * rounds // keys)] for k in range(keys)]
        assert query(c, "select k,count(*) from events group by k order by k").rows == [
            [str(k), str(clients * rounds // keys)] for k in range(keys)]
        query(c, "delete from counters")
        assert not query(c, "select * from events").rows
        total = clients // 2 * rounds
        query(c, f"""create table parents(id int primary key);
                     create table children(id int primary key references parents on delete restrict);
                     insert into parents select g from generate_series(0,{total-1}) g""")
        results = list(pool.map(race_fk, range(clients)))
        inserted = set().union(*results[::2])
        deleted = set().union(*results[1::2])
        assert inserted.isdisjoint(deleted) and inserted | deleted == set(range(total))
        for table in ("parents", "children"):
            assert query(c, f"select id from {table} order by id").rows == [[str(k)] for k in sorted(inserted)]
        print(clients, "clients,", len(values), "distinct values and cascading rows,", keys,
              "exact counters,", total, "FK races,", len(inserted), "insert wins,", len(deleted), "delete wins")


def serials(root, rounds=5):
    """Kill the server under 8 sessions taking serial values (some in
    transactions that roll back) and upserting shared keys, half of them
    in a second database copied from the first. Each database's counter
    is its own: the copy continues from the template's live value, no
    value is ever handed out twice within a database, and every
    acknowledged commit survives."""
    import threading
    clients, keys = 8, 4
    names = ["rattledb", "seqdb"]
    seen = {d: [] for d in names}
    committed = {d: [] for d in names}
    upserts = [0, 0]  # acknowledged, attempted
    failures = []
    guard = threading.Lock()

    def worker(i, stop):
        rng = random.Random(i)
        d = names[i % 2]
        try:
            with connect_to(d) as c:
                while not stop.is_set():
                    if rng.random() < .3:
                        with guard:
                            upserts[1] += 1
                        query(c, f"insert into tally values({rng.randrange(keys)},1) "
                                 "on conflict(k) do update set n=tally.n+excluded.n")
                        with guard:
                            upserts[0] += 1
                        continue
                    query(c, "begin", "T")
                    value = int(query(c, f"insert into ids(w) values({i}) returning id", "T").rows[0][0])
                    with guard:
                        seen[d].append(value)
                    keep = rng.random() < .6
                    query(c, "commit" if keep else "rollback")
                    if keep:
                        with guard:
                            committed[d].append(value)
        except (OSError, pgclient.ProtocolError):
            pass
        except BaseException as exc:
            with guard:
                failures.append(repr(exc))

    with server(root):
        with connect() as c:
            query(c, "create table ids(id serial primary key, w int); create table tally(k int primary key, n int)")
            for _ in range(3):
                committed["rattledb"].append(int(query(c, "insert into ids(w) values(-1) returning id").rows[0][0]))
            seen["rattledb"] += committed["rattledb"]
        with connect_to("postgres") as p:
            query(p, "create database seqdb template rattledb")
        with connect_to("seqdb") as c:
            first = int(query(c, "insert into ids(w) values(-1) returning id").rows[0][0])
            assert first == 4, first
            assert query(c, "select count(*) from ids").rows == [["4"]]
            seen["seqdb"] += [1, 2, 3, first]
            committed["seqdb"] += [1, 2, 3, first]
        with connect() as c:
            assert int(query(c, "select nextval('ids_id_seq')").rows[0][0]) == 4
            seen["rattledb"].append(4)
    for r in range(rounds):
        with server(root) as proc:
            stop = threading.Event()
            threads = [threading.Thread(target=worker, args=(r * clients + i, stop)) for i in range(clients)]
            for th in threads:
                th.start()
            time.sleep(random.uniform(.3, 1.2))
            proc.kill()
            proc.wait()
            stop.set()
            for th in threads:
                th.join(30)
            assert not failures, failures[:3]
        with server(root):
            total = 0
            for d in names:
                with connect_to(d) as c:
                    stored = [int(row[0]) for row in query(c, "select id from ids order by id").rows]
                    assert len(stored) == len(set(stored))
                    assert set(committed[d]) <= set(stored), (d, sorted(set(committed[d]) - set(stored))[:5])
                    # Values seen by rolled-back or unacknowledged inserts are never stored again.
                    assert not (set(stored) - set(seen[d])), (d, sorted(set(stored) - set(seen[d]))[:5])
                    fresh = int(query(c, "insert into ids(w) values(-1) returning id").rows[0][0])
                    assert fresh > max(seen[d]), (d, fresh, max(seen[d]))
                    seen[d].append(fresh)
                    committed[d].append(fresh)
                    total += int(query(c, "select coalesce(sum(n),0) from tally").rows[0][0])
                    assert len(query(c, "select k from tally").rows) <= keys
            assert upserts[0] <= total <= upserts[1], (upserts, total)
    for d in names:
        assert len(seen[d]) == len(set(seen[d])), d
    print(rounds, "kills,", sum(map(len, seen.values())), "values handed out once in", len(names), "databases,",
          sum(map(len, committed.values())), "committed,", upserts[0], "acknowledged upserts")


def hot_upserts(root, seconds=10):
    """8 sessions upsert and update two hot keys whose rows grow and
    shrink, so updates move the row while upserts probe it. READ COMMITTED upserts
    never fail and none is lost; REPEATABLE READ may only raise 40001."""
    import threading
    clients, keys = 8, 2
    counts = {"rc": 0, "rr": 0, "rr40001": 0}
    failures = []
    guard = threading.Lock()
    stop = threading.Event()
    grow = ("insert into hot values({k},1,'x') on conflict(k) do update set n=hot.n+1, "
            "pad=case when length(hot.pad) > 3000 then 'x' else hot.pad || repeat('y', 97) end")

    def worker(i):
        rng = random.Random(i)
        try:
            with connect() as c:
                while not stop.is_set():
                    sql = grow.format(k=rng.randrange(keys))
                    roll = rng.random()
                    if roll < .3:
                        query(c, sql)
                        kind = "rc"
                    elif roll < .6:
                        # A plain update moves the row without the key
                        # reservation upserts queue on.
                        # SERIALIZABLE now runs concurrently under SSI, so it
                        # may raise 40001 on a hot row just like REPEATABLE READ.
                        serial = rng.random() < .7
                        if serial:
                            query(c, "begin isolation level serializable", "T")
                            response = c.query(
                                f"update hot set n=n+1, pad=case when length(pad) > 3000 then 'x' "
                                f"else pad || repeat('z', 89) end where k={rng.randrange(keys)}")
                            code = next((r.error["C"] for r in response if r.error), None)
                            if code == "40001":
                                query(c, "rollback")
                                with guard:
                                    counts["rr40001"] += 1
                                continue
                            assert code is None, (code, [r.error for r in response if r.error])
                            tag = response[-1].tag
                            commit_res = c.query("commit")
                            commit_code = next((r.error["C"] for r in commit_res if r.error), None)
                            if commit_code == "40001":
                                with guard:
                                    counts["rr40001"] += 1
                                continue
                            assert commit_code is None, (commit_code, [r.error for r in commit_res if r.error])
                        else:
                            tag = query(c, f"update hot set n=n+1, pad=case when length(pad) > 3000 then 'x' "
                                           f"else pad || repeat('z', 89) end where k={rng.randrange(keys)}", "I").tag
                        if tag != "UPDATE 1":
                            continue
                        kind = "rc"
                    elif roll < .8:
                        query(c, "begin", "T")
                        query(c, sql, "T")
                        query(c, sql, "T")
                        query(c, "commit")
                        kind = "rc"
                        with guard:
                            counts[kind] += 1
                    else:
                        query(c, "begin isolation level repeatable read", "T")
                        response = c.query(sql)
                        code = next((r.error["C"] for r in response if r.error), None)
                        if code == "40001":
                            query(c, "rollback")
                            with guard:
                                counts["rr40001"] += 1
                            continue
                        assert code is None, (sql, code, [r.error for r in response if r.error])
                        query(c, "commit")
                        kind = "rr"
                    with guard:
                        counts[kind] += 1
        except BaseException as exc:
            with guard:
                failures.append(repr(exc))

    with server(root), connect() as c:
        query(c, "create table hot(k int primary key, n int, pad text)")
        threads = [threading.Thread(target=worker, args=(i,)) for i in range(clients)]
        for th in threads:
            th.start()
        time.sleep(seconds)
        stop.set()
        for th in threads:
            th.join(60)
        assert not failures, failures[:3]
        total = int(query(c, "select coalesce(sum(n),0) from hot").rows[0][0])
        assert total == counts["rc"] + counts["rr"], (counts, total)
    print(clients, "sessions,", total, "upserts on", keys, "moving rows,", counts["rr40001"], "RR 40001")


def connect_to(database):
    # With two buffers nearly every page change waits for the disk, which the
    # other suites use too.
    return pgclient.connect("127.0.0.1", PORT, database=database, timeout=120)


def files(root):
    return sorted(p.name for p in (root / "db" / "base").iterdir())


def search_names(root):
    """A restart with a login setting that names a text search configuration, two databases
    that number their configurations alike, and a typed table."""
    root.mkdir()
    name = "default_text_search_config"

    def login(database, user="r", **params):
        return pgclient.connect("127.0.0.1", PORT, user=user, database=database, timeout=120, **params)

    def warned(c):
        return [(n["S"], n["C"], n["M"]) for n in c.startup_notices]

    invalid = [("WARNING", "22023", f'invalid value for parameter "{name}": "cfg.hotel"')]
    with server(root), connect() as c:
        query(c, "create database s1")
        query(c, "create database s2")
        query(c, "create role r login")
        with connect_to("s1") as s1:
            query(s1, "create schema cfg")
            query(s1, "grant usage on schema cfg to r")
            query(s1, "create text search configuration cfg.hotel (copy = french)")
            query(s1, "create table docs(lang regconfig, body text)")
            query(s1, "grant select on docs to r")
            query(s1, "insert into docs values('cfg.hotel', 'hotels'), ('english', 'running')")
            query(s1, f"alter role r set {name} = 'cfg.hotel'")
            query(s1, "create type lim as (a varchar(3), n numeric(5,2))")
            query(s1, "create table tl of lim")
        with connect_to("s2") as s2:
            query(s2, "create text search configuration first (copy = simple)")
            query(s2, "create table d2(lang regconfig)")
            query(s2, "insert into d2 values('first')")
            stored = query(s2, f"alter database s2 set {name} = 'cfg.hotel'")
            assert [n["C"] for n in stored.notices] == ["42704"], stored
    with server(root):
        with login("s1") as c:
            assert warned(c) == [], c.startup_notices
            assert query(c, f"show {name}").rows == [["cfg.hotel"]]
            assert query(c, "select lang, to_tsvector(body) from docs where lang <> 'english'").rows \
                == [["cfg.hotel", "'hotel':1"]]
        for database, user in [("rattledb", "r"), ("s2", "r"), ("s2", "rattledb")]:
            with login(database, user) as c:
                assert warned(c) == invalid, (database, user, c.startup_notices)
                assert query(c, f"show {name}").rows == [["pg_catalog.english"]]
        with login("s1", "rattledb") as c:
            assert query(c, "select lang from docs order by 1").rows == [["english"], ["cfg.hotel"]]
            assert query(c, "select reloftype::regtype::text from pg_class where relname='tl'").rows == [["lim"]]
            assert query(c, "select atttypmod from pg_attribute where attrelid='tl'::regclass and attnum>0 "
                            "order by attnum").rows == [["7"], ["327686"]]
            error(c, "insert into tl(a) values('abcd')", "22001")
        with login("s2", "rattledb") as c:
            assert query(c, "select lang from d2").rows == [["first"]]
        try:
            login("s2", default_text_search_config="cfg.hotel").close()
            raise AssertionError("a startup packet may not name a missing configuration")
        except pgclient.ServerError as e:
            assert e.fields["S"] == "FATAL" and e.fields["C"] == "22023", e.fields
        with login("s1", "rattledb") as c:
            query(c, "drop table docs")
            query(c, "drop text search configuration cfg.hotel")
        with login("s1") as c:
            assert warned(c) == invalid, c.startup_notices
    print("search names: 2 databases, restart, 4 logins past a setting that names nothing there")


def databases(root, n):
    """Same-named tables in three databases written by concurrent sessions,
    with CREATE and DROP DATABASE under SIGKILL. After every restart each
    database holds exactly its acknowledged rows (in-flight ones may go
    either way), every acknowledged CREATE/DROP DATABASE took effect
    whole, and dropped databases leave no files behind."""
    import threading
    names = ["d1", "d2", "d3"]
    acked = {d: set() for d in names}
    inflight = {d: set() for d in names}
    present, maybe = set(), set()
    with server(root), connect() as c:
        query(c, "create database tpl is_template true")
        with connect_to("tpl") as t:
            query(t, "create table seed(k int primary key, v text); insert into seed values(1,'seed')")
        for d in names:
            query(c, f"create database {d}")
            with connect_to(d) as t:
                query(t, f"create table t(k int primary key, v text); insert into t values(0,'{d}')")
                acked[d].add(0)
        baseline = files(root)
    key = 1

    def write(d, start, stop, flag):
        try:
            with connect_to(d) as w:
                for k in range(start, stop):
                    if flag.is_set():
                        return
                    inflight[d].add(k)
                    query(w, f"insert into t values({k},'{d}{k}')")
                    acked[d].add(k)
                    inflight[d].discard(k)
        except Exception:  # noqa: BLE001 - the kill ends every session
            pass

    def ddl(i, flag):
        try:
            with connect() as w:
                for j in range(4):
                    if flag.is_set():
                        return
                    name = f"x{i}_{j}"
                    maybe.add(name)
                    query(w, f"create database {name} template tpl")
                    maybe.discard(name)
                    present.add(name)
                    if j % 2:
                        old = f"x{i}_{j-1}"
                        present.discard(old)
                        maybe.add(old)
                        query(w, f"drop database {old}")
                        maybe.discard(old)
        except Exception:  # noqa: BLE001
            pass

    def check(c):
        listed = {r[0] for r in query(c, "select datname from pg_database").rows}
        assert present <= listed, (present - listed)
        assert listed - present - maybe <= {"rattledb", "postgres", "template0", "template1", "tpl", *names}, listed
        for name in sorted(listed & (present | maybe)):
            with connect_to(name) as t:
                assert query(t, "select * from seed").rows == [["1", "seed"]], name
        for d in names:
            with connect_to(d) as t:
                rows = {int(r[0]) for r in query(t, "select k from t").rows}
                assert acked[d] <= rows, (d, sorted(acked[d] - rows)[:5])
                assert rows <= acked[d] | inflight[d], (d, sorted(rows - acked[d] - inflight[d])[:5])
                assert query(t, f"select count(*) from t where v <> '{d}' || k::text and k <> 0").rows == [["0"]]
                acked[d] = rows
                inflight[d] = set()
        present.intersection_update(listed)
        present.update(listed & maybe)
        maybe.clear()

    for i in range(1, n + 1):
        with server(root) as proc, connect() as c:
            check(c)
            flag = threading.Event()
            threads = [threading.Thread(target=write, args=(d, key + 1000 * j, key + 1000 * j + 400, flag))
                       for j, d in enumerate(names)]
            threads.append(threading.Thread(target=write, args=("d1", key + 3000, key + 3400, flag)))
            threads.append(threading.Thread(target=ddl, args=(i, flag)))
            for t in threads:
                t.start()
            time.sleep(random.uniform(0.2, 1.5))
            proc.kill()
            assert proc.wait(30) == -signal.SIGKILL
            flag.set()
            for t in threads:
                t.join(60)
            key += 4000
        if i % 10 == 0:
            print(i, "kills,", sum(map(len, acked.values())), "acknowledged rows,", len(present), "databases", flush=True)
    with server(root), connect() as c:
        check(c)
        for name in sorted(present):
            query(c, f"drop database {name}")
        assert files(root) == baseline or set(files(root)) <= set(baseline), (len(files(root)), len(baseline))
    with server(root):
        assert set(files(root)) <= set(baseline)
    print(n, "kills passed,", sum(map(len, acked.values())), "acknowledged rows in", len(names),
          "databases, no files left by dropped databases")


def busy(root):
    """CREATE, DROP and ALTER DATABASE wait for other sessions before the
    installer lease: an idle session on the target gives 55006 after about
    five seconds while commits in another database go on; DROP ... WITH
    (FORCE) terminates the session, which receives 57P01."""
    import threading
    with server(root), connect() as c:
        query(c, "create table hits(i int)")
        query(c, "create database victim")
        query(c, "create database tpl")
        victim, holder = connect_to("victim"), connect_to("tpl")
        query(victim, "select 1")
        query(holder, "select 1")
        latency, stop = [], threading.Event()

        def commits():
            with connect() as w:
                while not stop.is_set():
                    start = time.monotonic()
                    query(w, "insert into hits values (1)")
                    latency.append(time.monotonic() - start)
                    time.sleep(.02)

        writer = threading.Thread(target=commits)
        writer.start()
        try:
            start = time.monotonic()
            dropped = c.query("drop database victim")
            waited = time.monotonic() - start
            copied = c.query("create database copy template tpl")
            renamed = c.query("alter database tpl rename to tpl2")
        finally:
            stop.set()
            writer.join()
        failure = dropped[-1].error
        assert failure and failure["C"] == "55006" and failure.get("D") == "There is 1 other session using the database.", dropped
        assert 4 < waited < 15, waited
        failure = copied[-1].error
        assert failure and failure["C"] == "55006" and failure["M"] == 'source database "tpl" is being accessed by other users', copied
        assert renamed[-1].error and renamed[-1].error["C"] == "55006", renamed
        # One commit every 20 ms went on throughout the three waits.
        assert len(latency) > 100 and max(latency) < 1, (len(latency), max(latency))
        query(c, "drop database victim with (force)")
        kind, body = victim._read_message()
        terminated = pgclient._fields(body)
        assert kind == "E" and terminated["C"] == "57P01", (kind, terminated)
        assert query(c, "select datname from pg_database where datname in ('victim','tpl','copy')").rows == [["tpl"]]
        holder.close()
        query(c, "alter database tpl rename to tpl2")
        assert query(c, "select count(*) > 100 from hits").rows == [["t"]]
        # Shared writes leave a private writer in another database valid,
        # and pg_locks lists the locks of every database.
        with connect_to("tpl2") as w:
            query(w, "create table w(i int primary key)")
            query(w, "begin; insert into w values (1)", "T")
            query(c, "create database later")
            query(c, "create role later_role")
            query(c, "grant connect on database later to later_role")
            query(w, "insert into w values (2); commit")
            assert query(w, "select count(*) from w").rows == [["2"]]
            query(w, "begin; lock table w in access exclusive mode", "T")
            assert query(c, """select l.mode from pg_locks l join pg_database d on d.oid = l.database
                where d.datname = 'tpl2' and l.locktype = 'relation'""").rows == [["AccessExclusiveLock"]]
            query(w, "commit")
    print("busy target databases: 55006 after", round(waited, 1), "s;", len(latency), "commits elsewhere meanwhile, slowest",
          round(max(latency) * 1000), "ms; WITH (FORCE) terminated the session (57P01);",
          "a private writer survived CREATE DATABASE/ROLE and GRANT; pg_locks showed another database's lock")


def upgrade(root):
    """A directory written by a pre-databases build (RATTLEDB_OLD_RATTLED)
    becomes database `rattledb` with OID 16384, the OID w15 reported for its
    database, gains empty postgres, template1 and template0, and the old
    build then refuses it. The first w15 object takes OID 16384 too, so its
    ACL and the database ACL must stay apart. The old build predates the
    rename: its bootstrap role and database are both called krait, and its
    table definitions name that owner, which now resolves to rattledb."""
    old = os.environ["RATTLEDB_OLD_RATTLED"]
    global CMD
    current = CMD
    CMD = [old, *current[1:]]
    try:
        old_name = "krait"  # the pre-rename bootstrap role and database
        with server(root), pgclient.connect("127.0.0.1", PORT, user=old_name, database=old_name, timeout=30) as c:
            query(c, """create table first(i int); create role legacy login; alter role legacy set extra_float_digits = 2;
                        grant select on first to legacy; create schema kept; create table kept.t(i int primary key, v text);
                        insert into kept.t select g, md5(g::text) from generate_series(1,300) g;
                        create index t_v on kept.t(v); create sequence kept.s start 40;
                        grant usage on schema kept to legacy; grant select on kept.t to legacy;
                        grant create on database krait to legacy""")
            assert query(c, "select nextval('kept.s')").rows == [["40"]]
            assert query(c, "select 'first'::regclass::oid, oid from pg_database where datname='krait'").rows == [["16384", "16384"]]
            before = query(c, "select * from kept.t order by i").rows
    finally:
        CMD = current
    databases = [["1", "template1", "t", "t"], ["4", "template0", "t", "f"], ["5", "postgres", "f", "t"],
                 ["16384", "rattledb", "f", "t"]]
    with server(root):
        with connect() as c:
            assert query(c, "select current_database(), (select oid from pg_database where datname=current_database())").rows == [["rattledb", "16384"]]
            assert query(c, "select * from kept.t order by i").rows == before
            assert query(c, "select nextval('kept.s')").rows == [["41"]]
            assert query(c, "select oid, datname, datistemplate, datallowconn from pg_database order by oid").rows == databases
            assert query(c, "select has_database_privilege('legacy','rattledb','create'), has_database_privilege('legacy','postgres','create'), "
                            "has_table_privilege('legacy','kept.t','select'), has_table_privilege('legacy','first','select')").rows == [["t", "f", "t", "t"]]
            assert query(c, "select rolconfig from pg_roles where rolname='legacy'").rows == [["{extra_float_digits=2}"]]
            # The old bootstrap role is the renamed one, not a new identity.
            assert query(c, "select current_user, (select count(*) from pg_roles where rolname='krait')").rows == [["rattledb", "0"]]
            assert query(c, "select tablename, tableowner from pg_tables where tablename in ('first','t') order by 1").rows == \
                [["first", "rattledb"], ["t", "rattledb"]]
            assert query(c, "select datacl from pg_database where datname='rattledb'").rows[0][0].count("legacy=C/") == 1
        with connect_to("postgres") as c:
            error(c, "select * from kept.t", "42P01")
            assert query(c, "select count(*) from pg_class where oid >= 16384").rows == [["0"]]
            assert query(c, "select oid, datname, datistemplate, datallowconn from pg_database order by oid").rows == databases
            query(c, "create database fresh")
            with connect_to("fresh") as f:
                error(f, "select * from kept.t", "42P01")
                assert query(f, "select count(*) from pg_roles where rolname='legacy'").rows == [["1"]]
        control = (root / "db" / "krait.control").read_bytes()
        assert control[4:8] == (3).to_bytes(4, "little"), control[4:8]
    with server(root), connect() as c:
        assert query(c, "select count(*) from kept.t").rows == [["300"]]
        assert query(c, "select oid, datname, datistemplate, datallowconn from pg_database order by oid").rows[:4] == databases
    refused = subprocess.run([old, "--listen", ADDR, "--data", root / "db"], capture_output=True, timeout=60)
    assert refused.returncode != 0, refused
    assert b"invalid control file magic or version" in refused.stderr + refused.stdout, refused.stderr
    print("pre-databases directory opened as rattledb (OID 16384) with 300 rows, roles, grants and settings, "
          "beside empty postgres, template1 and template0; "
          "old build refused the upgraded directory:", refused.stderr.decode().strip().splitlines()[-1])


if __name__ == "__main__":
    mode = sys.argv[1] if len(sys.argv) > 1 else "crash"
    with tempfile.TemporaryDirectory(dir=os.environ["TEST_TMPDIR"], prefix="rattledb-port-") as tmp:
        root = Path(tmp)
        if mode == "objects":
            objects(root)
        elif mode == "restart":
            restart(root)
            search_names(root / "names")
        elif mode == "dml":
            dml(root, int(sys.argv[2]) if len(sys.argv) > 2 else 30)
        elif mode == "analyze":
            analyze(root, int(sys.argv[2]) if len(sys.argv) > 2 else 30)
        elif mode == "readers":
            readers(root)
        elif mode == "writers":
            writers(root)
        elif mode == "concurrent":
            concurrent(root)
        elif mode == "bulk":
            bulk(root)
        elif mode == "serial":
            serials(root, int(sys.argv[2]) if len(sys.argv) > 2 else 5)
        elif mode == "upserts":
            hot_upserts(root, float(sys.argv[2]) if len(sys.argv) > 2 else 10)
        elif mode == "upgrade":
            upgrade(root)
        elif mode == "busy":
            busy(root)
        elif mode == "databases":
            databases(root, int(sys.argv[2]) if len(sys.argv) > 2 else 30)
        elif mode in ("crash", "audit"):
            crash(root, int(sys.argv[2]) if len(sys.argv) > 2 else 100, mode == "audit")
        elif mode == "e2e":
            with server(root):
                subprocess.run([sys.executable, "-B", E2E / "run.py", "--check",
                                "--server", f"127.0.0.1:{PORT}"], check=True)
        else:
            raise SystemExit("use restart, crash, audit, analyze, dml, concurrent, writers, readers, bulk, serial, upserts, "
                             "databases, busy, upgrade or e2e")
