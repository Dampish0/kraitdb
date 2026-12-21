"""Run in the build tree with TEST_TMPDIR and RATTLEDB_PORT set.

On Docker Desktop run 'python -B tests/ops/run.py clients' from Windows
and 'python3 -B tests/ops/run.py local' in WSL. The clients mode relays
the Docker archive over stdin to the Linux test process. No shared mounts.
"""
import base64
import datetime
import hashlib
import io
import os
from pathlib import Path
import random
import shutil
import struct
import subprocess
import sys
import tarfile
import threading
import time

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tests/replication"))
from run import BIN, PORT, cluster, connect, query, scalar, wait, error, caught_up, position, pgclient

# Format, WAL method, persistent slot, source node.
FORMATS = [("p", "stream", False, 0), ("t", "fetch", False, 0),
           ("p", "stream", True, 0), ("p", "fetch", False, 2), ("t", "stream", False, 2)]


def client(fmt, mode, slot, source):
    docker = ["docker", "run", "--rm", "--pull=never",
              "--add-host=host.docker.internal:host-gateway", "-e", "PGUSER=rattledb",
              "-e", "PGHOST=host.docker.internal", "-e", f"PGPORT={PORT + source}", "postgres:17-alpine"]
    script = """set -eu
d=$(mktemp -d)
pg_basebackup -D "$d/data" -F "$1" -X "$2" -c fast -P -v """
    if slot:
        script += "-C -S ops_slot "
    script += """
cd "$d/data"
if [ "$1" = t ]; then
    tar xf base.tar
    rm base.tar
    if [ -f pg_wal.tar ]; then tar xf pg_wal.tar -C pg_wal; rm pg_wal.tar; fi
fi
pg_verifybackup --no-parse-wal . >&2
tar cf - .
"""
    return subprocess.run(docker + ["sh", "-c", script, "ops", fmt, mode],
                          stdout=subprocess.PIPE, timeout=120, check=True).stdout


def remote():
    # Keep the WSL side responsible for all process cleanup, even if a
    # Docker command fails while the primary is waiting for its archive.
    cmd = ["wsl", "-d", "Ubuntu-24.04", "--", "bash", "-c",
           f"cd {os.environ.get('RATTLEDB_BUILD_DIR', '~/src/rattledb-ops')} && TEST_TMPDIR=$(mktemp -d) RATTLEDB_PORT={PORT} python3 -Bu tests/ops/run.py relay"]
    with subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE) as proc:
        try:
            for fmt, mode, slot, source in FORMATS:
                while True:
                    line = proc.stdout.readline()
                    assert line, proc.poll()
                    if line.strip() == b"ready":
                        break
                    print(line.decode().strip())
                # Wait for the Docker Desktop route to a new WSL listener.
                import time
                time.sleep(2)
                proc.stdin.write(base64.b64encode(client(fmt, mode, slot, source)) + b"\n")
                proc.stdin.flush()
        finally:
            proc.stdin.close()
            print(proc.stdout.read().decode())
            assert proc.wait(60) == 0


def checksum(c):
    return hashlib.sha256(repr(query(c, "select * from ops order by id").rows).encode()).hexdigest()


