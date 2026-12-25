"""The memory limit of statements (RATTLEDB_QUERY_MEMORY, docs/query.md).

    python3 -B tests/e2e/query_memory.py <rattled binary> <port>

Starts a server of its own with a 64 MB limit (48 MB for one statement) and a
limit on its address space, so that a statement that escapes the count can't
take the machine down.
"""
import resource
import subprocess
import sys
import tempfile
import time

import pgclient

LIMIT = 64 * 1024 * 1024
ROWS = 400_000
FAILED = []


def bounded():
    most = 4_000_000 * 1024
    resource.setrlimit(resource.RLIMIT_AS, (most, most))


def connect(port):
    return pgclient.connect("127.0.0.1", port, timeout=120.0)


def run(c, sql):
    r = c.query(sql)
    for result in r:
        if result.error:
            return result.error
    return r[-1] if len(r.results) else None


def check(name, ok, got):
    if not ok:
        FAILED.append(name)
        print(f"FAIL {name}: {str(got)[:400]}")


def passes(c, name, sql, rows=None):
    got = run(c, sql)
    ok = not isinstance(got, dict) and (rows is None or got.rows == rows)
    check(name, ok, got if isinstance(got, dict) else got.rows[:5])


def refused(c, other, name, sql, word="for one statement"):
    got = run(c, sql)
    ok = isinstance(got, dict) and got.get("C") == "53200" and got.get("M") == "out of memory" \
        and word in got.get("D", "")
    check(name, ok, got if isinstance(got, dict) else got.tag)
    passes(other, name + ": another session", "select 1", [["1"]])
    passes(c, name + ": the same session", "select 2", [["2"]])


def main(binary, port):
    with tempfile.TemporaryDirectory() as directory:
        env = {"RATTLEDB_QUERY_MEMORY": str(LIMIT), "PATH": "/usr/bin:/bin"}
        log = open(f"{directory}/log", "w+")
        server = subprocess.Popen([binary, "--listen", f"127.0.0.1:{port}", "--data", f"{directory}/data"],
                                  env=env, stdout=log, stderr=log, preexec_fn=bounded)
        try:
            for _ in range(150):
                log.seek(0)
                if "listening on" in log.read():
                    break
                time.sleep(0.1)
            test(connect(port), connect(port))
            check("the server still runs", server.poll() is None, server.poll())
        finally:
            server.kill()
            server.wait()
    print(f"query_memory: {'FAILED ' + str(len(FAILED)) if FAILED else 'passed'}")
    return 1 if FAILED else 0


