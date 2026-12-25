"""Kill the server while sessions change the schema, with small and large definitions.

TEST_TMPDIR=... python3 -B tests/crash/definitions.py [rounds]

Four sessions each own a schema. A transaction replaces, drops or creates up
to three objects in it, whose definitions take one to twelve rows of the
system heap. After each kill every schema must be exactly as the last
answered COMMIT left it, or as a COMMIT that got no answer would have.
"""
from concurrent.futures import ThreadPoolExecutor
import os
from pathlib import Path
import random
import signal
import sys
import tempfile
import time

from server import connect, pgclient, query, server

CLIENTS = 4
OBJECTS = 6
SIZES = [10, 500, 7900, 8100, 8200, 16500, 70000, 90000]
LOST = (OSError, pgclient.ProtocolError)


def text(stamp, size):
    return f"{stamp}:" + "x" * size


def drop(k, old):
    return {"function": f"drop function o{k}()", "view": f"drop view o{k}", "table": f"drop table o{k}"}[old[0]]


def create(k, new):
    """The statements that make one object, with what hangs on it."""
    kind, stamp, size = new
    value = text(stamp, size)
    if kind == "function":
        return [f"create or replace function o{k}() returns text language sql as $$select '{value}'::text$$",
                f"comment on function o{k}() is '{stamp}'", f"revoke execute on function o{k}() from public"]
    if kind == "view":
        return [f"create or replace view o{k} as select '{value}'::text as a",
                f"comment on view o{k} is '{stamp}'", f"grant select on o{k} to crash_reader"]
    return [f"create table o{k}(id int primary key, a text default '{value}')", f"insert into o{k} values(1,'1')",
            f"create trigger t before update on o{k} for each row execute function public.crash_keep()",
            f"grant select on o{k} to crash_reader", f"comment on table o{k} is '{stamp}'"]


def change(state, stamp, rng):
    """The statements of one transaction, and the state that it leaves."""
    new, sql = dict(state), []
    for k in rng.sample(range(OBJECTS), rng.randint(1, 3)):
        old = new.pop(k, None)
        if old and rng.random() < .25:
            sql.append(drop(k, old))
            continue
        made = (rng.choice(["function", "view", "table"]), stamp, rng.choice(SIZES))
        if old and (old[0] != made[0] or made[0] == "table"):
            sql.append(drop(k, old))
        sql += create(k, made)
        new[k] = made
    return sql, new


def ran(c, sql):
    """Whether the statement went on in its transaction. Of two transactions
    that made objects and then need the serialized path, one is a deadlock."""
    result = c.query(sql)
    failed = [r.error for r in result if r.error]
    assert all(e["C"] in ("40P01", "25P02") for e in failed), (sql[:180], failed)
    assert result.status == ("E" if failed else "T"), (sql[:180], result.status)
    return not failed


def session(n, state, stamps, seed):
    """Change the schema until the server is gone. Returns the states that are allowed."""
    rng, done = random.Random(seed), 0
    allowed = [state]
    try:
        with connect() as c:
            query(c, f"set search_path = s{n}")
            while True:
                stamps[n] += 1
                sql, new = change(allowed[0], stamps[n], rng)
                if len(sql) == 1 and rng.random() < .5:
                    allowed.append(new)
                    query(c, sql[0])
                else:
                    query(c, "begin", "T")
                    if not all([ran(c, one) for one in sql]) or rng.random() < .2:
                        query(c, "rollback")
                        continue
                    allowed.append(new)
                    query(c, "commit")
                allowed = [new]
                done += 1
    except LOST:
        return allowed, done


def found(c, n):
    """What the schema holds, with each value read through its object."""
    query(c, f"set search_path = s{n}")
    names = query(c, f"""select relname, case relkind when 'v' then 'view' else 'table' end from pg_class
                         where relnamespace = 's{n}'::regnamespace and relkind in ('r','v')
                         union all select proname, 'function' from pg_proc where pronamespace = 's{n}'::regnamespace""").rows
    state = {}
    for name, kind in names:
        # A row can't hold the largest defaults, so a table's is read from the catalog.
        value = query(c, {"function": f"select {name}()", "view": f"select a from {name}",
                          "table": f"select split_part(pg_get_expr(adbin, adrelid), chr(39), 2) from pg_attrdef"
                                   f" where adrelid = '{name}'::regclass"}[kind]).rows
        assert len(value) == 1, (n, name, kind, len(value))
        stamp, rest = value[0][0].split(":")
        assert rest == "x" * len(rest), (n, name, kind)
        if kind == "table":
            query(c, f"begin; insert into {name} values(2,'1')", "T")
            assert query(c, f"select count(distinct a) from {name}", "T").rows == [["1"]], (n, name)
            query(c, "rollback")
        object = f"'{name}()'::regprocedure, 'pg_proc'" if kind == "function" else f"'{name}'::regclass, 'pg_class'"
        note = query(c, f"select obj_description({object})").rows
        assert note == [[stamp]], (n, name, note, stamp)
        allowed = (f"has_function_privilege('crash_reader','{name}()','execute')" if kind == "function"
                   else f"has_table_privilege('crash_reader','{name}','select')")
        assert query(c, "select " + allowed).rows == [["f" if kind == "function" else "t"]], (n, name)
        if kind == "table":
            assert query(c, f"select count(*) from pg_trigger where tgrelid = '{name}'::regclass").rows == [["1"]], (n, name)
        k = int(name[1:])
        assert k not in state, (n, name)
        state[k] = (kind, int(stamp), len(rest))
    return state


def run(root, rounds):
    states, stamps = [{} for _ in range(CLIENTS)], [0] * CLIENTS
    seed = int(os.environ.get("RATTLEDB_SEED", random.randrange(1 << 30)))
    print("seed", seed, flush=True)
    rng = random.Random(seed)
    total = unanswered = kept = 0
    with server(root), connect() as c:
        query(c, "create role crash_reader")
        query(c, "create function public.crash_keep() returns trigger language plpgsql as $$begin return new; end$$")
        for n in range(CLIENTS):
            query(c, f"create schema s{n}")
    with ThreadPoolExecutor(CLIENTS) as pool:
        for _ in range(rounds):
            with server(root) as proc:
                work = [pool.submit(session, n, states[n], stamps, rng.random()) for n in range(CLIENTS)]
                time.sleep(rng.uniform(.1, 1.2))
                early = [w for w in work if w.done()]
                proc.send_signal(signal.SIGKILL)
                proc.wait()
                results = [w.result() for w in work]
                assert not early, "a session ended before the kill"
            with server(root), connect() as c:
                for n, (allowed, done) in enumerate(results):
                    total += done
                    now = found(c, n)
                    assert now in allowed, (n, now, allowed)
                    if len(allowed) == 2:
                        unanswered += 1
                        kept += now == allowed[1]
                    states[n] = now
    print(f"{rounds} kills, {total} schema transactions, {unanswered} commits without an answer, {kept} of them kept")
    assert total > rounds


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(dir=os.environ["TEST_TMPDIR"], prefix="rattledb-port-") as tmp:
        run(Path(tmp), int(sys.argv[1]) if len(sys.argv) > 1 else 20)
