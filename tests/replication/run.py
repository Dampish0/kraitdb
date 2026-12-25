"""Run in the WSL build copy. Only the three assigned listeners are used."""
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager, ExitStack
from pathlib import Path
import os
import random
import signal
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tests/crash"))
from server import query, error, pgclient, parse, bind, execute, sync, done, transcript
from protocol import describe

BIN = ROOT / "bazel-bin/crates/rattled/rattled"
PORT = int(os.environ.get("RATTLEDB_PORT", 47361))
rng = random.Random(int(os.environ.get("RATTLEDB_SEED", "505")))
clock = time.monotonic


def addr(i):
    return f"127.0.0.1:{PORT+i}"


def upstream_address(i):
    ca = os.environ.get("RATTLEDB_REPL_TEST_CA")
    return addr(i) + (f" sslmode=verify-full sslrootcert={ca}" if ca else "")


def connect(i, user="postgres", **kwargs):
    return pgclient.connect("127.0.0.1", PORT+i, user=user, timeout=30, **kwargs)


def wait(check, timeout=30):
    deadline = clock() + timeout
    while not check():
        assert clock() < deadline, "timed out"
        time.sleep(.002)


def scalar(c, sql):
    return query(c, "select " + sql).rows[0][0]


def position(text):
    high, low = text.split("/")
    return int(high, 16) << 32 | int(low, 16)


def caught_up(p, r):
    end = position(scalar(p, "pg_current_wal_lsn()"))
    wait(lambda: position(scalar(r, "pg_last_wal_replay_lsn()")) >= end)
    assert position(scalar(r, "pg_last_wal_receive_lsn()")) >= end


class Node:
    def __init__(self, root, i):
        self.i = i
        self.db = root / str(i)
        self.log = root / f"log{i}"
        self.proc = None

    def start(self, upstream=None, *options):
        assert self.proc is None
        cmd = [BIN, "--listen", f"0.0.0.0:{PORT+self.i}", "--data", self.db, "--buffers", "8"]
        if os.environ.get("RATTLEDB_REPL_TEST_CA"):
            d = Path(os.environ["RATTLEDB_REPL_TEST_CA"]).parent
            cmd += ["--tls-cert", d / "chain.pem", "--tls-key", d / "server.key"]
        if upstream is not None:
            cmd += ["--standby-of", upstream_address(upstream)]
        with self.log.open("wb") as out:
            self.proc = subprocess.Popen([*cmd, *options], stdout=out, stderr=out,
                                         env=dict(os.environ, RATTLEDB_CHECK_INDEX="1"))
        wait(lambda: self.proc.poll() is not None or b"listening on" in self.log.read_bytes())
        assert self.proc.poll() is None, self.log.read_text()

    def stop(self, kill=False):
        if self.proc is None:
            return
        proc = self.proc
        if proc.poll() is None:
            proc.send_signal(signal.SIGKILL if kill else signal.SIGTERM)
        try:
            code = proc.wait(30)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()
            raise
        self.proc = None
        assert code == (-9 if kill else 0), (code, self.log.read_text())

    def backup(self, i=0):
        before = clock()
        result = subprocess.run([BIN, "basebackup", "--from", upstream_address(i), "--data", self.db],
                                text=True, capture_output=True, timeout=90)
        assert result.returncode == 0, (result.stderr, result.stdout)
        return clock() - before

    def logged(self, text):
        wait(lambda: text in self.log.read_text())


@contextmanager
def cluster():
    with tempfile.TemporaryDirectory(dir=os.environ["TEST_TMPDIR"], prefix="rattledb-repl-") as tmp, ExitStack() as stack:
        nodes = [Node(Path(tmp), i) for i in range(3)]
        for node in nodes:
            stack.callback(node.stop, True)
        try:
            yield nodes
        except BaseException:
            for n in nodes:
                if n.log.exists():
                    print(n.log.read_text()[-1600:], file=sys.stderr)
            raise


def baseline():
    with cluster() as (a, _, _):
        a.start()
        for test in ("e2e/protocol.py", "clients/cancel.py"):
            subprocess.run([sys.executable, "-B", ROOT / "tests" / test], check=True,
                           env=dict(os.environ, RATTLEDB_PORT=str(PORT)))
        a.stop()


def login_identities():
    """Configuration cannot lend ownership or sender rights to a SQL namesake."""
    with cluster() as (a, _, _):
        users = a.log.parent / "users"
        users.write_text("external_user md5" + "0" * 32 + "\n")
        users_late = a.log.parent / "users_late"
        users_late.write_text("external_user md5" + "0" * 32 + "\nsquatter md5" + "0" * 32 + "\n")
        rules = a.log.parent / "hba"
        rules.write_text("host all rattledb all trust\nhost all postgres all reject\n"
                         "host all all all trust\nhost replication all all trust\n")
        a.start(None, "--users", users, "--hba", rules, "--replication-user", "sender")
        with connect(0, "rattledb") as c:
            query(c, "create role manager createrole; grant create on schema public to external_user")
            query(c, "set role manager; create role candidate; create role squatter login")
            for name in ("external_user", "sender"):
                error(c, f"create role {name}", "42710")
                error(c, f"alter role candidate rename to {name}", "42710")
        with connect(0, "external_user") as c:
            query(c, "create table private_data(i int); insert into private_data values(42)")
            oid = scalar(c, "relowner from pg_class where relname='private_data'")
            assert oid == scalar(c, "oid from pg_roles where rolname='external_user'")
            assert int(oid) >= 16384
        a.stop()
        # A SQL role must never inherit a name that configuration reserves
        # later: startup refuses instead of handing it the login or sender
        # rights while its creator keeps ADMIN over it.
        for opts in (["--users", users, "--hba", rules, "--replication-user", "squatter"],
                     ["--users", users_late, "--hba", rules]):
            try:
                a.start(None, *opts)
            except AssertionError as exc:
                assert "belongs to a role created with SQL" in str(exc), exc
                a.proc = None
            else:
                raise AssertionError(opts)
        # The alias would match the broad fallback, while rattledb is rejected.
        rules.write_text("host all rattledb all reject\nhost all all all trust\nhost replication all all trust\n")
        a.start(None, "--users", users, "--hba", rules)
        for user, opts, code in [("postgres", {}, "28000"),
                                 ("squatter", {"replication": "true"}, "42501"),
                                 ("sender", {"replication": "true"}, "42501")]:
            try:
                with connect(0, user, **opts):
                    raise AssertionError(user)
            except pgclient.ServerError as exc:
                assert code in str(exc), exc
        with connect(0, "external_user") as c:
            assert scalar(c, "relowner from pg_class where relname='private_data'") == oid
            assert scalar(c, "i from private_data") == "42"
            query(c, "drop table private_data")
        a.stop()
        print("file owner, reserved names, sender collision and alias HBA passed")


