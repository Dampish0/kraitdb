"""Two-phase commit with max_prepared_transactions enabled, across restarts,
SIGKILL, a standby and its promotion. It starts its own servers, so it runs
where rattled was built:

    python3 -B tests/clients/two_phase.py [kills]

RATTLEDB_BIN and RATTLEDB_PORT (two ports from there) override the defaults."""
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
PORT = int(os.environ.get("RATTLEDB_PORT", "26780"))
rng = random.Random(int(os.environ.get("RATTLEDB_SEED", "154")))


class Server:
    def __init__(self, root, name, port):
        self.db, self.log, self.port, self.proc = root / name, root / (name + ".log"), port, None

    def start(self, *options):
        with self.log.open("wb") as out:
            self.proc = subprocess.Popen([BIN, "--listen", f"127.0.0.1:{self.port}", "--data", self.db,
                                          "--max-prepared-transactions", "4", *options], stdout=out, stderr=out)
        deadline = time.monotonic() + 60
        while b"listening on" not in self.log.read_bytes():
            assert self.proc.poll() is None and time.monotonic() < deadline, self.log.read_text()
            time.sleep(.005)

    def stop(self, how=signal.SIGTERM):
        if self.proc is not None:
            self.proc.send_signal(how)
            self.proc.wait(30)
            self.proc = None

    def connect(self, user="rattledb", database="rattledb"):
        return pgclient.connect("127.0.0.1", self.port, user=user, database=database, timeout=30)


def run(c, sql, status=None):
    response = c.query(sql)
    for r in response:
        assert not r.error, (sql[:200], r.error)
    assert status is None or response.status == status, (sql, response.status)
    return response[-1] if response else None


def rows(c, sql):
    return run(c, sql).rows


def fails(c, sql, code, message=None):
    errors = [r.error for r in c.query(sql) if r.error]
    assert errors and errors[0]["C"] == code, (sql[:200], code, errors)
    assert message is None or message in (errors[0]["M"], errors[0].get("D"), errors[0].get("H")), errors[0]
    return errors[0]


def prepared(c):
    return [r[0] for r in rows(c, "select gid from pg_prepared_xacts order by gid")]


def blocked(c, sql):
    """The statement waits for a lock of a prepared transaction."""
    run(c, "set lock_timeout = '150ms'")
    fails(c, sql, "55P03")
    run(c, "set lock_timeout = 0")


def locked(c):
    """What the transaction 'p1' holds."""
    assert rows(c, "select id, v from t order by id") == [["1", "0"], ["2", "0"], ["3", "0"]]
    for sql in ("update t set v = 9 where id = 1", "delete from t where id = 2",
                "insert into t values (10, 9)", "select * from t where id = 3 for share",
                "select pg_advisory_lock(7)", "alter table t add column x int",
                "vacuum full t", "truncate t"):
        blocked(c, sql)
    assert rows(c, "select count(*) > 0 from pg_locks where pid is null and granted") == [["t"]]


def basics(s):
    with s.connect() as c:
        run(c, "create table t (id int primary key, v int)")
        run(c, "insert into t values (1, 0), (2, 0), (3, 0)")
    with s.connect() as a:
        run(a, "begin")
        run(a, "update t set v = 1 where id = 1")
        run(a, "delete from t where id = 2")
        run(a, "insert into t values (10, 1)")
        run(a, "savepoint s")
        run(a, "insert into t values (11, 1)")
        run(a, "rollback to s")
        assert rows(a, "select id from t where id = 3 for update") == [["3"]]
        run(a, "select pg_advisory_xact_lock(7)")
        assert run(a, "prepare transaction 'p1'", "I").tag == "PREPARE TRANSACTION"
        # The session is outside the transaction, which others can't see.
        assert rows(a, "select id, v from t order by id") == [["1", "0"], ["2", "0"], ["3", "0"]]
    with s.connect() as c:
        assert prepared(c) == ["p1"]
        assert rows(c, "select gid from pg_prepared_xact()") == [["p1"]]
        assert rows(c, "show max_prepared_transactions") == [["4"]]
        assert rows(c, "select owner, database, transaction::text::bigint > 0 from pg_prepared_xacts") == \
            [["rattledb", "rattledb", "t"]]
        locked(c)
    for how in (signal.SIGTERM, signal.SIGKILL):
        s.stop(how)
        s.start()
        with s.connect() as c:
            assert prepared(c) == ["p1"]
            locked(c)
    # A waiter goes on when another session commits.
    with s.connect() as b, s.connect() as c:
        done = []
        waiter = threading.Thread(target=lambda: done.append(rows(b, "update t set v = v + 10 where id = 1 returning v")))
        waiter.start()
        time.sleep(.3)
        assert not done
        assert run(c, "commit prepared 'p1'", "I").tag == "COMMIT PREPARED"
        waiter.join(20)
        assert done == [[["11"]]], done
        assert prepared(c) == []
        assert rows(c, "select id, v from t order by id") == [["1", "11"], ["3", "0"], ["10", "1"]]
        fails(c, "insert into t values (10, 2)", "23505")
        run(c, "select pg_advisory_lock(7), pg_advisory_unlock(7)")
        fails(c, "commit prepared 'p1'", "42704", 'prepared transaction with identifier "p1" does not exist')


