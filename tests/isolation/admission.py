"""rattleDB-only scheduling assertions on a disposable snapshot-enabled node."""
from contextlib import ExitStack
from pathlib import Path
import select
import socket
import struct
import sys
import time

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "e2e"))
import pgclient
from protocol import parse, simple, sync, transcript


def send(c, sql):
    c._send(*simple(sql))


def drain(c):
    result = []
    while True:
        kind, data = c._read_message()
        if kind == "Z":
            return result
        if kind == "C":
            result.append(data.cstring())
        if kind == "E":
            result.append(pgclient._fields(data)["C"])


def blocked(c):
    assert not select.select([c.sock], [], [], .08)[0], "expected queued command"


def ok(c, sql):
    result = c.query(sql)
    for row in result:
        assert not row.error, (sql, row.error)
    return result[-1].rows


def rows_or_code(c, sql):
    """Rows of the last result, or the SQLSTATE of the first error."""
    for r in c.query(sql):
        if r.error:
            return r.error["C"]
    return r.rows


def ready(c, seconds):
    return bool(select.select([c.sock], [], [], seconds)[0])


def schema_pin(connect):
    """DDL from a routine or trigger publishes a new generation without
    the top-level barrier. An RR reader must keep the definitions of its
    cut, or fail cleanly; never wrong rows or XX001. PostgreSQL would
    block the DDL on locks instead, so these are rattleDB-only."""
    w, a = connect(), connect()
    ok(w, "create table pin_t(i int); insert into pin_t values (1),(2)")
    ok(w, "create function pin_add() returns int language plpgsql as "
          "$$ begin alter table pin_t add column j int default 7; return 1; end $$")
    ok(w, "create table pin_d(i int); insert into pin_d values (1),(2)")
    ok(w, "create function pin_swap() returns int language plpgsql as "
          "$$ begin drop table pin_d; create table pin_d(x text); insert into pin_d values ('a'); return 1; end $$")
    ok(w, "create table pin_k(i int); insert into pin_k values (1),(2); create table pin_u(i int)")
    ok(w, "create function pin_tf() returns trigger language plpgsql as "
          "$$ begin alter table pin_k add column k int default 5; return new; end $$")
    ok(w, "create trigger pin_tr after insert on pin_u for each row execute function pin_tf()")
    cases = [
        ("pin_t", "select pin_add()", "SELECT 1", [["1"], ["2"]], [["1", "7"], ["2", "7"]]),
        ("pin_d", "select pin_swap()", "SELECT 1", [["1"], ["2"]], [["a"]]),
        ("pin_k", "insert into pin_u values (1)", "INSERT 0 1", [["1"], ["2"]], [["1", "5"], ["2", "5"]]),
    ]
    for table, ddl, tag, old, new in cases:
        read = "select * from %s order by 1" % table
        ok(a, "begin isolation level repeatable read")
        assert ok(a, read) == old
        # The routine's DDL does not wait for the reader: this is the path
        # that bypasses the barrier.
        send(w, ddl)
        assert ready(w, 5), table
        assert drain(w) == [tag], table
        seen = rows_or_code(a, read)
        assert seen in (old, "40001"), (table, seen)
        ok(a, "rollback")
        assert ok(a, read) == new, table
        # READ COMMITTED takes definitions and image together per statement.
        ok(a, "begin")
        assert ok(a, read) == new
        ok(a, "rollback")
    ok(w, "drop table pin_t, pin_d, pin_k, pin_u")
    ok(w, "drop function pin_add(); drop function pin_swap(); drop function pin_tf()")


def barrier_retry(connect):
    """A cancelled barrier wait recovered with ROLLBACK TO must wait again."""
    w, a = connect(), connect()
    ok(w, "create table bar_t(i int); insert into bar_t values (1)")
    ok(a, "begin isolation level repeatable read")
    assert ok(a, "select i from bar_t") == [["1"]]
    ok(w, "set statement_timeout='200ms'")
    ok(w, "begin; savepoint s")
    send(w, "alter table bar_t add n int")
    assert drain(w) == ["57014"]
    ok(w, "rollback to s")
    ok(w, "set statement_timeout=0")
    send(w, "alter table bar_t add n int")
    blocked(w)
    assert ok(a, "select * from bar_t") == [["1"]]
    ok(a, "commit")
    assert drain(w) == ["ALTER TABLE"]
    ok(w, "commit")
    assert ok(a, "select * from bar_t") == [["1", None]]
    ok(w, "drop table bar_t")


