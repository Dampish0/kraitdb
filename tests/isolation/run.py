"""Replay named, ordered cross-session steps. Record only on PostgreSQL 17.

Use a disposable cluster. A step that would wait for a future client
packet fails by socket timeout. Portal steps retain exact DataRow frames.
"""
import argparse
from concurrent.futures import ThreadPoolExecutor
import time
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
create table iso_defer(k int references iso_pair(k) deferrable initially deferred);
create function iso_move() returns integer language plpgsql as $$
begin update iso_pair set v=v-10 where k=1; return 30; end $$;
create function iso_total() returns bigint language sql stable as 'select sum(v) from iso_pair';
create role iso_reader;
grant select on iso_pair to iso_reader;
alter table iso_pair enable row level security;
create policy iso_positive on iso_pair using (v > 0);
create policy iso_even on iso_pair as restrictive using (k < 10);
create sequence iso_seq;
create table iso_serial(id serial primary key, v int);
create table iso_ident(id int generated always as identity primary key, v int);
create extension if not exists btree_gist;
create table iso_room(room int, during int4range, exclude using gist (room with =, during with &&));
create table iso_hash(k int, exclude using hash (k with =));
create table iso_late(r int4range, exclude using gist (r with &&) deferrable initially deferred);
create table iso_a(k int primary key, v int);
create table iso_b(k int primary key, v int);
create table iso_c(k int primary key, v int);
create view iso_view as select k, v as amount from iso_a where v < 100;
create table iso_part(k int primary key, v int) partition by range (k);
create table iso_part1 partition of iso_part for values from (0) to (10);
create table iso_part2 partition of iso_part for values from (10) to (20);
create view iso_over as select k, v from iso_part where v < 100;
create table iso_trig(k int primary key, v int);
create function iso_bump() returns trigger language plpgsql as $$ begin new.v := new.v + 1; return new; end $$;
create trigger iso_bump before update on iso_trig for each row execute function iso_bump();
create table iso_log(k int, op text, by text, calm int, v int);
create table iso_fire(k int primary key, v int);
create function iso_calm() returns int language plpgsql stable as $$
begin perform pg_advisory_xact_lock_shared(4243,1); return (select v from iso_a where k=1); end $$;
create function iso_note() returns trigger language plpgsql as $$ declare c int; n int; begin
c := iso_calm(); select v into n from iso_a where k=1;
insert into iso_log values (coalesce(new.k,old.k),tg_op,tg_name,c,n); return null; end $$;
create trigger iso_row after insert or update or delete on iso_fire for each row execute function iso_note();
create table iso_parent(k int primary key, v int);
create table iso_cascade(id int primary key, k int references iso_parent on delete cascade on update cascade, v int);
create table iso_null(id int primary key, k int references iso_parent on delete set null on update set null, v int);
create trigger iso_row after update or delete on iso_cascade for each row execute function iso_note();
create table iso_end(k int primary key, v int);
create function iso_finish() returns trigger language plpgsql as $$ declare c int; n int; begin
c := iso_calm(); if new.v > 0 then update iso_a set v=v+new.v where k=1; end if;
select v into n from iso_a where k=1;
insert into iso_log values (new.k,tg_op,(select count(*) from iso_log)::text,c,n); return null; end $$;
create constraint trigger iso_end after insert on iso_end initially deferred for each row execute function iso_finish()
"""
CLEAN = ("drop table iso_end; drop function iso_finish(); drop table iso_cascade; drop table iso_null; drop table iso_parent; drop table iso_fire; drop table iso_log; "
         "drop function iso_note(); drop function iso_calm(); drop view iso_view; drop view iso_over; drop table iso_part; drop table iso_trig; drop function iso_bump(); drop function iso_total(); drop function iso_move(); drop table iso_child; drop table iso_defer; "
         "drop table iso_pair; drop sequence iso_counter; drop role iso_reader; drop sequence iso_seq; "
         "drop table iso_serial; drop table iso_ident; drop table iso_room; drop table iso_hash; drop table iso_late; "
         "drop table iso_a; drop table iso_b; drop table iso_c")
RESET = ("delete from iso_end; delete from iso_room; delete from iso_hash; delete from iso_late; insert into iso_room values (9,'[1,3)'); "
         "delete from iso_cascade; delete from iso_null; delete from iso_parent; delete from iso_fire; "
         "delete from iso_defer; delete from iso_child; delete from iso_pair; "
         "insert into iso_pair values (1,40,'a'),(2,60,'b'),(11,-99,'hidden'); "
         "delete from iso_a; delete from iso_b; delete from iso_c; "
         "delete from iso_part; delete from iso_trig; insert into iso_part values (1,40),(11,40); insert into iso_trig values (1,40); "
         "insert into iso_a values (1,40); insert into iso_b values (1,60); insert into iso_c values (1,50); "
         "insert into iso_parent values (1,1),(2,2),(3,3); insert into iso_cascade values (1,1,10),(2,2,20); "
         "insert into iso_null values (1,1,10),(2,2,20); insert into iso_fire values (1,1),(2,2); delete from iso_log")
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


def joined_locks():
    """Row locks over outer joins, subqueries and views."""
    held = [("s", "select v from iso_a for update skip locked"), ("s", "select v from iso_b for update skip locked")]
    probes = {
        "left": "select a.v,b.v from iso_a a left join iso_b b on b.k=a.k and b.v<a.v+50 where a.v<100 for update of a",
        "right": "select a.v,b.v from iso_b b right join iso_a a on b.k=a.k and b.v<a.v+50 where a.v<100 for update of a",
        "reduced": "select a.v,b.v from iso_b b left join iso_a a on b.k=a.k and b.v<a.v+50 where a.v<100 for update",
        "nested": "select a.v,b.v,c.v from iso_c c join (iso_a a left join iso_b b on b.k=a.k and b.v<a.v+50) on a.k=c.k for update of a",
        "derived": "select b.v,s.w from iso_b b join (select k,v+1 as w from iso_a where v<100) s on s.k=b.k for update",
        "derived_left": "select s.w,b.v from (select k,v+1 as w from iso_a where v<100) s left join iso_b b on b.v<s.w+50 for update of s",
        "view": "select amount,b.v from iso_view x left join iso_b b on b.k=x.k for update of x",
        "limited": "select s.v from (select v from iso_a where v<100 order by v limit 1) s for update",
        "grouped": "select a.v,s.n from iso_a a join (select k,count(*) n from iso_b group by k) s on s.k=a.k where a.v<100 for update of a",
        "lateral": "select a.v,s.v from iso_a a cross join lateral (select b.v from iso_b b where b.v<a.v+50) s for update",
        "values": "select a.v,x from iso_a a join (values (1,7)) t(k,x) on t.k=a.k where a.v<100 for update",
    }
    changes = {"kept": "update iso_a set v=41 where k=1", "unmatched": "update iso_a set v=5 where k=1",
               "dropped": "update iso_a set v=500 where k=1", "deleted": "delete from iso_a where k=1"}
    for name, probe in probes.items():
        yield f"joined/{name}/held", [("r", "begin"), ("r", probe), *held, ("r", "rollback")]
        for label, change in changes.items():
            yield f"joined/{name}/{label}", [("w", "begin"), ("w", change), ("r", "begin"), ("r", "@wait " + probe),
                                             ("w", "commit"), ("r", "@drain"), *held, ("r", "rollback")]
        yield f"joined/{name}/repeatable", [("r", RR), ("r", "select v from iso_a"), ("w", changes["kept"]), ("r", probe),
                                            ("r", "rollback")]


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


    row = "select k from iso_pair where k=1 for "
    modes = ["key share", "share", "no key update", "update"]
    for first in modes:
        for second in modes:
            yield f"matrix/{first}/{second}", [
                ("r", "begin"), ("r", row + first), ("s", row + second + " nowait"),
                ("s", row + second + " skip locked"), ("r", "rollback")]
    change = "update iso_pair set v=v+1 where k=1"
    other = "update iso_pair set v=v+1 where k=2"
    for level in ("begin", RR):
        yield "disjoint/" + level, [("r", level), ("s", level), ("s", PAIR), ("r", change),
            ("s", other), ("w", PAIR), ("s", "commit"), ("r", PAIR), ("r", "commit"), ("w", PAIR)]
        for label, probe in [
            ("assign", change + " returning v"),
            ("filter", "delete from iso_pair where v=40 returning k"),
            ("lock", "select v from iso_pair where k=1 for update"),
            ("join", "select a.v,b.v from iso_pair a join iso_pair b on b.k=a.k+1 where a.k=1 for update of a"),
        ]:
            yield label + "/" + level, [("r", level), ("r", PAIR), ("w", "begin"), ("w", change),
                ("r", "@wait " + probe), ("w", "commit"), ("r", "@drain"), ("r", "rollback")]
    ins = "insert into iso_pair values(3,10,'x')"
    child = "insert into iso_child values(1)"
    delete = "delete from iso_pair where k=1"
    for decision in ("commit", "rollback"):
        yield "deferred/" + decision, [
            ("w", "begin"), ("w", delete), ("r", "begin"), ("r", "insert into iso_defer values(1)"),
            ("r", "@wait commit"), ("w", decision), ("r", "@drain"), ("s", "select k from iso_defer")]
        for label, first, second in [
            ("upsert", ins, ins + " on conflict(k) do update set v=iso_pair.v+1 returning v"),
            ("unique", ins, ins), ("fk-parent", delete, child), ("fk-child", child, delete),
            ("table", "lock table iso_pair in share mode", change),
            ("upgrade", row + "share", row + "update"),
            ("moving", "update iso_pair set payload=repeat('x',5200),v=99 where k=1", change+" returning v"),
            ("vanished", delete, change+" returning v"),
            ("fk-upgrade", "update iso_pair set payload='z' where k=1; " + delete, child),
            ("fk-rekey", "update iso_pair set payload='z' where k=1; update iso_pair set k=5 where k=1", child),
            ("fk-relock", "update iso_pair set payload='z' where k=1; " + row + "update", child),
        ]:
            yield label + "/" + decision, [("w", "begin"), ("w", first),
                ("r", "@wait " + second), ("w", decision), ("r", "@drain"), ("s", PAIR)]
    yield "fk-convert", [("w","begin"),("w","update iso_pair set payload='z' where k=1"),
        ("r","begin"),("r",child),("w","@wait "+delete),("r","commit"),("w","@drain"),
        ("w","rollback"),("s",PAIR),("s","select k from iso_child")]
    yield "skip/limit", [("r","begin"),("r",row+"update"),
        ("s","select k from iso_pair order by k limit 1 for update skip locked"),("r","rollback")]
    yield from joined_locks()
    yield "timeout", [("r","begin"),("r",change),("s","set lock_timeout='60ms'"),("s",change),("r","rollback")]
    yield "downgrade", [("r","begin"),("r",row+"share"),("r","savepoint x"),("r",row+"update"),
        ("r","rollback to x"),("s",row+"share nowait"),("s",row+"update nowait"),("r","rollback")]
    rooms = "select room, during from iso_room order by room, during"
    for decision in ("commit", "rollback"):
        for label, first, second, probe in [
            ("exclude-gist", "insert into iso_room values (1,'[1,5)')", "insert into iso_room values (1,'[3,8)')", rooms),
            ("exclude-hash", "insert into iso_hash values (1)", "insert into iso_hash values (1)", "select k from iso_hash"),
            ("exclude-move", "update iso_room set during='[20,30)' where room=9", "insert into iso_room values (9,'[25,26)')", rooms),
            ("exclude-delete", "delete from iso_room where room=9", "insert into iso_room values (9,'[2,4)')", rooms),
            ("exclude-vacate", "update iso_room set during='[20,30)' where room=9", "insert into iso_room values (9,'[1,2)')", rooms),
        ]:
            yield label + "/" + decision, [("w", "begin"), ("w", first),
                ("r", "@wait " + second), ("w", decision), ("r", "@drain"), ("s", probe)]
        yield "exclude-deferred/" + decision, [("w", "begin"), ("w", "insert into iso_late values ('[1,5)')"),
            ("r", "begin"), ("r", "insert into iso_late values ('[3,8)')"), ("r", "@wait commit"),
            ("w", decision), ("r", "@drain"), ("s", "select r from iso_late order by r")]
    yield "exclude-disjoint", [("w", "begin"), ("w", "insert into iso_room values (1,'[1,5)')"),
        ("r", "insert into iso_room values (1,'[5,8)')"), ("r", "insert into iso_room values (2,'[1,5)')"),
        ("r", "insert into iso_room values (9,'[3,4)')"), ("w", "commit"), ("s", rooms)]
    yield "exclude-own", [("r", "begin"), ("r", "insert into iso_room values (1,'[1,5)')"),
        ("r", "savepoint x"), ("r", "insert into iso_room values (1,'[2,3)')"), ("r", "rollback to x"),
        ("r", "insert into iso_room values (1,'[5,6)')"), ("s", "insert into iso_room values (2,'[1,9)')"),
        ("r", "commit"), ("s", rooms)]
    room = lambda r, span: f"insert into iso_room values ({r},'{span}')"
    # Two waiters on one owner proceed independently once it rolls back.
    yield "exclude-waiters", [("w", "begin"), ("w", room(1, "[1,10)")), ("r", "begin"),
        ("r", "@wait " + room(1, "[2,3)")), ("s", "begin"), ("s", "@wait " + room(1, "[5,6)")),
        ("w", "rollback"), ("r", "@drain"), ("s", "@drain"), ("r", "@wait " + room(1, "[5,7)")),
        ("s", "commit"), ("r", "@drain"), ("r", "rollback"), ("w", rooms)]
    yield "exclude-timeout", [("w", "begin"), ("w", room(1, "[1,5)")),
        ("s", "set lock_timeout='60ms'"), ("s", room(1, "[3,8)")), ("s", "reset lock_timeout"),
        ("s", "set statement_timeout='60ms'"), ("s", room(1, "[2,3)")), ("s", "reset statement_timeout"),
        ("w", "commit"), ("s", rooms)]
    yield "exclude-deadlock", [("r", "set deadlock_timeout='200ms'"), ("r", "begin"), ("s", "begin"),
        ("r", room(1, "[1,5)")), ("s", room(2, "[1,5)")), ("r", "@wait " + room(2, "[3,8)")),
        ("s", "@wait " + room(1, "[3,8)")), ("r", "@drain"), ("s", "@drain"), ("s", "commit"),
        ("r", "rollback"), ("w", rooms)]
    yield "exclude-savepoint", [("r", "begin"), ("r", room(1, "[0,1)")), ("r", "savepoint x"),
        ("r", room(1, "[1,5)")), ("s", "@wait " + room(1, "[3,8)")), ("r", "rollback to x"),
        ("s", "@drain"), ("r", room(1, "[20,21)")), ("r", "commit"), ("w", rooms)]
    yield "deadlock", [("r","set deadlock_timeout='200ms'"),("r","begin"),("s","begin"),
        ("r",change),("s",other),("r","@wait "+other),("s","@wait "+change),
        ("r","@drain"),("s","@drain"),("s","commit"),("r","rollback"),("w",PAIR)]
    yield from counters()
    yield from upserts()
    yield from merges()
    yield from writers()
    yield from layers()
    yield from fires()
    yield from finishes()
    yield from cascades()
    yield from cursors()
    yield from xids()
    yield from waits()
    yield from advisory()
    yield from soft_deadlocks()
    yield from late_parents()
    yield from notifications()
    yield from definitions()
    yield from open_definitions()
    yield from serializable()


def definitions():
    """New objects stay private until COMMIT, beside other sessions' work."""
    make = "create table iso_new(k int primary key, v serial)"
    other = "create table iso_new2(k int primary key, v text default 'x')"
    there = "select to_regclass('iso_new') is not null, to_regclass('iso_new2') is not null"
    row = "insert into iso_new values(1)"
    first, second = "update iso_pair set v=41 where k=1", "update iso_pair set v=59 where k=2"
    drop, drop_both = "drop table iso_new", "drop table iso_new, iso_new2"
    patient, quick = "set deadlock_timeout='10s'", "set deadlock_timeout='100ms'"
    for level in ("begin", RR):
        yield "define/disjoint/" + level, [("r", level), ("r", make), ("s", level), ("s", other), ("r", row),
            ("s", "insert into iso_new2 values(1)"), ("w", first), ("w", there), ("r", there), ("s", there),
            # Not to_regclass: PostgreSQL may answer it from a name cache older than the commit.
            ("r", "commit"), ("w", there), ("s", VISIBLE), ("s", "insert into iso_new2 values(2,'y')"),
            ("s", "commit"), ("w", "select * from iso_new, iso_new2 order by 3"), ("w", drop_both)]
        yield "define/writer/" + level, [("r", level), ("r", make), ("r", first), ("w", "begin"), ("w", second),
            ("w", "commit"), ("r", row), ("r", VISIBLE), ("r", "commit"), ("s", VISIBLE), ("s", drop)]
        yield "define/beside_writer/" + level, [("w", level), ("w", first), ("s", make), ("w", second), ("s", row),
            ("w", VISIBLE), ("w", "commit"), ("s", VISIBLE), ("s", drop)]
        yield "define/savepoint/" + level, [("r", level), ("r", "savepoint x"), ("r", make), ("r", row),
            ("r", "rollback to x"), ("r", there), ("s", other), ("r", "create table iso_new(a text)"),
            ("r", "insert into iso_new values('b')"), ("r", "savepoint y"), ("r", "alter table iso_new add b int default 7"),
            ("r", "select * from iso_new"), ("r", "rollback to y"), ("r", "select * from iso_new"), ("r", "commit"),
            ("s", "select * from iso_new"), ("s", drop_both)]
    for kind, sql, gone in [("table", make, drop), ("view", "create view iso_new as select 1 as a", "drop view iso_new"),
                            ("sequence", "create sequence iso_new", "drop sequence iso_new"),
                            ("type", "create type iso_new as enum('a')", "drop type iso_new"),
                            ("schema", "create schema iso_new", "drop schema iso_new")]:
        for decision in ("commit", "rollback"):
            yield f"define/same_{kind}/{decision}", [("w", "begin"), ("w", sql), ("s", first), ("r", "@wait " + sql),
                ("w", decision), ("r", "@drain"), ("s", gone)]
    yield "define/same_multirange", [("w", "begin"),
        ("w", "create type iso_new as range(subtype=int4, multirange_type_name=iso_new2)"),
        ("r", "@wait create type iso_new2 as enum('a')"), ("w", "rollback"), ("r", "@drain"), ("s", "drop type iso_new2")]
    yield "define/snapshot", [("r", RR), ("r", PAIR), ("s", other), ("r", make), ("r", row), ("r", "commit"),
        ("s", "select * from iso_new, iso_new2"), ("s", drop_both)]
    yield "define/same_name_savepoint", [("w", "begin"), ("w", "savepoint x"), ("w", make), ("r", "@wait " + make),
        ("w", "rollback to x"), ("r", "@drain"), ("w", "commit"), ("s", there), ("s", drop)]
    yield "define/disconnect", [("w", "begin"), ("w", make), ("r", "@wait " + make), ("w", "@disconnect"),
        ("r", "@drain"), ("s", drop)]
    yield "define/index", [("r", "begin"), ("r", "create table iso_new as select n%2 as k, n from generate_series(1,4) n"),
        ("s", other), ("r", "savepoint x"), ("r", "create unique index iso_newk on iso_new(k)"), ("r", "rollback to x"),
        ("r", "create index iso_newk on iso_new(k)"), ("r", "create unique index iso_newn on iso_new(n)"),
        ("r", "select n from iso_new where k=1 order by n"), ("r", "drop index iso_newk"), ("s", first),
        ("r", "alter table iso_new add primary key (n)"), ("r", "commit"),
        ("s", "select count(*) from pg_indexes where tablename='iso_new'"), ("s", "insert into iso_new values(1,4)"), ("s", drop_both)]
    yield "define/chain", [("r", "begin"), ("r", "create schema iso_new"), ("r", "create type iso_new.mood as enum('a','b')"),
        ("r", "create table iso_new.t(k int primary key, m iso_new.mood check (m<>'b'))"), ("s", other),
        ("r", "create table iso_new.u(k int references iso_new.t)"), ("r", "insert into iso_new.t values(1,'a')"),
        ("r", "insert into iso_new.u values(1)"), ("r", "create view iso_new.v as select m from iso_new.t join iso_new.u using(k)"),
        ("s", "insert into iso_new2 values(1)"), ("r", "alter table iso_new.u rename to w"), ("r", "select * from iso_new.v"),
        ("r", "commit"), ("s", "select * from iso_new.v"), ("s", "drop table iso_new2; drop view iso_new.v; drop table iso_new.w; "
         "drop table iso_new.t; drop type iso_new.mood; drop schema iso_new")]
    yield "define/dropped", [("r", "begin"), ("r", make), ("r", row), ("s", other), ("r", drop), ("r", there), ("r", "commit"),
        ("s", there), ("s", "drop table iso_new2")]
    full = "@wait vacuum full iso_a"
    for level, begin in [("rc", "begin"), ("rr", RR)]:
        yield f"vacuum_full/{level}/cursor", [("r", begin), ("r", "declare c cursor for select k,v from iso_a order by k"), ("r", "fetch c"),
            ("w", full), ("r", "fetch c"), ("r", "commit"), ("w", "@drain"), ("s", "select k,v from iso_a order by k")]
        yield f"vacuum_full/{level}/write", [("r", begin), ("r", "select k,v from iso_a order by k"), ("w", full),
            ("r", "update iso_a set v=v+1 where k=1 returning v"), ("r", "rollback"), ("w", "@drain"),
            ("s", "update iso_a set v=v where k=1 returning v"), ("s", "select k,v from iso_a order by k")]
    yield "vacuum_full/holds", [("r", "begin"), ("r", "update iso_a set v=v+1 where k=1"), ("w", full), ("r", "commit"), ("w", "@drain"),
        ("s", "select k,v from iso_a order by k"), ("s", "update iso_a set v=v-1 where k=1")]
    yield "deadlock/names", [("r", patient), ("s", quick), ("r", "begin"), ("s", "begin"), ("r", make), ("s", other),
        ("r", "@wait " + other), ("s", make), ("r", "@drain"), ("s", "rollback"), ("r", "commit"), ("s", there), ("s", drop_both)]


