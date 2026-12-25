"""A database larger than the snapshot memory: a long REPEATABLE READ reader
keeps its cut and holds up nobody, and the scratch file is bounded, has no
name and is empty again when no one needs it. It starts its own servers, so
it runs where rattled was built:

    python3 -B tests/clients/outgrown.py [port]"""
import os
from pathlib import Path
import random
import signal
import subprocess
import sys
import tempfile
import threading
import time

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tests/e2e"))
import pgclient

BIN = os.environ.get("RATTLEDB_BIN", str(ROOT / "bazel-bin/crates/rattled/rattled"))
PORT = int(sys.argv[1] if len(sys.argv) > 1 else os.environ.get("RATTLEDB_PORT", "26794"))
MIB = 1 << 20
ROWS = 40000


def connect(timeout=60):
    return pgclient.connect("127.0.0.1", PORT, user="rattledb", timeout=timeout)


def run(c, sql):
    r = c.query(sql).results[-1]
    assert r.error is None, (sql[:80], r.error)
    return r.rows


def one(c, sql):
    return run(c, sql)[0][0]


def scratch(server):
    """The size of the server's unnamed scratch file, or None."""
    for link in Path(f"/proc/{server.pid}/fd").iterdir():
        try:
            if "snapshot_scratch" in os.readlink(link):
                return link.stat().st_size
        except FileNotFoundError:
            pass
    return None


def start(data, log, memory, file):
    env = dict(os.environ, RATTLEDB_SNAPSHOT_BYTES=str(memory), RATTLEDB_SNAPSHOT_SCRATCH_BYTES=str(file))
    server = subprocess.Popen([BIN, "--data", str(data), "--listen", f"127.0.0.1:{PORT}"],
                              stdin=subprocess.DEVNULL, stdout=log, stderr=log, env=env)
    for _ in range(600):
        try:
            connect().close()
            return server
        except (OSError, pgclient.ProtocolError):
            assert server.poll() is None, "the server ended"
            time.sleep(0.1)
    raise AssertionError("the server doesn't answer")


def stop(server):
    server.send_signal(signal.SIGTERM)
    assert server.wait(60) == 0


def outgrown(server):
    c = connect()
    before = one(c, "SELECT sum(v) FROM big")
    reader = connect()
    run(reader, "BEGIN ISOLATION LEVEL REPEATABLE READ")
    assert one(reader, "SELECT sum(v) FROM big") == before
    failures, done = [], []

    def write(seed):
        try:
            # A writer that has to wait for the reader runs into this.
            w, pick = connect(20), random.Random(seed)
            for _ in range(40):
                run(w, f"UPDATE big SET v = v + 1 WHERE id = {pick.randint(1, ROWS)}")
                done.append(1)
            w.close()
        except Exception as e:
            failures.append(repr(e))

    writers = [threading.Thread(target=write, args=(n,)) for n in range(4)]
    for t in writers:
        t.start()
    pick = random.Random(9)
    while any(t.is_alive() for t in writers):
        n = pick.randint(1, ROWS)
        # Both the rows and the index are read back from the file.
        assert run(reader, f"SELECT id, v, length(t) FROM big WHERE id = {n}") == [[str(n), str(n), "200"]]
    for t in writers:
        t.join()
    assert not failures, failures[:3]
    assert one(reader, "SELECT sum(v) FROM big") == before
    size = scratch(server)
    assert size, "nothing went to the scratch file"
    assert one(c, "SELECT sum(v) FROM big") == str(int(before) + len(done))
    run(reader, "COMMIT")
    assert one(reader, "SELECT sum(v) FROM big") == str(int(before) + len(done))
    # What only the reader needed is given back, and the rest stays bounded.
    run(c, "DROP TABLE big")
    deadline = time.time() + 20
    while time.time() < deadline and scratch(server):
        run(c, "CREATE TABLE IF NOT EXISTS other(a int)")
        run(c, "INSERT INTO other VALUES (1)")
        time.sleep(0.2)
    left = scratch(server)
    assert left is not None and left < size, (left, size)
    c.close()
    reader.close()
    return len(done), size


server = None
with tempfile.TemporaryDirectory(dir=os.environ.get("TEST_TMPDIR")) as name:
    work = Path(name)
    with open(work / "log", "wb") as log:
        try:
            server = start(work / "data", log, 2 * MIB, 64 * MIB)
            c = connect()
            run(c, "CREATE TABLE big(id int PRIMARY KEY, v int, t text)")
            run(c, f"INSERT INTO big SELECT i, i, repeat('x', 200) FROM generate_series(1, {ROWS}) i")
            total = one(c, "SELECT sum(v) FROM big")
            c.close()
            # The image that a restart builds goes to the file as well.
            stop(server)
            assert not list((work / "data").glob("snapshot_scratch*")), "the scratch file has a name"
            server = start(work / "data", log, 2 * MIB, 64 * MIB)
            assert scratch(server), "the first image didn't use the file"
            commits, size = outgrown(server)
            stop(server)
            # Too little room for it: slower, but nothing is wrong.
            server = start(work / "data", log, 1 * MIB, 1 * MIB)
            c = connect()
            run(c, "CREATE TABLE big(id int PRIMARY KEY, v int, t text)")
            run(c, f"INSERT INTO big SELECT i, i, repeat('x', 200) FROM generate_series(1, {ROWS}) i")
            assert one(c, "SELECT sum(v) FROM big") == total
            assert (scratch(server) or 0) <= 1 * MIB
            c.close()
            stop(server)
        except BaseException:
            print((work / "log").read_text(errors="replace")[-3000:], file=sys.stderr)
            raise
        finally:
            if server and server.poll() is None:
                server.kill()
print(f"{commits} commits beside a long reader, {size} bytes in the scratch file")
