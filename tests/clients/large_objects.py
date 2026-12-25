"""Large objects as a client sees them: the FunctionCall message that libpq's
lo_* functions send, descriptors beside other sessions, database copies,
restarts, SIGKILL during writes and a standby. It starts its own servers, so
it runs where rattled was built:

    python3 -B tests/clients/large_objects.py [kills]

RATTLEDB_BIN and RATTLEDB_PORT (two ports from there) override the defaults.
`--server HOST:PORT` instead runs the message checks on a running server,
which may be PostgreSQL, the oracle for them."""
import os
from pathlib import Path
import signal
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
PORT = int(os.environ.get("RATTLEDB_PORT", "27900"))

LO_CREATE, LO_OPEN, LO_CLOSE, LOREAD, LOWRITE, LO_LSEEK, LO_TELL64 = 715, 952, 953, 954, 955, 956, 3171
LO_UNLINK, LO_LSEEK64, LO_GET, LO_PUT, COUNT, SERIES, LO_IMPORT = 964, 3170, 3458, 3460, 2147, 1066, 764
READ, WRITE = 0x40000, 0x20000
OID = 900100


class Server:
    def __init__(self, root, name, port):
        self.db, self.log, self.port, self.proc = root / name, root / (name + ".log"), port, None

    def start(self, *options):
        with self.log.open("wb") as out:
            self.proc = subprocess.Popen([BIN, "--listen", f"127.0.0.1:{self.port}", "--data", self.db, *options],
                                         stdout=out, stderr=out)
        deadline = time.monotonic() + 60
        while b"listening on" not in self.log.read_bytes():
            assert self.proc.poll() is None and time.monotonic() < deadline, self.log.read_text()
            time.sleep(.005)

    def stop(self, how=signal.SIGTERM):
        if self.proc is not None:
            self.proc.send_signal(how)
            self.proc.wait(30)
            self.proc = None

    def connect(self, database="rattledb"):
        return pgclient.connect("127.0.0.1", self.port, database=database, timeout=60)


def run(c, sql, status=None):
    response = c.query(sql)
    for r in response:
        assert not r.error, (sql[:200], r.error)
    assert status is None or response.status == status, (sql, response.status)
    return response[-1] if response else None


def rows(c, sql):
    return run(c, sql).rows


def fails(c, sql, code):
    errors = [r.error for r in c.query(sql) if r.error]
    assert errors and errors[0]["C"] == code, (sql[:200], code, errors)


def i4(n):
    return struct.pack("!i", n)


def i8(n):
    return struct.pack("!q", n)


def oid(n):
    return struct.pack("!I", n)


def message(function, args=(), formats=(1,), result=1):
    body = struct.pack("!IH", function, len(formats)) + b"".join(struct.pack("!h", f) for f in formats)
    body += struct.pack("!H", len(args))
    for a in args:
        body += i4(-1) if a is None else i4(len(a)) + a
    return body + struct.pack("!h", result)


def exchange(c, body):
    """One FunctionCall: its value or error, and the transaction status."""
    c._send(b"F", body)
    value = error = None
    while True:
        kind, r = c._read_message()
        if kind == "V":
            n = r.int32()
            value = None if n < 0 else r.bytes(n)
            r.done()
        elif kind == "E":
            error = pgclient._fields(r)
        elif kind == "N":
            pgclient._fields(r)
        elif kind == "Z":
            return value, error, r.byte().decode()
        else:
            assert kind == "S", kind


def call(c, function, *args, status=None, **options):
    value, error, state = exchange(c, message(function, args, **options))
    assert error is None, (function, args, error)
    assert status is None or state == status, (function, state)
    return value


def refused(c, code, words, body, status=None):
    value, error, state = exchange(c, body)
    assert error and error["C"] == code and words in error["M"], (code, words, error)
    assert status is None or state == status, (code, state)


def clean(c):
    run(c, f"select lo_unlink(oid) from pg_largeobject_metadata where oid between {OID} and {OID + 99}")


