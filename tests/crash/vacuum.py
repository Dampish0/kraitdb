"""Kill the server during updates, VACUUM and VACUUM FULL.

TEST_TMPDIR=... python3 -B tests/crash/vacuum.py [rounds]

Writers each own a range of ids and delete, insert and update its rows, some
of them long, while one session vacuums the table, plainly and in full, and a
REPEATABLE READ session reads it twice across that. After each kill every
range is as the last answered COMMIT left it, or as a COMMIT that got no
answer would have, by way of the indexes too, and every index passes the
check at startup.

One more session uses a table as a queue, with keys so long that few fit on an
index page: it adds rows at the end and takes the oldest away. VACUUM must hand
the emptied index pages to later rows, so the index stays small.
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


def name(n):
    return f"{n:09}" + "k" * 600


def queue(state, seed):
    """Add rows at the end and remove the oldest until the server is gone."""
    rng, done, allowed = random.Random(seed), 0, [state]
    try:
        with connect(timeout=120) as c:
            while True:
                first, end = allowed[0]
                add = rng.randint(1, 150)
                gone = max(0, end + add - first - rng.choice([0, 20, 200]))
                query(c, "begin", "T")
                query(c, f"insert into q select lpad(n::text, 9, '0') || repeat('k', 600), n"
                         f" from generate_series({end}, {end + add - 1}) n", "T")
                query(c, f"delete from q where id < '{first + gone:09}'", "T")
                if rng.random() < .1:
                    query(c, "rollback")
                    continue
                allowed.append((first + gone, end + add))
                query(c, "commit")
                allowed = allowed[1:]
                done += add
    except LOST:
        return allowed, done


def queued(c, allowed):
    """Which of the allowed states the queue holds, read both ways."""
    held = [int(n) for (n,) in query(c, "select n from q order by n").rows]
    query(c, "set enable_seqscan = off")
    keys = query(c, "select id, n from q where id >= '' order by id").rows
    last = query(c, "select n from q where id >= '' order by id desc").rows
    query(c, "set enable_seqscan = on")
    assert keys == [[name(n), str(n)] for n in held], "the queue's index differs"
    assert [int(n) for (n,) in last] == held[::-1], "the queue's index differs backwards"
    for first, end in allowed:
        if held == list(range(first, end)):
            return first, end
    raise AssertionError((held[:1], held[-1:], len(held), allowed))


def vacuum(seed):
    rng, done = random.Random(seed), [0, 0]
    try:
        with connect(timeout=120) as c:
            while True:
                full = rng.random() < .6
                query(c, "vacuum full v" if full else rng.choice(["vacuum v", "vacuum q"]))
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
    total = plain = full = reads = passed = 0
    line = (0, 0)
    with server(root), connect() as c:
        query(c, "create table v(id int primary key, k int, t text)")
        query(c, "create index v_k on v(k)")
        query(c, "create table q(id text primary key, n int)")
    with ThreadPoolExecutor(WRITERS + 3) as pool:
        for turn in range(rounds):
            buffers = "2" if turn % 2 else "64"
            with server(root, env=CHECKED, buffers=buffers) as proc:
                work = [pool.submit(session, n, states[n], stamps, rng.random()) for n in range(WRITERS)]
                cleaner = pool.submit(vacuum, rng.random())
                watcher = pool.submit(reader, rng.random())
                moving = pool.submit(queue, line, rng.random())
                time.sleep(rng.uniform(.3, 4))
                early = [w for w in [*work, cleaner, watcher, moving] if w.done()]
                if early:
                    early[0].result()
                proc.send_signal(signal.SIGKILL)
                proc.wait()
                results = [w.result() for w in work]
                ends, moved = moving.result()
                passed += moved
                done = cleaner.result()
                plain, full, reads = plain + done[0], full + done[1], reads + watcher.result()
                assert not early, "a session ended before the kill"
            with server(root, env=CHECKED), connect(timeout=120) as c:
                for n, (allowed, done) in enumerate(results):
                    total += done
                    states[n] = found(c, n, allowed)
                indexes(c)
                line = queued(c, ends)
                if turn % 3 == 0:
                    query(c, "vacuum full v")
                    for n in range(WRITERS):
                        found(c, n, [states[n]])
                    indexes(c)
    with server(root), connect() as c:
        query(c, "vacuum q")
        size = int(query(c, "select pg_relation_size('q_pkey')").rows[0][0])
    files = sum(p.stat().st_size for p in (root / "db" / "base").iterdir())
    print(f"{rounds} kills, {total} transactions, {plain} VACUUM, {full} VACUUM FULL, {reads} snapshots read twice")
    print(f"data files {files} bytes; {passed} rows went through the queue, whose index has {size}")
    assert total > rounds and full > 0
    # Without reuse the index would hold about 700 bytes for each row that passed.
    assert passed < 20000 or size < passed * 350, "emptied index pages are not used again"


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(dir=os.environ.get("TEST_TMPDIR")) as directory:
        run(Path(directory), int(sys.argv[1]) if len(sys.argv) > 1 else 20)