def wire():
    login_identities()
    with cluster() as (a, b, second):
        rules = a.log.parent / "hba"
        rules.write_text('host all all all trust\nhost replication alice,bob,postgres all trust\n')
        a.start(None, "--hba", rules, "--replication-user", "alice")
        for role, state in [("mallory", "28000"), ("bob", "42501")]:
            try:
                connect(0, role, replication="true")
                raise AssertionError(role)
            except pgclient.ServerError as exc:
                assert state in str(exc), exc
        with connect(0, "alice", replication="database") as c:
            result = query(c, "IDENTIFY_SYSTEM")
            assert result.columns == [("systemid", 25), ("timeline", 23), ("xlogpos", 25), ("dbname", 25)]
            assert result.rows[0][3] == "rattledb"
            xlog = result.rows[0][2]
            c._send(b"Q", f"START_REPLICATION PHYSICAL {xlog} TIMELINE 1\0".encode())
            assert c._read_message()[0] == "W"
            kind, msg = c._read_message()
            assert kind == "d" and msg.body[:1] == b"k" and len(msg.body) == 18
            c._send(b"d", b"h" + bytes(24))
            c._send(b"d", b"r" + struct.pack("!QQQQB", *([position(xlog)] * 3), 0, 1))
            assert c._read_message()[1].body[-1:] == b"\0"
            c._send(b"d", b"r" + bytes(29))
            # A sender samples feedback at its next heartbeat.
            kind, msg = c._read_message()
            if kind == "d":
                assert msg.body[:1] == b"k"
                kind, msg = c._read_message()
            assert kind == "E" and pgclient._fields(msg)["C"] == "08P01"
        with connect(0) as c:
            error(c, "select pg_promote()", "55000")
        a.stop()
        a.start(None, "--sync-standbys", "2")
        with connect(0) as p, connect(0) as observer, ThreadPoolExecutor(1) as pool:
            future = pool.submit(p.query, "create table blocked(i int)")
            wait(lambda: not observer.query("select * from blocked")[0].error)
            assert not future.done()
            with socket.create_connection(("127.0.0.1", PORT)) as cancel:
                cancel.sendall(struct.pack("!IIII", 16, 80877102, p.backend_pid, p.backend_key))
            resp = future.result(5)
            assert resp[-1].tag == "CREATE TABLE" and "already committed locally" in resp.notices[0]["D"]
            query(p, "set statement_timeout='250ms'")
            resp = p.query("insert into blocked values(7)")
            assert resp[-1].tag == "INSERT 0 1" and "already committed locally" in resp.notices[0]["D"]
            assert scalar(observer, "i from blocked") == "7"
            # Cached counter values logged by a rolled-back transaction
            # still wait for the standby, also when committing nothing else.
            query(p, "create sequence cached cache 20")
            query(p, "begin; select nextval('cached'); rollback")
            resp = p.query("begin isolation level serializable; select nextval('cached'); commit")
            assert resp[-1].tag == "COMMIT" and resp[1].rows == [["2"]], resp
            assert any("already committed locally" in n["D"] for n in resp.notices), resp.notices
            # Publishing a counter record queues for the installer behind an
            # idle serialized transaction; a cancel ends that queue.
            with connect(0) as holder, connect(0) as taker, ThreadPoolExecutor(2) as both:
                assert query(taker, "begin; select nextval('cached')", "T").rows == [["21"]]
                # The serialized transaction is admitted once the taker's
                # locks are gone, before the taker publishes its counter.
                held = both.submit(query, holder, "begin isolation level serializable; select 1", "T")
                time.sleep(.3)
                future = both.submit(taker.query, "commit")
                held.result(5)
                time.sleep(.5)
                assert not future.done()
                with socket.create_connection(("127.0.0.1", PORT)) as cancel:
                    cancel.sendall(struct.pack("!IIII", 16, 80877102, taker.backend_pid, taker.backend_key))
                resp = future.result(5)
                assert resp[-1].tag == "COMMIT" and "already committed locally" in resp.notices[0]["D"], resp
                query(holder, "set statement_timeout='250ms'", "T")
                query(holder, "commit")
            query(p, "reset statement_timeout")
            future = pool.submit(query, p, "insert into blocked values(42)")
            wait(lambda: scalar(observer, "count(*) from blocked") == "2")
            assert not future.done()
            b.backup()
            b.start(0)
            b.logged("streaming from")
            with connect(1) as r:
                caught_up(observer, r)
            assert not future.done()
            second.backup()
            second.start(0)
            future.result(10)
        print("HBA, IDENTIFY_SYSTEM, CopyBoth, malformed feedback, sync block, cancel and timeout passed")