def rollback(s):
    with s.connect() as a:
        run(a, "begin")
        run(a, "update t set v = 99")
        run(a, "insert into t select g, g from generate_series(100, 3099) g")
        run(a, "prepare transaction 'big'")
    s.stop(signal.SIGKILL)
    s.start()
    with s.connect() as c:
        blocked(c, "delete from t where id = 1")
        assert run(c, "rollback prepared 'big'").tag == "ROLLBACK PREPARED"
        assert rows(c, "select count(*), max(v) from t") == [["3", "11"]]
        run(c, "delete from t where id = 10")
        run(c, "begin")
        run(c, "insert into t select g, g from generate_series(100, 3099) g")
        run(c, "prepare transaction 'big'")
    s.stop(signal.SIGKILL)
    s.start()
    with s.connect() as c:
        run(c, "commit prepared 'big'")
        assert rows(c, "select count(*), sum(v) from t") == [["3002", str(sum(range(100, 3100)) + 11)]]
        run(c, "delete from t where id >= 100")


def foreign_keys(s):
    with s.connect() as c:
        run(c, "create table parent (id int primary key, note text)")
        run(c, "create table child (p int references parent)")
        run(c, "insert into parent values (1, 'a'), (2, 'b')")
    with s.connect() as a, s.connect() as c:
        run(a, "begin")
        run(a, "insert into child values (1)")
        run(a, "prepare transaction 'fk'")
        # A change of another column moves the row; the lock goes with it.
        for i in range(3):
            run(c, f"update parent set note = 'c{i}' where id = 1")
        blocked(c, "delete from parent where id = 1")
    s.stop(signal.SIGKILL)
    s.start()
    with s.connect() as c:
        blocked(c, "delete from parent where id = 1")
        blocked(c, "update parent set id = 5 where id = 1")
        run(c, "update parent set note = 'd' where id = 1")
        run(c, "delete from parent where id = 2")
        run(c, "commit prepared 'fk'")
        fails(c, "delete from parent where id = 1", "23503")
    with s.connect() as a:
        run(a, "begin")
        run(a, "set constraints all deferred")
        run(a, "create temporary table unused (i int)")
        run(a, "rollback")
        run(a, "create table d (p int references parent deferrable initially deferred)")
        run(a, "begin")
        run(a, "insert into d values (77)")
        fails(a, "prepare transaction 'bad'", "23503")
        assert rows(a, "select count(*) from d") == [["0"]] and prepared(a) == []


def serialized(s):
    """A transaction that called what may change definitions wrote physically."""
    with s.connect() as c:
        run(c, "create table s (id int primary key, v int); create table audit (n serial, id int)")
        run(c, "create function note() returns trigger language plpgsql as "
               "$$ begin insert into audit (id) values (new.id); return new; end $$")
        run(c, "create trigger note after insert or update on s for each row execute function note()")
        run(c, "create function zero() returns int language plpgsql as "
               "$$ begin if false then truncate audit; end if; return 0; end $$")
        run(c, "insert into s values (1, 0), (2, 0)")
    with s.connect() as a:
        run(a, "begin")
        run(a, "insert into s values (3, zero())")
        run(a, "update s set v = 1 where id = 3")
        run(a, "update s set v = 1 where id = 1")
        run(a, "update s set v = 2 where id = 1")
        run(a, "delete from s where id = 2")
        run(a, "prepare transaction 'phys'", "I")
    s.stop(signal.SIGKILL)
    s.start()
    with s.connect() as c:
        assert rows(c, "select id, v from s order by id") == [["1", "0"], ["2", "0"]]
        blocked(c, "insert into s values (9, 9)")
        run(c, "commit prepared 'phys'")
        assert rows(c, "select id, v from s order by id") == [["1", "2"], ["3", "1"]]
        assert rows(c, "select v from s where id = 3") == [["1"]]
        assert rows(c, "select count(*) from audit") == [["6"]]
        fails(c, "insert into s values (3, 9)", "23505")
        run(c, "create table tr (n serial primary key, v int); insert into tr (v) values (1), (2)")
        run(c, "begin; truncate tr; insert into tr (v) values (3)")
        run(c, "prepare transaction 'truncate'")
    s.stop(signal.SIGKILL)
    s.start()
    with s.connect() as c:
        blocked(c, "select v from tr")  # ACCESS EXCLUSIVE, as in PostgreSQL
        run(c, "commit prepared 'truncate'")
        assert rows(c, "select n, v from tr") == [["3", "3"]]
        run(c, "begin; truncate tr restart identity")
        fails(c, "prepare transaction 'restart'", "0A000")  # the new sequence is a definition


