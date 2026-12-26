"""Everything that the server accepts as a definition must be readable again.

    python3 -B tests/crash/reopen.py cases|regress [FILE...]
    python3 -B tests/crash/reopen.py types|operators

The catalog is read when a server starts and after a rolled-back
subtransaction. `cases` and `regress` run the statements of those suites.
After each definition a statement fails inside an exception block, which reads
the catalog anew. Before objects are dropped and at the end of a file, a
second server opens a copy of the data directory and must show the same
catalog. `types` and `operators` put every type and every operator that the
server has into every kind of definition.
"""
import collections
import glob
import importlib.util
import multiprocessing
import os
from pathlib import Path
import re
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import time

TESTS = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(TESTS / "e2e"))
import pgclient  # noqa: E402
import run  # noqa: E402

BINARY = os.environ.get("RATTLED", str(TESTS.parent / "bazel-bin/crates/rattled/rattled"))
RELOAD = "do $$ begin raise unique_violation; exception when others then null; end $$"
# Errors of the reload that say nothing about the catalog: a read-only or
# failed transaction, a role without rights, a timeout or a dropped setting.
UNRELATED = ("25006", "42501", "57014", "25P02", "42704", "0A000")
DEFINES = ("create", "alter", "comment", "grant", "revoke", "commit", "do", "call")
CHANGES = DEFINES + ("security", "import", "end", "begin", "refresh", "cluster", "reindex", "analyze", "vacuum",
                     "truncate", "reassign")
# What a client can see of the definitions, without temporary objects.
KEPT = "relnamespace in (select oid from pg_namespace where nspname !~ '^pg_')"
SHOWN = [
    f"select oid::regclass::text, relkind, relacl::text, reltuples from pg_class where oid >= 16384 and {KEPT}",
    f"""select attrelid, attnum, attname, atttypid, atttypmod, attnotnull, attgenerated, attidentity, attcollation
        from pg_attribute where attrelid in (select oid from pg_class where oid >= 16384 and {KEPT})""",
    f"select adrelid, adnum, pg_get_expr(adbin, adrelid) from pg_attrdef join pg_class c on c.oid = adrelid where {KEPT}",
    "select conrelid, contypid, conname, pg_get_constraintdef(oid) from pg_constraint where connamespace in "
    "(select oid from pg_namespace where nspname !~ '^pg_')",
    f"select indexrelid, pg_get_indexdef(indexrelid) from pg_index join pg_class c on c.oid = indexrelid where c.oid >= 16384 and {KEPT}",
    f"select oid, pg_get_viewdef(oid) from pg_class where relkind in ('v', 'm') and oid >= 16384 and {KEPT}",
    """select oid, proname, pronamespace, prokind, proargtypes::text, proallargtypes::text, proargnames::text, prorettype,
        proretset, provolatile, proacl::text, pg_get_function_arguments(oid), pg_get_function_result(oid), prosrc
        from pg_proc where oid >= 16384""",
    "select oid, typname, typnamespace, typtype, typbasetype, typtypmod, typnotnull, typdefault from pg_type where oid >= 16384 "
    "and typnamespace in (select oid from pg_namespace where nspname !~ '^pg_')",
    "select enumtypid, enumsortorder, enumlabel from pg_enum",
    "select rngtypid, rngsubtype from pg_range where rngtypid >= 16384",
    "select oid, oprname, oprnamespace, oprleft, oprright, oprresult, oprcode::oid from pg_operator where oid >= 16384",
    "select aggfnoid::oid, aggkind, aggtransfn::oid, aggfinalfn::oid, aggtranstype, agginitval from pg_aggregate where aggfnoid::oid >= 16384",
    "select castsource, casttarget, castfunc, castcontext, castmethod from pg_cast where oid >= 16384",
    f"select t.oid, tgname, tgenabled, pg_get_triggerdef(t.oid) from pg_trigger t join pg_class c on c.oid = tgrelid where {KEPT}",
    "select polrelid, polname, polcmd, pg_get_expr(polqual, polrelid), pg_get_expr(polwithcheck, polrelid) from pg_policy",
    "select ev_class, rulename, pg_get_ruledef(oid) from pg_rewrite where ev_class >= 16384",
    "select objoid, classoid, objsubid, description from pg_description where objoid >= 16384",
    "select extname, extnamespace, extversion from pg_extension",
]