def messages(connect):
    with connect() as c:
        clean(c)
        assert call(c, LO_CREATE, oid(OID), status="I") == oid(OID)
        refused(c, "23505", "duplicate key", message(LO_CREATE, [oid(OID)]), "I")
        # A descriptor opened outside a block ends with its call.
        assert call(c, LO_OPEN, oid(OID), i4(READ | WRITE)) == i4(0)
        refused(c, "42704", "invalid large-object descriptor: 0", message(LOWRITE, [i4(0), b"abc"]), "I")
        run(c, "begin")
        assert call(c, LO_OPEN, oid(OID), i4(READ | WRITE), status="T") == i4(0)
        assert call(c, LOWRITE, i4(0), b"abcdef") == i4(6)
        assert call(c, LO_LSEEK, i4(0), i4(0), i4(0)) == i4(0)
        assert call(c, LOREAD, i4(0), i4(100)) == b"abcdef"
        assert call(c, LO_TELL64, b"0", formats=(0,), result=0) == b"6"
        assert call(c, LO_LSEEK64, i4(0), i8(2), i4(0)) == i8(2)
        assert call(c, LO_PUT, oid(OID), i8(1), b"ZZ") == b""
        assert call(c, LO_PUT, str(OID).encode(), b"1", b"\\x5a5a", formats=(0,), result=0) == b""
        assert call(c, LO_GET, str(OID).encode(), formats=(0,), result=0) == b"\\x615a5a646566"
        assert call(c, LO_GET, oid(OID)) == b"aZZdef"
        assert call(c, LO_GET, None) is None
        assert call(c, LO_OPEN, None, i4(READ)) is None
        refused(c, "42883", "function with OID 999999 does not exist", message(999999), "E")
        refused(c, "25P02", "current transaction is aborted", message(LO_CLOSE, [i4(0)]), "E")
        refused(c, "25P02", "current transaction is aborted", message(999999), "E")
        run(c, "rollback")
        # Malformed calls leave the session usable.
        wrong = [
            ("08P01", "contains 2 arguments but function requires 1", message(LO_CREATE, [oid(1), oid(2)])),
            ("08P01", "contains 0 arguments but function requires 1", message(LO_CREATE)),
            ("22P03", "incorrect binary data format", message(LO_CREATE, [i8(OID)])),
            ("08P01", "insufficient data left", message(LO_CLOSE, [b"ab"])),
            ("22P02", "invalid input syntax", message(LO_CLOSE, [b"xx"], formats=(0,), result=0)),
            ("08P01", "3 argument formats but 2 arguments", message(LOREAD, [i4(0), i4(1)], formats=(1, 1, 1))),
            ("22023", "unsupported format code: 2", message(LO_CLOSE, [i4(0)], formats=(2,))),
            ("08P01", "invalid argument size -2", struct.pack("!IHHih", LO_CLOSE, 0, 1, -2, 1)),
            ("08P01", "insufficient data left", struct.pack("!IHHih", LO_CLOSE, 0, 1, 100, 1)),
            ("08P01", "insufficient data left", struct.pack("!HB", 0, 3)),
            ("08P01", "invalid message format", message(LO_CLOSE, [i4(0)]) + b"x"),
            ("22021", "invalid byte sequence", message(LO_IMPORT, [b"\xff\xfe"], formats=(0,), result=0)),
            ("0A000", 'cannot call function "count" via fastpath', message(COUNT, [i4(1)])),
            ("0A000", 'cannot call function "generate_series" via fastpath', message(SERIES, [i4(1), i4(2)])),
            ("22003", "out of range for type oid", message(LO_UNLINK, [b"4294967296"], formats=(0,), result=0)),
            ("42704", "large object 4294967295 does not exist", message(LO_UNLINK, [b"-1"], formats=(0,), result=0)),
        ]
        for code, words, body in wrong:
            refused(c, code, words, body, "I")
        assert call(c, LO_GET, oid(OID)) == b""
        run(c, "begin read only")
        assert call(c, LO_GET, oid(OID), status="T") == b""
        refused(c, "25006", "cannot execute lo_create() in a read-only", message(LO_CREATE, [oid(OID + 1)]), "E")
        run(c, "rollback")

        # Privileges of the function and of the object.
        run(c, "create schema if not exists w18_lobs")
        run(c, "create function w18_lobs.add_one(int) returns int language sql as 'select $1+1'")
        add = int(rows(c, "select oid from pg_proc where proname='add_one'")[0][0])
        assert call(c, add, i4(41)) == i4(42)
        run(c, "create role w18_fp")
        run(c, "grant usage on schema w18_lobs to w18_fp")
        run(c, "revoke execute on function w18_lobs.add_one(int) from public")
        run(c, "set role w18_fp")
        refused(c, "42501", "permission denied for function add_one", message(add, [i4(41)]), "I")
        refused(c, "42501", f"permission denied for large object {OID}", message(LO_GET, [oid(OID)]), "I")
        run(c, "reset role")
        run(c, "drop function w18_lobs.add_one(int); revoke usage on schema w18_lobs from w18_fp; drop role w18_fp")
        assert call(c, LO_UNLINK, oid(OID)) == i4(1)