def names_like_statements(connect):
    """A column may be called `comment` or `call`. Reading or writing one
    leaves the installer to others, as with any other name."""
    a, b = connect(), connect()
    ok(a, "create table named_t(i int, comment text, call int); insert into named_t values (1, 'x', 1), (2, 'y', 2); "
          "create view named_v as select i as execute, comment from named_t")
    for c in (a, b):
        ok(c, "begin isolation level serializable")
        assert ok(c, "select i as copy, comment from named_t order by 1") == [["1", "x"], ["2", "y"]]
        assert ok(c, "select count(*) from named_v") == [["2"]]
    ok(a, "insert into named_t(i, comment) values (3, 'z')")
    # Under the installer lease this one would wait for the other COMMIT.
    send(b, "update named_t set comment = 'w', call = 3 where i = 1")
    assert ready(b, 5) and drain(b) == ["UPDATE 1"]
    ok(a, "commit")
    # Each read what the other wrote.
    assert rows_or_code(b, "commit") == "40001"
    ok(a, "drop table named_t cascade")


def ddl_beside_readers(connect):
    """An open transaction that created something lets readers go on, and
    can still take the stronger lock while a writer queues behind it."""
    w, a = connect(), connect()
    ok(w, "create table ddl_t(i int primary key); insert into ddl_t values (1)")
    ok(w, "begin; create table ddl_new(i int); insert into ddl_new values (1); create index ddl_i on ddl_t(i); "
          "create view ddl_v as select i from ddl_t; comment on table ddl_t is 'x'")
    assert ok(a, "select i from ddl_t") == [["1"]]
    assert rows_or_code(a, "select i from ddl_new") == "42P01"
    ok(a, "begin")
    assert ok(a, "select count(*) from pg_class where relname like 'ddl~_%' escape '~'") == [["2"]]
    send(a, "update ddl_t set i = 2")
    blocked(a)
    ok(w, "alter table ddl_t add n int; drop table ddl_new; commit")
    assert drain(a) == ["UPDATE 1"]
    assert ok(a, "select * from ddl_v") == [["2"]]
    ok(a, "commit")
    # New tables are private until COMMIT: neither creator waits for the other.
    ok(w, "begin")
    ok(a, "begin")
    assert ok(w, "select i from ddl_t") == ok(a, "select i from ddl_t") == [["2"]]
    ok(w, "create table ddl_1(i int)")
    ok(a, "create table ddl_2(i int); commit")
    ok(w, "drop view ddl_v; commit")
    # A new table beside a transaction that keeps its snapshot doesn't keep it from writing.
    ok(a, "begin isolation level repeatable read")
    assert ok(a, "select i from ddl_t") == [["2"]]
    ok(w, "create table ddl_3(i int)")
    ok(a, "update ddl_t set i = 3; commit")
    ok(a, "begin isolation level repeatable read read only")
    assert ok(a, "select i from ddl_t") == [["3"]]
    ok(w, "create table ddl_4(i int)")
    assert ok(a, "select i from ddl_t") == [["3"]]
    ok(a, "commit")
    ok(w, "drop table ddl_t, ddl_1, ddl_2, ddl_3, ddl_4")


def ddl_waits_apart(connect):
    """A schema change that waits for a writer must not hold up the change
    that the writer goes on to make."""
    with connect() as a, connect() as b:
        ok(a, "create table apart(i int)")
        for first in ["insert into apart values (1)", "create table apart_new(i int)"]:
            for alone, tag in [("truncate apart_old", "TRUNCATE TABLE"),
                               ("drop table apart_old", "DROP TABLE")]:
                ok(a, "create table if not exists apart_old(i int)")
                ok(a, "begin; " + first)
                send(b, alone)
                blocked(b)
                ok(a, "create or replace function apart_g() returns int language sql as 'select 2'; commit")
                assert drain(b) == [tag]
                ok(a, "drop table if exists apart_new")
        ok(a, "drop table if exists apart, apart_old; drop function apart_g()")


def batch_texts(connect):
    """A BEGIN ATOMIC body splits differently from the parser; the batch
    then runs through the installer instead of misclassifying."""
    w, a = connect(), connect()
    ok(w, "create table atom_t(i int); insert into atom_t values (1)")
    ok(w, "begin; update atom_t set i = 2")
    send(a, "create function atom_f() returns int language sql begin atomic select 1; end; select i from atom_t")
    blocked(a)
    ok(w, "commit")
    assert drain(a) == ["CREATE FUNCTION", "SELECT 1"]
    ok(w, "drop function atom_f(); drop table atom_t")


