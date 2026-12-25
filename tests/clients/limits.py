"""The connection limit: max_connections, the slots reserved for superusers,
cancel and replication at the limit, slots that come back, and a flood of
sockets that never log in. It starts its own servers, so it runs where rattled
was built:

    python3 -B tests/clients/limits.py

RATTLEDB_BIN and RATTLEDB_PORT override the defaults. Each session reserves a
large stack, so give it room: ulimit -v 12000000 or more."""
import os
from pathlib import Path
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tests/e2e"))
import pgclient

BIN = os.environ.get("RATTLEDB_BIN", str(ROOT / "bazel-bin/crates/rattled/rattled"))
PORT = int(os.environ.get("RATTLEDB_PORT", "26790"))
TOO_MANY = ("53300", "sorry, too many clients already")
RESERVED = ("53300", "remaining connection slots are reserved for roles with the SUPERUSER attribute")


def start(root, *options):
    log = root / "log"
    with log.open("wb") as out:
        server = subprocess.Popen([BIN, "--listen", f"127.0.0.1:{PORT}", "--data", root / "data",
                                   "--autovacuum", "off", *options], stdout=out, stderr=out)
    deadline = time.monotonic() + 60
    while b"listening on" not in log.read_bytes():
        assert server.poll() is None and time.monotonic() < deadline, log.read_text()
        time.sleep(.01)
    return server


def stop(server):
    server.terminate()
    server.wait(30)


def connect(user="rattledb", **params):
    return pgclient.connect("127.0.0.1", PORT, user=user, database="rattledb", timeout=30, **params)


def refused(user="rattledb", **params):
    try:
        connect(user, **params).close()
    except pgclient.ServerError as e:
        return e.fields["C"], e.fields["M"]
    raise AssertionError("the login was not refused")


def admitted(user="rattledb"):
    """A slot is given back a moment after the client has gone."""
    deadline = time.monotonic() + 10
    while True:
        try:
            return connect(user)
        except pgclient.ServerError:
            assert time.monotonic() < deadline
            time.sleep(.01)


def rows(c, sql):
    response = c.query(sql)
    for r in response:
        assert not r.error, (sql, r.error)
    return response.results[-1].rows


def cancel(c):
    with socket.create_connection(("127.0.0.1", PORT), timeout=10) as s:
        s.sendall(struct.pack("!III", 16, 80877102, c.backend_pid) + struct.pack("!I", c.backend_key & 0xffffffff))
        assert s.recv(1) == b""


def limit(root):
    server = start(root)
    try:
        admin = connect()
        assert rows(admin, "show max_connections") == [["100"]]
        assert rows(admin, "show superuser_reserved_connections") == [["3"]]
        assert rows(admin, "select setting from pg_settings where name = 'max_connections'") == [["100"]]
        rows(admin, "create role bob login")
        admin.close()
        bobs = [admitted("bob")] + [connect("bob") for _ in range(96)]
        assert refused("bob") == RESERVED
        supers = [connect() for _ in range(3)]
        assert refused() == TOO_MANY
        assert refused("bob") == TOO_MANY

        # A cancel request needs no slot.
        answer = []
        worker = threading.Thread(target=lambda: answer.append(bobs[0].query("select pg_sleep(30)")))
        worker.start()
        time.sleep(.3)
        cancel(bobs[0])
        worker.join(10)
        assert answer and answer[0].results[0].error["C"] == "57014", answer
        # Nor does replication.
        walsender = connect(replication="true")
        assert walsender.query("IDENTIFY_SYSTEM").results[0].rows
        walsender.close()

        # Logins that fail after authentication give nothing away.
        for c in supers:
            c.close()
        bobs.pop().close()
        bobs.pop().close()
        time.sleep(.2)
        for _ in range(50):
            try:
                pgclient.connect("127.0.0.1", PORT, user="bob", database="missing", timeout=10)
                raise AssertionError("no error")
            except pgclient.ServerError as e:
                assert e.fields["C"] in ("3D000", "53300"), e.fields
        bobs += [admitted("bob"), admitted("bob")]
        assert refused("bob") == RESERVED
        # A terminated session's slot comes back, and a vanished client's.
        bobs.pop().close()
        bobs.pop().close()
        supers = [admitted()]
        assert rows(supers[0], f"select pg_terminate_backend({bobs[1].backend_pid}, 5000)") == [["t"]]
        bobs[1] = admitted("bob")
        bobs[2].sock.close()
        bobs[2] = admitted("bob")
        for c in bobs + supers:
            c.close()

        # Sockets that never log in, more than there is room for.
        admitted().close()
        silent = [socket.create_connection(("127.0.0.1", PORT), timeout=30) for _ in range(500)]
        time.sleep(.5)
        began = time.monotonic()
        sessions = [connect() for _ in range(20)]
        assert time.monotonic() - began < 20
        for c in sessions:
            assert rows(c, "select 1") == [["1"]]
            c.close()
        # The oldest were told why they had to go.
        assert b"sorry, too many clients already" in silent[0].recv(200)
        for s in silent:
            s.close()
    finally:
        stop(server)


def small(root):
    server = start(root, "--max-connections", "4")
    try:
        first = connect()
        rows(first, "create role bob login")
        first.close()
        bob = admitted("bob")
        assert refused("bob") == RESERVED
        others = [connect() for _ in range(3)]
        assert refused() == TOO_MANY
        for c in [bob, *others]:
            c.close()
    finally:
        stop(server)
    result = subprocess.run([BIN, "--listen", f"127.0.0.1:{PORT}", "--data", root / "data", "--max-connections", "3"],
                            capture_output=True, timeout=60)
    assert result.returncode == 1 and b"must be less than max_connections (3)" in result.stderr, result


if __name__ == "__main__":
    for test in (limit, small):
        with tempfile.TemporaryDirectory(prefix="limits.") as root:
            test(Path(root))
        print(f"{test.__name__}: ok")