def sessions(s):
    """A read-only descriptor keeps its snapshot, a writable one sees commits."""
    with s.connect() as a, s.connect() as b:
        run(a, f"select lo_from_bytea({OID}, 'first')")
        run(a, "begin")
        assert rows(a, f"select lo_open({OID}, {READ})") == [["0"]]
        run(b, f"select lo_put({OID}, 0, 'SECOND')")
        assert rows(a, "select loread(0, 100)") == [["\\x6669727374"]]
        assert rows(a, f"select lo_open({OID}, {READ | WRITE})") == [["1"]]
        assert rows(a, "select loread(1, 100)") == [["\\x5345434f4e44"]]
        run(a, "rollback")
        # An uncommitted writer is invisible to another reader.
        run(a, "begin")
        run(a, f"select lo_put({OID}, 0, 'open__')")
        assert rows(b, f"select lo_get({OID})") == [["\\x5345434f4e44"]]
        run(a, "commit")
        assert rows(b, f"select lo_get({OID})") == [["\\x6f70656e5f5f"]]
        clean(a)


def databases(s):
    with s.connect() as c:
        run(c, "create database lo_source")
    with s.connect("lo_source") as c:
        run(c, f"select lo_from_bytea({OID}, 'copied')")
        run(c, f"comment on large object {OID} is 'kept'")
    with s.connect() as c:
        run(c, "create database lo_copy template lo_source")
    with s.connect("lo_copy") as c:
        assert rows(c, f"select lo_get({OID}), obj_description({OID}, 'pg_largeobject')") == [["\\x636f70696564", "kept"]]
        run(c, f"select lo_put({OID}, 0, 'C'); select lo_create({OID + 1})")
    with s.connect("lo_source") as c:
        assert rows(c, f"select lo_get({OID})") == [["\\x636f70696564"]]
        assert rows(c, "select count(*) from pg_largeobject_metadata") == [["1"]]
    with s.connect() as c:
        assert rows(c, "select count(*) from pg_largeobject_metadata") == [["0"]]
        run(c, "drop database lo_copy")
        run(c, "drop database lo_source")


PAGES = 6


def uniform(c):
    """The generation that every byte of every page has."""
    data = rows(c, f"select lo_get({OID})")[0][0]
    body = bytes.fromhex(data[2:])
    assert len(body) == PAGES * 2048 and len(set(body)) == 1, (len(body), sorted(set(body)))
    return body[0]


def kills(s, count):
    """SIGKILL at any point leaves every write of a transaction or none."""
    with s.connect() as c:
        run(c, f"select lo_from_bytea({OID}, decode(repeat('00', {PAGES * 2048}), 'hex'))")
    acked = 0
    for round_ in range(count):
        sent = acked

        def work():
            nonlocal acked, sent
            try:
                with s.connect() as c:
                    while True:
                        sent += 1
                        run(c, "begin")
                        assert call(c, LO_OPEN, oid(OID), i4(WRITE)) == i4(0)
                        for page in range(PAGES):
                            call(c, LOWRITE, i4(0), bytes([sent % 251]) * 2048)
                        run(c, "commit")
                        acked = sent
            except (pgclient.ProtocolError, OSError):
                pass  # the server was killed
        worker = threading.Thread(target=work)
        worker.start()
        time.sleep(.02 + .017 * (round_ % 7))
        s.stop(signal.SIGKILL)
        worker.join(60)
        s.start()
        with s.connect() as c:
            found = uniform(c)
            assert found in (acked % 251, sent % 251), (found, acked, sent)
            if found == sent % 251:
                acked = sent
    with s.connect() as c:
        assert rows(c, "select count(*) from pg_largeobject") == [[str(PAGES)]]
        clean(c)
    print(f"{count} kills after {acked} committed generations")