class Server:
    """A server of its own on a free port."""

    def __init__(self, data):
        self.data, self.log = data, f"{data}.log"
        with socket.socket() as s:
            s.bind(("127.0.0.1", 0))
            self.port = s.getsockname()[1]
        with open(self.log, "w") as out:
            self.process = subprocess.Popen([BINARY, "--listen", f"127.0.0.1:{self.port}", "--data", data],
                                            stdout=out, stderr=subprocess.STDOUT)

    def connect(self, database="rattledb", user="rattledb"):
        until, last = time.time() + 20, "no answer"
        while time.time() < until:
            if self.process.poll() is not None:
                raise RuntimeError(f"the server ended: {self.said()}")
            try:
                return pgclient.connect("127.0.0.1", self.port, user=user, database=database, timeout=30)
            except pgclient.ServerError as e:
                if e.fields.get("C") != "57P03":
                    raise
                last = e
            except (OSError, pgclient.ProtocolError) as e:
                last = e
            time.sleep(0.05)
        raise RuntimeError(f"no connection: {last}; {self.said()}")

    def said(self):
        return Path(self.log).read_text(errors="replace")[-300:].strip()

    def stop(self):
        self.process.kill()
        self.process.wait()


def shown(client):
    """The rows of every catalog query, or its error."""
    out = []
    for sql in SHOWN:
        r = client.query(sql).results[-1]
        out.append([str(r.error.get("M"))] if r.error else sorted(map(str, r.rows)))
    return out


def reopen(server, why):
    """Opens a copy of the data directory. Returns what is wrong with it."""
    copy = server.data + "c"
    shutil.rmtree(copy, ignore_errors=True)
    # The server stands still meanwhile, so that the copy is what a crash leaves.
    os.kill(server.process.pid, signal.SIGSTOP)
    try:
        subprocess.run(["cp", "-r", server.data, copy], check=True)
    finally:
        os.kill(server.process.pid, signal.SIGCONT)
    second = Server(copy)
    try:
        client = second.connect()
        try:
            after = shown(client)
        finally:
            client.close()
        said = second.said()
        if "offline" in said or "cannot open" in said:
            return f"REOPEN after {why[:150]!r}: {said}"
        client = server.connect()
        try:
            before = shown(client)
        finally:
            client.close()
        for sql, a, b in zip(SHOWN, before, after):
            if a != b:
                gone, new = [x for x in a if x not in b], [x for x in b if x not in a]
                return f"CHANGED after {why[:150]!r}: {sql[:60]!r}: before {gone[:2]} after {new[:2]}"
        return None
    except (RuntimeError, OSError, pgclient.ProtocolError, pgclient.ServerError) as e:
        return f"REOPEN after {why[:150]!r}: {e}"
    finally:
        second.stop()
        shutil.rmtree(copy, ignore_errors=True)