def open_definitions():
    """Functions, triggers, grants, comments and replacements beside other transactions."""
    quiet = "set client_min_messages=error"
    def migration(name, tag):
        body = "begin new.v := new.v + 1; return new; end"
        return [f"create table {name}(k int primary key, v int)",
                f"create function {name}_f() returns trigger language plpgsql as $$ {body} $$",
                f"create trigger {name}_t before insert on {name} for each row execute function {name}_f()",
                f"grant select on {name} to iso_reader",
                f"comment on table {name} is '{tag}'",
                f"create policy {name}_p on {name} using (true)",
                f"alter table {name} enable row level security",
                f"insert into {name} values(1,1)"]
    seen = ("select v, obj_description('iso_new'::regclass), has_table_privilege('iso_reader','iso_new','select') "
            "from iso_new")
    seen2 = seen.replace("iso_new", "iso_new2")
    drop = "drop table iso_new, iso_new2; drop function iso_new_f(); drop function iso_new2_f()"
    for level in ("begin", RR):
        for first, second in (("r", "s"), ("s", "r")):
            steps = [("r", level), ("s", level)]
            for a, b in zip(migration("iso_new", "r"), migration("iso_new2", "s")):
                steps += [("r", a), ("s", b)]
            yield f"open/migrations/{first}_first/{level}", steps + [(first, "commit"), (second, "commit"),
                ("w", seen), ("w", seen2), ("w", drop)]
        # Changes of older objects too.
        yield "open/migrations/older/" + level, [("r", level), ("s", level), ("r", "create table iso_new(k int)"),
            ("s", "create table iso_new2(k int)"), ("r", "grant select on iso_a to iso_reader"),
            ("s", "grant select on iso_b to iso_reader"), ("r", "comment on table iso_b is 'r'"),
            ("s", "comment on table iso_c is 's'"),
            ("r", "create trigger iso_new_t before update on iso_new for each row execute function iso_bump()"),
            ("s", "create function iso_new_f() returns int language sql as 'select 1'"),
            ("r", "commit"), ("s", "commit"),
            ("w", "select has_table_privilege('iso_reader','iso_a','select'), "
                  "has_table_privilege('iso_reader','iso_b','select'), obj_description('iso_b'::regclass), "
                  "obj_description('iso_c'::regclass), iso_new_f()"),
            ("w", "revoke select on iso_a from iso_reader; revoke select on iso_b from iso_reader; "
                  "comment on table iso_b is null; comment on table iso_c is null; "
                  "drop table iso_new, iso_new2; drop function iso_new_f()")]
    f = "create function iso_new_f(a int) returns int language sql as 'select {}'"
    g = "create or replace function iso_new_f(a int) returns int language sql as 'select {}'"
    text = "create function iso_new_f(a text) returns int language sql as 'select 9'"
    call = "select iso_new_f(1)"
    for decision in ("commit", "rollback"):
        for kind, sql in (("create", f), ("replace_new", g)):
            yield f"open/same_function/{kind}/{decision}", [("w", "begin"), ("w", f.format(1)), ("s", "begin"),
                ("s", text), ("r", "@wait " + sql.format(2)), ("w", decision), ("r", "@drain"), ("s", "commit"),
                ("w", call), ("w", "drop function iso_new_f(int); drop function iso_new_f(text)")]
        yield "open/replace_function/" + decision, [("s", f.format(1)), ("w", "begin"), ("w", g.format(2)),
            ("s", call), ("w", call), ("r", "begin"), ("r", "create table iso_new(k int)"),
            ("r", "@wait " + g.format(3)), ("w", decision), ("r", "@drain"), ("r", "commit"), ("s", call),
            ("s", quiet), ("s", "drop table if exists iso_new; drop function iso_new_f(int)")]
        yield "open/replace_view/" + decision, [("s", "create view iso_new as select 1 as a"), ("w", "begin"),
            ("w", "create or replace view iso_new as select 2 as a"),
            ("r", "@wait create or replace view iso_new as select 3 as a"), ("w", decision), ("r", "@drain"),
            ("s", "select * from iso_new"), ("s", "drop view iso_new")]
        yield "open/same_comment/" + decision, [("w", "begin"), ("w", "comment on table iso_a is 'w'"),
            ("r", "@wait comment on table iso_a is 'r'"), ("w", decision), ("r", "@drain"),
            ("s", "select obj_description('iso_a'::regclass)"), ("s", "comment on table iso_a is null")]
        yield "open/same_grant/" + decision, [("w", "begin"), ("w", "grant select on iso_a to iso_reader"),
            ("s", "grant select on iso_b to iso_reader"),
            ("r", "@wait grant insert on iso_a to iso_reader"), ("w", decision), ("r", "@drain"),
            ("s", "select has_table_privilege('iso_reader','iso_a','select'), "
                  "has_table_privilege('iso_reader','iso_a','insert')"),
            ("s", "revoke all on iso_a from iso_reader; revoke select on iso_b from iso_reader")]
    read = "select k from iso_a"
    yield "open/revoke", [("s", "grant select on iso_a to iso_reader"), ("w", "set role iso_reader"), ("w", "begin"),
        ("w", read), ("r", "begin"), ("r", "revoke select on iso_a from iso_reader"), ("w", read),
        ("r", "commit"), ("w", read), ("w", "rollback"), ("w", "reset role")]
    yield "open/revoke_beside_migration", [("s", "grant select on iso_a to iso_reader"), ("w", "set role iso_reader"),
        ("r", "begin"), ("r", "create table iso_new(k int)"), ("w", read),
        ("s", "revoke select on iso_a from iso_reader"), ("w", read), ("r", "commit"), ("w", "reset role"),
        ("s", "drop table iso_new")]
    definer = "create or replace function iso_new_f() returns int language sql security definer as 'select {}'"
    yield "open/replace_definer", [("s", definer.format(1)), ("w", "begin"), ("w", "select iso_new_f() from iso_a"),
        ("r", "begin"), ("r", definer.format(2)), ("w", "select iso_new_f() from iso_a"), ("r", "commit"),
        ("w", "select iso_new_f() from iso_a"), ("w", "commit"), ("s", "drop function iso_new_f()")]
    yield "open/writer_beside_grant", [("w", "begin"), ("w", "update iso_a set v=v+1"),
        ("s", "grant select on iso_a to iso_reader"), ("s", "comment on table iso_a is 's'"), ("w", "commit"),
        ("s", "select v, obj_description('iso_a'::regclass) from iso_a"),
        ("s", "revoke select on iso_a from iso_reader; comment on table iso_a is null")]
    yield "open/savepoint", [("r", "begin"), ("r", "savepoint x"), ("r", "grant select on iso_a to iso_reader"),
        ("r", f.format(1)), ("r", "rollback to x"), ("s", f.format(2)), ("r", "select iso_new_f(1)"),
        ("r", "commit"), ("s", "select has_table_privilege('iso_reader','iso_a','select')"),
        ("s", "drop function iso_new_f(int)")]


