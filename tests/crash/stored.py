"""Measure single-row lookups with expression and partial unique indexes."""
import os
from pathlib import Path
from statistics import median
import tempfile
from time import perf_counter

from server import connect, query, server


def lookup(c, sql, index):
    plan = query(c, "EXPLAIN (COSTS OFF) " + sql).rows
    print("\n".join(row[0] for row in plan), flush=True)
    assert index in plan[0][0]
    samples = []
    for _ in range(101):
        start = perf_counter()
        assert query(c, sql).rows == [["765432"]]
        samples.append(1000 * (perf_counter() - start))
    print(index, "median of 100 warm reads (ms)", median(samples[1:]), flush=True)


def run(c):
    query(c, "create table million(id int,email text,deleted_at int)")
    for lo in range(1, 1000001, 10000):
        query(c, f"""insert into million select i,'User'||i::text,case when i%2=1 then i end
                     from generate_series({lo},{lo+9999}) i""")
    assert query(c, "select count(*) from million").rows == [["1000000"]]
    query(c, "create unique index folded_email on million(lower(email))")
    query(c, "create unique index live_email on million(email) where deleted_at is null")
    lookup(c, "select id from million where lower(email)='user765432'", "folded_email")
    lookup(c, "select id from million where email='User765432' and deleted_at is null", "live_email")
    assert not query(c, "select id from million where email='User765433' and deleted_at is null").rows
    assert query(c, "select id from million where email='User765433'").rows == [["765433"]]


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(dir=os.environ["TEST_TMPDIR"]) as tmp:
        with server(Path(tmp)), connect() as c:
            run(c)