def triggers(s):
    """A trigger's rows are prepared with those of its statement, and other
    writers go on."""
    with s.connect() as c, s.connect() as d:
        run(c, "create table w (id int primary key, v int); create table w_log (id int)")
        run(c, "create function w_note() returns trigger language plpgsql as "
               "$$ begin insert into w_log values (new.id); return new; end $$")
        run(c, "create trigger w_note after insert or update on w for each row execute function w_note()")
        run(c, "insert into w values (1, 0), (2, 0)")
        run(c, "begin")
        run(c, "insert into w values (3, 0)")
        run(c, "update w set v = 1 where id = 1")
        run(c, "prepare transaction 'fired'")
        run(d, "insert into w values (4, 0)")
        blocked(d, "update w set v = 5 where id = 1")
        assert rows(d, "select id from w_log order by id") == [["1"], ["2"], ["4"]]
    s.stop(signal.SIGKILL)
    s.start()
    with s.connect() as c:
        run(c, "insert into w values (5, 0)")
        blocked(c, "update w set v = 5 where id = 1")
        run(c, "commit prepared 'fired'")
        assert rows(c, "select id, v from w order by id") == [["1", "1"], ["2", "0"], ["3", "0"], ["4", "0"], ["5", "0"]]
        assert rows(c, "select id from w_log order by id") == [["1"], ["1"], ["2"], ["3"], ["4"], ["5"]]


def restrictions(s):
    with s.connect() as c:
        run(c, "create temporary table tmp (i int)")
        for work, message in (
                ("insert into tmp values (1)", "operated on temporary objects"),
                ("select * from tmp", "operated on temporary objects"),
                ("declare h cursor with hold for select 1", "created a cursor WITH HOLD"),
                ("listen ch", "executed LISTEN, UNLISTEN, or NOTIFY"),
                ("notify ch", "executed LISTEN, UNLISTEN, or NOTIFY")):
            run(c, "begin")
            run(c, work)
            fails(c, "prepare transaction 'no'", "0A000", "cannot PREPARE a transaction that has " + message)
            assert rows(c, "select 1") == [["1"]]
        run(c, "select pg_advisory_lock(5)")
        run(c, "begin; select pg_advisory_xact_lock(5)")
        fails(c, "prepare transaction 'no'", "0A000")
        run(c, "begin; select pg_advisory_xact_lock(6)")
        run(c, "prepare transaction 'session'")
        with s.connect() as d:
            blocked(d, "select pg_advisory_lock(5)")
            blocked(d, "select pg_advisory_lock(6)")
        run(c, "rollback prepared 'session'")
        assert rows(c, "select pg_advisory_unlock(5)") == [["t"]]
        for work in ("create table ddl (i int)", "alter table t add column y int", "create index on t (v)"):
            run(c, "begin")
            run(c, work)
            fails(c, "prepare transaction 'ddl'", "0A000")
        assert prepared(c) == [] and rows(c, "select count(*) from t") == [["2"]]
        fails(c, "select * from ddl", "42P01")
        run(c, "begin")
        fails(c, "prepare transaction '%s'" % ("g" * 200), "22023")
        for gid in "abcd":
            run(c, f"begin; prepare transaction '{gid}'")
        run(c, "begin")
        fails(c, "prepare transaction 'a'", "42710", 'transaction identifier "a" is already in use')
        run(c, "begin")
        fails(c, "prepare transaction 'e'", "53200", "maximum number of prepared transactions reached")
        run(c, "create role other login; create role boss login superuser")
        with s.connect("other") as o:
            fails(o, "commit prepared 'a'", "42501", "permission denied to finish prepared transaction")
        with s.connect("boss") as b:
            run(b, "commit prepared 'a'")
        run(c, "create database elsewhere")
        with s.connect(database="elsewhere") as e:
            fails(e, "rollback prepared 'b'", "0A000", "prepared transaction belongs to another database")
            run(e, "begin; prepare transaction 'far'")
        time.sleep(.1)
        fails(c, "drop database elsewhere", "55006", "There is 1 prepared transaction using the database.")
        with s.connect(database="elsewhere") as e:
            run(e, "rollback prepared 'far'")
        time.sleep(.1)
        run(c, "drop database elsewhere")
        for gid in "bcd":
            run(c, f"rollback prepared '{gid}'")