def clients(relay):
    with cluster() as (a, b, standby):
        a.start()
        with connect(0) as c:
            query(c, "create table ops(id int primary key, v text); insert into ops select i,md5(i::text) from generate_series(1,500) i")
            query(c, "create database ops2")
            with connect(0, database="ops2") as o:
                query(o, "create table ops(id int primary key, v text); insert into ops select i,'ops2' from generate_series(1,50) i")
            standby.backup()
            standby.start(0)
            standby.logged("streaming from")
            for i, (fmt, mode, slot, source) in enumerate(FORMATS):
                query(c, f"insert into ops values ({501+i},'next')")
                with connect(2) as replica:
                    caught_up(c, replica)
                    assert scalar(replica, "status from pg_stat_wal_receiver") == "streaming"
                    assert scalar(c, "count(*) from pg_stat_replication") == "1"
                expected = checksum(c)
                if relay:
                    print("ready", flush=True)
                    line = sys.stdin.buffer.readline()
                    if not line:
                        return
                    data = base64.b64decode(line.strip(), validate=True)
                else:
                    data = client(fmt, mode, slot, source)
                b.db = a.db.parent / f"backup-{i}"
                with tarfile.open(fileobj=io.BytesIO(data)) as tar:
                    tar.extractall(b.db, filter="data")
                b.start()
                with connect(1) as r:
                    assert checksum(r) == expected
                    assert scalar(r, "pg_is_in_recovery()") == "f"
                with connect(1, database="ops2") as r:
                    assert scalar(r, "count(*) from ops where v='ops2'") == "50"
                b.stop()
                print(f"-F{fmt} -X {mode} slot={slot} source={source} pg_verifybackup -n and restart {expected}", flush=True)
        standby.stop()
        a.stop()


def activity():
    with cluster() as (a, _, _):
        a.start()
        with connect(0) as admin, connect(0) as victim:
            query(admin, "create user observer; create user worker; create table leases(i int)")
            pid = victim.backend_pid
            query(victim, "begin; insert into leases values (1)", "T")
            sql = f" from pg_stat_activity where pid={pid}"
            info = query(admin, "select state,query,backend_start is not null,xact_start is not null,"
                                "query_start is not null,state_change is not null,wait_event,backend_xid" + sql).rows[0]
            assert info[:7] == ["idle in transaction", "begin; insert into leases values (1)", "t", "t", "t", "t", "ClientRead"], info
            # A private write set gets its transaction ID at its first write,
            # as in PostgreSQL, long before it installs (docs/mvcc.md).
            assert info[7] is not None and int(info[7]) > 0, info
            with connect(0, "observer") as watcher:
                assert scalar(watcher, "query" + sql) == "<insufficient privilege>"
                error(watcher, f"select pg_terminate_backend({pid})", "42501")
            assert scalar(admin, f"pg_terminate_backend({pid},5000)") == "t"
            assert scalar(admin, "count(*) from leases") == "0"
            with connect(0) as serialized:
                # Upserts also run privately and get their ID at the first write.
                query(serialized, "begin; insert into leases values (2) on conflict do nothing", "T")
                assert scalar(admin, f"backend_xid from pg_stat_activity where pid={serialized.backend_pid}"), "serialized xid"
                query(serialized, "rollback")
            query(admin, "grant pg_signal_backend,pg_read_all_stats to observer")
            with connect(0, "observer") as watcher, connect(0) as running:
                error(watcher, f"select pg_cancel_backend({admin.backend_pid})", "42501")
                error(admin, "select pg_terminate_backend(0,-1)", "22003")
                with connect(0, "worker") as ordinary:
                    assert scalar(watcher, f"pg_terminate_backend({ordinary.backend_pid},5000)") == "t"
                running._send(b"Q", b"do $$ begin loop null; end loop; end $$\0")
                wait(lambda: scalar(watcher, f"query from pg_stat_activity where pid={running.backend_pid}").startswith("do "))
                assert scalar(admin, f"pg_cancel_backend({running.backend_pid})") == "t"
                tag, body = running._read_message()
                assert tag == "E" and b"57014" in body.body
                assert running._read_message()[0] == "Z"
                assert scalar(running, "42") == "42"
        a.stop()
        print("activity, redaction, grants, superuser protection, cancellation and rollback passed")


