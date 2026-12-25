"""Kill the server during updates, VACUUM and VACUUM FULL.

TEST_TMPDIR=... python3 -B tests/crash/vacuum.py [rounds]

Writers each own a range of ids and delete, insert and update its rows, some
of them long, while one session vacuums the table, plainly and in full, and a
REPEATABLE READ session reads it twice across that. After each kill every
range is as the last answered COMMIT left it, or as a COMMIT that got no
answer would have, by way of the indexes too, and every index passes the
check at startup.
"""
from concurrent.futures import ThreadPoolExecutor
import os
from pathlib import Path
import random
import signal
import sys
import tempfile
import time

from server import connect, pgclient, query, server

WRITERS = 3
ROWS = 120
SIZES = [5, 100, 900, 900, 3000, 20000]
LOST = (OSError, pgclient.ProtocolError)
RETRY = ("40001", "40P01")
CHECKED = {"RATTLEDB_CHECK_INDEX": "1"}


def value(stamp, size):
    pieces = (f"{stamp}.{i};" for i in range(size // 4 + 1))
    return "".join(pieces)[:size]


def change(n, state, stamp, rng):
    """One transaction's statements and the rows that it leaves."""
    new, sql = dict(state), []
    keys = rng.sample(range(ROWS), rng.choice([1, 3, 20]))
    drop = rng.random() < .4
    for k in keys:
        key = n * 1000 + k
        if k in new and drop:
            sql.append(f"delete from v where id = {key}")
            del new[k]
            continue
        made = (stamp, rng.choice(SIZES))
        if k in new:
            sql.append(f"update v set k = {stamp % 7}, t = '{value(*made)}' where id = {key}")
        else:
            sql.append(f"insert into v values({key}, {stamp % 7}, '{value(*made)}')")
        new[k] = made
    return sql, new


def session(n, state, stamps, seed):
    """Write until the server is gone. Returns the states that are allowed."""
    rng, done = random.Random(seed), 0
    allowed = [state]
    try:
        with connect(timeout=120) as c:
            while True:
                stamps[n] += 1
                sql, new = change(n, allowed[0], stamps[n] * WRITERS + n, rng)
                try:
                    query(c, "begin", "T")
                    for one in sql:
                        query(c, one, "T")
                    if rng.random() < .15:
                        query(c, "rollback")
                        continue
                    allowed.append(new)
                    query(c, "commit")
                except AssertionError as e:
                    if e.args[0][1].get("C") not in RETRY:
                        raise
                    query(c, "rollback")
                    allowed = allowed[:1]
                    continue
                allowed = [new]
                done += 1
    except LOST:
        return allowed, done


def vacuum(seed):
    rng, done = random.Random(seed), [0, 0]
    try:
        with connect(timeout=120) as c:
            while True:
                full = rng.random() < .6
                query(c, "vacuum full v" if full else "vacuum v")
                done[full] += 1
                time.sleep(rng.uniform(0, .05))
    except LOST:
        return done


WHOLE = "select count(*), md5(string_agg(id || ':' || md5(t) || ':' || xmin::text, ',' order by id)) from v"


def reader(seed):
    """What one snapshot sees does not change while files are replaced."""
    rng, done = random.Random(seed), 0
    try:
        with connect(timeout=120) as c:
            while True:
                query(c, "begin isolation level repeatable read read only", "T")
                first = query(c, WHOLE, "T").rows
                time.sleep(rng.uniform(.05, .2))
                assert query(c, WHOLE, "T").rows == first, "a snapshot changed"
                query(c, "commit")
                done += 1
    except LOST:
        return done


def found(c, n, allowed):
    """Which of the allowed states the table holds."""
    where = f"id between {n * 1000} and {n * 1000 + 999}"
    rows = query(c, f"select id, t, k from v where {where} order by id").rows
    held = {int(key) - n * 1000: text for key, text, _ in rows}
    assert len(held) == len(rows), (n, "a key twice")
    for state in allowed:
        if held == {k: value(*made) for k, made in state.items()}:
            for k in range(ROWS):
                one = query(c, f"select t from v where id = {n * 1000 + k}").rows
                assert one == ([[value(*state[k])]] if k in state else []), (n, k, "by the primary key")
            return state
    raise AssertionError((n, {k: len(t) for k, t in held.items()}, allowed))


def indexes(c):
    query(c, "set enable_seqscan = off")
    for k in range(7):
        by_index = query(c, f"select id from v where k = {k} order by id").rows
        by_heap = query(c, f"select id from v where k + 0 = {k} order by id").rows
        assert by_index == by_heap, ("v_k", k, len(by_index), len(by_heap))
    query(c, "set enable_seqscan = on")


def run(root, rounds):
    states, stamps = [{} for _ in range(WRITERS)], [0] * WRITERS
    seed = int(os.environ.get("RATTLEDB_SEED", random.randrange(1 << 30)))
    print("seed", seed, flush=True)
    rng = random.Random(seed)
    total = plain = full = reads = 0
    with server(root), connect() as c:
        query(c, "create table v(id int primary key, k int, t text)")
        query(c, "create index v_k on v(k)")
    with ThreadPoolExecutor(WRITERS + 2) as pool:
        for turn in range(rounds):
            buffers = "2" if turn % 2 else "64"
            with server(root, env=CHECKED, buffers=buffers) as proc:
                work = [pool.submit(session, n, states[n], stamps, rng.random()) for n in range(WRITERS)]
                cleaner = pool.submit(vacuum, rng.random())
                watcher = pool.submit(reader, rng.random())
                time.sleep(rng.uniform(.3, 4))
                early = [w for w in [*work, cleaner, watcher] if w.done()]
                if early:
                    early[0].result()
                proc.send_signal(signal.SIGKILL)
                proc.wait()
                results = [w.result() for w in work]
                done = cleaner.result()
                plain, full, reads = plain + done[0], full + done[1], reads + watcher.result()
                assert not early, "a session ended before the kill"
            with server(root, env=CHECKED), connect(timeout=120) as c:
                for n, (allowed, done) in enumerate(results):
                    total += done
                    states[n] = found(c, n, allowed)
                indexes(c)
                if turn % 3 == 0:
                    query(c, "vacuum full v")
                    for n in range(WRITERS):
                        found(c, n, [states[n]])
                    indexes(c)
    files = sum(p.stat().st_size for p in (root / "db" / "base").iterdir())
    print(f"{rounds} kills, {total} transactions, {plain} VACUUM, {full} VACUUM FULL, {reads} snapshots read twice")
    print(f"data files {files} bytes")
    assert total > rounds and full > 0


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(dir=os.environ.get("TEST_TMPDIR")) as directory:
        run(Path(directory), int(sys.argv[1]) if len(sys.argv) > 1 else 20)
