"""Measure durable and session-local inserts and an indexed view on a fresh cluster."""
import os
from pathlib import Path
from statistics import median
import tempfile
from time import perf_counter

from server import connect, query, server


def load(c, table, count):
    start = perf_counter()
    for lo in range(1, count + 1, 10000):
        query(c, f"insert into {table} select i,i%31 from generate_series({lo},{lo+9999}) i")
    elapsed = perf_counter() - start
    assert query(c, f"select count(*) from {table}").rows == [[str(count)]]
    return elapsed


def run(c):
    query(c, "create table durable(id int, v int); create temp table local_rows(id int, v int)")
    permanent = load(c, "durable", 100000)
    before = query(c, "select pg_current_wal_lsn()").rows
    local = load(c, "local_rows", 100000)
    assert query(c, "select pg_current_wal_lsn()").rows == before
    print(f"100000 rows, durable {permanent:.3f}s, temporary {local:.3f}s, {permanent/local:.2f}x", flush=True)
    query(c, "create table million(id int, v int)")
    load(c, "million", 1000000)
    query(c, "create unique index million_key on million(id)")
    query(c, "create view indexed_view as select id,v from million")
    sql = "select v from indexed_view where id=765432"
    plan = query(c, "explain (costs off) " + sql).rows
    assert "Index Scan using million_key on million" in plan[0][0], plan
    print("\n".join(row[0] for row in plan))
    samples = []
    for i in range(101):
        start = perf_counter()
        assert query(c, sql).rows == [[str(765432 % 31)]]
        if i:
            samples.append(1000 * (perf_counter() - start))
    print(f"100 warm simple queries, median {median(samples):.3f} ms")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(dir=os.environ["TEST_TMPDIR"]) as tmp:
        with server(Path(tmp)), connect() as connection:
            run(connection)
