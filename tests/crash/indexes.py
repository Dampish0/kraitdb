"""Run in the WSL build copy with TEST_TMPDIR and RATTLEDB_PORT set.

python3 -B tests/crash/indexes.py fuzz|crash|amfuzz|amcrash [iterations]
fuzz and crash cover B+trees; amfuzz and amcrash cover hash, GIN and GiST
indexes and exclusion constraints.
"""
import mmap
import os
import random
import select
import signal
import struct
import sys
import tempfile
import time
from pathlib import Path

from server import connect, connect_to, error, files, query, server
import amcases


def run(c, sql):
    """Rows, or the SQLSTATE when the statement fails."""
    response = c.query(sql)
    last = response[-1]
    return ("error", last.error["C"]) if last.error else last.rows


def amfuzz(root, n):
    """Hash, GIN and GiST tables against unindexed copies, plus exclusions."""
    rng = random.Random(int(os.environ.get("RATTLEDB_SEED", "73129")))
    pairs = exclusions = 0
    with server(root), connect(120) as c:
        # Scalar GiST keys (b with =, the btree_gist scenario) need the extension, as in PostgreSQL.
        query(c, "create extension btree_gist")
        query(c, "create extension btree_gin")
        for i in range(n):
            scenario = amcases.SCENARIOS[i % len(amcases.SCENARIOS)]
            name, using, create, steps = amcases.workload(rng, scenario, rng.randint(20, 120))
            for t in ("indexed", "plain"):
                for sql in create:
                    query(c, sql.replace("{t}", t))
            query(c, f"create index indexed_am on indexed {using}")
            for kind, sql in steps:
                got = [run(c, sql.replace("{t}", t)) for t in ("indexed", "plain")]
                if kind == "q":
                    assert got[0] == got[1], (i, name, sql, got)
                    pairs += 1
                else:
                    assert got[0] == got[1] or "error" not in str(got), (i, name, sql, got)
            query(c, "drop table indexed, plain")
            # Exclusion: the constraint must reject exactly what the model does.
            method = rng.choice(["gist (b with =, a with &&)", "gist (a with &&)", "hash (b with =)",
                                 "gist (b with <>, a with &&)"])
            query(c, f"create table ex(id int, a int4range, b int, exclude using {method}); "
                     "create table model(id int, a int4range, b int)")
            for j in range(rng.randint(20, 60)):
                a, b = amcases.int_range(rng, 0, 60), rng.randint(0, 4)
                if "a with" in method and rng.randrange(10) == 0:
                    a = "null"
                ops = {"gist (b with =, a with &&)": f"b = {b} and a && {a}",
                       "gist (a with &&)": f"a && {a}", "hash (b with =)": f"b = {b}",
                       "gist (b with <>, a with &&)": f"b <> {b} and a && {a}"}[method]
                clash = query(c, f"select count(*) from model where {ops}").rows[0][0] != "0"
                values = f"({j},{a},{b})"
                if clash:
                    error(c, "insert into ex values " + values, "23P01")
                else:
                    query(c, "insert into ex values " + values + "; insert into model values " + values)
                if rng.randrange(6) == 0:
                    query(c, f"delete from ex where id = {j - 3}; delete from model where id = {j - 3}")
                exclusions += 1
            assert run(c, "select * from ex order by id") == run(c, "select * from model order by id")
            query(c, "drop table ex, model")
        amdatabases(c, root)
        lifetimes(c)
    # Every ended transaction, savepoint and session dropped its keys.
    assert b"exclusion announcements=0" in (root / "log").read_bytes()
    print(pairs, "indexed/unindexed query pairs and", exclusions, "exclusion inserts passed, registry empty")