def apply(c, sql):
    messages = list(transcript(c, [parse(sql), bind(), execute(), sync]))
    assert messages[-1] == "Z 49" and not any(m.startswith("E ") for m in messages), messages


TYPED = """create table typed(n numeric(12,2) primary key, z timestamptz, d interval, j jsonb, a int[], r int4range);
           create index typed_z on typed(z); create index typed_j on typed(j);
           create index typed_jg on typed using gin (j jsonb_path_ops); create index typed_ag on typed using gin (a);
           create index typed_rg on typed using gist (r); create index typed_dh on typed using hash (d);
           alter table typed add constraint typed_rx exclude using gist (r with &&) where (n < 0)"""
AM_PROBES = ["j @> '{{\"key\": {k}}}'", "a && array[{k}]", "r @> {k}", "d = '{k} days'"]


def am_probes(c, k):
    """Hash, GIN and GiST index scans over typed rows."""
    return [query(c, "select n from typed where " + p.format(k=k) + " order by n").rows for p in AM_PROBES]


def typed(n):
    return (f"insert into typed values({n}.125,'2020-01-02 01:00+01','{n} days',"
            f"""'{{"key":{n}}}',array[{n},NULL],int4range({n},{n}+2))""")


def mix(c, n):
    query(c, typed(n))
    query(c, f"begin; insert into tx values({n}, 'before'); update tx set val='after' where i={n}; commit")
    query(c, f"begin; delete from tx; insert into tx values(-1, 'undo'); rollback")
    apply(c, f"insert into ext values({n})")
    messages = list(transcript(c, [parse("copy cp from stdin"), bind(), execute(),
                                   (b"d", f"{n}\tA\n".encode()), done, sync]))
    assert not any(m.startswith("E ") for m in messages), messages
    query(c, f"create table temp{n}(x int); drop table temp{n}")
    query(c, f"delete from cp where i={n} and i%3=0")


def dump(c):
    return [query(c, f"select * from {t} order by 1").rows
            for t in ("tx", "ext", "cp", "accounts", "pad", "after_backup", "typed", "typed_audit", "fk_parent", "fk_child")]


