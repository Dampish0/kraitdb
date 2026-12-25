"""ANALYZE beside writers, and automatic ANALYZE: what it reads, what it
leaves alone, that it gives way, and that a standby never runs it. It starts
its own servers, so it runs where rattled was built:

    python3 -B tests/clients/autovacuum.py

RATTLEDB_BIN and RATTLEDB_PORT (two ports from there) override the defaults."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import time

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tests/e2e"))
import pgclient

BIN = os.environ.get("RATTLEDB_BIN", str(ROOT / "bazel-bin/crates/rattled/rattled"))
PORT = int(os.environ.get("RATTLEDB_PORT", "26792"))


def start(root, name, port, *options):
    log = root / (name + ".log")
    env = dict(os.environ, RATTLEDB_AUTOVACUUM_NAPTIME="1")
    with log.open("ab") as out:
        server = subprocess.Popen([BIN, "--listen", f"127.0.0.1:{port}", "--data", root / name, *options],
                                  stdout=out, stderr=out, env=env)
    deadline = time.monotonic() + 60
    while b"listening on" not in log.read_bytes():
        assert server.poll() is None and time.monotonic() < deadline, log.read_text()
        time.sleep(.01)
    return server


def stop(server):
    server.terminate()
    assert server.wait(30) == 0


def connect(port=PORT):
    return pgclient.connect("127.0.0.1", port, user="rattledb", database="rattledb", timeout=120)


def rows(c, sql):
    response = c.query(sql)
    for r in response:
        assert not r.error, (sql[:200], r.error)
    return response.results[-1].rows


def until(check, seconds=30):
    deadline = time.monotonic() + seconds
    while not check():
        assert time.monotonic() < deadline
        time.sleep(.1)


def analyzed(c, table):
    """How often autovacuum and ANALYZE have been at the table."""
    return [int(n) for n in rows(c, "select autoanalyze_count, analyze_count from pg_stat_user_tables "
                                    f"where relname = '{table}'")[0]]


def reltuples(c, table):
    return rows(c, f"select reltuples::int8 from pg_class where relname = '{table}'")[0][0]


def beside_writers(root):
    server = start(root, "data", PORT, "--autovacuum", "off")
    try:
        a, b = connect(), connect()
        rows(a, "create table big (k int, v text, w text)")
        rows(a, "insert into big select g, md5(g::text), repeat('x', 100) from generate_series(1, 400000) g")
        rows(a, "create table small (k int primary key, v int); insert into small values (1, 1)")

        # A writer is done long before the ANALYZE that started first. Now and
        # then a commit is slow for reasons of its own, so try a few times.
        times = []
        for attempt in range(5):
            done = []
            def analyze():
                began = time.monotonic()
                done.append((a.query("analyze big"), time.monotonic() - began))
            worker = threading.Thread(target=analyze)
            worker.start()
            time.sleep(.05)
            began = time.monotonic()
            rows(b, f"update small set v = {attempt}")
            took = time.monotonic() - began
            running = worker.is_alive()
            worker.join()
            assert not done[0][0].results[0].error, done[0][0].results[0]
            times.append((took, done[0][1]))
            if running and took < done[0][1] / 2:
                break
        else:
            raise AssertionError(f"(write, ANALYZE) seconds: {times}")
        rows(b, "insert into big values (0, 'new', 'row')")
        assert reltuples(b, "big") in ("400000", "400001")

        # A transaction that keeps its snapshot goes on writing.
        for level in ("repeatable read", "serializable"):
            rows(a, f"begin isolation level {level}")
            rows(a, "select * from small")
            rows(b, "analyze small")
            rows(a, "update small set v = v + 1")
            rows(a, "commit")

        # Several tables, a temporary one, notices, and a block as before.
        rows(a, "create temp table mine (k int); insert into mine select generate_series(1, 7)")
        response = a.query("analyze verbose mine, small")
        assert response.results[0].tag == "ANALYZE" and not response.results[0].error
        assert reltuples(a, "mine") == "7" and reltuples(a, "small") == "1"
        rows(a, "analyze")
        rows(a, "begin; analyze small; rollback")
        rows(a, "begin; insert into small values (2, 2); analyze small; commit")
        assert reltuples(a, "small") == "2"
        error = a.query("analyze small, missing").results[0].error
        assert error["C"] == "42P01", error
        rows(a, "set statement_timeout = 1")
        assert a.query("analyze big").results[0].error["C"] == "57014"
        rows(a, "reset statement_timeout")
        rows(b, "insert into small values (3, 3)")
        a.close()
        b.close()
    finally:
        stop(server)


def automatic(root):
    server = start(root, "data", PORT)
    standby = None
    try:
        c, holder = connect(), connect()
        assert rows(c, "show autovacuum") == [["on"]]
        assert rows(c, "show autovacuum_naptime") == [["1s"]]
        rows(c, "create table t (k int, v text)")
        rows(c, "create table off_ (k int) with (autovacuum_enabled = off)")
        rows(c, "create table high (k int) with (autovacuum_analyze_threshold = 100000)")
        rows(c, "create table few (k int); insert into few values (1)")
        for table in ("off_", "high"):
            rows(c, f"insert into {table} select generate_series(1, 10000)")
        rows(c, "insert into t select g, 'v' || g from generate_series(1, 10000) g")
        until(lambda: analyzed(c, "t")[0] >= 1)
        assert reltuples(c, "t") == "10000"
        assert analyzed(c, "t")[1] == 0
        assert rows(c, "select last_autoanalyze is not null, last_analyze is null, n_mod_since_analyze "
                       "from pg_stat_user_tables where relname = 't'") == [["t", "t", "0"]]
        assert rows(c, "select count(*) from pg_stats where tablename = 't'") == [["2"]]
        for table in ("off_", "high", "few"):
            assert analyzed(c, table) == [0, 0] and reltuples(c, table) == "-1", table

        # A writer that stays open is not waited for.
        rows(holder, "begin")
        rows(holder, "insert into few values (2)")
        rows(c, "insert into t select g, 'w' from generate_series(1, 5000) g")
        began = time.monotonic()
        for n in range(30):
            rows(c, f"insert into few values ({n})")
            time.sleep(.1)
        assert time.monotonic() - began < 15
        assert analyzed(c, "t")[0] == 1
        rows(holder, "commit")
        until(lambda: analyzed(c, "t")[0] == 2)
        assert reltuples(c, "t") == "15000"

        # Nor does it stand in the way of a change of definitions.
        rows(c, "insert into t select g, 'x' from generate_series(1, 100000) g")
        time.sleep(1)
        began = time.monotonic()
        rows(c, "alter table t add column w int")
        assert time.monotonic() - began < 10
        rows(c, "drop table few")

        result = subprocess.run([BIN, "basebackup", "--from", f"127.0.0.1:{PORT}", "--data", root / "standby"],
                                capture_output=True, timeout=90)
        assert result.returncode == 0, result.stderr
        standby = start(root, "standby", PORT + 1, "--standby-of", f"127.0.0.1:{PORT}")
        s = connect(PORT + 1)
        rows(c, "insert into off_ values (1)")
        rows(c, "insert into high values (1)")
        time.sleep(3)
        assert analyzed(s, "off_") == [0, 0]
        s.close()
        c.close()
        holder.close()
    finally:
        if standby:
            stop(standby)
        stop(server)
    for name in ("data", "standby"):
        log = (root / (name + ".log")).read_text()
        assert "autovacuum" not in log, log


if __name__ == "__main__":
    for test in (beside_writers, automatic):
        with tempfile.TemporaryDirectory(prefix="autovacuum.") as root:
            test(Path(root))
        print(f"{test.__name__}: ok")