def amdatabases(c, root):
    """Two databases copied from one template share every logical index
    OID. Their exclusion keys must stay apart: equal keys in the other
    database neither wait nor conflict, and must not retire this
    database's announcements (a later inserter here still waits). The
    copied hash, GIN and GiST indexes answer like heap scans in both
    copies, and DROP DATABASE leaves no files behind."""
    before = set(files(root))
    query(c, "create database am_tpl")
    oids = "select 'ex_kr'::regclass::oid, 'exh_k'::regclass::oid, 'tg'::regclass::oid"
    with connect_to("am_tpl") as t:
        query(t, "create extension if not exists btree_gist; "
                 "create table ex(k int, r int4range, constraint ex_kr exclude using gist (k with =, r with &&)); "
                 "create table exh(k int, constraint exh_k exclude using hash (k with =))")
        for name in ("t", "plain"):
            query(t, f"create table {name}(i int, k text, j jsonb, arr int[], r int4range, pad text); "
                     f"insert into {name} values " + am_rows(0, 400, "x"))
        query(t, AM_INDEXES)
        template = query(t, oids).rows
    for d in ("am_e1", "am_e2"):
        query(c, f"create database {d} template am_tpl")
    with connect_to("am_e1") as a1, connect_to("am_e1") as a2, connect_to("am_e2") as b:
        assert query(a1, oids).rows == query(b, oids).rows == template, template
        query(a1, "begin; insert into ex values (1,'[1,5)'); insert into exh values (1)", "T")
        query(b, "set lock_timeout = '3s'")
        query(b, "insert into ex values (1,'[1,5)'); insert into exh values (1)")
        query(a2, "set lock_timeout = '500ms'")
        error(a2, "insert into exh values (1)", "55P03")
        error(a2, "insert into ex values (1,'[2,3)')", "55P03")
        query(a1, "commit")
        error(a2, "insert into exh values (1)", "23P01")
        error(a2, "insert into ex values (1,'[2,3)')", "23P01")
        error(b, "insert into exh values (1)", "23P01")
        query(a2, "insert into ex values (2,'[2,3)')")
        assert run(a2, "select k, r from ex order by k") == [["1", "[1,5)"], ["2", "[2,3)"]]
        assert run(b, "select k, r from ex order by k") == [["1", "[1,5)"]]
        for conn, tag in ((a2, "y"), (b, "z")):
            query(conn, "insert into t values " + am_rows(400, 600, tag) + "; insert into plain values " + am_rows(400, 600, tag))
            for probe in AM_PROBES:
                rows = [query(conn, f"select i from {t} where {probe} order by i").rows for t in ("t", "plain")]
                assert rows[0] == rows[1], (probe, rows)
            assert run(conn, "select count(*) from t where j ? 'h5' and pad = 'x'") != [["0"]]
    for d in ("am_e1", "am_e2", "am_tpl"):
        query(c, f"drop database {d}")
    assert set(files(root)) <= before, sorted(set(files(root)) - before)[:5]


def lifetimes(c):
    """Commit, rollback, savepoint and exception rollback, and a disconnect
    inside a transaction, each leaving announcements behind if leaked."""
    query(c, "create table life(k int, r int4range, exclude using gist (k with =, r with &&)); "
             "create table life_h(k int, exclude using hash (k with =))")
    rows = ",".join(f"({i},'[{i},{i + 1})')" for i in range(3000))
    query(c, f"begin; insert into life values {rows}; commit")
    query(c, "begin; insert into life select -g, int4range(g, g + 1) from generate_series(1, 2000) g", "T")
    query(c, "rollback")
    query(c, "begin; savepoint a; insert into life_h select generate_series(1, 500); rollback to a; "
             "insert into life_h values (1); commit")
    query(c, "do $$ begin begin insert into life_h values (2); insert into life_h values (1); "
             "exception when exclusion_violation then null; end; end $$")
    with connect() as d:
        query(d, "begin; insert into life values (5000, '[1,2)'); insert into life_h values (9)", "T")
    # The abandoned transaction ends with the disconnect; until it does,
    # these inserts wait on its token rather than failing.
    query(c, "insert into life_h values (9); insert into life values (5000, '[1,2)')")
    assert run(c, "select count(*) from life") == [["3001"]] and run(c, "select k from life_h order by k") == [["1"], ["9"]]
    query(c, "drop table life, life_h")


