"""Whole-server restart and SIGKILL tests. Run in the Linux build tree.

TEST_TMPDIR=... python3 -B tests/crash/server.py [restart|crash|e2e] [iterations]
"""

from contextlib import contextmanager
import os
from pathlib import Path
import random
import select
import signal
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[2]
E2E = ROOT / "tests/e2e"
sys.path.insert(0, str(E2E))
import pgclient

PORT = int(os.environ.get("KRAIT_PORT", "47361"))
ADDR = f"0.0.0.0:{PORT}"
CMD = [str(ROOT / "bazel-bin/crates/kraitd/kraitd.verdict"), "--listen", ADDR,
       "--buffers", "2", "--data"]


def connect():
    return pgclient.connect("127.0.0.1", PORT, timeout=30)


@contextmanager
def server(root, stop=signal.SIGTERM):
    log = root / "log"
    with log.open("wb") as out:
        proc = subprocess.Popen([*CMD, root / "db"], stdout=out, stderr=out)
        try:
            deadline = time.monotonic() + 60
            while proc.poll() is None and time.monotonic() < deadline:
                if b"listening on" in log.read_bytes():
                    break
                time.sleep(.005)
            else:
                raise RuntimeError("startup failed or timed out")
            yield proc
            if proc.poll() is None:
                if stop == signal.SIGTERM:
                    subprocess.run(["pkill", "-f", f"kraitd.verdict --listen {ADDR}"], check=True)
                else:
                    proc.send_signal(stop)
                assert proc.wait(30) == 0
                assert b"clean shutdown" in log.read_bytes()
            else:
                assert proc.returncode == -signal.SIGKILL
            assert b"store recovery" in log.read_bytes()
        except BaseException:
            print(log.read_text(), file=sys.stderr)
            raise
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait()


def query(conn, sql, status="I"):
    response = conn.query(sql)
    for result in response:
        if result.error:
            raise AssertionError((sql[:180], result.error))
    assert response.status == status, (sql[:180], response.status)
    return response[-1]


def error(conn, sql, code, status="I"):
    response = conn.query(sql)
    assert response.status == status and response[-1].error["C"] == code, response


def snapshot(conn):
    error(conn, "select * from gone", "42P01")
    assert query(conn, "select * from emptied").rows == []
    result = query(conn, "select * from items order by id")
    assert result.rows == [["1", "Ab", "X  ", "42"], ["2", "cd", "X  ", "42"]]
    return result.column_info, result.rows


def restart(root):
    # Refusal must precede even creation of a lock file or base directory.
    other = root / "other"
    other.mkdir()
    (other / "sentinel").touch()
    refused = subprocess.run([*CMD, other], capture_output=True, timeout=10)
    assert refused.returncode != 0 and b"not a Krait cluster" in refused.stderr
    assert list(other.iterdir()) == [other / "sentinel"]
    with server(root), connect() as c:
        query(c, """create table items(id int, v varchar(3) not null, obsolete bool);
                   insert into items values (1,'Ab',true),(2,'cd',null);
                   alter table items add constraint item_key primary key(id);
                   alter table items drop column obsolete;
                   alter table items rename v to label;
                   alter table items add padded char(3) default upper('x');
                   alter table items add n int default (6 * 7);
                   create table emptied(i int primary key); insert into emptied values(1);
                   truncate emptied; create table gone(i int); drop table gone""")
        query(c, "begin; truncate items; drop table items; rollback")
        before = snapshot(c)
        query(c, "begin; delete from items where id=1", "T")
        error(c, "insert into items(id,label) values(2,'z')", "23505", "E")
        error(c, "select 1", "25P02", "E")
        assert query(c, "commit").tag == "ROLLBACK"
        with connect() as abandoned:
            query(abandoned, "begin; drop table items", "T")
        assert snapshot(c) == before

        # Even before expansion, 256 x 300 bytes takes more than two pages.
        values = ",".join(f"({i},repeat('a',300))" for i in range(256))
        query(c, "create table big(i int primary key,v text)")
        query(c, "insert into big values " + values)
        assert query(c, "update big set v=v || repeat('b',200)").tag == "UPDATE 256"
        query(c, "alter table big add n int not null default 17")
        assert query(c, "delete from big where i%2=0").tag == "DELETE 128"
        check_big(c)
    with server(root, signal.SIGINT), connect() as c:
        assert snapshot(c) == before
        error(c, "insert into items(id,label) values(1,'x')", "23505")
        error(c, "insert into items(id) values(3)", "23502")
        error(c, "insert into items(id,label) values(3,'abcd')", "22001")
        query(c, "insert into items(id,label) values(3,'abc')")
        assert query(c, "select * from items where id=3").rows == [["3", "abc", "X  ", "42"]]
        query(c, "insert into emptied values(1)")
        check_big(c)
    print("restart passed, SIGTERM and SIGINT, 256 rows updated, 128 retained, 2 frames")