def serializable():
    """Serializable snapshot isolation (SSI): concurrent execution with
    rw-antidependency tracking and 40001 on dangerous structures.
    Separate tables iso_a/iso_b/iso_c isolate true SSI conflicts from
    PostgreSQL's heap-page lock granularity."""
    SER = "begin isolation level serializable"
    ra = "select v from iso_a where k=1"
    rb = "select v from iso_b where k=1"
    rc = "select v from iso_c where k=1"
    ua = "update iso_a set v=v+1 where k=1"
    ub = "update iso_b set v=v+1 where k=1"
    uc = "update iso_c set v=v+1 where k=1"
    abc = "select (select v from iso_a where k=1),(select v from iso_b where k=1),(select v from iso_c where k=1)"
    # Classic 2-txn write skew (separate tables: zero page-lock aliasing).
    yield "ser/write_skew", [
        ("r", SER), ("s", SER), ("r", ra), ("s", rb),
        ("r", ub), ("s", ua), ("r", "commit"), ("s", "commit"), ("w", abc)]
    # Same-table write skew on iso_pair.
    yield "ser/write_skew_same_table", [
        ("r", SER), ("s", SER),
        ("r", "select v from iso_pair where k=1"),
        ("s", "select v from iso_pair where k=2"),
        ("r", "update iso_pair set v=v+1 where k=2"),
        ("s", "update iso_pair set v=v+1 where k=1"),
        ("r", "commit"), ("s", "commit"), ("w", PAIR)]
    # Second reader reads after the first writer already committed (must still detect rw-edge).
    yield "ser/write_skew_late_read", [
        ("r", SER), ("s", SER), ("r", rb), ("s", rb),
        ("s", ua), ("s", "commit"), ("r", ra), ("r", ub), ("r", "commit"), ("w", abc)]
    # Phantom write skew via sequential scan + disjoint inserts.
    yield "ser/write_skew_insert", [
        ("r", SER), ("s", SER), ("r", BALANCE), ("s", BALANCE),
        ("r", "insert into iso_pair values(5,10,'r')"),
        ("s", "insert into iso_pair values(6,10,'s')"),
        ("r", "commit"), ("s", "commit"), ("w", PAIR)]
    # Phantom write skew via secondary btree index range scan + disjoint inserts.
    rng = "select count(*) from iso_pair where v>=40 and v<=60"
    yield "ser/write_skew_index_range", [
        ("r", SER), ("s", SER), ("r", rng), ("s", rng),
        ("r", "insert into iso_pair values(5,45,'r')"),
        ("s", "insert into iso_pair values(6,55,'s')"),
        ("r", "commit"), ("s", "commit"), ("w", PAIR)]
    # Fekete read-only anomaly: pivot commits before reader reads overwritten row.
    yield "ser/read_only_anomaly", [
        ("r", SER), ("s", SER), ("r", ra), ("s", ra),
        ("s", ua), ("s", "commit"),
        ("w", SER), ("w", ra),
        ("r", ub), ("r", "commit"),
        ("w", rb), ("w", "commit"), ("m", abc)]
    # Fekete read-only anomaly: reader reads before pivot commits; pivot aborts.
    yield "ser/read_only_anomaly_pivot", [
        ("r", SER), ("s", SER), ("r", ra), ("s", ra),
        ("s", ua), ("s", "commit"),
        ("w", SER), ("w", ra), ("w", rb),
        ("r", ub), ("r", "commit"), ("w", "commit"), ("m", abc)]
    # Disjoint reads and writes on separate tables commit together.
    yield "ser/disjoint_ok", [
        ("r", SER), ("s", SER), ("r", ra), ("s", rb),
        ("r", ua), ("s", ub), ("r", "commit"), ("s", "commit"), ("w", abc)]
    # Disjoint point probes + disjoint inserts on separate tables commit together.
    yield "ser/disjoint_insert", [
        ("r", SER), ("s", SER), ("r", ra), ("s", rb),
        ("r", "insert into iso_a values(5,10)"),
        ("s", "insert into iso_b values(6,10)"),
        ("r", "commit"), ("s", "commit"),
        ("w", "select count(*) from iso_a"), ("w", "select count(*) from iso_b")]
    # Single writer + concurrent reader: no dangerous structure, both commit.
    yield "ser/ro_safe", [
        ("r", SER + " read only"), ("s", SER), ("r", PAIR),
        ("s", "update iso_pair set v=v+1 where k=1"), ("s", "commit"),
        ("r", PAIR), ("r", "commit"), ("w", PAIR)]
    # Aborted peer does not cause spurious 40001.
    yield "ser/abort_clears", [
        ("r", SER), ("s", SER), ("r", ra), ("s", rb),
        ("r", "rollback"), ("s", ua), ("s", "commit"), ("w", abc)]
    # 3-transaction pure rw-cycle on separate tables.
    yield "ser/three_cycle", [
        ("r", SER), ("s", SER), ("w", SER),
        ("r", ra), ("s", rb), ("w", rc),
        ("r", ub), ("s", uc), ("w", ua),
        ("r", "commit"), ("s", "commit"), ("w", "commit"), ("m", abc)]
    # pg_locks exposes SIReadLock entries while a SERIALIZABLE transaction is active.
    yield "ser/siread_locks", [
        ("r", SER), ("r", ra),
        ("m", "select count(*) > 0 from pg_locks where mode='SIReadLock' and granted"),
        ("r", "rollback"),
        ("m", "select count(*) from pg_locks where mode='SIReadLock'")]