def fuzz(root, n):
    rng = random.Random(int(os.environ.get("RATTLEDB_SEED", "73129")))
    with server(root), connect() as c:
        for i in range(n):
            # Each typed leading key also exercises ties with different spellings.
            types = ("int", "numeric", "timestamptz", "interval", "int2", "float4",
                     "inet", "int4range", "bytea", "int4[]", "uuid", "nummultirange")
            ty = types[i % len(types)]

            def literal(v):
                if ty == "numeric":
                    if v in (-4, 3, 4):
                        return {-4: "'-Infinity'", 3: "'Infinity'", 4: "'NaN'"}[v]
                    return f"{v}.{'0' * rng.randint(1, 5)}"
                if ty == "timestamptz":
                    h = rng.choice([0, 3, 8])
                    return f"'2024-01-{v+13:02} {h:02}:00+{h:02}'"
                if ty == "interval":
                    return rng.choice([f"'{v} days'", f"'{v*24} hours'"])
                if ty == "inet":
                    return f"'10.1.0.{v+10}/24'"
                if ty == "int4range":
                    return f"'[{v},{v+2})'"
                if ty == "nummultirange":
                    return f"'{{[{v}.0,{v+2})}}'"
                if ty == "bytea":
                    return f"'\\x00{v+10:02x}'"
                if ty == "uuid":
                    return f"'00000000-0000-0000-0000-{v+10:012d}'"
                if ty == "int4[]":
                    return f"'[0:1]={{{v},NULL}}'"
                if ty in ("int2", "float4"):
                    return f"'{v}'"
                return str(v)

            def value():
                return "null" if rng.randrange(10) == 0 else literal(rng.randint(-4, 4))

            data = ",".join(f"({j},{value()},{value()})" for j in range(rng.randint(10, 80)))
            for t in ("indexed", "plain"):
                query(c, f"create table {t}(id int, a {ty}, b {ty}); insert into {t} values " + data)
            col = rng.choice(["a", "b"])
            other = "a" if col == "b" else "b"
            desc, first = rng.randrange(2), rng.randrange(2)

            def ordering(reverse):
                direction = "desc" if desc ^ reverse else "asc"
                nulls = "first" if first ^ reverse else "last"
                return f"{col} {direction} nulls {nulls}, {other} {direction}, id {direction}"

            query(c, "create index on indexed (" + ordering(False) + ")")
            query(c, "create index indexed_even on indexed ((id+1)) include(a) where id%2=0")
            for _ in range(12):
                a, b = map(literal, sorted(rng.sample(range(-6, 7), 2)))
                op = rng.choice(["=", "<", ">", "<=", ">="])
                test = rng.choice([f"{col} {op} {a}", f"{a} {op} {col}",
                                   f"{col} between {a} and {b}", f"{col} in ({b},{a},{b})",
                                   f"{col} is null", f"{col}={a} and {other} >= {b}", "true",
                                   "id+1>5 and id%2=0", "id+1=7", "id+1=9 and id%2=0"])
                order = rng.choice([ordering(False), ordering(True), "id", "b desc,a,id"])
                suffix = (f" where {test} order by {order} limit {rng.randrange(25)}"
                          f" offset {rng.randrange(5)}")
                rows = [query(c, "select * from " + t + suffix).rows for t in ("indexed", "plain")]
                assert rows[0] == rows[1], (i, suffix, rows)
            query(c, "drop table indexed, plain")
        print(n * 12, "indexed/unindexed query pairs passed")


def tail(wal, pos, wanted=None):
    """Stop at a complete record or the current zero tail in a fresh segment."""
    pending = False
    while pos + 35 <= len(wal):
        length = struct.unpack_from("<I", wal, pos)[0]
        if length < 26 or pos + length > len(wal):
            break
        if wal[pos + 8] == 1:
            tag = wal[pos + 34]
            if tag == 38:
                pending = True
            if tag == 41:
                pending = False
            if tag == wanted:
                return pos, True
        pos += length
    return pos, pending


def kill_at(root, proc, c, statement, tag):
    segment = root / "db/wal/0000000000000000"
    with segment.open("rb") as f, mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ) as wal:
        start, _ = tail(wal, 0)
        pos = start
        c._send(b"Q", statement.encode() + b"\0")
        deadline = time.monotonic() + 30
        while time.monotonic() < deadline:
            pos, hit = tail(wal, pos, tag)
            if hit or select.select([c.sock], [], [], 0)[0]:
                break
        proc.kill()
        assert proc.wait(30) == -signal.SIGKILL
        assert hit, ("missing WAL operation", tag)
        return tail(wal, start)[1]