def converge():
    with cluster() as (a, b, _):
        a.start()
        with connect(0) as p:
            query(p, TYPED)
            query(p, """create table tx(i int primary key, val text);
                    create table ext(i int); create table cp(i int, val text);
                    create table accounts(i int primary key, v int);
                    insert into accounts values(1,1000),(2,1000); create table pad(i int, v text)""")
            for i in range(8):
                query(p, "insert into pad values " + ",".join(f"({i*250+j},repeat('x',4000))" for j in range(250)))
            with ThreadPoolExecutor(1) as pool:
                backup = pool.submit(b.backup)
                wait(lambda: any((b.db / "base").glob("[0-9]*")))
                query(p, "create index tx_val on tx(val); create table after_backup(i int primary key)")
                assert not backup.done(), "backup did not overlap DDL"
                for n in range(1, 9):
                    mix(p, n)
                backup.result()
            # No upstream can repair a bad copy before this audit.
            b.start(2)
            with connect(1) as r:
                assert scalar(r, "sum(v) from accounts") == "2000"
                assert scalar(r, "count(*) from tx where val!='after' or i<0") == "0"
            b.stop(True)
            b.start(0)
            with connect(1) as r:
                # All these definitions must arrive via WAL after base backup.
                # The primary key also detects accidental re-firing during replay.
                query(p, """create table typed_audit(n numeric(12,2) primary key, j jsonb, a int[], r int4range);
                    create function log_typed() returns trigger language plpgsql as $$
                    begin insert into typed_audit values(new.n,new.j,new.a,new.r); return new; end $$;
                    create trigger typed_log after insert on typed for each row execute function log_typed();
                    create function audited() returns bigint language sql as $$select count(*) from typed_audit$$;
                    create function recovering() returns boolean language plpgsql as $$
                    begin return pg_is_in_recovery(); end $$;
                    create function erase_audit() returns void language plpgsql as $$
                    begin delete from typed_audit; end $$""")
                query(p, """create table fk_parent(i serial primary key);
                    create table fk_child(i int primary key, p int references fk_parent on update cascade
                        on delete cascade, n int check(n>0));
                    insert into fk_parent values(default),(default);
                    insert into fk_child values(1,1,1),(2,2,2);
                    update fk_parent set i=3 where i=1; delete from fk_parent where i=2""")
                assert query(p, "select * from fk_child").rows == [["1","3","1"]]
                for n in range(9, 15):
                    mix(p, n)
                query(p, "create unique index ext_i on ext(i); insert into after_backup values(42)")
                query(p, "create schema archive; create sequence archive.tickets start 10; "
                         "create table archive.items(i int primary key, n int check(n>0) references fk_parent); "
                         "select nextval('archive.tickets'); "
                         "create function archive.inc() returns trigger language plpgsql as $$"
                         "begin new.i:=new.i+1; return new; end $$; "
                         "create trigger inc before insert on archive.items for each row execute function archive.inc(); "
                         "insert into archive.items values(86,3); alter schema archive rename to history")
                caught_up(p, r)
                # A standby sees the row the primary logged ahead (10 + 32),
                # as PostgreSQL's SEQ_LOG_VALS does.
                assert scalar(r, "last_value from history.tickets") == "42"
                assert scalar(r, "count(*) from pg_constraint where conrelid='history.items'::regclass") == "3"
                # Statistics and extensions are catalog rows: they replicate.
                query(p, "create extension pg_stat_statements; alter table pad alter column v set statistics 50; analyze pad")
                caught_up(p, r)
                assert query(r, "select attname, n_distinct from pg_stats where tablename='pad' order by 1").rows == \
                    query(p, "select attname, n_distinct from pg_stats where tablename='pad' order by 1").rows
                assert scalar(r, "count(*) from pg_stats where tablename='pad'") == "2"
                assert scalar(r, "reltuples::int from pg_class where relname='pad'") == "2000"
                assert scalar(r, "count(*) from pg_extension where extname='pg_stat_statements'") == "1"
                query(p, """create role standby_reader login; grant select on after_backup to standby_reader;
                    alter table after_backup enable row level security;
                    create policy filtered on after_backup to standby_reader using (i = 42);
                    insert into after_backup values(43)""")
                caught_up(p, r)
                with connect(1, "standby_reader") as reader:
                    assert query(reader, "select i from after_backup").rows == [["42"]]
                    error(reader, "select * from accounts", "42501")
                query(p, "delete from after_backup where i=43")
                caught_up(p, r)
                assert scalar(r, "i from history.items") == "87"
                query(p, """create table directory(id int primary key, email text, gone int,
                    folded text generated always as (lower(email)) stored,
                    constraint reserved unique(id,email) deferrable initially deferred,
                    exclude using btree(id with =));
                    create unique index active_email on directory(lower(email)) include(id) where gone is null;
                    insert into directory(id,email) values(1,'Bee'),(2,'Sea');
                    update directory set gone=1 where id=2""")
                caught_up(p, r)
                assert scalar(r, "folded from directory where lower(email)='bee' and gone is null") == "bee"
                assert scalar(r, "count(*) from directory where lower(email)='sea' and gone is null") == "0"
                assert scalar(r, "pg_get_indexdef('active_email'::regclass)") == scalar(p, "pg_get_indexdef('active_email'::regclass)")
                for k in range(0, 10):
                    assert am_probes(r, k) == am_probes(p, k), k
                assert scalar(r, "pg_get_indexdef('typed_jg'::regclass)").endswith("USING gin (j jsonb_path_ops)")
                error(p, "insert into typed values(-1,null,null,null,null,'[1,5)'),(-2,null,null,null,null,'[4,9)')", "23P01")
                query(p, """create type temperature as enum ('cold','warm');
                    create domain positive as integer check (value > 0);
                    create table readings(seq positive, state temperature);
                    insert into readings values(1,'cold');
                    create view recent as select * from readings;
                    create materialized view frozen as select * from recent;
                    create unique index frozen_seq on frozen(seq);
                    insert into readings values(2,'warm')""")
                caught_up(p, r)
                before = scalar(p, "pg_current_wal_lsn()")
                query(p, "create temp table private_rows(i int primary key); insert into private_rows values(1)")
                assert scalar(p, "pg_current_wal_lsn()") == before
                query(p, "alter type temperature add value 'hot'; insert into readings values(3,'hot')")
                caught_up(p, r)
                error(r, "table private_rows", "42P01")
                assert query(r, "select state::text from recent order by seq").rows == [["cold"], ["warm"], ["hot"]]
                assert query(r, "select seq from frozen").rows == [["1"]]
                query(p, "refresh materialized view concurrently frozen")
                caught_up(p, r)
                assert scalar(r, "sum(seq) from frozen") == "6"
                assert scalar(r, "count(*) from pg_type where typname='positive' and typtype='d'") == "1"
                print("replicated enum, domain, view and indexed materialized refresh; temp WAL unchanged")
                assert scalar(r, "tgfoid from pg_trigger where tgrelid='history.items'::regclass") == scalar(p, "'history.inc'::regproc::oid")
                assert scalar(r, "'history.items'::regclass::oid") == scalar(p, "'history.items'::regclass::oid")
                error(r, "drop schema history cascade", "25006")
                caught_up(p, r)
                assert dump(r) == dump(p)
                assert scalar(r, "audited()") == "6"
                assert scalar(r, "count(*) from typed_audit where r @> a[1]") == "6"
                assert scalar(r, "recovering()") == "t"
                error(r, "select erase_audit()", "25006")
                error(r, "create function bad() returns int language sql return 1", "25006")
                error(r, "create trigger bad after insert on typed for each row execute function log_typed()", "25006")
                error(r, "drop trigger typed_log on typed", "25006")
                error(r, "drop function audited()", "25006")
                assert scalar(r, "pg_is_in_recovery()") == "t"
                assert scalar(r, "pg_last_xact_replay_timestamp()")
                assert r.parameters["in_hot_standby"] == "on"
                assert query(r, "show transaction_read_only").rows == [["on"]]
                query(r, "set timezone='UTC+03'")
                assert r.parameters["TimeZone"] == "UTC+03"
                assert scalar(r, "now() is not null") == "t"
                query(r, "reset timezone")
                error(r, "set transaction_read_only=off", "0A000")
                assert "rattledb" in scalar(p, "rattledb_replication_status()")
                for sql in ("insert into ext values(9)", "update ext set i=2", "delete from ext",
                            "drop table tx", "create index nope on ext(i)", "copy ext from stdin",
                            "truncate tx", "select nextval('x')"):
                    error(r, sql, "25006")
                error(r, "begin read write", "0A000")
                error(r, "select pg_current_wal_lsn()", "55000")
                messages = list(transcript(r, [parse("insert into ext values(8)"), bind(), execute(), sync]))
                assert "'C': '25006'" in messages[-2], messages
                messages = list(transcript(r, [parse("select * from after_backup"), bind(), execute(), sync]))
                assert any(m.startswith("D ") and m.endswith("3432") for m in messages), messages

                # A partially installed pair must stay invisible on both
                # nodes. Compare the same cut after commit and again on restart.
                query(p, "create table cut_pair(k int primary key,v int); insert into cut_pair values(1,40),(2,60)")
                caught_up(p, r)
                pair = "select k,v from cut_pair order by k"
                with connect(0) as writer, connect(0) as old:
                    query(writer, "begin; update cut_pair set k=3,v=30 where k=1", "T")
                    query(old, "begin isolation level repeatable read", "T")
                    assert query(old, pair, "T").rows == query(r, pair).rows == [["1","40"],["2","60"]]
                    query(writer, "delete from cut_pair where k=2; insert into cut_pair values(4,70); commit")
                    caught_up(p, r)
                    assert query(old, pair, "T").rows == [["1","40"],["2","60"]]
                    assert query(p, pair).rows == query(r, pair).rows == [["3","30"],["4","70"]]
                    query(old, "commit")

                def transfers():
                    with connect(0) as writer:
                        for i in range(150):
                            query(writer, "begin; update accounts set v=v-1 where i=1", "T")
                            query(writer, "update accounts set v=v+1 where i=2; commit")

                def reader():
                    with connect(1) as other:
                        totals, balances = set(), set()
                        for _ in range(1200):
                            total, balance = query(other, "select sum(v), min(v) from accounts").rows[0]
                            totals.add(total)
                            balances.add(balance)
                        assert totals == {"2000"}
                        return balances

                def describer():
                    # Parse and Describe keep the previous definitions
                    # while the standby replays WAL; they never see 55000.
                    with connect(1) as other:
                        for _ in range(600):
                            messages = list(transcript(other, [parse("select sum(v) from accounts"), describe, sync]))
                            assert not any(m.startswith("E ") for m in messages), messages

                with ThreadPoolExecutor(5) as pool:
                    futures = [pool.submit(reader) for _ in range(2)]
                    described = pool.submit(describer)
                    tx = [pool.submit(transfers) for _ in range(2)]
                    balances = set().union(*(f.result() for f in futures))
                    described.result()
                    for writer in tx:
                        writer.result()
                    assert len(balances) > 1, balances
                caught_up(p, r)
                assert scalar(r, "v from accounts where i=1") == "700"
                assert dump(r) == dump(p)
            b.stop()
            b.start(0)
            with connect(1) as r:
                assert dump(r) == dump(p)
                assert query(r, pair).rows == [["3","30"],["4","70"]]
        print("snapshot pair through standby restart, describe during replay, online backup, 10 ordered dumps, DDL, triggers, COPY, extended, read-only, 2400 invariant reads passed")