def counters():
    """nextval is not transactional: values are never handed out twice,
    whatever the outcome of the transaction that took them."""
    seq = "select nextval('iso_seq')"
    for level in ("begin", RR):
        yield "seq/abort/" + level, [("r", level), ("r", seq), ("w", "begin"), ("w", seq),
            ("r", "rollback"), ("w", seq), ("w", "commit"), ("s", "select currval('iso_seq')"),
            ("s", seq), ("r", "select lastval()"), ("r", "select currval('iso_seq')"),
            ("s", "select last_value,is_called from iso_seq")]
        for table in ("iso_serial", "iso_ident"):
            ins = f"insert into {table}(v) values(1) returning id"
            yield f"seq/{table}/{level}", [("w", f"delete from {table}"), ("r", level), ("r", ins), ("w", level), ("w", ins),
                ("s", ins), ("r", "rollback"), ("w", ins), ("w", "commit"), ("s", ins),
                ("s", f"select id,v from {table} order by id")]
    yield "seq/setval", [("r", "begin"), ("r", "select setval('iso_seq',100)"), ("w", seq),
        ("r", "rollback"), ("w", seq), ("s", "select setval('iso_seq',7,false)"), ("w", seq),
        ("w", "select last_value,is_called from iso_seq")]
    yield "seq/readonly", [("r", "begin read only"), ("r", seq), ("r", "rollback"),
        ("r", "begin read only"), ("r", "select setval('iso_seq',1)"), ("r", "rollback")]


