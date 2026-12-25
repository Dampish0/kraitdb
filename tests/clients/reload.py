"""Access rules and users loaded again by SIGHUP and pg_reload_conf(), and
what stays in force when a file is broken. It starts its own server, so it
runs where rattled was built:

    python3 -B tests/clients/reload.py [port]"""
import os
from pathlib import Path
import signal
import socket
import struct
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tests/e2e"))
import pgclient

BIN = os.environ.get("RATTLEDB_BIN", str(ROOT / "bazel-bin/crates/rattled/rattled"))
PORT = int(sys.argv[1] if len(sys.argv) > 1 else os.environ.get("RATTLEDB_PORT", "26793"))
RULES = "host all alice all password\nhost all all all trust\n"


def verifier(user, password):
    return subprocess.check_output([BIN, "--make-verifier", user], input=password.encode() + b"\n").decode()


def login(password):
    """The SQLSTATE of alice's login with a cleartext password, or None."""
    with socket.create_connection(("127.0.0.1", PORT), 10) as sock:
        reader = sock.makefile("rb")

        def message():
            kind = reader.read(1)
            return kind, reader.read(struct.unpack("!i", reader.read(4))[0] - 4)

        body = struct.pack("!i", 196608) + b"user\0alice\0database\0rattledb\0\0"
        sock.sendall(struct.pack("!i", len(body) + 4) + body)
        assert message() == (b"R", struct.pack("!i", 3)), "no password was asked for"
        body = password.encode() + b"\0"
        sock.sendall(b"p" + struct.pack("!i", len(body) + 4) + body)
        kind, body = message()
        if kind == b"R":
            assert body == struct.pack("!i", 0)
            return None
        return pgclient._fields(pgclient._Reader(kind, body))["C"]


def connect(user="rattledb"):
    return pgclient.connect("127.0.0.1", PORT, user=user, timeout=20)


def refused(user):
    try:
        connect(user).close()
    except pgclient.ServerError as e:
        return "28000" in str(e)
    return False


def one(c, sql):
    r = c.query(sql).results[0]
    assert r.error is None, r.error
    return r.rows[0][0]


with tempfile.TemporaryDirectory(dir=os.environ.get("TEST_TMPDIR")) as name:
    work = Path(name)
    hba, users, log = work / "hba", work / "users", work / "log"
    hba.write_text(RULES)
    users.write_text(verifier("alice", "first"))
    with log.open("wb") as out:
        server = subprocess.Popen([BIN, "--listen", f"127.0.0.1:{PORT}", "--data", work / "data",
                                   "--hba", hba, "--users", users], stdout=out, stderr=out)

    def wait(text, times=1):
        deadline = time.monotonic() + 60
        while log.read_text().count(text) < times:
            assert server.poll() is None and time.monotonic() < deadline, log.read_text()
            time.sleep(.01)

    try:
        wait("listening on")
        admin = connect()
        admin.query("create role plain login")
        assert login("first") is None and login("second") == "28P01"

        users.write_text(verifier("alice", "second"))
        assert login("first") is None, "nothing was loaded yet"
        server.send_signal(signal.SIGHUP)
        wait("configuration files loaded again")
        assert login("second") is None and login("first") == "28P01"

        # A session outlives the rule that let it in.
        plain = connect("plain")
        r = plain.query("select pg_reload_conf()").results[0]
        assert "permission denied for function pg_reload_conf" in str(r.error), r.error
        before = one(admin, "select pg_conf_load_time()")
        hba.write_text("host all plain all reject\n" + RULES)
        assert one(admin, "select pg_reload_conf()") == "t"
        assert one(admin, f"select pg_conf_load_time() > '{before}'") == "t"
        assert refused("plain") and one(plain, "select 1") == "1"

        # What can't be loaded changes nothing, and never opens the server.
        for broken in ["host all all all nonsense\n", None]:
            hba.unlink() if broken is None else hba.write_text(broken)
            assert one(admin, "select pg_reload_conf()") == "f"
            assert refused("plain") and login("wrong") == "28P01" and login("second") is None
        hba.write_text(RULES)
        users.write_text(verifier("alice", "third") + verifier("bob", "third"))
        assert one(admin, "select pg_reload_conf()") == "f"
        assert 'user "bob" is new in the users file' in log.read_text()
        assert login("second") is None and login("third") == "28P01"
        assert log.read_text().count("retaining previous access rules and users") == 3

        # Not even a schema change of another session holds it up.
        users.write_text(verifier("alice", "third"))
        with connect() as other:
            other.query("begin; create table held (i int); lock table held")
            assert one(admin, "select pg_reload_conf()") == "t"
        assert login("third") is None and not refused("plain")
        print("access rules and users reloaded by signal and by SQL; broken files change nothing")
    finally:
        server.terminate()
        server.wait(60)