def restarts():
    with cluster() as (a, b, _):
        a.start()
        with connect(0) as p:
            query(p, "create table t(i int primary key, v text)")
            b.backup()
            b.start(0)
            b.logged("streaming from")
            a.proc.send_signal(signal.SIGSTOP)
            try:
                b.logged("retry in")
            finally:
                a.proc.send_signal(signal.SIGCONT)
            wait(lambda: b.log.read_text().count("streaming from") >= 2)
            stop = threading.Event()

            def writer():
                with connect(0) as w:
                    i = 0
                    while not stop.is_set():
                        query(w, f"insert into t values({i},repeat('x',1000))")
                        i += 1
                        time.sleep(.001)
                    return i

            with ThreadPoolExecutor(1) as pool:
                writes = pool.submit(writer)
                try:
                    for _ in range(30):
                        b.logged("streaming from")
                        time.sleep(rng.uniform(.002, .02))
                        b.stop(True)
                        b.start(0)
                finally:
                    stop.set()
                count = writes.result()
            with connect(1) as r:
                caught_up(p, r)
                assert count > 30
                assert query(p, "select * from t order by i").rows == query(r, "select * from t order by i").rows
            # Force an incomplete transaction into the primary WAL by
            # overflowing the small pool, then stream restart's undo.
            query(p, "begin; update t set v=repeat('y',2000)", "T")
            a.stop(True)
        a.start()
        with connect(0) as p, connect(1) as r:
            query(p, "insert into t values(-1, 'restarted')")
            caught_up(p, r)
            assert query(p, "select * from t order by i").rows == query(r, "select * from t order by i").rows
        print("STOP/CONT reconnect, primary undo, 30 standby kills,", count, "writes passed")