def upserts():
    """Speculative insertion: wait for an in-progress inserter or updater,
    then update or insert; repeatable read fails when the row it would
    update is invisible to its snapshot."""
    new = "insert into iso_pair values(5,1,'u') on conflict(k) do update set v=iso_pair.v+excluded.v returning k,v"
    old = "insert into iso_pair values(1,1,'u') on conflict(k) do update set v=iso_pair.v+excluded.v returning k,v"
    nothing = "insert into iso_pair values(5,1,'u') on conflict do nothing returning k"
    for label, level in (("rc", "begin"), ("rr", RR)):
        for decision in ("commit", "rollback"):
            # Both orders: the second session upserts after the first.
            yield f"upsert/{label}/insert/{decision}", [("r", level), ("s", level), ("s", PAIR),
                ("r", new), ("s", "@wait " + new), ("r", decision), ("s", "@drain"), ("s", "commit"), ("w", PAIR)]
            yield f"upsert/{label}/nothing/{decision}", [("r", level), ("s", level), ("s", PAIR),
                ("r", new), ("s", "@wait " + nothing), ("r", decision), ("s", "@drain"), ("s", "commit"), ("w", PAIR)]
            for kind, first in (("update", "update iso_pair set v=v+1 where k=1"),
                                ("delete", "delete from iso_pair where k=1"),
                                ("upsert", old)):
                yield f"upsert/{label}/{kind}/{decision}", [("r", level), ("s", level), ("s", PAIR),
                    ("r", first), ("s", "@wait " + old), ("r", decision), ("s", "@drain"),
                    ("s", PAIR), ("s", "commit"), ("w", PAIR)]
        yield f"upsert/{label}/invisible", [("s", level), ("s", PAIR),
            ("w", "insert into iso_pair values(5,9,'w')"), ("s", nothing), ("s", "rollback"),
            ("s", level), ("s", PAIR), ("w", "update iso_pair set v=v+1 where k=1"), ("s", old),
            ("s", "rollback"), ("w", PAIR)]
    yield "upsert/twice", [("r", "insert into iso_pair values(5,1,'a'),(5,2,'b') on conflict(k) do update set v=excluded.v"),
        ("r", "insert into iso_pair values(5,1,'a'),(5,2,'b') on conflict do nothing returning k,v"),
        ("r", PAIR)]
    yield "upsert/where", [("r", "insert into iso_pair values(1,5,'x') on conflict(k) do update set v=99 where iso_pair.v>100 returning v"),
        ("r", "insert into iso_pair values(1,5,'x') on conflict(k) do update set v=excluded.v+iso_pair.v where iso_pair.v<100 returning k,v,payload"),
        ("r", "insert into iso_pair values(1,5,'x') on conflict on constraint iso_pair_pkey do nothing"),
        ("r", PAIR)]


def cursors():
    """A cursor reads the snapshot of its DECLARE, whatever commits later."""
    write = "update iso_pair set v=v+1 where k=1; delete from iso_pair where k=2; insert into iso_pair values(3,3,'n')"
    for label, level in (("rc", "begin"), ("rr", RR)):
        yield f"cursor/{label}/snapshot", [("r", level), ("r", "declare c scroll cursor for " + PAIR),
            ("r", "fetch 1 in c"), ("w", write), ("r", "fetch all in c"), ("r", "fetch backward all in c"),
            ("r", PAIR), ("r", "commit"), ("r", PAIR)]
    yield "cursor/hold", [("r", "declare h cursor with hold for " + PAIR), ("w", write),
        ("r", "fetch all in h"), ("r", "close h"), ("r", PAIR)]
    yield "cursor/for-update", [("r", "begin"), ("r", "declare c cursor for select k,v from iso_pair where k=1 for update"),
        ("r", "fetch all in c"), ("s", "@wait update iso_pair set v=v+1 where k=1"), ("r", "commit"),
        ("s", "@drain"), ("w", PAIR)]


def merges():
    """MERGE against a concurrent writer of its target rows: READ COMMITTED
    joins and tests WHEN conditions on the newest version and loses no
    update; repeatable read fails instead."""
    add = ("merge into iso_pair t using (values(1,1),(5,1)) s(k,v) on t.k=s.k "
           "when matched then update set v=t.v+s.v "
           "when not matched then insert values(s.k,s.v,'m') returning merge_action(),t.k,t.v")
    pick = ("merge into iso_pair t using (values(1,1)) s(k,v) on t.k=s.k "
            "when matched and t.v=40 then update set v=t.v+s.v "
            "when matched then delete "
            "when not matched then insert values(9,s.v,'n') returning merge_action(),t.k,t.v")
    firsts = (("update", "update iso_pair set v=v+100 where k=1"),
              ("key", "update iso_pair set k=3 where k=1"),
              ("delete", "delete from iso_pair where k=1"),
              ("insert", "insert into iso_pair values(5,7,'r')"),
              ("merge", add))
    for label, level in (("rc", "begin"), ("rr", RR)):
        for decision in ("commit", "rollback"):
            for kind, first in firsts:
                # Only `add` has a source row for the inserted key.
                for name, second in (("add", add), ("pick", pick))[:1 if kind == "insert" else 2]:
                    yield f"merge/{label}/{kind}/{name}/{decision}", [("r", level), ("s", level), ("s", PAIR),
                        ("r", first), ("s", "@wait " + second), ("r", decision), ("s", "@drain"),
                        ("s", PAIR), ("s", "commit"), ("w", PAIR)]
            # An UPDATE that arrives second waits for the MERGE.
            yield f"merge/{label}/first/{decision}", [("r", level), ("s", level), ("s", PAIR), ("r", add),
                ("s", "@wait update iso_pair set v=v+100 where k=1"), ("r", decision), ("s", "@drain"),
                ("s", PAIR), ("s", "commit"), ("w", PAIR)]


def soft_deadlocks():
    """A cycle that only the order of a lock's line makes: the waiter behind
    passes it, as PostgreSQL reorders the queue."""
    hold = "select pg_advisory_xact_lock(77)"
    index = "create index iso_soft on iso_pair(v)"
    change = "update iso_pair set v=v+1 where k=1"
    yield "soft/advisory", [("s", "begin"), ("s", hold), ("r", "begin"), ("r", change),
        ("r", "@wait " + hold), ("w", "@wait " + index), ("s", "update iso_a set v=v+1 where k=1"),
        ("s", "commit"), ("r", "@drain"), ("r", "commit"), ("w", "@drain"), ("w", "drop index iso_soft")]


def late_parents():
    """A child of a parent that was deleted after the snapshot."""
    child = "insert into iso_child values(1)"
    for level, begin in [("rc", "begin"), ("rr", RR), ("serializable", "begin isolation level serializable")]:
        for label, statement in [("insert", child), ("copy", "@copy copy iso_child from stdin\n1\n"),
                                 ("deferred", "insert into iso_defer values(1)")]:
            yield f"late_parent/{label}/{level}", [("r", begin), ("r", PAIR),
                ("w", "delete from iso_pair where k=1"), ("r", statement), ("r", "commit"),
                ("s", "select k from iso_child union all select k from iso_defer")]