def serializable(s):
    with s.connect() as c:
        run(c, "create table duty (id int primary key, on_call bool); insert into duty values (1, true), (2, true)")
    with s.connect() as a, s.connect() as b:
        for c, me in ((a, 1), (b, 2)):
            run(c, "begin isolation level serializable")
            assert rows(c, "select count(*) from duty where on_call") == [["2"]]
        run(a, "update duty set on_call = false where id = 1")
        run(b, "update duty set on_call = false where id = 2")
        run(a, "prepare transaction 'skew'")
        errors = [r.error for sql in ("commit",) for r in b.query(sql) if r.error]
        assert errors and errors[0]["C"] == "40001", errors
        run(a, "commit prepared 'skew'")
        assert rows(a, "select count(*) from duty where on_call") == [["1"]]


def standby(s, t):
    with s.connect() as c:
        run(c, "create table r (i int primary key)")
        run(c, "begin; insert into r values (1); prepare transaction 'r1'")
        run(c, "begin; insert into r values (2); prepare transaction 'r2'")
    result = subprocess.run([BIN, "basebackup", "--from", f"127.0.0.1:{s.port}", "--data", t.db],
                            capture_output=True, timeout=90)
    assert result.returncode == 0, result.stderr
    t.start("--standby-of", f"127.0.0.1:{s.port}")

    def until(check):
        deadline = time.monotonic() + 30
        while not check():
            assert time.monotonic() < deadline, "standby did not follow"
            time.sleep(.02)

    with s.connect() as c, t.connect() as r:
        assert prepared(r) == ["r1", "r2"]
        fails(r, "commit prepared 'r1'", "25006")
        run(c, "commit prepared 'r1'")
        run(c, "begin; insert into r values (3); prepare transaction 'r3'")
        until(lambda: prepared(r) == ["r2", "r3"] and rows(r, "select i from r") == [["1"]])
    s.stop(signal.SIGKILL)
    with t.connect() as r:
        assert rows(r, "select pg_promote()") == [["t"]]
        assert prepared(r) == ["r2", "r3"]
        blocked(r, "insert into r values (2)")
        run(r, "insert into r values (50)")
        run(r, "delete from r where i = 50")
        run(r, "commit prepared 'r2'")
        run(r, "rollback prepared 'r3'")
        assert rows(r, "select i from r order by i") == [["1"], ["2"]]
    t.stop()


def kills(s, count):
    """SIGKILL at any point leaves each transaction absent, prepared or committed."""
    with s.connect() as c:
        run(c, "create table k (i int primary key, pad text); create table n (total int); insert into n values (0)")
    started = 0
    seen = [0, 0, 0]
    for _ in range(count):
        def work():
            nonlocal started
            try:
                with s.connect() as c:
                    while True:
                        started += 1
                        i = started
                        run(c, f"begin; insert into k values ({i}, repeat('x', 6000)); update n set total = total + 1")
                        run(c, f"prepare transaction 'k{i}'")
                        run(c, f"commit prepared 'k{i}'")
            except (OSError, pgclient.ProtocolError):
                pass  # the server was killed
        worker = threading.Thread(target=work)
        worker.start()
        time.sleep(rng.uniform(0.01, 0.4))
        s.stop(signal.SIGKILL)
        worker.join(30)
        s.start()
        with s.connect() as c:
            waiting = prepared(c)
            assert len(waiting) <= 1, waiting
            committed = [r[0] for r in rows(c, "select i from k")]
            assert rows(c, "select total from n") == [[str(len(committed))]]
            for gid in waiting:
                assert gid[1:] not in committed
                seen[1] += 1
                if rng.random() < 0.5:
                    run(c, f"commit prepared '{gid}'")
                    assert rows(c, f"select count(*) from k where i = {gid[1:]}") == [["1"]]
                else:
                    run(c, f"rollback prepared '{gid}'")
            seen[2] = len(committed)
            run(c, "update n set total = total")
    print(f"{count} kills: {seen[1]} found prepared, {seen[2]} committed of {started} started")


def main():
    count = int(sys.argv[1]) if len(sys.argv) > 1 else 30
    with tempfile.TemporaryDirectory(prefix="rattledb-2pc-") as tmp:
        s, t = Server(Path(tmp), "a", PORT), Server(Path(tmp), "b", PORT + 1)
        try:
            s.start()
            for test in (basics, rollback, foreign_keys, serialized, triggers, restrictions, serializable):
                test(s)
                print("ok", test.__name__, flush=True)
            kills(s, count)
            standby(s, t)
            print("ok two_phase")
        except BaseException:
            for server in (s, t):
                if server.log.exists():
                    print(server.log.read_text()[-3000:], file=sys.stderr)
            raise
        finally:
            for server in (s, t):
                server.stop(signal.SIGKILL)


if __name__ == "__main__":
    main()