def recovery():
    with cluster() as (a, b, r):
        root = a.db.parent
        dest = root / "archive"
        args = ("--wal-archive", dest)
        a.start(None, *args)
        with connect(0) as c:
            query(c, "create table ops(id int primary key); insert into ops values(0)")
            b.backup()
            query(c, "insert into ops values(1)")
            # Force an archive failure and a checkpoint with the source
            # unavailable for pruning until the copier actually succeeds.
            offline = root / "offline"
            dest.rename(offline)
            scalar(c, "pg_switch_wal()")
            wait(lambda: int(scalar(c, "failed_count from pg_stat_archiver")) > 0)
            query(c, "update ops set id=id where id=0")
            assert (a.db / "wal" / "0000000000000000").is_file()
            offline.rename(dest)
            wait(lambda: any(dest.glob("*.tmp")))
            a.stop(True)
        a.start(None, *args)
        with connect(0) as c:
            wait(lambda: int(scalar(c, "archived_count from pg_stat_archiver")) >= 1)
            query(c, "insert into ops values(2)")
            scalar(c, "pg_switch_wal()")
            # backend_xid is known from the first write on.
            query(c, "begin; insert into ops values(3),(4) on conflict do nothing", "T")
            with connect(0) as monitor:
                xid = scalar(monitor, f"backend_xid from pg_stat_activity where pid={c.backend_pid}")
            query(c, "commit")
            lsn = scalar(c, "pg_current_wal_lsn()")
            stamp = scalar(c, "now()")
            scalar(c, "pg_create_restore_point('keep')")
            query(c, "drop table ops; create table later(i int); insert into later values(8)")
            scalar(c, "pg_switch_wal()")
            wait(lambda: int(scalar(c, "archived_count from pg_stat_archiver")) >= 3)
        a.stop()
        for i, (target, inclusive) in enumerate([("name=keep", True), ("lsn="+lsn, True),
                ("time="+stamp, True), ("xid="+xid, False), ("lsn="+lsn, False), ("latest", True)]):
            r.db = root / f"restore-{i}"
            shutil.copytree(b.db, r.db)
            options = ["--restore-from", dest, "--recovery-target", target, "--recovery-inclusive",
                       "on" if inclusive else "off", "--recovery-action", "promote"]
            if i == 0:
                with r.log.open("wb") as out:
                    r.proc = subprocess.Popen([BIN, "--data", r.db, "--listen", f"127.0.0.1:{PORT+2}", *options],
                                              stdout=out, stderr=out)
                    r.logged("archive recovery installing")
                    r.stop(True)
            if i == 1:
                result = subprocess.run([BIN, "--data", r.db, "--listen", f"127.0.0.1:{PORT+2}",
                                         *options[:-1], "shutdown"], timeout=60, capture_output=True)
                assert result.returncode == 0, result.stderr
            if i == 2:
                options[-1] = "pause"
            r.start(None, *options)
            with connect(2) as restored:
                if target == "latest":
                    assert scalar(restored, "i from later") == "8"
                    error(restored, "select * from ops", "42P01")
                else:
                    rows = query(restored, "select * from ops order by id").rows
                    assert rows == [[str(j)] for j in range(5 if inclusive else 3)], (target, rows)
                    error(restored, "select * from later", "42P01")
                if i == 2:
                    assert scalar(restored, "pg_is_in_recovery()") == "t"
                    error(restored, "drop table ops", "25006")
                    assert scalar(restored, "pg_promote()") == "t"
                assert scalar(restored, "pg_is_in_recovery()") == "f"
                assert (r.db / "00000002.history").is_file()
            r.stop()
            print("restored", target, inclusive)
        # No promotion if the segment spanning the backup end is corrupt.
        first = sorted(dest.glob("KA1-*"))[0]
        with first.open("r+b") as f:
            f.seek(-1, 2)
            v = f.read(1)[0]
            f.seek(-1, 2)
            f.write(bytes([v ^ 1]))
        attempt = subprocess.run([BIN, "--data", b.db, "--listen", f"127.0.0.1:{PORT+2}",
                                  "--restore-from", dest, "--recovery-action", "shutdown"],
                                 capture_output=True, timeout=30)
        assert attempt.returncode and b"archive checksum mismatch" in attempt.stderr, attempt
        print("archive failure, retention, checksum and PITR passed: 1 archive kill, 1 recovery kill")


def lsn_text(n):
    return f"{n >> 32:X}/{n & 0xFFFFFFFF:X}"


