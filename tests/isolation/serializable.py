"""Random concurrent transactions whose history must be serializable.

python -B tests/isolation/serializable.py PORT [--seconds 30] [--sessions 10] [--seed S] [--level LEVEL] [--expect-cycles]

Every write stores a version that no other write uses and returns the version
it replaced, so the outcome gives the order of each row's versions and what
each transaction saw. An absent row is version 0. The committed transactions
then form a graph: T1 before T2 when T2 read or replaced what T1 wrote, or
replaced what T1 read. Any cycle is an anomaly, however rare its timing.
Reads go through a key, a secondary index, a range, a whole scan and a
PL/pgSQL function; writes are updates, inserts and updates through a view.

`--level "repeatable read" --expect-cycles` checks the checker: snapshot
isolation allows write skew, so it must find some.
"""
import argparse
import multiprocessing
import os
import random
import sys
import time

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "e2e"))
import pgclient

KEYS, GROUPS, STEP = 16, 4, 10 ** 9
RETRY = {"40001", "40P01", "23505"}
SETUP = """drop table if exists szn cascade;
create table szn(k int primary key, g int, v bigint, prev bigint, pad text);
create index szn_g on szn(g);
create view szn_view as select k, g, v, prev from szn;
create or replace function szn_read(int) returns bigint language plpgsql as $$
declare x bigint; begin select v into x from szn where k = $1; return coalesce(x, 0); end; $$"""


class Retry(Exception):
    pass


def ask(c, sql):
    last = c.query(sql)[-1]
    if last.error:
        if last.error["C"] in RETRY:
            raise Retry(last.error["C"])
        raise AssertionError((sql, last.error))
    return last


def read(c, rng, seen):
    """Adds {key: version} for each key that the predicate covers."""
    how, k = rng.random(), rng.randrange(KEYS)
    if how < .45:
        keys, where = [k], f"k = {k}"
    elif how < .65:
        keys, where = [x for x in range(KEYS) if x % GROUPS == k % GROUPS], f"g = {k % GROUPS}"
    elif how < .85:
        keys, where = range(k, min(KEYS, k + 3)), f"k >= {k} and k < {k + 3}"
    elif how < .95:
        keys, where = range(KEYS), "true"
    else:
        seen.append((k, int(ask(c, f"select szn_read({k})").rows[0][0])))
        return
    found = {int(a): int(b) for a, b in ask(c, f"select k, v from szn where {where}").rows}
    seen.extend((x, found.get(x, 0)) for x in keys)


def write(c, rng, version, wrote):
    k = rng.randrange(KEYS)
    table = "szn_view" if rng.random() < .05 else "szn"
    rows = ask(c, f"update {table} set prev = v, v = {version} where k = {k} returning prev").rows
    if not rows:
        ask(c, f"insert into szn values ({k}, {k % GROUPS}, {version}, 0, 'x')")
    wrote.append((k, version, int(rows[0][0]) if rows else 0))


def session(address, level, seed, number, deadline, out):
    rng, log, aborts, n = random.Random(f"{seed}/{number}"), [], 0, 0
    c = pgclient.connect(*address, timeout=60)
    try:
        while time.time() < deadline:
            seen, wrote = [], []
            read_only = rng.random() < .3
            try:
                ask(c, f"begin isolation level {level}{' read only' if read_only and rng.random() < .5 else ''}")
                for _ in range(rng.randint(1, 3)):
                    read(c, rng, seen)
                if not read_only:
                    for _ in range(rng.randint(1, 2)):
                        n += 1
                        write(c, rng, STEP * (number + 1) + n, wrote)
                    if rng.random() < .3:
                        read(c, rng, seen)
                if rng.random() < .05:
                    ask(c, "rollback")
                    continue
                ask(c, "commit")
                log.append((seen, wrote))
            except Retry:
                aborts += 1
                c.query("rollback")
        out.put((number, log, aborts, None))
    except BaseException as e:
        out.put((number, log, aborts, repr(e)))