def longrows():
    """Rows over several pages: in the backup, streamed, cut off by kills, undone and promoted."""
    def same(p, r):
        caught_up(p, r)
        for q in ("select i, length(v), md5(v), n from t order by i", "select count(*), sum(length(v)) from t where n >= 0",
                  "select i from t where n between 3 and 40 order by i"):
            assert query(p, q).rows == query(r, q).rows, q

    def text(i, size):
        return f"(select string_agg(md5(({i}*1000+g)::text), '') from generate_series(1,{size}) g)"

    with cluster() as (a, b, c):
        a.start()
        with connect(0) as p:
            query(p, "create table t(i int primary key, v text, n int); create index on t(n)")
            for i in range(20):
                query(p, f"insert into t values({i}, {text(i, 100 + 150 * i)}, {i})")
            b.backup()
            b.start(0)
            with connect(1) as r:
                same(p, r)
            for i in range(20, 60):
                query(p, f"insert into t values({i}, {text(i, rng.randrange(1, 4000))}, {i})")
                # Longer, shorter, short enough for one page, and gone.
                j = rng.randrange(i)
                query(p, (f"update t set v = {text(j + 100, rng.randrange(1, 4000))} where i = {j}",
                          f"update t set v = 'short' where i = {j}", f"update t set n = n + 1 where i = {j}",
                          f"delete from t where i = {j}")[i % 4])
                if i % 10 == 7:
                    query(p, "vacuum full t")
                if i % 8 == 0:
                    b.stop(True)
                    b.start(0)
            # A backup of a table that moves to new files again and again.
            with ThreadPoolExecutor(1) as pool:
                copying = pool.submit(c.backup)
                moves = 0
                while not copying.done() or moves < 3:
                    query(p, "vacuum full t")
                    moves += 1
                copying.result()
            c.start(0)
            with connect(2) as r:
                same(p, r)
            c.stop()
            query(p, f"begin; insert into t values(900, {text(9, 9000)}, 9); rollback")
            query(p, f"insert into t values(901, {text(9, 160000)}, 9)")
            with connect(1) as r:
                same(p, r)
                assert query(r, "select length(v) from t where i = 901").rows == [["5120000"]]
            query(p, "vacuum t")
            query(p, f"insert into t select 1000 + g, repeat(md5(g::text), 700), g from generate_series(1, 40) g")
            with connect(1) as r:
                same(p, r)
            # Restart has to undo these on the primary, and the standby follows.
            query(p, "begin; update t set v = v || repeat('y', 20000)", "T")
            a.stop(True)
        a.start()
        with connect(0) as p, connect(1) as r:
            same(p, r)
            kept = query(p, "select i, md5(v), n from t order by i").rows
        a.stop(True)
        with connect(1) as r:
            assert scalar(r, "pg_promote()") == "t"
        with connect(1) as r:
            assert query(r, "select i, md5(v), n from t order by i").rows == kept
            query(r, f"insert into t values(2000, {text(20, 3000)}, 1); update t set v = v || 'z' where i > 1000")
            after = query(r, "select i, md5(v), n from t order by i").rows
        b.stop(True)
        b.start()
        with connect(1) as r:
            assert query(r, "select i, md5(v), n from t order by i").rows == after
        b.stop()
    print(f"long rows: base backup during {moves} VACUUM FULL, streaming with 5 standby kills, undo, promotion and restart kept every value")


def reuse():
    """Index pages that VACUUM frees and later rows take again: streamed, in a
    backup taken meanwhile, cut off by kills, and on the promoted standby."""
    first, end = 0, 0

    def move(p, rows):
        """Add rows at the end of the queue, and take all but 30 away."""
        nonlocal first, end
        query(p, f"insert into q select lpad(n::text, 9, '0') || repeat('k', 600), n from generate_series({end}, {end + rows - 1}) n")
        end += rows
        first = max(first, end - 30)
        query(p, f"delete from q where id < '{first:09}'")
        query(p, "vacuum q")

    def held(c):
        """The queue by its index alone, both ways. The check at the start read the index too."""
        query(c, "set enable_seqscan = off")
        want = [[str(n)] for n in range(first, end)]
        assert query(c, "select n from q where id >= '' order by id").rows == want, (first, end)
        assert query(c, "select n from q where id >= '' order by id desc").rows == want[::-1], (first, end)

    def size(c):
        return int(scalar(c, "pg_relation_size('q_pkey')"))

    with cluster() as (a, b, c):
        a.start()
        with connect(0) as p:
            query(p, "create table q(id text primary key, n int)")
            move(p, 200)
            b.backup()
            b.start(0)
            for i in range(24):
                move(p, rng.randrange(1, 200))
                if i % 6 == 5:
                    b.stop(True)
                    b.start(0)
            with connect(1) as r:
                caught_up(p, r)
                held(r)
                assert size(r) == size(p)
            with ThreadPoolExecutor(1) as pool:
                copying = pool.submit(c.backup)
                turns = 0
                while not copying.done() or turns < 5:
                    move(p, 100)
                    turns += 1
                copying.result()
            c.start(0)
            with connect(2) as r:
                caught_up(p, r)
                held(r)
            c.stop()
            c.start(0)
            c.stop()
            assert size(p) < end * 200, (size(p), end)
            with connect(1) as r:
                caught_up(p, r)
        a.stop(True)
        with connect(1) as r:
            assert scalar(r, "pg_promote()") == "t"
        with connect(1) as r:
            held(r)
            before, passed = size(r), end
            for _ in range(20):
                move(r, 100)
            held(r)
            grown = size(r) - before
            assert grown < (end - passed) * 200, (grown, end - passed)
        b.stop(True)
        b.start()
        with connect(1) as r:
            held(r)
        b.stop()
    print(f"{end} rows went through a queue whose index grew to {before + grown} bytes: 4 standby kills, a backup during {turns} VACUUM, promotion")