def restart(s):
    with s.connect() as c:
        run(c, f"select lo_from_bytea({OID}, 'durable')")
        run(c, f"select lo_put({OID}, 10000, 'far')")
        run(c, "create role w18_keep")
        run(c, f"grant select on large object {OID} to w18_keep")
        before = rows(c, f"select lo_get({OID}), lomacl from pg_largeobject_metadata where oid = {OID}")
        run(c, "begin")
        run(c, f"select lo_create({OID + 1}); select lo_put({OID}, 0, 'lost')")
    s.stop()
    s.start()
    with s.connect() as c:
        assert rows(c, f"select lo_get({OID}), lomacl from pg_largeobject_metadata where oid = {OID}") == before
        assert rows(c, "select count(*) from pg_largeobject_metadata") == [["1"]]
        run(c, "set role w18_keep")
        assert rows(c, f"select length(lo_get({OID}))") == [["10003"]]
        fails(c, f"select lo_put({OID}, 0, 'x')", "42501")
        run(c, "reset role")
        clean(c)
        run(c, "drop role w18_keep")


def standby(s, t):
    with s.connect() as c:
        run(c, f"select lo_from_bytea({OID}, 'replicated')")
    result = subprocess.run([BIN, "basebackup", "--from", f"127.0.0.1:{s.port}", "--data", t.db],
                            capture_output=True, timeout=90)
    assert result.returncode == 0, result.stderr
    t.start("--standby-of", f"127.0.0.1:{s.port}")
    with s.connect() as c, t.connect() as r:
        run(c, f"select lo_put({OID}, 0, 'R')")
        deadline = time.monotonic() + 30
        while rows(r, f"select lo_get({OID}, 0, 2)") != [["\\x5265"]]:
            assert time.monotonic() < deadline, "standby did not follow"
            time.sleep(.02)
        run(r, "begin")
        assert call(r, LO_OPEN, oid(OID), i4(READ)) == i4(0)
        assert call(r, LOREAD, i4(0), i4(4)) == b"Repl"
        assert call(r, LO_LSEEK, i4(0), i4(0), i4(2)) == i4(10)
        assert call(r, LO_CLOSE, i4(0)) == i4(0)
        refused(r, "25006", "cannot execute lo_open(INV_WRITE)", message(LO_OPEN, [oid(OID), i4(WRITE)]), "E")
        run(r, "rollback")
        refused(r, "25006", "cannot execute lo_create()", message(LO_CREATE, [oid(OID + 1)]), "I")
        clean(c)
    t.stop()


def triggers(s):
    """Triggers that write one object from statements of several sessions:
    pages have no row locks, so no write may be lost."""
    with s.connect() as c:
        run(c, "create table fed (n int primary key)")
        run(c, "select lo_from_bytea(900300, decode(repeat('00', 200), 'hex'))")
        run(c, "create function feed() returns trigger language plpgsql as "
               "$$ begin perform lo_put(900300, new.n, '\\x01'); return new; end $$")
        run(c, "create trigger feed after insert on fed for each row execute function feed()")
    failures = []

    def work(first):
        try:
            with s.connect() as c:
                for n in range(first, 200, 4):
                    run(c, f"insert into fed values ({n})")
        except BaseException as e:
            failures.append(e)

    threads = [threading.Thread(target=work, args=(i,)) for i in range(4)]
    for t in threads: t.start()
    for t in threads: t.join()
    assert not failures, failures[0]
    with s.connect() as c:
        assert run(c, "select lo_get(900300) = decode(repeat('01', 200), 'hex')").rows == [["t"]]
        run(c, "drop table fed; drop function feed()")
        run(c, "select lo_unlink(900300)")


def main():
    if "--server" in sys.argv:
        host, port = sys.argv[sys.argv.index("--server") + 1].rsplit(":", 1)
        messages(lambda: pgclient.connect(host, int(port), timeout=30))
        print("ok large_objects messages")
        return
    count = int(sys.argv[1]) if len(sys.argv) > 1 else 15
    with tempfile.TemporaryDirectory(prefix="rattledb-lobs-") as tmp:
        s, t = Server(Path(tmp), "a", PORT), Server(Path(tmp), "b", PORT + 1)
        try:
            s.start()
            messages(s.connect)
            print("ok messages", flush=True)
            for test in (sessions, triggers, databases, restart):
                test(s)
                print("ok", test.__name__, flush=True)
            kills(s, count)
            standby(s, t)
            print("ok large_objects")
        except BaseException:
            for server in (s, t):
                if server.log.exists():
                    print(server.log.read_text()[-3000:], file=sys.stderr)
            raise
        finally:
            s.stop(signal.SIGKILL)
            t.stop(signal.SIGKILL)


if __name__ == "__main__":
    main()