def result_rows(c):
    """Read one result set of a replication command up to CommandComplete."""
    rows = []
    while True:
        kind, msg = c._read_message()
        if kind == "D":
            row = []
            for _ in range(msg.int16()):
                size = msg.int32()
                row.append(None if size < 0 else msg.bytes(size).decode())
            rows.append(row)
        elif kind == "C":
            return rows
        elif kind == "E":
            raise AssertionError(pgclient._fields(msg))
        else:
            assert kind == "T", kind


def stream_backup(i, label, dest=None):
    """What PostgreSQL 17 pg_basebackup -Fp -X stream sends, with its
    temporary slot on a second connection. Optionally writes the copy."""
    with connect(i, replication="true") as main, connect(i, replication="true") as wal:
        quoted = label.replace("'", "''")
        main._send(b"Q", f"BASE_BACKUP ( LABEL '{quoted}',  PROGRESS,  CHECKPOINT 'fast',  "
                         f"WAIT 0,  MANIFEST 'yes',  TARGET 'client')\0".encode())
        start, tli = result_rows(main)[0]
        result_rows(main)
        out = {}

        def receive():
            assert main._read_message()[0] == "H"
            data = bytearray()
            while True:
                kind, msg = main._read_message()
                if kind == "c":
                    break
                assert kind == "d", kind
                if msg.body[:1] == b"d":
                    data += msg.body[1:]
                elif msg.body[:1] == b"m":
                    out["manifest"] = True
            out["stop"] = result_rows(main)[0][0]
            assert main._read_message()[0] == "C"
            assert main._read_message()[0] == "Z"
            out["tar"] = bytes(data)

        thread = threading.Thread(target=receive)
        thread.start()
        slot = f"pg_basebackup_{wal.backend_pid}"
        query(wal, "IDENTIFY_SYSTEM")
        query(wal, f'CREATE_REPLICATION_SLOT "{slot}" TEMPORARY PHYSICAL ( RESERVE_WAL )')
        begin = position(start) & ~0xFFFFF
        wal._send(b"Q", f'START_REPLICATION SLOT "{slot}" {lsn_text(begin)} TIMELINE {tli}\0'.encode())
        assert wal._read_message()[0] == "W"
        blocks = {}
        at, end = begin, None
        while end is None or at < end:
            kind, msg = wal._read_message()
            assert kind == "d" and msg.body[:1] == b"w", (kind, msg.body[:40])
            first, end, _ = struct.unpack("!QQQ", msg.body[1:25])
            assert first == at
            blocks.setdefault(at & ~0xFFFFF, bytearray()).extend(msg.body[25:])
            at += len(msg.body) - 25
        wal._send(b"c", b"")
        assert [wal._read_message()[0] for _ in range(3)] == ["c", "C", "Z"]
        thread.join(60)
        assert not thread.is_alive() and out.get("manifest"), out.keys()
        if dest is not None:
            with tarfile.open(fileobj=io.BytesIO(out["tar"])) as tar:
                tar.extractall(dest, filter="data")
            for at, data in blocks.items():
                name = f"{int(tli):08X}{at >> 32:08X}{(at & 0xFFFFFFFF) >> 20:08X}"
                (dest / "pg_wal" / name).write_bytes(data)
        return begin, position(out["stop"])


def plain_start(i, at, expect_end):
    """START_REPLICATION without PHYSICAL reaches the ordinary sender."""
    with connect(i, replication="true") as w:
        w._send(b"Q", f"START_REPLICATION {lsn_text(at)} TIMELINE 1\0".encode())
        kind, msg = w._read_message()
        assert kind == "W", (kind, msg.body)
        kind, msg = w._read_message()
        assert kind == "d" and msg.body[:1] in (b"w", b"k"), (kind, msg.body[:40])
        end = struct.unpack("!Q", msg.body[1:9] if msg.body[:1] == b"k" else msg.body[9:17])[0]
        assert end >= expect_end, (lsn_text(end), lsn_text(expect_end))
        w._send(b"c", b"")
        assert [w._read_message()[0] for _ in range(3)] == ["c", "C", "Z"]