def failover():
    total = races = 0
    promoted = []
    for iteration in range(30):
        with cluster() as (a, b, c):
            a.start()
            with connect(0) as p:
                query(p, "create table t(i int primary key, v int); create index tv on t(v); create sequence promoted_counter")
                query(p, TYPED)
            b.backup()
            c.backup()
            a.stop()
            a.start(None, "--sync-standbys", "1")
            b.start(0)
            b.logged("streaming from")
            # Leave C disconnected, so only B can satisfy ANY 1.
            ack = []
            outstanding = []
            ready = threading.Event()
            after = rng.randrange(3, 9)

            def writes():
                with connect(0) as w:
                    i = 1
                    try:
                        while True:
                            query(w, f"begin; insert into t values(-{i},0); rollback")
                            outstanding[:] = [i]
                            query(w, f"begin; insert into t values({i},{i}); {typed(i)}", "T")
                            if i == after:
                                ready.set()
                            assert query(w, "select nextval('promoted_counter')", "T").rows == [[str(i)]]
                            query(w, "commit")
                            ack.append(i)
                            outstanding.clear()
                            i += 1
                    except pgclient.ProtocolError:
                        assert ready.is_set()

            with ThreadPoolExecutor(1) as pool:
                future = pool.submit(writes)
                assert ready.wait(15)
                time.sleep(rng.uniform(0, .060))
                a.stop(True)
                future.result()
            with connect(1) as r:
                start = clock()
                if iteration == 0:
                    b.proc.send_signal(signal.SIGUSR1)
                    wait(lambda: scalar(r, "pg_is_in_recovery()") == "f")
                else:
                    assert scalar(r, "pg_promote()") == "t"
                next_id = int(scalar(r, "nextval('promoted_counter')"))
                assert next_id > max(ack, default=0), (ack, next_id)
                query(r, "insert into t values(0,0)")
                if iteration:
                    promoted.append((clock() - start) * 1000)
                actual = [int(x) for x, in query(r, "select i from t order by i").rows]
                assert actual in ([0] + ack, [0] + ack + outstanding), (iteration, ack, actual)
                assert query(r, "select n,z,d,j from typed order by n").rows == [
                    [f"{i}.13", "2020-01-02 00:00:00+00", f"{i} day" + ("s" if i != 1 else ""), f'{{"key": {i}}}']
                    for i in actual[1:]]
                assert r.parameters["in_hot_standby"] == "off"
                for k in (1, actual[-1] if len(actual) > 1 else 1):
                    rows = set(actual[1:])
                    want = [[[f"{k}.13"]] if k in rows else []] * 2 + [
                        [[f"{i}.13"] for i in (k - 1, k) if i in rows], [[f"{k}.13"]] if k in rows else []]
                    assert am_probes(r, k) == want, (k, am_probes(r, k), want)
                total += len(ack)
                races += len(actual) - 1 - len(ack)
            b.stop(True)
            b.start()
            c.start(1)
            with connect(1) as p, connect(2) as r:
                query(p, "insert into t values(999999,42)")
                caught_up(p, r)
                assert query(p, "select * from t order by i").rows == query(r, "select * from t order by i").rows
                assert query(p, "select * from typed order by n").rows == query(r, "select * from typed order by n").rows
            c.stop()
            c.start(1)  # index audit after the fork
            if iteration == 0:
                c.stop()
                a.start()
                c.start(0)
                c.logged("diverged")
                with connect(2) as r:
                    assert scalar(r, "count(*) from t where i=999999") == "1"
            print(iteration + 1, "promotions,", total, "ACKs", flush=True)
    print("extra in-flight commits retained", races)
    stats("SQL promotion through first insert ms", promoted)


def slots():
    with cluster() as (a, b, c):
        a.start()
        with connect(0) as p:
            query(p, "create table t(i int primary key, v text)")
            query(p, "select pg_create_physical_replication_slot('keep')")
            b.backup()
            c.backup()
            b.start(0, "--slot", "keep")
            b.logged("streaming from")
            b.stop()
        a.stop()
        a.start()
        with connect(0) as p:
            query(p, "insert into t values " + ",".join(f"({i},repeat('a',3900))" for i in range(250)))
            for i in range(110):
                query(p, f"update t set v=repeat('{i%10}',3900)")
            end = position(scalar(p, "pg_current_wal_lsn()"))
            assert end > 90 * 1048576
            b.start(0, "--slot", "keep")
            with connect(1) as r:
                caught_up(p, r)
                assert query(r, "select * from t order by i").rows == query(p, "select * from t order by i").rows
            b.stop()
            wait(lambda: not scalar(p, "rattledb_replication_status()"))
            query(p, "select pg_drop_replication_slot('keep')")
            query(p, "select pg_create_physical_replication_slot('dead')")
            c.start(0)
            c.logged("has already been removed")
            c.stop()
        a.stop()
        a.start(None, "--max-slot-wal-keep", "1")
        with connect(0) as p:
            for _ in range(3):
                query(p, "update t set v=repeat('z',3900)")
            a.logged("invalidated")
            c.start(0, "--slot", "dead")
            c.logged("invalidated")
            c.stop()
        print("slot restart and catch-up, missing WAL, cap passed at", end, "bytes")


