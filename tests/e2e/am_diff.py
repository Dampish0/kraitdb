"""Randomized differential test of hash, GIN and GiST indexes against PostgreSQL 17.

python -B tests/e2e/am_diff.py --rattledb 127.0.0.1:PORT --ref 127.0.0.1:PORT [--rounds N] [--seed S]

Each round builds the same table on both servers, indexes it with one
scenario from tests/crash/amcases.py, applies the same mutations and
compares every query's rows (or SQLSTATE). PostgreSQL runs with
enable_seqscan = off so both servers answer through the index. A query that
differs is asked again without the reference's index: when rattleDB agrees
with that sequential scan, PostgreSQL's index lost or invented the row, and
the query is reported and counted apart. Tables are named amd_t and dropped at the end; run against a scratch database.
"""
import argparse
import os
import random
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
sys.path.insert(0, os.path.join(HERE, "..", "crash"))
import amcases
import pgclient


def run(c, sql):
    response = c.query(sql)
    last = response[-1]
    return ("error", last.error["C"]) if last.error else last.rows


SCANS = ("enable_indexscan", "enable_indexonlyscan", "enable_bitmapscan")


def without_index(c, sql):
    for name in SCANS:
        run(c, f"set {name} = off")
    run(c, "set enable_seqscan = on")
    rows = run(c, sql)
    for name in SCANS:
        run(c, f"set {name} = on")
    run(c, "set enable_seqscan = off")
    return rows


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--rattledb", required=True)
    p.add_argument("--ref", required=True)
    p.add_argument("--rounds", type=int, default=120)
    p.add_argument("--seed", type=int, default=91731)
    args = p.parse_args()
    rng = random.Random(args.seed)
    conns = [pgclient.connect(*a.split(":"), timeout=60) for a in (args.rattledb, args.ref)]
    for c in conns:
        run(c, "set enable_seqscan = off")
        run(c, "create extension if not exists btree_gist")
        run(c, "create extension if not exists btree_gin")
        run(c, "drop table if exists amd_t")
    queries = failures = reference = 0
    for i in range(args.rounds):
        scenario = amcases.SCENARIOS[i % len(amcases.SCENARIOS)]
        name, using, create, steps = amcases.workload(rng, scenario, rng.randint(20, 150))
        for sql in create + [f"create index amd_i on {{t}} {using}"]:
            got = [run(c, sql.replace("{t}", "amd_t")) for c in conns]
            assert got[0] == got[1] == [], (name, sql, got)
        for kind, sql in steps:
            got = [run(c, sql.replace("{t}", "amd_t")) for c in conns]
            if kind == "q":
                queries += 1
            if got[0] != got[1]:
                if kind == "q" and got[0] == without_index(conns[1], sql.replace("{t}", "amd_t")):
                    reference += 1
                    print("REFERENCE INDEX DIFFERS FROM ITS TABLE", name, sql, sep="\n  ")
                    continue
                failures += 1
                print("MISMATCH", name, sql, got[0], got[1], sep="\n  ")
        for c in conns:
            run(c, "drop table amd_t")
    print(f"{queries} queries in {args.rounds} rounds, {failures} mismatches, "
          f"{reference} wrong in the reference's index only")
    sys.exit(1 if failures else 0)


if __name__ == "__main__":
    main()