def graph(history):
    """Returns {transaction: {later transaction: why}} and checks each row's chain of versions."""
    writer, after = {}, {}
    for t, (_, wrote) in history.items():
        for k, version, prev in wrote:
            writer[version] = t
            assert (k, prev) not in after or after[k, prev] == version, f"lost update of key {k}: {prev} replaced twice"
            after[k, prev] = version
    edges = {t: {} for t in history}

    def edge(a, b, why):
        if a is not None and b is not None and a != b:
            edges[a].setdefault(b, why)
    for t, (seen, wrote) in history.items():
        for k, version, prev in wrote:
            edge(writer.get(prev), t, f"replaced k{k}")
        for k, version in seen:
            assert version == 0 or version in writer, f"{t} read version {version}, which never committed"
            edge(writer.get(version), t, f"read k{k}")
            edge(t, writer.get(after.get((k, version))), f"read k{k} before its replacement")
    return edges


def cycles(edges):
    """One short cycle per strongly connected component (Tarjan, without recursion)."""
    index, low, stack, on, found = {}, {}, [], set(), []
    for root in edges:
        if root in index:
            continue
        work = [(root, iter(edges[root]))]
        index[root] = low[root] = len(index)
        stack.append(root); on.add(root)
        while work:
            node, rest = work[-1]
            for nxt in rest:
                if nxt not in index:
                    index[nxt] = low[nxt] = len(index)
                    stack.append(nxt); on.add(nxt)
                    work.append((nxt, iter(edges[nxt])))
                    break
                if nxt in on:
                    low[node] = min(low[node], index[nxt])
            else:
                work.pop()
                if work:
                    low[work[-1][0]] = min(low[work[-1][0]], low[node])
                if low[node] == index[node]:
                    part = set()
                    while True:
                        x = stack.pop(); on.discard(x); part.add(x)
                        if x == node:
                            break
                    if len(part) > 1:
                        found.append(shortest(edges, part))
    return found


def shortest(edges, part):
    best = None
    for start in list(part)[:200]:
        before, queue = {start: None}, [start]
        for node in queue:
            if start in edges[node]:
                path = [start]
                while node is not None:
                    path.append(node); node = before[node]
                if best is None or len(path) < len(best):
                    best = path[::-1]
                break
            for nxt in edges[node]:
                if nxt in part and nxt not in before:
                    before[nxt] = node; queue.append(nxt)
    return best


def main():
    p = argparse.ArgumentParser()
    p.add_argument("port", type=int)
    p.add_argument("--seconds", type=float, default=30)
    p.add_argument("--sessions", type=int, default=10)
    p.add_argument("--seed", type=int, default=random.randrange(10 ** 6))
    p.add_argument("--level", default="serializable")
    p.add_argument("--expect-cycles", action="store_true")
    a = p.parse_args()
    address = ("127.0.0.1", a.port)
    c = pgclient.connect(*address, timeout=60)
    for sql in SETUP.split(";\n"):
        ask(c, sql)
    for k in range(0, KEYS, 2):
        ask(c, f"insert into szn values ({k}, {k % GROUPS}, 0, 0, 'x')")
    out, deadline = multiprocessing.Queue(), time.time() + a.seconds
    workers = [multiprocessing.Process(target=session, args=(address, a.level, a.seed, i, deadline, out)) for i in range(a.sessions)]
    for w in workers:
        w.start()
    history, aborts, failed = {}, 0, []
    for _ in workers:
        number, log, lost, error = out.get(timeout=a.seconds + 90)
        history.update({(number, i): t for i, t in enumerate(log)})
        aborts += lost
        if error:
            failed.append(error)
    for w in workers:
        w.join()
    assert not failed, failed[:3]
    edges = graph(history)
    found = cycles(edges)
    for path in found[:5]:
        print("CYCLE " + "; ".join(f"{x} -> {y} ({edges[x][y]})" for x, y in zip(path, path[1:])))
    ask(c, "drop table szn cascade; drop function szn_read(int)")
    print(f"{len(history)} {a.level} transactions committed, {aborts} retries, {len(found)} cycles (seed {a.seed})")
    assert len(history) > 100, "too few transactions to say anything"
    sys.exit(bool(found) != a.expect_cycles)


if __name__ == "__main__":
    main()