def join_locks(connect):
    """Locking joins use index paths and probes instead of a cross
    product, and lock only the rows they return. Bounds are loose:
    a cross product of 3,000 x 3,000 rows takes many seconds."""
    w, a = connect(), connect()
    ok(w, "create table lj1(id int primary key, v int); create table lj2(id int primary key, w int); "
          "insert into lj1 select g, g from generate_series(1,3000) g; "
          "insert into lj2 select g, g from generate_series(1,3000) g")
    cases = [
        ("select lj1.id from lj1 join lj2 on lj1.id=lj2.id where lj1.id=7 for update of lj1", [["7"]], .5),
        ("select lj1.id from lj1, lj2 where lj1.id=lj2.id and lj1.id between 10 and 12 for update",
         [["10"], ["11"], ["12"]], .5),
        ("select lj1.id from lj1 join lj2 on lj2.id=lj1.v for update of lj1", 3000, 3),
    ]
    for sql, rows, bound in cases:
        ok(w, "begin")
        start = time.monotonic()
        result = rows_or_code(w, sql)
        elapsed = time.monotonic() - start
        ok(w, "rollback")
        if isinstance(rows, int):
            assert isinstance(result, list) and len(result) == rows, (sql, result)
        else:
            assert result == rows, (sql, result)
        assert elapsed < bound, (sql, elapsed)
    # Only returned rows are locked: other rows stay free.
    ok(w, "begin")
    assert ok(w, "select lj1.id from lj1 join lj2 on lj1.id=lj2.id where lj1.id=7 for update") == [["7"]]
    assert ok(a, "select id from lj1 where id=8 for update nowait") == [["8"]]
    assert ok(a, "select id from lj2 where id=8 for update nowait") == [["8"]]
    assert rows_or_code(a, "select id from lj2 where id=7 for update nowait") == "55P03"
    ok(w, "rollback")
    ok(w, "drop table lj1, lj2")


def jobs(addr):
    from concurrent.futures import ThreadPoolExecutor
    from threading import Barrier

    start = Barrier(8, timeout=10)

    def worker(_):
        with pgclient.connect(*addr, timeout=10) as c:
            start.wait()
            taken = []
            while True:
                result = ok(c, "begin; select k from iso_jobs order by k limit 1 for update skip locked")
                if not result:
                    ok(c, "rollback")
                    return taken
                key = int(result[0][0])
                assert ok(c, f"delete from iso_jobs where k={key} returning k") == result
                ok(c, "commit")
                taken.append(key)

    with pgclient.connect(*addr, timeout=10) as admin:
        ok(admin, "create table iso_jobs(k int primary key); "
                  "insert into iso_jobs select g from generate_series(1,1000) g")
        with ThreadPoolExecutor(8) as pool:
            batches = list(pool.map(worker, range(8)))
        assert all(batches) and sorted(k for group in batches for k in group) == list(range(1,1001))
        assert not ok(admin, "select k from iso_jobs")
        ok(admin, "drop table iso_jobs")
        print("8 workers drained 1000 distinct jobs", list(map(len,batches)))


