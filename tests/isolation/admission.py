"""Krait-only scheduling assertions on a disposable snapshot-enabled node."""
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
    block the DDL on locks instead, so these are Krait-only."""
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
        ok(a, "begin isolation level serializable")
        send(w, "delete from fifo")
        blocked(w)
        ok(a, "commit")
        assert drain(w) == ["DELETE 1"]
        ok(w, "drop table fifo")
        schema_pin(connect)
        barrier_retry(connect)
        batch_texts(connect)
        print("FIFO, cancel, timeout, disconnect, ParseComplete, DDL barrier, serializable, "
              "routine/trigger DDL pins, barrier retry, batch texts passed")


if __name__ == "__main__":
    main(int(sys.argv[1]))