def stats(name, values):
    values = sorted(values)
    print(name, len(values), "p50 %.3f p99 %.3f" %
          (values[(len(values)-1)//2], values[(len(values)*99-1)//100]))


def measure():
    with cluster() as (a, b, follower):
        a.start()
        with connect(0) as p:
            query(p, "create table t(i int primary key); create table payload(v text)")
            values = ",".join("(repeat('x',4000))" for _ in range(500))
            for _ in range(8):
                query(p, "insert into payload values " + values)
            seconds = b.backup()
            size = sum(f.stat().st_size for f in (b.db / "base").iterdir()) / 1048576
            print("backup %.1f MiB in %.3f s = %.2f MiB/s" % (size, seconds, size / seconds))
            b.start(0)
            b.logged("streaming from")
            # This trigger arrives over WAL after the backup. Its condition
            # must keep the original function OID when the standby promotes.
            query(p, """create table pinned(i int);
                     create function audit_ok(int) returns boolean language sql as 'select true';
                     create function audit_insert() returns trigger language plpgsql as $$
                         begin new.i := new.i + 1; return new; end $$;
                     create trigger guard before insert on pinned for each row
                         when (audit_ok(new.i)) execute function audit_insert()""")
            with connect(1) as r:
                caught_up(p, r)
                lag, latency = [], []
                # Continuous polling records the first observed visibility.
                observed = {}
                def observe():
                    with connect(1) as monitor:
                        last = 0
                        while last < 200:
                            seen = int(scalar(monitor, "count(*) from t"))
                            stamp = clock()
                            for n in range(last + 1, seen + 1):
                                observed[n] = stamp
                            last = seen
                with ThreadPoolExecutor(1) as pool:
                    poll = pool.submit(observe)
                    ack = {}
                    for i in range(1, 201):
                        before = clock()
                        query(p, f"insert into t values({i})")
                        ack[i] = clock()
                        latency.append((ack[i] - before)*1000)
                        time.sleep(.002)
                    poll.result(30)
                    lag = [max(0, (observed[i] - ack[i])*1000) for i in ack]
                stats("async commit ms", latency)
                stats("ACK to visibility ms", lag)
                b.proc.send_signal(signal.SIGSTOP)
                try:
                    for i in range(201, 221):
                        query(p, f"insert into t values({i})")
                    a.stop(True)
                finally:
                    b.proc.send_signal(signal.SIGCONT)
                assert scalar(r, "pg_promote()") == "t"
                left = int(scalar(r, "count(*) from t"))
                print("async loss", 220-left, "of 20 commits with receiver stopped")
                assert 200 <= left < 220
                query(r, """create schema shadow;
                         create function shadow.audit_ok(int) returns boolean language sql as 'select false';
                         set search_path=shadow,public""")
                assert query(r, "insert into pinned values (1) returning i").rows == [["2"]]
        b.stop()
        # The promoted node now uses a fresh synchronous follower.
        b.start(None, "--sync-standbys", "1")
        try:
            follower.backup(1)
            follower.start(1)
            follower.logged("streaming from")
            with connect(1) as p:
                latency = []
                for i in range(301, 501):
                    before = clock()
                    query(p, f"insert into t values({i})")
                    latency.append((clock() - before)*1000)
                stats("sync commit ms", latency)
        finally:
            follower.stop(True)


def databases():
    """A standby built from a base backup taken while databases are created
    follows CREATE/DROP DATABASE and writes in every database, refuses
    logins to dropped ones, and keeps all of them after promotion."""
    def rows(i, db, sql):
        with connect(i, database=db) as c:
            return query(c, sql).rows

    with cluster() as (a, b, _):
        a.start()
        with connect(0) as p:
            query(p, "create database tpl is_template true")
            with connect(0, database="tpl") as t:
                query(t, "create table seed(k int primary key); insert into seed values(1)")
            for d in ("r1", "r2"):
                query(p, f"create database {d} template tpl")
                with connect(0, database=d) as t:
                    query(t, f"create table t(k int primary key, v text); insert into t values(1,'{d}')")
            with ThreadPoolExecutor(1) as pool:
                backup = pool.submit(b.backup)
                wait(lambda: any((b.db / "base").glob("[0-9]*")))
                query(p, "create database r3 template tpl")
                with connect(0, database="r2") as t:
                    query(t, "insert into t values(2,'r2')")
                backup.result()
            b.start(0)
            b.logged("streaming from")
            with connect(0, database="r3") as t:
                query(t, "create table t(k int primary key, v text); insert into t values(1,'r3')")
            query(p, "drop database r1")
            query(p, "create database r4 template tpl")
            with connect(1) as r:
                caught_up(p, r)
                names = [x[0] for x in query(r, "select datname from pg_database order by datname").rows]
                assert names == ["postgres", "r2", "r3", "r4", "rattledb", "template0", "template1", "tpl"], names
            assert rows(1, "r2", "select * from t order by k") == [["1", "r2"], ["2", "r2"]]
            assert rows(1, "r3", "select * from t order by k") == [["1", "r3"]]
            assert rows(1, "r4", "select * from seed") == [["1"]]
            try:
                connect(1, database="r1").close()
                raise AssertionError("dropped database accepted a login")
            except pgclient.ServerError as e:
                assert e.fields.get("C") == "3D000", e.fields
            # Writes in every database keep streaming; same-named tables stay apart.
            with connect(1, database="r3") as standby:
                for n in range(2, 40):
                    for d in ("r2", "r3"):
                        with connect(0, database=d) as t:
                            query(t, f"insert into t values({n+1},'{d}')")
                with connect(1) as r:
                    caught_up(p, r)
                assert scalar(standby, "count(*) from t where v='r3'") == "39"
                error(standby, "insert into t values(0,'x')", "25006")
            assert rows(1, "r2", "select count(*) from t") == [["40"]]
        a.stop()
        with connect(1) as r:
            assert scalar(r, "pg_promote()") == "t"
        with connect(1, database="r4") as t:
            query(t, "create table after(i int); insert into after values(1)")
        with connect(1) as r:
            query(r, "drop database r2")
            query(r, "create database r5")
        assert rows(1, "r5", "select count(*) from pg_class where relname='seed'") == [["0"]]
        b.stop()
        b.start()
        assert rows(1, "r4", "select * from after") == [["1"]]
        names = [x[0] for x in rows(1, "rattledb", "select datname from pg_database where datname ~ '^r[0-9]+$' order by 1")]
        assert names == ["r3", "r4", "r5"], names
        b.stop()
    print("standby followed CREATE/DROP DATABASE across a base backup, writes in 3 databases, promotion")


if __name__ == "__main__":
    cases = (baseline, wire, converge, restarts, longrows, reuse, failover, slots, databases, measure)
    chosen = sys.argv[1:] or [f.__name__ for f in cases]
    for name in chosen:
        next(f for f in cases if f.__name__ == name)()