def streaming():
    with cluster() as (a, b, _):
        a.start()
        with connect(0) as c:
            query(c, "create table s(i int primary key, v text); insert into s select i, repeat('x', 4000) from generate_series(1,50) i")
            stream_backup(0, "one")
            begin, stop = stream_backup(0, "two")
            query(c, "insert into s select i, repeat('y', 4000) from generate_series(51,400) i")
            here = position(scalar(c, "pg_current_wal_lsn()"))
            assert here > (stop | 0xFFFFF)
            plain_start(0, here, here)
            plain_start(0, begin, here)
            # Option values are data, never keywords.
            dest = a.db.parent / "copy"
            stream_backup(0, "x, WAL, MANIFEST 'NO', INCREMENTAL, COMPRESSION 'gzip'", dest)
            expected = query(c, "select count(*), sum(length(v)) from s").rows
            for options, code in [("LABEL 'a', LABEL 'b'", "42601"), ("LABEL 'a', BOGUS", "42601"),
                                  ("LABEL 'it''s', COMPRESSION 'gzip'", "0A000"), ("INCREMENTAL", "0A000"),
                                  ("TARGET 'server'", "0A000"), ("MANIFEST_CHECKSUMS 'SHA256'", "0A000"),
                                  ("LABEL 'unterminated", "42601")]:
                with connect(0, replication="true") as w:
                    w._send(b"Q", f"BASE_BACKUP ({options})\0".encode())
                    kind, msg = w._read_message()
                    assert kind == "E" and b"C" + code.encode() + b"\0" in msg.body, (options, kind, msg.body)
            plain_start(0, here, here)
        # Kill the first start of a converted copy at random points.
        rng = random.Random(int(os.environ.get("RATTLEDB_SEED", "7")))
        b.db = dest
        kills = 0
        while True:
            with b.log.open("wb") as out:
                b.proc = subprocess.Popen([BIN, "--data", b.db, "--listen", f"127.0.0.1:{PORT+1}"],
                                          stdout=out, stderr=out)
            time.sleep(rng.uniform(0, 0.04))
            if b"listening on" in b.log.read_bytes() or kills >= 40:
                break
            b.stop(True)
            kills += 1
        wait(lambda: b"listening on" in b.log.read_bytes() or b.proc.poll() is not None)
        assert b.proc.poll() is None, b.log.read_text()
        with connect(1) as r:
            assert query(r, "select count(*), sum(length(v)) from s").rows == expected
            assert scalar(r, "pg_is_in_recovery()") == "f"
            query(r, "insert into s values (0, 'writable')")
        b.stop()
        assert not (dest / "krait.pgbackup").exists()
        # A crash after durable promotion but before marker removal.
        (dest / "krait.pgbackup").write_bytes(b"KB1\n")
        b.start()
        with connect(1) as r:
            assert scalar(r, "count(*) from s") == str(int(expected[0][0]) + 1)
        b.stop()
        assert not (dest / "krait.pgbackup").exists()
        a.stop()
        print(f"streamed backups, transfer scoping, option parsing, {kills} conversion kills passed")


def restore(source, root, dest, target, n, inclusive=True):
    copy = root / f"attempt-{n}"
    shutil.copytree(source, copy)
    return subprocess.run([BIN, "--data", copy, "--listen", f"127.0.0.1:{PORT+2}", "--restore-from", dest,
                           "--recovery-target", target, "--recovery-inclusive", "on" if inclusive else "off",
                           "--recovery-action", "shutdown"], capture_output=True, timeout=60), copy


def crc32c(data):
    crc = 0xFFFFFFFF
    for byte in data:
        crc ^= byte
        for _ in range(8):
            crc = (crc >> 1) ^ (0x82F63B78 if crc & 1 else 0)
    return crc ^ 0xFFFFFFFF


def control_time(db):
    """The version 2 control file's last commit time as a UTC timestamp."""
    data = (db / "krait.control").read_bytes()
    assert len(data) == 37, data
    micros = struct.unpack("<Q", data[25:33])[0]
    assert micros != 2**64 - 1
    stamp = datetime.datetime(2000, 1, 1) + datetime.timedelta(microseconds=micros)
    return stamp.strftime("%Y-%m-%d %H:%M:%S.%f+00")