def crash(root, n):
    # A fresh cluster per kill keeps all WAL within one segment, so the
    # observer can distinguish interrupted splits from already finished ones.
    splits = 0
    values = ",".join(f"({i},repeat('x',650))" for i in range(96))
    more = ",".join(f"({i},repeat('y',650))" for i in range(100, 300))
    for i in range(n):
        with tempfile.TemporaryDirectory(dir=root) as tmp:
            work = Path(tmp)
            with server(work) as proc, connect() as c:
                query(c, "create table t(i int primary key, v text); insert into t values " + values)
                query(c, "create unique index tv on t(v,i)")
                query(c, "create unique index tv_expr on t(lower(v),i) include(v) where i>0")
                query(c, "begin; delete from t where i=12; update t set i=-1 where i=8", "T")
                if i % 3 == 0:
                    kill_at(work, proc, c, "create index building on t(v desc,i)", 33)
                else:
                    # Private edits reach the WAL only during installation.
                    query(c, "insert into t values " + more, "T")
                    splits += kill_at(work, proc, c, "commit", 38 if i % 3 == 1 else 35)
            with server(work), connect() as c:
                assert query(c, "select * from t order by i").rows == [[str(j), "x" * 650] for j in range(96)]
                error(c, "drop index building", "42704")
                error(c, "insert into t values(12,'x')", "23505")
                query(c, "insert into t values " + ",".join(f"({j},repeat('z',650))" for j in range(101, 125)))
            if (i + 1) % 10 == 0:
                print(i + 1, "kills,", splits, "pending splits", flush=True)
    if n >= 100:
        assert splits > 0
    print(n, "index crashes passed,", splits, "pending splits")


AM_INDEXES = ("create index th on t using hash (k); create index tg on t using gin (j); "
              "create index tp on t using gin (j jsonb_path_ops); create index ta on t using gin (arr); "
              "create index tr on t using gist (r)")
AM_PROBES = ["k = 'k7'", "j @> '{\"g\": 3}'", "j ? 'h5'", "arr && '{4,9}'", "arr @> '{2}'",
             "r && '[100,140)'", "r @> 777", "r <@ '[0,50)'"]


def am_rows(lo, hi, tag):
    return ",".join(f"({i},'k{i % 13}','{{\"g\": {i % 7}, \"h{i % 11}\": \"{tag}\"}}',"
                    f"'{{{i % 10},{i % 3}}}','[{i},{i + i % 9 + 1})','{tag}')" for i in range(lo, hi))


def amcrash(root, n):
    """SIGKILL during hash/GIN/GiST builds and private commits."""
    splits = 0
    for i in range(n):
        with tempfile.TemporaryDirectory(dir=root) as tmp:
            work = Path(tmp)
            # The server checks each index after every statement, so a loaded machine needs time.
            with server(work) as proc, connect(120) as c:
                for t in ("t", "plain"):
                    query(c, f"create table {t}(i int, k text, j jsonb, arr int[], r int4range, pad text); "
                             f"insert into {t} values " + am_rows(0, 400, "x"))
                query(c, AM_INDEXES)
                query(c, "alter table t add constraint tx exclude using gist (r with &&) where (i >= 5000)")
                query(c, "begin; delete from t where i=12; update t set r='[1,2)' where i=8", "T")
                if i % 3 == 0:
                    kill_at(work, proc, c, "create index building on t using gin (j, arr)", 33)
                else:
                    query(c, "insert into t values " + am_rows(400, 3000, "y"), "T")
                    splits += kill_at(work, proc, c, "commit", 38 if i % 3 == 1 else 35)
            with server(work), connect(120) as c:
                assert query(c, "select count(*) from t").rows == [["400"]]
                for probe in AM_PROBES:
                    rows = [query(c, f"select i from {t} where {probe} order by i").rows for t in ("t", "plain")]
                    assert rows[0] == rows[1], (i, probe, rows)
                error(c, "drop index building", "42704")
                query(c, "insert into t values (5000,'k','{}','{}','[0,10)','z')")
                error(c, "insert into t values (5001,'k','{}','{}','[5,6)','z')", "23P01")
                query(c, "insert into t values " + am_rows(400, 600, "z") + "; insert into plain values " + am_rows(400, 600, "z"))
                for probe in AM_PROBES:
                    rows = [query(c, f"select i from {t} where {probe} and i <> 5000 order by i").rows for t in ("t", "plain")]
                    assert rows[0] == rows[1], (i, probe, rows)
            if (i + 1) % 10 == 0:
                print(i + 1, "kills,", splits, "pending splits", flush=True)
    print(n, "access method index crashes passed,", splits, "pending splits")


if __name__ == "__main__":
    os.environ["RATTLEDB_CHECK_INDEX"] = "1"
    with tempfile.TemporaryDirectory(dir=os.environ["TEST_TMPDIR"]) as tmp:
        mode = {"fuzz": fuzz, "crash": crash, "amfuzz": amfuzz, "amcrash": amcrash}[sys.argv[1]]
        mode(Path(tmp), int(sys.argv[2]) if len(sys.argv) > 2 else 100)