def test(c, other):
    passes(c, "table", "create table t(a int, s text); create table made(a int, s text)")
    for start in range(1, ROWS, 50_000):
        passes(c, "fill", f"insert into t select g, repeat('x', 100) from generate_series({start}, {start + 49_999}) g")
    passes(c, "small table", "create table u(k int); insert into u select g from generate_series(1, 100) g")

    for name, sql in [
        ("result", "select * from t"),
        ("order by", "select * from t order by s, a"),
        ("group by", "select count(*) from (select a, count(*) from t group by a) x"),
        ("array_agg", "select cardinality(array_agg(s)) from t"),
        ("string_agg", "select length(string_agg(s, ',')) from t"),
        ("distinct aggregate", "select count(distinct s || a) from t"),
        ("ordered aggregate", "select cardinality(array_agg(a order by s)) from t"),
        ("json_agg", "select length(json_agg(s)::text) from t"),
        ("jsonb_object_agg", "select length(jsonb_object_agg(a, s)::text) from t"),
        ("join", "select count(*) from t x join t y on x.a = y.a"),
        ("window", "select count(*) from (select sum(a) over (partition by a % 10) from t) x"),
        ("distinct", "select count(*) from (select distinct a, s from t) x"),
        ("union", "select count(*) from (select a, s from t union select a, s from t) x"),
        ("except", "select count(*) from (select a, s from t except select a, s from t) x"),
        ("subquery kept", "select count(*) from u where (k, repeat('x', 100)) in (select a, s from t)"),
        ("cte", "with x as materialized (select * from t) select count(*) from x"),
        ("generate_series", "select count(*) from generate_series(1, 1000000) g"),
        ("product", "select count(*) from generate_series(1, 2000) a, generate_series(1, 2000) b"),
        ("insert select", "insert into made select * from t"),
        ("update", "update t set s = s"),
        ("delete returning", "delete from t returning *"),
        ("data-modifying cte", "with d as (delete from t returning *) select count(*) from d"),
        ("merge", "merge into made m using t on m.a = t.a when not matched then insert values (t.a, t.s)"),
        ("for loop", "do $$ declare r record; begin for r in select * from t loop null; end loop; end $$"),
    ]:
        refused(c, other, name, sql)

    passes(c, "return next function", """create function many() returns setof text language plpgsql as
        $$ begin for i in 1..1000000 loop return next repeat('y', 100); end loop; end $$""")
    refused(c, other, "return next", "select count(*) from many()")
    got = run(c, "begin; declare big cursor for select * from t")
    check("cursor", isinstance(got, dict) and got.get("C") == "53200", got)
    passes(c, "rollback", "rollback")

    got = run(c, "begin; select * from t order by a")
    check("in a transaction", isinstance(got, dict) and got.get("C") == "53200", got)
    got = run(c, "select 1")
    check("the transaction is aborted", isinstance(got, dict) and got.get("C") == "25P02", got)
    passes(c, "rollback", "rollback")
    passes(c, "nothing was written", "select count(*), count(distinct length(s)) from t where a <= 1000",
           [["1000", "1"]])
    passes(c, "nothing was inserted", "select count(*) from made", [["0"]])

    # What a statement held is given back: one that needs most of its limit
    # runs again and again, also after others failed.
    for i in range(50):
        passes(c, f"repeat {i}", "select count(*) from (select * from t where a <= 75000 offset 0) x", [["75000"]])
        if FAILED:
            break

    # A subquery that runs for every row must neither pile up nor leak.
    passes(c, "correlated",
           "select count(*) from t where a <= 200000 and (select count(*) from u where u.k = t.a % 100) >= 0",
           [["200000"]])
    passes(c, "keys", "create table w(a int); insert into w select g from generate_series(1, 40000) g")
    passes(c, "lateral", "select count(*) from w, lateral (select k from u where u.k = w.a % 100 + 1) l", [["40000"]])
    passes(c, "function per row", """create function one(n int) returns int language plpgsql as
        $$ declare x int; begin select count(*) into x from u where k <= n % 100; return x; end $$""")
    passes(c, "function calls", "select count(one(a)) from t where a <= 100000", [["100000"]])
    passes(c, "loop of queries", """do $$ declare x int; begin for i in 1..20000 loop
        select count(*) into x from (select * from u order by k) s; end loop; end $$""")
    passes(c, "recursion keeps its limit",
           "with recursive r(n) as (select 1 union all select n + 1 from r where n < 30000) select count(*) from r",
           [["30000"]])

    # The server's total: a cursor holds on to its rows, so the next large
    # statement of another session is refused and a small one runs.
    passes(c, "holder", "begin; declare held cursor for select * from t where a <= 50000")
    passes(c, "holder two", "declare more cursor for select * from t where a <= 25000")
    refused(other, c, "server total", "select count(*) from (select * from t where a <= 75000 offset 0) x",
            "all sessions")
    passes(other, "small while full", "select count(*) from (select * from t where a <= 10000 order by a) x",
           [["10000"]])
    passes(c, "release", "commit")
    passes(other, "after release", "select count(*) from (select * from t where a <= 75000 offset 0) x",
           [["75000"]])


if __name__ == "__main__":
    sys.exit(main(sys.argv[1], int(sys.argv[2])))