def regress_statements(path):
    spec = importlib.util.spec_from_file_location("regress", TESTS / "regress/run.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return [x[0] for x in module.statements(Path(path)) if x[2] is None]


def follow(server, statements, wrong, count):
    client, dirty = server.connect(), None
    for st in statements:
        if st.connect:
            try:
                other = server.connect(st.connect[0], st.connect[1] or "rattledb")
            except (RuntimeError, pgclient.ServerError):
                continue
            client.close()
            client = other
            continue
        low = re.sub(r"--[^\n]*", "", st.sql.lower()).strip()
        if dirty and low.startswith("drop") and client.query("select 1").status == "I":
            count["reopens"] += 1
            problem, dirty = reopen(server, dirty), None
            if problem:
                wrong.append(problem)
                return
        if low.startswith("copy") and re.search(r"\b(stdin|stdout)\b", low):
            continue
        reply = client.query(st.sql)
        if any(r.error for r in reply.results) or reply.status != "I" or not low.startswith(CHANGES):
            continue
        dirty = st.sql
        if low.startswith(DEFINES):
            count["reloads"] += 1
            error = client.query(RELOAD).results[-1].error
            if error and error.get("C") not in UNRELATED:
                wrong.append(f"RELOAD after #{st.index} {st.sql[:200]!r}: {error.get('C')} {error.get('M')}")
                return
    if dirty:
        count["reopens"] += 1
        problem = reopen(server, dirty)
        if problem:
            wrong.append(problem)


def case(job):
    kind, path, base = job
    wrong, count = [], collections.Counter()
    data = f"{base}/{Path(path).parent.name}-{Path(path).stem}"
    statements = regress_statements(path) if kind == "regress" else run.parse_case(path)
    server = Server(data)
    try:
        follow(server, statements, wrong, count)
    except (RuntimeError, OSError, pgclient.ProtocolError, pgclient.ServerError) as e:
        wrong.append(f"{type(e).__name__} {e}")
    finally:
        server.stop()
        shutil.rmtree(data, ignore_errors=True)
    return [f"FAIL {Path(path).name}: {x}" for x in wrong], count


EXTENSIONS = """citext hstore ltree pg_trgm btree_gin btree_gist intarray cube earthdistance uuid-ossp pgcrypto tablefunc
    bloom fuzzystrmatch unaccent seg isn lo tcn""".split()
SETUP = """create type en as enum ('a', 'b')
create type co as (x int, y text)
create domain dm as int check (value > 0)
create domain dn as text
create type rg as range (subtype = float8)
create table tb(a int, b oid, c regclass)
create function mydom(int, int) returns bool language sql immutable as 'select $1 = $2'
create operator === (leftarg = int, rightarg = int, procedure = mydom)
create schema os
create operator os.@@@ (leftarg = int, rightarg = int, procedure = mydom)
create operator !!! (rightarg = int, procedure = int4abs)"""
# Each definition of g1 and how it is dropped. T is the type.
OF_TYPE = [(k, *v.split(" | ")) for k, v in {
    "column": "create table g1(a int, b T) | drop table g1",
    "default": "create table g1(a int, b T default null::T) | drop table g1",
    "check": "create table g1(a int, b T, check (b is distinct from null::T)) | drop table g1",
    "cast to": "create table g1(a text, check (a::T is not null)) | drop table g1",
    "argument": "create function g1(a int, b T default null) returns int language sql as 'select 1' | drop function g1(int, T)",
    "result": "create function g1() returns T language plpgsql as 'begin return null; end' | drop function g1",
    "set": "create function g1() returns setof T language plpgsql as 'begin return; end' | drop function g1",
    "table result": "create function g1() returns table(a int, b T) language plpgsql as 'begin return; end' | drop function g1",
    "body": "create function g1(a T) returns bool language sql begin atomic select a is null or a::text is null; end | drop function g1(T)",
    "procedure": "create procedure g1(inout a T) language plpgsql as 'begin end' | drop procedure g1(T)",
    "composite": "create type g1 as (a int, b T) | drop type g1",
    "domain": "create domain g1 as T | drop domain g1",
    "domain check": "create domain g1 as T check (value::text <> 'q') | drop domain g1",
    "range": "create type g1 as range (subtype = T) | drop type g1",
    "view": "create view g1 as select null::T as x, coalesce(null::T) y | drop view g1",
    "values": "create view g1 as select * from (values (null::T)) v(x) | drop view g1",
    "aggregate": "create aggregate g1(T) (sfunc = array_append, stype = T[], initcond = '{}') | drop aggregate g1(T)",
    "any aggregate": "create aggregate g1(T) (sfunc = int8inc_any, stype = int8, initcond = '0') | drop aggregate g1(T)",
    "partitioned": "create table g1(b T) partition by list (b) | drop table g1",
    "added column": "alter table tb add g1 T | alter table tb drop g1",
}.items()]
OF_COLUMN = [(k, *v.split(" | ")) for k, v in {
    "index": "create index g1 on gk(b) | drop index g1",
    "hash index": "create index g1 on gk using hash (b) | drop index g1",
    "index expression": "create index g1 on gk((b is null)) | drop index g1",
    "index predicate": "create index g1 on gk(a) where b is not null | drop index g1",
    "policy": "create policy g1 on gk using (b is not null) | drop policy g1 on gk",
    "row type": "create function g1(x gk) returns gk language sql as 'select x' | drop function g1",
    "generated": "alter table gk add g1 bool generated always as (b is null) stored | alter table gk drop g1",
    "statistics": "create statistics g1 on (b is null), a from gk | drop statistics g1",
    "materialized view": "create materialized view g1 as select b from gk | drop materialized view g1",
    "like": "create table g1(like gk including all) | drop table g1",
    "inherited": "create table g1() inherits (gk) | drop table g1",
}.items()]
OF_FUNCTION = [(k, *v.split(" | ")) for k, v in {
    "cast": "create cast (T as bool) with function gf(T) | drop cast (T as bool)",
    "operator": "create operator @#@ (rightarg = T, procedure = gf) | drop operator @#@ (none, T)",
    "comment": "comment on function gf(T) is 'x' | comment on function gf(T) is null",
    "grant": "grant execute on function gf(T) to public | revoke execute on function gf(T) from public",
}.items()]
# E is the operator's expression.
OF_OPERATOR = [(k, *v.split(" | ")) for k, v in {
    "check": "create table g1(a int, check ((E) is null)) | drop table g1",
    "default": "create table g1(a int, b bool default ((E) is null)) | drop table g1",
    "generated": "create table g1(a int, b bool generated always as ((E) is null) stored) | drop table g1",
    "domain": "create domain g1 as int check ((E) is null) | drop domain g1",
    "view": "create view g1 as select E as x | drop view g1",
    "body": "create function g1() returns bool language sql begin atomic select (E) is null; end | drop function g1",
    "argument": "create function g1(a bool default ((E) is null)) returns bool language sql as 'select a' | drop function g1",
    "index predicate": "create index g1 on tb(a) where (E) is null | drop index g1",
    "index expression": "create index g1 on tb(((E) is null)) | drop index g1",
    "policy": "create policy g1 on tb using ((E) is null) | drop policy g1 on tb",
}.items()]


class Grid:
    """Tries definitions one after another on one database."""

    def __init__(self, base):
        self.base, self.wrong, self.tried, self.server, self.round = base, [], collections.Counter(), None, 0
        self.fresh()

    def fresh(self):
        self.close()
        self.round += 1
        self.server = Server(f"{self.base}/grid{self.round}")
        self.client = self.server.connect()
        for name in EXTENSIONS:
            self.refused(f'create extension "{name}"')
        for sql in SETUP.splitlines():
            error = self.refused(sql) or self.refused(RELOAD)
            if error:
                raise SystemExit(f"FAIL setup {sql!r}: {error}")

    def close(self):
        if self.server:
            self.client.close()
            self.server.stop()
            shutil.rmtree(self.server.data, ignore_errors=True)

    def refused(self, sql):
        return next((r.error.get("M") for r in self.client.query(sql).results if r.error), None)

    def rows(self, sql):
        return self.client.query(sql).results[-1].rows

    def check(self, kind, create, drop):
        if self.refused(create):
            self.tried["refused"] += 1  # by the statement itself, which is fine
            return
        self.tried["definitions"] += 1
        error = self.refused(RELOAD)
        if error:
            self.wrong.append(f"FAIL {kind}: {create!r}: {error}")
        lost = self.refused(drop)
        if lost:
            self.wrong.append(f"FAIL {kind}: {create!r}, then {drop!r}: {lost}")
        if error or lost:
            self.fresh()

    def types(self):
        names = [r[0] for r in self.rows(
            "select format_type(oid, null) from pg_type where typtype in ('b', 'd', 'e', 'r', 'm', 'c') and typname <> 'tb' "
            "and (typtype <> 'c' or oid > 15000) and typname not like '\\_%' order by oid")]
        for one in dict.fromkeys(names + ['"char"']):
            for name in (one, one + "[]"):
                fill = lambda rows: [(f"{kind} of {name}", c.replace("T", name), d.replace("T", name)) for kind, c, d in rows]
                for row in fill(OF_TYPE):
                    self.check(*row)
                for make, rows, drop in (
                        (f"create table gk(a int, b {name})", OF_COLUMN, "drop table gk"),
                        (f"create function gf(a {name}) returns bool language plpgsql immutable as 'begin return true; end'",
                         OF_FUNCTION, f"drop function gf({name})")):
                    for row in fill(rows):
                        # A failure starts with a new database.
                        if self.refused(make) in (None, 'relation "gk" already exists',
                                                  'function "gf" already exists with same argument types'):
                            self.check(*row)
                    self.refused(drop)

    def operators(self):
        for name, kind, left, right, schema in self.rows(
                "select oprname, oprkind, format_type(oprleft, null), format_type(oprright, null), n.nspname "
                "from pg_operator o join pg_namespace n on n.oid = oprnamespace where oprcode <> 0"):
            for spelled in (name, f"operator({schema}.{name})"):
                e = f"{spelled} null::{right}" if kind == "l" else f"null::{left} {spelled} null::{right}"
                for what, c, d in OF_OPERATOR if spelled == name else OF_OPERATOR[:1]:
                    self.check(f"{what} with {name}", re.sub(r"\bE\b", lambda _: e, c), d)
            if kind == "b":
                self.check(f"any with {name}", f"create table g1(a int, check ((null::{left} {name} any (null::{right}[])) is null))",
                           "drop table g1")


def main():
    kind = sys.argv[1]
    start, base = time.time(), tempfile.mkdtemp(prefix="reopen.", dir=os.environ.get("TEST_TMPDIR"))
    try:
        if kind in ("types", "operators"):
            grid = Grid(base)
            try:
                getattr(grid, kind)()
            finally:
                grid.close()
            wrong, count = grid.wrong, grid.tried
        else:
            folder = "regress/sql/*" if kind == "regress" else "e2e/cases"
            files = sys.argv[2:] or sorted(glob.glob(f"{TESTS}/{folder}/*.sql"))
            wrong, count = [], collections.Counter(files=len(files))
            with multiprocessing.Pool(4) as pool:
                for lines, n in pool.imap_unordered(case, [(kind, f, base) for f in files]):
                    wrong += lines
                    count += n
        for line in wrong:
            print(line)
        print(f"{kind}: {len(wrong)} wrong,", ", ".join(f"{n} {what}" for what, n in count.items()), f"in {time.time() - start:.0f}s")
        return 1 if wrong else 0
    finally:
        shutil.rmtree(base, ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main())
