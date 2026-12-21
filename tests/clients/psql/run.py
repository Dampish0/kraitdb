"""Compare stock psql 17 output on an empty disposable database.

Run with --reference against the local reference container. Otherwise use
RATTLEDB_PORT. The runner cleans up the fixture tables, routines and schema.
"""
import argparse
import difflib
import os
import re
from pathlib import Path
import subprocess
import sys

HERE = Path(__file__).parent
IMAGE = "postgres:17-alpine"


def docker(port):
    return ["docker", "run", "--rm", "-i", "--pull=never",
            "--add-host=host.docker.internal:host-gateway", "-e", "PGUSER=rattledb",
            "-e", "PGHOST=host.docker.internal", "-e", f"PGPORT={port}", IMAGE]


def run(client, sql):
    return subprocess.run(client + ["psql", "-X", "-U", "rattledb", "-v", "ON_ERROR_STOP=1"],
                          input=sql, text=True, capture_output=True, timeout=90)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--reference", action="store_true")
    parser.add_argument("--record", action="store_true")
    args = parser.parse_args()
    if args.record and not args.reference:
        parser.error("--record needs --reference")
    client = (["docker", "exec", "-i", os.getenv("RATTLEDB_REF_NAME", "rattledb-ref-catalog")]
              if args.reference else docker(os.getenv("RATTLEDB_PORT", "47391")))
    setup = run(client, (HERE / "setup.sql").read_text() + """
        CREATE ROLE catalog_reader;
        GRANT SELECT ON goods,goods_view,goods_saved TO catalog_reader;
        REVOKE USAGE ON TYPE shipping_state,item_count,location_pair FROM PUBLIC;
        GRANT USAGE ON TYPE shipping_state,item_count,location_pair TO catalog_reader;
        GRANT UPDATE(label) ON goods TO catalog_reader;
        CREATE POLICY view_goods ON goods TO catalog_reader USING (id > 0);
        ALTER DEFAULT PRIVILEGES IN SCHEMA warehouse GRANT SELECT ON TABLES TO catalog_reader;
    """)
    if setup.returncode:
        sys.exit(setup.stderr)
    try:
        # A failed meta-command must not obscure the following comparisons.
        commands = (HERE / "commands.sql").read_text()
        result = run(client, "\\set ON_ERROR_STOP off\n" + commands)
        if result.stderr:
            print(result.stderr, file=sys.stderr)
        # Session numbers vary with the server and previous connections.
        result.stdout = re.sub(r"pg_temp_[0-9]+", "pg_temp_N", result.stdout)
        expected = HERE / "expected.out"
        if args.record:
            if result.returncode or result.stderr:
                sys.exit("failed to record psql session")
            expected.write_text(result.stdout, newline="\n")
            return
        diff = list(difflib.unified_diff(expected.read_text().splitlines(True),
                                         result.stdout.splitlines(True), "PostgreSQL 17", "actual"))
        sys.stdout.writelines(diff)
        if diff or result.returncode or result.stderr:
            sys.exit(1)
        print(len(commands.splitlines()), "psql commands matched")
    finally:
        cleanup = run(client, "DROP VIEW public.goods_view; DROP MATERIALIZED VIEW public.goods_saved; DROP TABLE public.shipments, public.directory; DROP TYPE public.location_pair,public.shipping_state; DROP DOMAIN public.item_count; DROP SEQUENCE warehouse.batch_no; DROP TABLE public.orders, public.goods, warehouse.stock; DROP FUNCTION public.price_plus(integer); DROP FUNCTION warehouse.stamp_goods(); DROP SCHEMA warehouse; DROP ROLE catalog_reader;")
        if cleanup.returncode:
            sys.exit(cleanup.stderr)


if __name__ == "__main__":
    main()