def writers():
    """Writes that run privately beside other writers: MERGE and COPY FROM
    wait only for the rows and keys that they need."""
    child = "select k from iso_child order by k"
    fired = "select k,op,by from iso_log order by k,op,by"
    copy = lambda table, *rows: f"@copy copy {table} from stdin\n" + "".join(r + "\n" for r in rows)
    pair = lambda *keys: copy("iso_pair", *(f"{k}\t{k}\tc" for k in keys))
    upsert = lambda k, v: (f"merge into iso_pair t using (values({k},{v})) s(k,v) on t.k=s.k "
                           "when matched then update set v=t.v+s.v when not matched then insert values(s.k,s.v,'m')")
    # The row leaves the join: its source row then has no match, and the
    # target row none by source.
    leave = ("merge into iso_pair t using (values(1,40)) s(k,v) on t.k=s.k and t.v=s.v "
             "when matched then delete "
             "when not matched by source and t.k<10 then update set payload='s' "
             "when not matched then insert values(5,s.v,'n') returning merge_action(),t.k,t.v,t.payload")
    adopt = ("merge into iso_child t using (values(1)) s(k) on t.k=s.k "
             "when not matched then insert values(s.k)")
    for label, level in (("rc", "begin"), ("rr", RR)):
        held = [("r", level), ("s", level), ("s", PAIR)]
        done = [("s", "@drain"), ("s", "commit"), ("w", PAIR)]
        for decision in ("commit", "rollback"):
            def beside(name, first, second, look=PAIR):
                return f"writers/{name}/{label}/{decision}", held + [("r", first), ("s", "@wait " + second),
                    ("r", decision), ("s", "@drain"), ("s", "commit"), ("w", look)]
            yield beside("merge/new-key", upsert(5, 1), upsert(5, 2))
            yield beside("merge/reverse-key", upsert(5, 2), upsert(5, 1))
            yield beside("merge/same-row", upsert(1, 1), upsert(1, 2))
            yield beside("merge/leaves-value", "update iso_pair set v=41 where k=1", leave)
            yield beside("merge/leaves-key", "update iso_pair set k=3 where k=1", leave)
            yield beside("merge/leaves-delete", "delete from iso_pair where k=1", leave)
            yield beside("merge/parent-gone", "delete from iso_pair where k=1", adopt, child)
            yield beside("merge/child-first", adopt, "delete from iso_pair where k=1", child)
            yield beside("copy/new-key", pair(5), pair(6, 5))
            yield beside("copy/insert", "insert into iso_pair values(5,1,'r')", pair(5))
            yield beside("copy/then-insert", pair(5), "insert into iso_pair values(5,1,'s')")
            yield beside("copy/deleted-key", "delete from iso_pair where k=1", pair(1))
            yield beside("copy/parent-gone", "delete from iso_pair where k=1", copy("iso_child", "1"), child)
            yield beside("copy/child-first", copy("iso_child", "1"), "delete from iso_pair where k=1", child)
        for order in ("first", "second"):
            ends = [("r", "commit"), ("s", "commit")]
            if order == "second":
                ends.reverse()
            for name, first, second in (("copy/apart", pair(5), pair(6)),
                                        ("copy/beside-update", pair(5), "update iso_pair set v=v+1 where k=1"),
                                        ("merge/apart", upsert(1, 1), upsert(2, 1)),
                                        ("merge/beside-insert", upsert(1, 1), "insert into iso_pair values(5,1,'s')")):
                yield f"writers/{name}/{label}/{order}", held + [("r", first), ("s", second)] + ends + [("w", PAIR)]
        # Nothing is locked against other writers while a client sends.
        yield f"writers/copy/slow/{label}", held + [("r", "@copy-begin copy iso_pair from stdin"),
            ("w", "update iso_pair set v=v+1 where k=1"), ("w", pair(7)), ("w", upsert(2, 1)),
            ("s", "delete from iso_pair where k=2"), ("s", "commit"),
            ("r", "@copy-end 5\t1\tc\n"), ("r", "commit"), ("w", PAIR)]
        yield f"writers/copy/slow-taken/{label}", held + [("r", "@copy-begin copy iso_pair from stdin"),
            ("w", "insert into iso_pair values(5,9,'w')"), ("r", "@copy-end 5\t1\tc\n"), ("r", "rollback"),
            ("s", "commit"), ("w", PAIR)]
        yield f"writers/copy/savepoint/{label}", held + [("r", pair(5)), ("r", "savepoint x"), ("r", pair(6)),
            ("s", "@wait " + pair(6)), ("r", "rollback to x"), ("s", "@drain"), ("s", "commit"), ("r", "commit"),
            ("w", PAIR)]
        # TRUNCATE of the transaction's own table keeps nobody out.
        yield f"writers/truncate/{label}", held + [("r", "create table iso_made(k serial primary key, v int)"),
            ("r", "insert into iso_made(v) values(1),(2)"), ("r", "truncate iso_made restart identity"),
            ("r", "insert into iso_made(v) values(3) returning k,v"), ("w", "update iso_pair set v=v+1 where k=1"),
            ("s", "delete from iso_pair where k=2"), ("s", "commit"), ("r", "select * from iso_made"),
            ("r", "rollback"), ("w", PAIR)]
        yield f"writers/copy/trigger/{label}", held + [("r", copy("iso_fire", "5\t1", "6\t1")),
            ("s", copy("iso_fire", "7\t1")), ("r", "commit"), ("s", "commit"), ("w", fired)]


    # SERIALIZABLE tracks what these writes read: each pair below is a write skew.
    level = "begin isolation level serializable"
    total = lambda into, source: (f"merge into {into} t using (select sum(v) as v from {source}) s on t.k=1 "
                                  "when matched then update set v=s.v")
    absent = ("merge into iso_pair t using (values(5)) s(k) on t.k=s.k "
              "when matched then update set v=0 when not matched then do nothing")
    for name, first, second in (
            ("merge", [total("iso_a", "iso_b")], [total("iso_b", "iso_a")]),
            ("merge-absent", [absent, "update iso_a set v=v+1 where k=1"],
             ["select v from iso_a where k=1", "insert into iso_pair values(5,1,'s')"]),
            ("copy", ["select sum(v) from iso_pair where k<10", copy("iso_c", "7\t7")],
             ["select sum(v) from iso_c", pair(7)])):
        yield f"writers/serializable/{name}", [("r", level), ("s", level), *(("r", q) for q in first),
            *(("s", q) for q in second), ("r", "commit"), ("s", "commit"), ("w", PAIR)]


def layers():
    """Writes through a view, to a partitioned table and to a table with a
    trigger wait for the row below, and then see its newest version."""
    for name, column, table in (("iso_view", "amount", "iso_a"), ("iso_over", "v", "iso_part"),
                                ("iso_part", "v", "iso_part"), ("iso_trig", "v", "iso_trig")):
        look = f"select k,v from {table} order by k"
        add = f"update {name} set {column}={column}+1 where k=1 returning {column}"
        seconds = [("update", add), ("filter", f"delete from {name} where {column}=40 returning k"),
                   ("delete", f"delete from {name} where k=1"),
                   ("join", f"update {name} set {column}={name}.{column}+b.v from iso_b b where {name}.k=b.k returning {name}.{column}"),
                   ("merge", f"merge into {name} t using (values(1,2)) s(k,v) on t.k=s.k when matched then update set {column}=t.{column}+s.v")]
        firsts = [("update", add), ("away", f"update {table} set v=500 where k=1"), ("delete", f"delete from {table} where k=1")]
        for label, level in (("rc", "begin"), ("rr", RR)):
            for decision in ("commit", "rollback"):
                for kind, first in firsts:
                    for what, second in seconds:
                        if kind != "update" and what not in ("update", "merge"):
                            continue
                        yield f"layer/{name}/{label}/{kind}/{what}/{decision}", [("r", level), ("s", level), ("s", look),
                            ("r", first), ("s", "@wait " + second), ("r", decision), ("s", "@drain"),
                            ("s", "commit"), ("w", look)]


def fires():
    """Statements that fire triggers run beside each other, and each
    statement of a VOLATILE trigger function sees the newest commits."""
    log = "select * from iso_log order by k,op,by"
    changes = {"insert": "insert into iso_fire values (%d,7)", "update": "update iso_fire set v=v+1 where k=%d",
               "delete": "delete from iso_fire where k=%d",
               "upsert": "insert into iso_fire values (%d,7) on conflict (k) do update set v=iso_fire.v+100"}
    for label, level in (("rc", "begin"), ("rr", RR)):
        for name, change in changes.items():
            first, second = (change % 5, change % 6) if name == "insert" else (change % 1, change % 2)
            for decision in ("commit", "rollback"):
                yield f"fire/{label}/{name}/beside/{decision}", [("r", level), ("s", level), ("r", first), ("s", second),
                    ("w", "update iso_a set v=41 where k=1"), ("r", decision), ("s", "commit"), ("w", log)]
            yield f"fire/{label}/{name}/newest", [("s", "begin"), ("s", "select pg_advisory_xact_lock(4243,1)"),
                ("r", level), ("r", "@wait " + first), ("s", "update iso_a set v=42 where k=1"), ("s", "commit"), ("r", "@drain"),
                ("r", log), ("w", "update iso_a set v=43 where k=1"), ("r", "commit"), ("w", log)]
            yield f"fire/{label}/{name}/same", [("r", level), ("s", level), ("s", log), ("r", first), ("s", "@wait " + first),
                ("r", "commit"), ("s", "@drain"), ("s", "commit"), ("w", log), ("w", "select * from iso_fire order by k")]


