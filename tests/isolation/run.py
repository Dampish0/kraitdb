"""Replay named, ordered cross-session steps. Record only on PostgreSQL 17.

Use a disposable cluster. A step that would wait for a future client
packet fails by socket timeout. Portal steps retain exact DataRow frames.
"""
import argparse
from contextlib import ExitStack
import json
from pathlib import Path
import sys

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / "e2e"))
import pgclient
from protocol import parse, bind, execute, sync, transcript

PAIR = "select k,v from iso_pair order by k"
TOTAL = "select sum(v) from iso_pair"
RR = "begin isolation level repeatable read"
SETUP = """
create table iso_pair(k int primary key, v int, payload text);
create index iso_value on iso_pair(v);
create sequence iso_counter;
create table iso_child(k int references iso_pair(k));
create function iso_move() returns integer language plpgsql as $$
begin update iso_pair set v=v-10 where k=1; return 30; end $$;
create function iso_total() returns bigint language sql stable as 'select sum(v) from iso_pair';
create role iso_reader;
grant select on iso_pair to iso_reader;
alter table iso_pair enable row level security;
create policy iso_positive on iso_pair using (v > 0);
create policy iso_even on iso_pair as restrictive using (k < 10)
"""
CLEAN = ("drop function iso_total(); drop function iso_move(); drop table iso_child; "
         "drop table iso_pair; drop sequence iso_counter; drop role iso_reader")
RESET = "delete from iso_pair; insert into iso_pair values (1,40,'a'),(2,60,'b'),(11,-99,'hidden')"
VISIBLE = "select k,v from iso_pair where k<10 order by k"
BALANCE = "select sum(v) from iso_pair where k<10"

# Every permutation reads in the gap between the two changes, after
# both changes but before the decision, and again from both cuts.
WRITES = {
    "transfer": ("update iso_pair set v=30 where k=1", "update iso_pair set v=70 where k=2"),
    "motion": ("update iso_pair set k=3,v=30 where k=1", "update iso_pair set k=4,v=70 where k=2"),
    "reuse": ("delete from iso_pair where k=1", "insert into iso_pair values(1,30,'x'); update iso_pair set v=70 where k=2"),
    "rewind": ("savepoint s; update iso_pair set v=700 where k=1",
               "rollback to s; update iso_pair set v=35 where k=1; update iso_pair set v=65 where k=2"),
    "grow": ("update iso_pair set v=30,payload=repeat('a',5100) where k=1",
             "update iso_pair set v=70,payload=repeat('b',5100) where k=2"),
}
READS = {
    "heap": VISIBLE,
    "point": "select k,v from iso_pair where k in (1,2,3,4) order by k",
    "secondary": "select v,k from iso_pair where v>=0 order by v desc",
    "join": "select a.v,b.v,a.v+b.v from iso_pair a join iso_pair b on b.k=a.k+1",
    "subplan": "select v,(select sum(v) from iso_pair where k<10) from iso_pair where k<10 order by v",
    "call": "select iso_total()",
    "nested_policy": "select iso_total(),v from iso_pair order by v",
    "portal": VISIBLE,
    "gc": BALANCE,
}