def before_end():
    with cluster() as (a, b, r):
        root = a.db.parent
        dest = root / "archive"
        a.start(None, "--wal-archive", dest)
        with connect(0) as c:
            query(c, "create table gone(i int); insert into gone values(1),(2)")
            early = scalar(c, "pg_current_wal_lsn()")
            scalar(c, "pg_create_restore_point('early')")
            # backend_xid is known from the first write on.
            query(c, "begin; insert into gone values(3) on conflict do nothing", "T")
            with connect(0) as monitor:
                xid = scalar(monitor, f"backend_xid from pg_stat_activity where pid={c.backend_pid}")
            query(c, "commit")
            time.sleep(0.05)
            stamp = scalar(c, "now()")
            time.sleep(0.05)
            query(c, "delete from gone")
            r.backup()
            r.start(0)
            r.logged("streaming from")
            with connect(2) as replica:
                caught_up(c, replica)
            r.stop()
            time.sleep(0.05)
            after = scalar(c, "now()")
            b.backup()
            query(c, "insert into gone values(9)")
            scalar(c, "pg_switch_wal()")
            wait(lambda: int(scalar(c, "archived_count from pg_stat_archiver")) >= 1)
        a.stop()
        n = 0
        sources = [("seed", b.db), ("standby", r.db)]
        for kind, source in sources:
            # The last commit through the copy's end; inclusive off excludes it.
            last = control_time(source)
            cases = [("time=" + stamp, True), ("time=" + last, False), ("xid=" + xid, True),
                     ("name=early", True), ("lsn=" + early, True)]
            for target, inclusive in cases:
                n += 1
                result, _ = restore(source, root, dest, target, n, inclusive)
                assert result.returncode != 0, (kind, target, result.stderr[-600:])
                text = result.stderr.decode()
                if target.startswith("name="):
                    assert "recovery ended before configured recovery target was reached" in text, text
                else:
                    assert "requested recovery stop point is before consistent recovery point" in text, text
        # A target at or after the last commit through the end (and before
        # the next commit) stops at the end, which PostgreSQL also accepts.
        for kind, source in sources:
            for target, inclusive in (("time=" + control_time(source), True), ("time=" + after, False)):
                n += 1
                result, copy = restore(source, root, dest, target, n, inclusive)
                assert result.returncode == 0, (kind, target, result.stderr[-600:])
                # The receipt matches, so this only reopens the paused copy.
                r.db = copy
                r.start(None, "--restore-from", dest, "--recovery-target", target, "--recovery-inclusive",
                        "on" if inclusive else "off", "--recovery-action", "pause")
                with connect(2) as restored:
                    assert scalar(restored, "count(*) from gone") == "0"
                r.stop()
        # Version 1 control has no commit time. Refuse rather than guess.
        legacy = root / "legacy"
        shutil.copytree(b.db, legacy)
        control = (legacy / "krait.control").read_bytes()
        # Version 3 (databases) keeps the version 2 layout.
        assert len(control) == 37 and control[4:8] == struct.pack("<I", 3), control
        body = control[:4] + struct.pack("<I", 1) + control[8:25]
        (legacy / "krait.control").write_bytes(body + struct.pack("<I", crc32c(body)))
        result, _ = restore(legacy, root, dest, "time=" + after, n + 1)
        assert result.returncode != 0 and b"commit time at the backup end is unknown" in result.stderr, result.stderr
        result, _ = restore(legacy, root, dest, "latest", n + 2)
        assert result.returncode == 0, result.stderr[-600:]
        print("time, xid, name and LSN targets before the backup end refused for a seed and a stopped standby")