def main(port):
    addr = ("127.0.0.1", port)
    with ExitStack() as stack:
        def connect():
            return stack.enter_context(pgclient.connect(*addr, timeout=4))
        w, a, b, d, x, y = [connect() for _ in range(6)]
        ok(w, "create table fifo(i int primary key); insert into fifo values(1)")
        ok(d, "set statement_timeout='100ms'")
        ok(w, "begin; update fifo set i=2")
        assert list(transcript(a, [parse("select i from fifo"), sync])) == ["1", "Z 49"]
        for c in (a, b, x, y):
            send(c, "begin; update fifo set i=i+1")
            blocked(c)
        assert ok(d, "select count(*) from pg_locks where not granted") == [["4"]]
        assert ok(d, "select count(*) from pg_stat_activity where wait_event_type='Lock'") == [["4"]]
        send(d, "delete from fifo")
        assert drain(d) == ["57014"]
        with socket.create_connection(addr, timeout=3) as sock:
            sock.sendall(struct.pack("!IIII", 16, 80877102, b.backend_pid, b.backend_key))
            assert sock.recv(1) == b""
        assert drain(b) == ["BEGIN", "57014"]
        x.sock.close()
        ok(w, "commit")
        assert drain(a) == ["BEGIN", "UPDATE 1"]
        blocked(y)
        ok(a, "commit")
        assert drain(y) == ["BEGIN", "UPDATE 1"]
        ok(y, "commit")
        assert ok(w, "select i from fifo") == [["4"]]
        ok(a, "begin isolation level repeatable read; select i from fifo")
        send(w, "alter table fifo add n int")
        blocked(w)
        ok(a, "rollback")
        assert drain(w) == ["ALTER TABLE"]
        ok(a, "begin isolation level serializable; select i from fifo")
        send(w, "delete from fifo")
        assert drain(w) == ["DELETE 1"]
        ok(a, "commit")
        # After a savepoint rollback following 40001, SSI stays poisoned until ROLLBACK.
        ok(b, "rollback")
        ok(w, "create table ssi_a(k int primary key, v int); create table ssi_b(k int primary key, v int)")
        ok(w, "insert into ssi_a values (1,10); insert into ssi_b values (1,20)")
        ok(a, "begin isolation level serializable; select v from ssi_b where k=1")
        ok(b, "begin isolation level serializable; select v from ssi_b where k=1; update ssi_a set v=11 where k=1; commit")
        ok(a, "select v from ssi_a where k=1; savepoint sp")
        send(a, "update ssi_b set v=21 where k=1")
        assert drain(a) == ["40001"]
        ok(a, "rollback to savepoint sp")
        send(a, "select v from ssi_a where k=1")
        assert drain(a) == ["40001"]
        ok(a, "rollback")
        # Serialized fallback paths (writable view, PL/pgSQL, trigger, mid-txn switch)
        # must record physical-store SIReadLocks so write skew still raises 40001.
        ok(w, "create view ssi_va as select k, v from ssi_a")
        ok(w, "create function ssi_fn() returns int language plpgsql as $$ declare x int; begin select v into x from ssi_b where k=1; update ssi_a set v = x + 1 where k=1; return x; end; $$")
        ok(w, "update ssi_a set v=10 where k=1; update ssi_b set v=20 where k=1")
        ok(a, "begin isolation level serializable; select v from ssi_a where k=1")
        ok(b, "begin isolation level serializable; update ssi_va set v=(select v from ssi_b where k=1)+1 where k=1; commit")
        send(a, "update ssi_b set v=21 where k=1")
        assert drain(a) == ["40001"]
        ok(a, "rollback")
        ok(w, "update ssi_a set v=10 where k=1; update ssi_b set v=20 where k=1")
        ok(a, "begin isolation level serializable; select v from ssi_a where k=1")
        ok(b, "begin isolation level serializable; select ssi_fn(); commit")
        send(a, "update ssi_b set v=21 where k=1")
        assert drain(a) == ["40001"]
        ok(a, "rollback")
        ok(w, "update ssi_a set v=10 where k=1; update ssi_b set v=20 where k=1")
        ok(a, "begin isolation level serializable; select v from ssi_a where k=1")
        ok(b, "begin isolation level serializable; select 1; update ssi_va set v=11 where k=1; select v from ssi_b where k=1; commit")
        send(a, "update ssi_b set v=21 where k=1")
        assert drain(a) == ["40001"]
        ok(a, "rollback")
        ok(w, "create function ssi_trig() returns trigger language plpgsql as $$ declare x int; begin select v into x from ssi_b where k=1; new.v := x + 1; return new; end; $$")
        ok(w, "create trigger t_ssi_a before update on ssi_a for each row execute function ssi_trig()")
        ok(w, "update ssi_a set v=10 where k=1; update ssi_b set v=20 where k=1")
        ok(a, "begin isolation level serializable; select v from ssi_a where k=1")
        ok(b, "begin isolation level serializable; update ssi_a set v=0 where k=1; commit")
        send(a, "update ssi_b set v=21 where k=1")
        assert drain(a) == ["40001"]
        ok(a, "rollback")
        # Disjoint private DELETEs on the same table resolve base RowIds and commit together.
        ok(w, "create table ssi_del(k int primary key, v int); insert into ssi_del values (1,10),(2,20),(3,30),(4,40)")
        ok(a, "begin isolation level serializable; select v from ssi_del where k=1; delete from ssi_del where k=2")
        ok(b, "begin isolation level serializable; select v from ssi_del where k=3; delete from ssi_del where k=4")
        ok(a, "commit")
        ok(b, "commit")
        assert ok(w, "select k from ssi_del order by k") == [["1"], ["3"]]
        ok(w, "drop table ssi_del; drop trigger t_ssi_a on ssi_a; drop function ssi_trig(); drop function ssi_fn(); drop view ssi_va; drop table ssi_a; drop table ssi_b")
        ok(w, "drop table fifo")
        schema_pin(connect)
        barrier_retry(connect)
        names_like_statements(connect)
        ddl_beside_readers(connect)
        ddl_waits_apart(connect)
        batch_texts(connect)
        join_locks(connect)
        jobs(addr)
        print("FIFO, cancel, timeout, disconnect, ParseComplete, DDL barrier, serializable, "
              "routine/trigger DDL pins, barrier retry, names like statements, DDL apart, batch texts, join locks passed")


if __name__ == "__main__":
    main(int(sys.argv[1]))