def schedules():
    for write, (first, second) in WRITES.items():
        for read, probe in READS.items():
            steps = []
            if read == "nested_policy":
                steps += [("r", "set role iso_reader"), ("s", "set role iso_reader")]
            steps += [("r", "begin"), ("s", RR), ("w", "begin"), ("w", first),
                      ("r", probe), ("s", probe), ("r", BALANCE)]
            if read == "portal":
                steps += [("r", "@open"), ("s", "@open")]
            steps += [("w", second), ("s", BALANCE), ("r", probe), ("w", "commit")]
            if read == "gc":
                steps += [("w", "update iso_pair set v=v+1 where k<10; update iso_pair set v=v-1 where k<10"),
                          ("w", "vacuum iso_pair")]
            if read == "portal":
                steps += [("r", VISIBLE), ("w", "vacuum iso_pair"),
                          ("r", "@resume"), ("s", "@resume")]
            steps += [("r", probe), ("s", probe), ("r", BALANCE), ("s", BALANCE),
                      ("r", "commit"), ("s", "commit"), ("s", VISIBLE)]
            yield write + "/" + read, steps

    for level, begin in [("rc", "begin"), ("rr", RR), ("ru", "begin isolation level read uncommitted")]:
        for anomaly, change in [("phantom", "insert into iso_pair values(5,9,'new')"),
                                ("lost_row", "delete from iso_pair where k=2"),
                                ("nonrepeatable", "update iso_pair set v=42 where k=1")]:
            yield level + "/" + anomaly, [("r", begin), ("r", PAIR), ("w", change),
                                         ("r", PAIR), ("r", "commit")]
        yield level + "/first_read", [("r", begin), ("w", "update iso_pair set v=41 where k=1"),
                                       ("r", PAIR), ("r", "rollback")]
        yield level + "/own", [("r", begin), ("r", "savepoint x"), ("r", PAIR),
                                ("r", "update iso_pair set v=v+1 where k=1"), ("r", PAIR),
                                ("s", PAIR), ("r", "rollback to x"), ("r", PAIR), ("r", "commit")]
        yield level + "/conflict", [("r", begin), ("r", PAIR), ("w", "update iso_pair set v=42 where k=1"),
                                     ("r", "update iso_pair set v=v+1 where k=1 returning v"), ("r", "rollback")]
    yield "call_writes", [("r", RR), ("w", "begin"), ("w", "select iso_move()"),
                          ("r", VISIBLE), ("w", "update iso_pair set v=v+10 where k=2"),
                          ("w", "commit"), ("r", VISIBLE), ("s", VISIBLE), ("r", "commit")]
    yield "fk_own_parent", [("w", "begin"), ("w", "insert into iso_pair values(3,10,'new')"),
                            ("w", "insert into iso_child values(3)"), ("r", "select * from iso_child"),
                            ("w", "select v from iso_pair join iso_child using(k)"), ("w", "rollback"),
                            ("r", "select count(*) from iso_child")]
    yield "sequence_abort", [("r", RR), ("r", "select last_value from iso_counter"),
                             ("w", "begin"), ("w", "select nextval('iso_counter')"),
                             ("w", "select nextval('iso_counter')"), ("r", "select last_value from iso_counter"),
                             ("w", "rollback"), ("r", "select last_value from iso_counter"), ("r", "commit")]
    yield "prepared", [("r", "prepare cut as select k,v from iso_pair where k<10 order by k"),
                       ("w", "begin"), ("w", "delete from iso_pair"), ("r", "execute cut"),
                       ("w", "commit"), ("r", "execute cut")]
    yield "abort", [("w", "begin"), ("w", "delete from iso_pair"), ("r", TOTAL),
                    ("w", "rollback"), ("r", TOTAL)]
    yield "disconnect", [("w", "begin"), ("w", "delete from iso_pair"), ("w", "@disconnect"), ("r", PAIR)]
    yield "set", [("r", "begin"), ("r", "set transaction isolation level repeatable read"),
                  ("r", PAIR), ("s", "delete from iso_pair"), ("r", PAIR), ("r", "commit")]
    yield "error_mark", [("r", RR), ("r", "savepoint x"), ("r", PAIR), ("r", "select 1/0"),
                         ("r", "rollback to x"), ("w", "delete from iso_pair"), ("r", PAIR), ("r", "commit")]


def run(conn, sql):
    if sql == "@disconnect":
        conn.sock.close()
        return "closed"
    if sql in ("@open", "@resume"):
        frames = [parse(VISIBLE), bind(portal="p"), execute("p", 1)] if sql == "@open" else [execute("p")]
        result = list(transcript(conn, frames + [sync]))
        assert not any(line.startswith("E ") for line in result), result
        return result
    result = conn.query(sql)
    rows = []
    for r in result:
        if r.error:
            assert r.error["C"] in ("40001", "22012"), (sql, r.error)
            rows.append(r.error["C"])
        else:
            rows.append(r.rows if r.columns else r.tag)
    if sql == BALANCE:
        assert rows == [[["100"]]], rows
    return [result.status, rows]


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--port", type=int, required=True)
    parser.add_argument("--record", action="store_true")
    args = parser.parse_args()
    path = HERE / "expected.jsonl"
    expected = {} if args.record else dict(json.loads(line) for line in path.read_text().splitlines())
    actual = {}
    connect = lambda: pgclient.connect("127.0.0.1", args.port, timeout=3)
    with connect() as admin:
        version = admin.parameters["server_version"]
        if args.record and ("Krait" in version or not version.startswith("17.")):
            parser.error("record only on PostgreSQL 17")
        run(admin, SETUP)
        try:
            for name, steps in schedules():
                run(admin, RESET)
                with ExitStack() as stack:
                    sessions = {n: stack.enter_context(connect()) for n in "rsw"}
                    results = []
                    for i, (n, sql) in enumerate(steps):
                        try:
                            result = run(sessions[n], sql)
                            if not args.record:
                                assert result == expected[name][i], (expected[name][i], result)
                        except Exception as exc:
                            raise AssertionError((name, i, n, sql, str(exc))) from exc
                        results.append(result)
                    actual[name] = results
        finally:
            run(admin, CLEAN)
    if args.record:
        path.write_text("".join(json.dumps(item, separators=(",", ":")) + "\n" for item in actual.items()),
                        encoding="utf8", newline="\n")
    else:
        assert actual == expected
    print(len(actual), "schedules", sum(map(len, actual.values())), "steps",
          "recorded" if args.record else "passed", version)


if __name__ == "__main__":
    main()