def check_big(c):
    rows = query(c, "select * from big order by i").rows
    assert rows == [[str(i), "a" * 300 + "b" * 200, "17"] for i in range(1, 256, 2)]


def written(proc):
    return int(next(line.split()[1] for line in Path(f"/proc/{proc.pid}/io").read_text().splitlines()
                    if line.startswith("wchar:")))


def interrupt(proc, c, statement):
    # Wait until the writer has actually issued writes, then kill it at a
    # random point in the page work. Do not send COMMIT for these attempts.
    threshold = written(proc) + random.randint(1, 32000)
    c._send(b"Q", statement.encode() + b"\0")
    deadline = time.monotonic() + 30
    while written(proc) < threshold:
        assert time.monotonic() < deadline, statement
        if select.select([c.sock], [], [], 0)[0]:
            break
        time.sleep(random.uniform(.0001, .001))
    proc.kill()
    assert proc.wait(30) == -signal.SIGKILL
    return not received_tag(c)


def received_tag(c):
    # Drain even after SIGKILL. A CommandComplete already in the kernel
    # counts as acknowledged even when ReadyForQuery never arrived.
    try:
        kind, body = c._read_message()
    except pgclient.ProtocolError:
        return None
    assert kind == "C", kind
    return body.cstring()


def verify(c, committed, pending):
    actual = query(c, "select i from ledger order by i").rows
    expected = [[str(i)] for i in committed]
    if pending is not None and actual == expected + [[str(pending)]]:
        committed.append(pending)
    else:
        assert actual == expected, (actual, expected, pending)
    assert query(c, "select * from total").rows == [[str(sum(committed))]]
    assert query(c, "select * from payload order by i").rows == [
        [str(i), "x" * 800] for i in range(96)]
    error(c, "select * from transient", "42P01")


def crash(root, n):
    committed = []
    pending = None
    mid = [0, 0, 0]
    acks = 0
    with server(root), connect() as c:
        query(c, """create table ledger(i int primary key);
                    create table total(n int); insert into total values(0);
                    create table payload(i int primary key, v text)""")
        query(c, "insert into payload values " +
              ",".join(f"({i},repeat('x',800))" for i in range(96)))
    with (root / "acks").open("w") as log:
        for i in range(1, n + 1):
            with server(root) as proc, connect() as c:
                verify(c, committed, pending)
                pending = None
                # Both the ledger and its independent checksum must survive.
                query(c, f"begin; insert into ledger values({2*i}); update total set n=n+{2*i}", "T")
                assert query(c, "commit").tag == "COMMIT"
                print(2*i, file=log, flush=True)
                committed.append(2*i)
                acks += 1
                query(c, f"begin; insert into ledger values(-{i}); delete from total; rollback")
                query(c, f"begin; insert into ledger values({2*i+1}); update total set n=n+{2*i+1}", "T")
                mode = i % 4
                if mode == 3:
                    # Only this one COMMIT may be durable without an ACK.
                    c._send(b"Q", b"COMMIT\0")
                    time.sleep(random.uniform(0, .002))
                    proc.kill()
                    assert proc.wait(30) == -signal.SIGKILL
                    tag = received_tag(c)
                    if tag is None:
                        pending = 2*i+1
                    else:
                        assert tag == "COMMIT"
                        print(2*i+1, file=log, flush=True)
                        committed.append(2*i+1)
                        acks += 1
                else:
                    query(c, "create table transient(i int); insert into transient values(1)", "T")
                    operations = ["alter table payload add extra int default 7",
                                  "update payload set v=repeat('z',800)", "truncate payload"]
                    mid[mode] += interrupt(proc, c, operations[mode])
            if i % 10 == 0:
                print(i, "kills,", acks, "ACKs, interrupted ALTER/UPDATE/TRUNCATE", mid, flush=True)
        with server(root), connect() as c:
            verify(c, committed, pending)
            error(c, "insert into ledger values(2)", "23505")
    if n >= 100:
        assert all(mid), mid
    print(n, "kills passed,", acks, "ACKs,", len(committed) - acks, "unacknowledged commits")


if __name__ == "__main__":
    mode = sys.argv[1] if len(sys.argv) > 1 else "crash"
    with tempfile.TemporaryDirectory(dir=os.environ["TEST_TMPDIR"], prefix="krait-port-") as tmp:
        root = Path(tmp)
        if mode == "restart":
            restart(root)
        elif mode == "crash":
            crash(root, int(sys.argv[2]) if len(sys.argv) > 2 else 100)
        elif mode == "e2e":
            with server(root):
                subprocess.run([sys.executable, "-B", E2E / "run.py", "--check",
                                "--server", f"127.0.0.1:{PORT}"], check=True)
        else:
            raise SystemExit("use restart, crash or e2e")