def out_of_order():
    """Private writers get their IDs at the first write, so decisions can
    come in the other order. PITR to such an ID stops exactly at its
    decision, also when the backup ended between assignment and decision,
    and when the two writers run in different databases."""
    with cluster() as (a, b, r):
        root = a.db.parent
        dest = root / "archive"
        a.start(None, "--wal-archive", dest)
        with connect(0) as c:
            query(c, "create table ids(who text)")
            query(c, "create database other")
        with connect(0, database="other") as o:
            query(o, "create table ids(who text)")
        with connect(0) as c, connect(0) as first, connect(0, database="other") as second:
            query(first, "begin; insert into ids values ('first')", "T")
            query(second, "begin; insert into ids values ('second')", "T")
            early = int(query(first, "select txid_current()", "T").rows[0][0])
            late = int(query(second, "select pg_current_xact_id()", "T").rows[0][0])
            assert early < late, (early, late)
            assert scalar(c, f"backend_xid from pg_stat_activity where pid={first.backend_pid}") == str(early)
            b.backup()
            query(second, "commit")
            query(first, "commit")
            query(c, "insert into ids values ('after')")
            scalar(c, "pg_switch_wal()")
            wait(lambda: int(scalar(c, "archived_count from pg_stat_archiver")) >= 1)
        a.stop()
        cases = [(early, True, ["first", "second"]), (early, False, ["second"]),
                 (late, True, ["second"]), (late, False, [])]
        for n, (xid, inclusive, rows) in enumerate(cases):
            target = f"xid={xid}"
            result, copy = restore(b.db, root, dest, target, 100 + n, inclusive)
            assert result.returncode == 0, (target, inclusive, result.stderr[-600:])
            r.db = copy
            r.start(None, "--restore-from", dest, "--recovery-target", target, "--recovery-inclusive",
                    "on" if inclusive else "off", "--recovery-action", "pause")
            got = []
            for where in ({}, {"database": "other"}):
                with connect(2, **where) as restored:
                    got += [row[0] for row in query(restored, "select who from ids").rows]
            assert sorted(got) == rows, (target, inclusive, got)
            r.stop()
    print("xid targets decided out of ID order, across the backup end and two databases, recover exactly")


def databases():
    """PITR to a restore point between two CREATE DATABASE commands
    recovers exactly the first; replay before the point also undoes a
    DROP DATABASE that came after it."""
    with cluster() as (a, b, r):
        root = a.db.parent
        dest = root / "archive"
        a.start(None, "--wal-archive", dest)
        with connect(0) as c:
            query(c, "create database gone")
            b.backup()
            query(c, "create database first")
            with connect(0, database="first") as f:
                query(f, "create table t(i int); insert into t values(1)")
            scalar(c, "pg_create_restore_point('between')")
            query(c, "create database second")
            query(c, "drop database gone")
            scalar(c, "pg_switch_wal()")
            wait(lambda: int(scalar(c, "archived_count from pg_stat_archiver")) >= 1)
        a.stop()
        for target, expected in (("name=between", ["first", "gone"]), ("latest", ["first", "second"])):
            r.db = root / f"restore-{target.split('=')[0]}"
            shutil.copytree(b.db, r.db)
            r.start(None, "--restore-from", dest, "--recovery-target", target, "--recovery-action", "promote")
            with connect(2) as restored:
                names = [x[0] for x in query(restored, "select datname from pg_database where datname in "
                                             "('first','second','gone') order by 1").rows]
                assert names == expected, (target, names)
            with connect(2, database="first") as f:
                assert scalar(f, "count(*) from t") == "1"
            r.stop()
            print("restored", target, names)
        print("PITR between two CREATE DATABASE commands recovered exactly the first")


if __name__ == "__main__":
    mode = sys.argv[1] if len(sys.argv) > 1 else "all"
    if mode in ("local", "activity", "all"):
        activity()
    if mode in ("local", "streaming", "all"):
        streaming()
    if mode in ("local", "before", "all"):
        before_end()
    if mode in ("local", "recovery", "all"):
        recovery()
    if mode in ("local", "order", "all"):
        out_of_order()
    if mode in ("local", "databases", "all"):
        databases()
    if mode in ("clients", "relay", "all"):
        if os.name == "nt":
            remote()
        else:
            clients(mode == "relay")