def finishes():
    """Deferred triggers fire at the commit, with the snapshot and the locks
    that a last statement would have."""
    log = "select k,op,by,calm,v from iso_log order by k,op,by"
    look = "select v from iso_a where k=1"
    levels = {"rc": "begin", "rr": RR, "sr": "begin isolation level serializable"}
    for label, level in levels.items():
        for kind, v in (("reads", 0), ("writes", 5)):
            first, second = f"insert into iso_end values (5,{v})", f"insert into iso_end values (6,{v})"
            yield f"finish/{label}/{kind}/newest", [("r", level), ("r", look), ("r", first),
                ("w", "update iso_a set v=41 where k=1"), ("r", "commit"), ("w", log), ("w", look)]
            yield f"finish/{label}/{kind}/during", [("s", "begin"), ("s", "select pg_advisory_xact_lock(4243,1)"),
                ("r", level), ("r", first), ("r", "@wait commit"), ("s", "update iso_a set v=42 where k=1"), ("s", "commit"),
                ("r", "@drain"), ("w", log), ("w", look)]
            yield f"finish/{label}/{kind}/beside", [("r", level), ("s", level), ("r", first), ("s", second),
                ("r", log), ("s", log), ("r", "commit"), ("s", "commit"), ("w", log), ("w", look)]
        for decision in ("commit", "rollback"):
            yield f"finish/{label}/waits/{decision}", [("w", "begin"), ("w", "update iso_a set v=43 where k=1"),
                ("r", level), ("r", "insert into iso_end values (5,5)"), ("r", "@wait commit"), ("w", decision),
                ("r", "@drain"), ("w", log), ("w", look), ("w", "select * from iso_end")]
        yield f"finish/{label}/early", [("r", level), ("r", "insert into iso_end values (5,5)"),
            ("r", "set constraints iso_end immediate"), ("s", "@wait update iso_a set v=v+1 where k=1"), ("r", "commit"),
            ("s", "@drain"), ("w", log), ("w", look)]


def cascades():
    """Referential actions wait for the rows they change, and then see
    whether they still refer to the key."""
    look = ("select 'c',id,k,v from iso_cascade union all select 'n',id,k,v from iso_null "
            "union all select 'p',k,k,v from iso_parent order by 1,2")
    actions = {"delete": "delete from iso_parent where k=1", "update": "update iso_parent set k=9 where k=1"}
    for label, level in (("rc", "begin"), ("rr", RR)):
        for name, action in actions.items():
            for decision in ("commit", "rollback"):
                other = action.replace("k=1", "k=2").replace("k=9", "k=8")
                yield f"cascade/{label}/{name}/beside/{decision}", [("r", level), ("s", level), ("r", action), ("s", other),
                    ("s", "commit"), ("r", decision), ("w", look), ("w", "select * from iso_log order by k,op")]
                for table in ("iso_cascade", "iso_null"):
                    children = {"changed": f"update {table} set v=v+1 where id=1", "moved": f"update {table} set k=3 where id=1",
                                "gone": f"delete from {table} where id=1", "added": f"insert into {table} values (7,1,70)",
                                "locked": f"select v from {table} where id=1 for update"}
                    for kind, child in children.items():
                        yield f"cascade/{label}/{name}/{table}/{kind}/{decision}", [("r", level), ("s", level), ("r", look),
                            ("s", child), ("r", "@wait " + action), ("s", decision), ("r", "@drain"), ("r", "commit"), ("w", look)]
                    yield f"cascade/{label}/{name}/{table}/child_waits/{decision}", [("r", level), ("s", level), ("s", look),
                        ("r", action), ("s", "@wait " + children["changed"]), ("r", decision), ("s", "@drain"),
                        ("s", "commit"), ("w", look)]
        yield f"cascade/{label}/moved_in", [("r", level), ("r", look), ("s", "update iso_cascade set k=1 where id=2"),
            ("r", actions["delete"]), ("r", "commit"), ("w", look)]


def xids():
    """A transaction ID is assigned at the first write, or by txid_current()."""
    assigned = "select txid_current_if_assigned() is not null"
    have = "select count(*) from pg_stat_activity where backend_xid is not null"
    yield "xid/first_write", [("r", "begin"), ("r", assigned), ("r", PAIR), ("r", assigned),
        ("w", "begin"), ("w", "update iso_pair set v=v+1 where k=1"), ("w", assigned), ("s", have),
        ("r", "insert into iso_pair values(5,5,'x')"), ("r", assigned), ("s", have),
        ("r", "select txid_current() = txid_current_if_assigned()"),
        ("r", "select pg_current_xact_id()::text = txid_current()::text"),
        ("w", "rollback"), ("r", "commit"), ("s", have), ("r", assigned)]
    yield "xid/explicit", [("r", "begin"), ("r", "select txid_current() > 0"), ("r", assigned),
        ("s", have), ("r", "rollback"), ("r", "select txid_current_if_assigned()"),
        ("r", "begin"), ("r", "select k from iso_pair where k=1 for share"), ("r", assigned), ("r", "rollback")]
    # Switching to serialized execution (here for DDL) keeps the ID.
    mine = "select backend_xid::text = (select x::text from iso_x) from pg_stat_activity where pid = pg_backend_pid()"
    yield "xid/fallback", [("r", "begin"), ("r", "select txid_current() > 0"),
        ("r", "create temp table iso_x as select txid_current() as x"),
        ("r", "select x = txid_current_if_assigned() from iso_x"), ("r", mine),
        ("r", "select x = txid_current() from iso_x"), ("r", "rollback")]


def waits():
    """Row waiters: the first holds the tuple lock and waits on the
    holder's ID; later ones queue on the tuple lock."""
    change = "update iso_pair set v=v+1 where k=1"
    events = "select wait_event_type,wait_event from pg_stat_activity where wait_event_type='Lock' order by wait_event"
    table = ("select locktype,mode,granted,count(*) from pg_locks where locktype in ('tuple','transactionid') "
             "group by 1,2,3 order by 1,2,3")
    by = ("select wait_event,cardinality(pg_blocking_pids(a.pid)),exists(select 1 from pg_stat_activity b "
          "where b.pid=any(pg_blocking_pids(a.pid)) and b.wait_event_type='Lock') "
          "from pg_stat_activity a where wait_event_type='Lock' order by 1")
    yield "wait/row", [("r", "begin"), ("r", change), ("s", "begin"), ("s", "@wait " + change),
        ("w", "begin"), ("w", "@wait " + change), ("m", events), ("m", by), ("m", table),
        ("r", "rollback"), ("s", "@drain"), ("m", events), ("m", table), ("s", "commit"), ("w", "@drain"),
        ("w", "commit"), ("m", table)]
    ins = "insert into iso_pair values(5,1,'x')"
    yield "wait/key", [("r", "begin"), ("r", ins), ("s", "@wait " + ins), ("m", events), ("m", by), ("m", table),
        ("r", "commit"), ("s", "@drain")]
    yield "wait/share", [("r", "begin"), ("r", "select k from iso_pair where k=1 for share"),
        ("s", "begin"), ("s", "@wait " + change), ("m", events), ("m", table),
        ("r", "commit"), ("s", "@drain"), ("s", "rollback")]


def advisory():
    """Advisory locks: waiting never holds up writers or the holder, and
    deadlocks are found across advisory, row and table locks."""
    lock = "select pg_advisory_lock(4242,1)"
    xact = "select pg_advisory_xact_lock(4242,1)"
    unlock = "select pg_advisory_unlock(4242,1)"
    events = ("select wait_event_type,wait_event,state from pg_stat_activity where wait_event_type='Lock' "
              "and datname=current_database()")
    table = ("select classid,objid,objsubid,mode,granted from pg_locks where locktype='advisory' "
             "and database=(select oid from pg_database where datname=current_database()) order by 1,2,3,4,5")
    write = "update iso_pair set v=v+0 where k=2"
    patient, quick = "set deadlock_timeout='10s'", "set deadlock_timeout='100ms'"
    yield "advisory/wait", [("r", lock), ("s", "@wait " + lock), ("m", events), ("m", table),
        ("r", unlock), ("s", "@drain"), ("m", table), ("s", unlock), ("s", unlock)]
    yield "advisory/writer_waits", [("w", "begin"), ("w", "update iso_pair set v=v+0 where k=1"), ("r", lock),
        ("w", "@wait " + xact), ("r", write), ("s", write), ("s", "insert into iso_pair values(5,0,'x')"),
        ("r", unlock), ("w", "@drain"), ("s", "select pg_try_advisory_lock(4242,1)"), ("w", "commit"),
        ("s", "select pg_try_advisory_lock(4242,1)")]
    yield "advisory/holder_ddl", [("r", lock), ("s", "@wait " + lock), ("r", "create table iso_adv(a int)"),
        ("r", "drop table iso_adv"), ("r", unlock), ("s", "@drain")]
    yield "advisory/shared", [("r", "select pg_advisory_lock_shared(4242,1)"),
        ("s", "select pg_advisory_lock_shared(4242,1)"), ("w", "@wait " + lock),
        ("m", "select pg_try_advisory_lock_shared(4242,1)"), ("m", table),
        ("r", "select pg_advisory_unlock_shared(4242,1)"), ("s", "select pg_advisory_unlock_shared(4242,1)"),
        ("w", "@drain"), ("m", table)]
    yield "advisory/timeouts", [("r", lock), ("s", "set lock_timeout='20ms'"), ("s", lock),
        ("s", "set lock_timeout=0"), ("s", "set statement_timeout='20ms'"), ("s", xact), ("m", table)]
    yield "advisory/disconnect", [("r", "begin"), ("r", lock), ("r", "select pg_advisory_xact_lock(4242,2)"),
        ("s", "@wait " + lock), ("r", "@disconnect"), ("s", "@drain"),
        ("s", "select pg_try_advisory_lock(4242,2)")]
    yield "deadlock/advisory", [("r", patient), ("s", quick), ("r", "begin"), ("s", "begin"), ("r", xact),
        ("s", "select pg_advisory_xact_lock(4242,2)"), ("r", "@wait select pg_advisory_xact_lock(4242,2)"),
        ("s", xact), ("r", "@drain"), ("s", "rollback"), ("r", "commit"), ("m", table)]
    yield "deadlock/row", [("r", patient), ("s", quick), ("r", "begin"), ("s", "begin"),
        ("r", "update iso_pair set v=v+1 where k=1"), ("s", xact), ("r", "@wait " + xact),
        ("s", "update iso_pair set v=v+1 where k=1"), ("r", "@drain"), ("s", "rollback"), ("r", "rollback")]
    yield "deadlock/table", [("r", patient), ("s", quick), ("r", lock), ("r", "begin"), ("s", "begin"),
        ("s", "lock table iso_a"), ("r", "@wait lock table iso_a"), ("s", xact), ("r", "@drain"),
        ("s", "rollback"), ("r", "rollback"), ("r", unlock)]


