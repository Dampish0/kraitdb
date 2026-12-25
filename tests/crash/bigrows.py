"""Kill the server while sessions write rows from ten bytes to many pages.

TEST_TMPDIR=... python3 -B tests/crash/bigrows.py [rounds]

Four sessions share a table and each owns a range of ids. A transaction
inserts, updates and deletes some of its rows. After each kill every range
must be exactly as the last answered COMMIT left it, or as a COMMIT that got
no answer would have. A long row is several tuples of the heap: after each
clean shutdown the data files must hold no part that no row leads to. A
prepared transaction with a long row waits out each kill, the first one with
a row of 20 MB.
"""
from concurrent.futures import ThreadPoolExecutor
import os
from pathlib import Path
import random
import signal
import struct
import sys
import tempfile
import time

import server as harness
from server import connect, pgclient, query, server

harness.CMD[1:1] = ["--max-prepared-transactions", "2"]

CLIENTS = 4
ROWS = 6
SIZES = [10, 1000, 8000, 8140, 8150, 8160, 8170, 16400, 70000, 200000]
LOST = (OSError, pgclient.ProtocolError)


def value(stamp, size):
    """Text that no misplaced piece of itself or of another row can pass for."""
    pieces = (f"{stamp}.{i};" for i in range(size // 4 + 1))
    return "".join(pieces)[:size]


def change(n, state, stamp, rng):
    """The statements of one transaction, and the rows that it leaves."""
    new, sql = dict(state), []
    for k in rng.sample(range(ROWS), rng.randint(1, 4)):
        key = n * 100 + k
        if k in new and rng.random() < .25:
            sql.append(f"delete from big where id = {key}")
            del new[k]
            continue
        made = (stamp, rng.choice(SIZES))
        if k in new:
            sql.append(f"update big set v = '{value(*made)}' where id = {key}")
        else:
            sql.append(f"insert into big values({key}, '{value(*made)}')")
        new[k] = made
    return sql, new


def session(n, state, stamps, seed):
    """Write until the server is gone. Returns the states that are allowed."""
    rng, done = random.Random(seed), 0
    allowed = [state]
    try:
        with connect() as c:
            while True:
                stamps[n] += 1
                stamp = stamps[n] * CLIENTS + n
                sql, new = change(n, allowed[0], stamp, rng)
                if len(sql) == 1 and rng.random() < .5:
                    allowed.append(new)
                    query(c, sql[0])
                else:
                    query(c, "begin", "T")
                    for one in sql:
                        query(c, one, "T")
                    if rng.random() < .4:
                        # What follows the savepoint leaves no trace.
                        query(c, "savepoint s", "T")
                        for one in change(n, new, stamp, rng)[0]:
                            query(c, one, "T")
                        query(c, "rollback to s", "T")
                    if rng.random() < .2:
                        query(c, "rollback")
                        continue
                    allowed.append(new)
                    query(c, "commit")
                allowed = [new]
                done += 1
    except LOST:
        return allowed, done


def found(c, n, allowed):
    """Which of the allowed states the table holds."""
    rows = query(c, f"select id, v from big where id between {n * 100} and {n * 100 + 99} order by id").rows
    held = {int(key) - n * 100: text for key, text in rows}
    assert len(held) == len(rows), (n, "a key twice")
    for state in allowed:
        if held == {k: value(*made) for k, made in state.items()}:
            # The same rows by way of the index.
            for k, made in state.items():
                one = query(c, f"select v from big where id = {n * 100 + k}").rows
                assert one == [[value(*made)]], (n, k)
            return state
    raise AssertionError((n, {k: len(v) for k, v in held.items()}, allowed))


def prepare(c, stamp, size):
    """Leave a long row prepared, for the next server but one to decide."""
    query(c, "begin", "T")
    query(c, f"insert into big values({900 + stamp}, '{value(stamp, size)}')", "T")
    query(c, f"prepare transaction 'p{stamp}'")


def decide(c, stamp, size, commit):
    assert query(c, "select gid from pg_prepared_xacts").rows == [[f"p{stamp}"]]
    query(c, f"{'commit' if commit else 'rollback'} prepared 'p{stamp}'")
    held = query(c, f"select v from big where id = {900 + stamp}").rows
    assert held == ([[value(stamp, size)]] if commit else []), (stamp, len(held))
    query(c, f"delete from big where id = {900 + stamp}")


def tuples(page):
    """The live tuples of a heap page, by slot."""
    if page[12] != 1:
        return
    lower = struct.unpack_from("<H", page, 14)[0]
    for slot in range((lower - 24) // 8):
        offset, length, kind = struct.unpack_from("<HHH", page, 24 + 8 * slot)
        if kind == 1:
            yield slot, page[offset:offset + length]


def chains(data):
    """How many heads and parts the files hold. No part may lack a head."""
    heads = parts = 0
    for path in data.joinpath("base").iterdir():
        image = path.read_bytes()
        rows = {(n, slot): row for n in range(len(image) // 8192)
                for slot, row in tuples(image[n * 8192:(n + 1) * 8192])}
        # An index's pages are heap pages too, and number their tuples
        # otherwise. A chain that lost all its parts fails to be read.
        if not any(row[0] == 4 for row in rows.values()):
            continue
        named = set()
        for row in rows.values():
            if row[0] != 3:
                continue
            heads += 1
            length, block, slot = struct.unpack_from("<IIH", row, 1)
            seen = len(row) - 11
            while block != 0xffffffff:
                assert (block, slot) not in named, (path.name, "a part of two rows", block, slot)
                named.add((block, slot))
                part = rows[(block, slot)]
                assert part[0] == 4, (path.name, block, slot, part[0])
                seen += len(part) - 7
                block, slot = struct.unpack_from("<IH", part, 1)
            assert seen == length, (path.name, seen, length)
        loose = {at for at, row in rows.items() if row[0] == 4} - named
        assert not loose, (path.name, "parts without a head", sorted(loose)[:5])
        parts += len(named)
    return heads, parts


def run(root, rounds):
    states, stamps = [{} for _ in range(CLIENTS)], [0] * CLIENTS
    seed = int(os.environ.get("RATTLEDB_SEED", random.randrange(1 << 30)))
    print("seed", seed, flush=True)
    rng = random.Random(seed)
    total = unanswered = kept = heads = parts = 0
    # With two page buffers the 20 MB row costs a disk sync for most pages.
    with server(root), connect(timeout=120) as c:
        query(c, "create table big(id int primary key, v text)")
        waiting = (0, 20_000_000)
        prepare(c, *waiting)
    with ThreadPoolExecutor(CLIENTS) as pool:
        for turn in range(rounds):
            with server(root) as proc:
                work = [pool.submit(session, n, states[n], stamps, rng.random()) for n in range(CLIENTS)]
                time.sleep(rng.uniform(.1, 1.5))
                early = [w for w in work if w.done()]
                proc.send_signal(signal.SIGKILL)
                proc.wait()
                results = [w.result() for w in work]
                assert not early, "a session ended before the kill"
            with server(root), connect(timeout=120) as c:
                decide(c, *waiting, turn % 3 != 2)
                for n, (allowed, done) in enumerate(results):
                    total += done
                    states[n] = found(c, n, allowed)
                    if len(allowed) == 2:
                        unanswered += 1
                        kept += states[n] == allowed[1]
                waiting = (turn + 1, 100_000)
                prepare(c, *waiting)
            held = chains(root / "db")
            heads, parts = max(heads, held[0]), max(parts, held[1])
    print(f"{rounds} kills, {total} transactions, {unanswered} commits without an answer, {kept} of them kept")
    print(f"at most {heads} long rows with {parts} parts")
    assert total > rounds and parts > 0


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(dir=os.environ.get("TEST_TMPDIR")) as directory:
        run(Path(directory), int(sys.argv[1]) if len(sys.argv) > 1 else 20)
