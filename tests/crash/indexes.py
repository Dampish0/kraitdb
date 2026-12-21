"""Run in the WSL build copy with TEST_TMPDIR and KRAIT_PORT set."""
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

from server import connect, error, query, server


def fuzz(root, n):
    rng = random.Random(int(os.environ.get("KRAIT_SEED", "73129")))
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


if __name__ == "__main__":
    os.environ["KRAIT_CHECK_INDEX"] = "1"
    with tempfile.TemporaryDirectory(dir=os.environ["TEST_TMPDIR"]) as tmp:
        mode = {"fuzz": fuzz, "crash": crash}[sys.argv[1]]
        mode(Path(tmp), int(sys.argv[2]) if len(sys.argv) > 2 else 100)
