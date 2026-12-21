"""Randomized differential test of hash, GIN and GiST indexes against PostgreSQL 17.

python -B tests/e2e/am_diff.py --rattledb 127.0.0.1:PORT --ref 127.0.0.1:PORT [--rounds N] [--seed S]

Each round builds the same table on both servers, indexes it with one
scenario from tests/crash/amcases.py, applies the same mutations and
compares every query's rows (or SQLSTATE). PostgreSQL runs with
enable_seqscan = off so both servers answer through the index. Tables are
named amd_t and dropped at the end; run against a scratch database.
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
        run(c, "drop table if exists amd_t")
    queries = failures = 0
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
                failures += 1
                print("MISMATCH", name, sql, got[0], got[1], sep="\n  ")
        for c in conns:
            run(c, "drop table amd_t")
    print(f"{queries} queries in {args.rounds} rounds, {failures} mismatches")
    sys.exit(1 if failures else 0)


if __name__ == "__main__":
    main()