def notifications():
    """LISTEN and NOTIFY between sessions. "@notification" reads what an idle
    session is sent without asking."""
    listen = "listen iso"
    got = "@notification"
    yield "notify/commit_order", [("r", listen), ("s", "begin"), ("s", "notify iso,'s'"), ("w", "begin"),
        ("w", "notify iso,'w'"), ("w", "commit"), ("r", got), ("s", "commit"), ("r", got)]
    yield "notify/visible", [("r", listen), ("w", "begin"), ("w", "update iso_pair set v=41 where k=1"),
        ("w", "notify iso,'changed'"), ("r", "select v from iso_pair where k=1"), ("w", "commit"), ("r", got),
        ("r", "select v from iso_pair where k=1")]
    yield "notify/rollback", [("r", listen), ("s", "begin"), ("s", "notify iso,'undone'"), ("s", "rollback"),
        ("s", "begin"), ("s", "notify iso,'kept'"), ("s", "savepoint x"), ("s", "notify iso,'undone'"),
        ("s", "rollback to x"), ("s", "commit"), ("r", got), ("s", "notify iso,'last'"), ("r", got)]
    yield "notify/in_block", [("r", listen), ("r", "begin"), ("s", "notify iso,'one'"),
        ("s", "notify iso,'two'"), ("r", "select 1"), ("r", "commit"), ("r", "select 1")]
    yield "notify/failed_block", [("r", listen), ("r", "begin"), ("s", "notify iso,'one'"), ("r", "select 1/0"),
        ("r", "select 1"), ("r", "rollback")]
    yield "notify/unlisten", [("r", listen), ("r", "begin"), ("s", "notify iso,'dropped'"), ("r", "unlisten *"),
        ("r", "commit"), ("s", "notify iso,'unheard'"), ("r", "select 1")]
    yield "notify/all_listeners", [("r", listen), ("s", listen), ("w", "listen other"),
        ("s", "notify iso,'mine'"), ("r", got), ("w", "select 1")]
    yield "notify/late_listener", [("r", "begin"), ("r", listen), ("s", "notify iso,'early'"), ("r", "commit"),
        ("s", "notify iso,'late'"), ("r", got)]
    yield "notify/waiting", [("r", listen), ("r", "begin"), ("s", "begin"),
        ("s", "update iso_pair set v=v+0 where k=1"), ("r", "@wait update iso_pair set v=v+0 where k=1"),
        ("w", "notify iso,'while waiting'"), ("s", "commit"), ("r", "@drain"), ("r", "commit")]


def copy_in(conn, sql):
    """Send COPY FROM and read up to the server's request for data."""
    conn._send(b"Q", sql.encode() + b"\x00")
    kind, r = conn._read_message()
    while kind == "N":
        kind, r = conn._read_message()
    assert kind == "G", (sql, kind)


def copy_out(conn, data):
    """Send the data and read the outcome, as `run` reports one."""
    conn._send(b"d", data.encode())
    conn._send(b"c", b"")
    rows = []
    while True:
        kind, r = conn._read_message()
        if kind == "Z":
            conn.status = r.byte().decode()
            return [conn.status, rows]
        if kind == "C":
            rows.append(r.cstring())
        elif kind == "E":
            code = pgclient._fields(r)["C"]
            assert code in ("40001", "23505", "23503", "40P01", "25P02", "23P01"), code
            rows.append(code)


def run(conn, sql):
    if sql.startswith("@copy-begin "):
        copy_in(conn, sql[12:])
        return "copying"
    if sql.startswith("@copy-end "):
        return copy_out(conn, sql[10:])
    if sql.startswith("@copy "):
        statement, data = sql[6:].split("\n", 1)
        copy_in(conn, statement)
        return copy_out(conn, data)
    if sql == "@disconnect":
        conn.sock.close()
        return "closed"
    if sql in ("@open", "@resume"):
        frames = [parse(VISIBLE), bind(portal="p"), execute("p", 1)] if sql == "@open" else [execute("p")]
        result = list(transcript(conn, frames + [sync]))
        assert not any(line.startswith("E ") for line in result), result
        return result
    if sql == "@notification":
        kind, r = conn._read_message()
        assert kind == "A", kind
        return [sender(conn, r.int32()), r.cstring(), r.cstring()]
    result = conn.query(sql)
    rows = []
    for r in result:
        if r.error and sql.startswith("create ") and r.error["C"] in ("23505", "42P07", "42710", "42P06", "42723") and "unique index" not in sql:
            # PostgreSQL reports the catalog's unique index when the other
            # definition came while it waited; rattleDB the usual error.
            rows.append("duplicate")
        elif r.error:
            assert r.error["C"] in ("40001", "22012", "55P03", "23505", "23503", "40P01",
                                    "21000", "55000", "25006", "25P02", "23P01", "57014",
                                    "42501", "XX000"), (sql, r.error)
            rows.append(r.error["C"])
        else:
            rows.append(r.rows if r.columns else r.tag)
    if sql == BALANCE:
        assert rows == [[["100"]]], rows
    heard = [[sender(conn, pid), channel, payload] for pid, channel, payload in result.notifications]
    return [result.status, rows] + ([heard] if heard else [])


def wait_until_blocked(watch, conn, statement):
    """Until the server shows the statement waiting for a lock, since a loaded
    machine can take long to get it there. A wait that pg_blocking_pids does
    not show is left the time it has had after two seconds."""
    time.sleep(.045)
    end = time.monotonic() + 2
    ask = f"select cardinality(pg_blocking_pids({conn.backend_pid})) > 0"
    watch.sock.settimeout(.5)
    while not statement.done() and time.monotonic() < end:
        try:
            if watch.query(ask)[0].rows == [["t"]]:
                return
        except pgclient.ProtocolError:
            # rattleDB makes even this question wait behind a request for the
            # whole database, so the statement has made one.
            return
        time.sleep(.005)


def sender(conn, pid):
    return "self" if pid == conn.backend_pid else "another"


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--port", type=int, required=True)
    parser.add_argument("--record", action="store_true")
    parser.add_argument("--only", default="", help="schedules whose name starts with this")
    args = parser.parse_args()
    path = HERE / "expected.jsonl"
    expected = {} if args.record and not args.only else dict(json.loads(line) for line in path.read_text().splitlines())
    actual = {}
    connect = lambda: pgclient.connect("127.0.0.1", args.port, timeout=3)
    with connect() as admin:
        version = admin.parameters["server_version"]
        if args.record and ("rattleDB" in version or not version.startswith("17.")):
            parser.error("record only on PostgreSQL 17")
        run(admin, SETUP)
        try:
            for name, steps in schedules():
                if not name.startswith(args.only):
                    continue
                run(admin, RESET)
                with ExitStack() as stack:
                    names = sorted(set("rsw") | {n for n, _ in steps})
                    sessions = {n: stack.enter_context(connect()) for n in names}
                    pool = stack.enter_context(ThreadPoolExecutor(3))
                    waits = {}
                    results = []
                    for i, (n, sql) in enumerate(steps):
                        try:
                            if sql.startswith("@wait "):
                                with connect() as watch:
                                    waits[n] = pool.submit(run, sessions[n], sql[6:])
                                    wait_until_blocked(watch, sessions[n], waits[n])
                                assert not waits[n].done(), waits[n].result()
                                result = "blocked"
                            elif sql == "@drain":
                                result = waits.pop(n).result(timeout=2)
                            else:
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
        if args.only:
            expected.update(actual)
            actual = {name: expected[name] for name, _ in schedules() if name in expected}
        path.write_text("".join(json.dumps(item, separators=(",", ":")) + "\n" for item in actual.items()),
                        encoding="utf8", newline="\n")
    else:
        assert actual == {name: v for name, v in expected.items() if name.startswith(args.only)}
    print(len(actual), "schedules", sum(map(len, actual.values())), "steps",
          "recorded" if args.record else "passed", version)


if __name__ == "__main__":
    main()
