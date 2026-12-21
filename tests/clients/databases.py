"""createdb, dropdb, psql -l, \\l, \\l+, \\c, \\conninfo, pg_dump -d and
pg_dumpall round trips, compared with the reference PostgreSQL 17.

Provide disposable, empty servers on RATTLEDB_PORT (source) and
RATTLEDB_RESTORE_PORT, and RATTLEDB_REF_NAME (the reference container). Stock
17 clients run in the reference image; nothing is staged on disk.
"""
import difflib
import hashlib
import os
import re
import subprocess
import sys
from psql.run import docker

SOURCE = docker(os.getenv("RATTLEDB_PORT", "47391"))
DEST = docker(os.getenv("RATTLEDB_RESTORE_PORT", "47392"))
REF = ["docker", "exec", "-i", os.getenv("RATTLEDB_REF_NAME", "rattledb-ref-catalog")]
NAMES = ("cdb_one", "cdb_two", "cdb_restore")

SESSION = r"""\l
\pset format unaligned
\l+
\pset format aligned
\c cdb_one
\conninfo
SELECT current_database();
CREATE TABLE t(i int PRIMARY KEY, v text);
INSERT INTO t SELECT g, md5(g::text) FROM generate_series(1, 200) g;
CREATE SEQUENCE s START 7;
SELECT nextval('s');
\c cdb_two
SELECT current_database(), count(*) FROM pg_tables WHERE tablename = 't';
\c cdb_one
SELECT count(*) FROM t;
\c rattledb
DROP DATABASE cdb_one;
"""


def tool(client, *args, script=None, check=True):
    result = subprocess.run(client + list(args), input=script, stdout=subprocess.PIPE,
                            stderr=subprocess.PIPE, timeout=120)
    if check and result.returncode:
        sys.exit(f"{args[0]} failed: {result.stderr.decode()}")
    return result


def psql(client, script, database="rattledb", stop=True):
    flags = ["-v", "ON_ERROR_STOP=1"] if stop else []
    return tool(client, "psql", "-X", "-U", "rattledb", "-d", database, *flags, "-f", "-",
                script=script.encode(), check=stop)


def normalize(text):
    # The `rattledb` database's ACL depends on what earlier suites granted, so
    # its rows and the row counts are left out.
    lines, skipping = [], False
    for line in text.splitlines(True):
        if re.match(r" ?rattledb *\|", line):
            skipping = True
            continue
        if skipping and (re.match(r" +\|", line) or line.startswith("rattledb=")):
            continue
        skipping = False
        lines.append(line)
    text = re.sub(r"\(\d+ rows\)", "(N rows)", "".join(lines))
    # Hosts, ports and on-disk sizes legitimately differ.
    text = re.sub(r'on host "[^"]*"( \(address "[^"]*"\))? at port "\d+"', 'on host H at port P', text)
    text = re.sub(r'via socket in "[^"]*" at port "\d+"', 'on host H at port P', text)
    return re.sub(r"\|\d+ (bytes|kB|MB)\|", "|SIZE|", text)


def table(client, database):
    data = psql(client, "COPY (SELECT * FROM t ORDER BY 1) TO STDOUT;", database).stdout
    assert data.count(b"\n") == 200, data[:200]
    return hashlib.sha256(data).hexdigest()


def session(client):
    tool(client, "createdb", "-U", "rattledb", "cdb_one")
    tool(client, "createdb", "-U", "rattledb", "-T", "template0", "-E", "UTF8", "--locale=C", "-O", "rattledb", "cdb_two")
    listing = tool(client, "psql", "-X", "-U", "rattledb", "-l").stdout.decode()
    out = psql(client, SESSION).stdout.decode()
    refused = tool(client, "createdb", "-U", "rattledb", "cdb_two", check=False)
    tool(client, "dropdb", "-U", "rattledb", "cdb_two")
    missing = tool(client, "dropdb", "-U", "rattledb", "cdb_two", check=False)
    tool(client, "dropdb", "-U", "rattledb", "--if-exists", "cdb_two")
    errors = (refused.returncode, refused.stderr.decode().strip(), missing.returncode, missing.stderr.decode().strip())
    return normalize(listing + out) + "\n" + repr(errors) + "\n"


def cleanup(client):
    for name in NAMES:
        tool(client, "dropdb", "-U", "rattledb", "--if-exists", "--force", name, check=False)


def main():
    for client in (SOURCE, DEST, REF):
        cleanup(client)
    try:
        expected, actual = session(REF), session(SOURCE)
        diff = list(difflib.unified_diff(expected.splitlines(True), actual.splitlines(True),
                                         "PostgreSQL 17", "rattleDB"))
        sys.stdout.writelines(diff)
        if diff:
            sys.exit("createdb/psql session differs")
        print("createdb, dropdb, psql -l, \\l, \\l+, \\c and \\conninfo matched PostgreSQL 17:",
              len(expected.splitlines()), "lines")
        # pg_dump -d one database into a fresh database on each server.
        tool(SOURCE, "createdb", "-U", "rattledb", "cdb_one")
        psql(SOURCE, "CREATE TABLE t(i int PRIMARY KEY, v text); INSERT INTO t SELECT g, md5(g::text) FROM generate_series(1, 200) g;"
             "CREATE ROLE cdb_reader; GRANT SELECT ON t TO cdb_reader;", "cdb_one")
        psql(SOURCE, "GRANT CONNECT, TEMPORARY ON DATABASE cdb_one TO cdb_reader; ALTER DATABASE cdb_one SET search_path = public, pg_catalog;"
             "ALTER ROLE cdb_reader IN DATABASE cdb_one SET extra_float_digits = 2;")
        original = table(SOURCE, "cdb_one")
        dump = tool(SOURCE, "pg_dump", "-U", "rattledb", "-d", "cdb_one").stdout
        assert b"CREATE TABLE public.t" in dump and b"COPY public.t" in dump
        for name, client in (("PostgreSQL", REF), ("rattleDB", DEST)):
            psql(client, "CREATE ROLE cdb_reader;", stop=False)
            tool(client, "createdb", "-U", "rattledb", "cdb_restore")
            psql(client, dump.decode(), "cdb_restore")
            assert table(client, "cdb_restore") == original, name
            print("pg_dump -d cdb_one restored into", name, original)
            tool(client, "dropdb", "-U", "rattledb", "cdb_restore")
        # pg_dumpall: roles, database entries, settings and contents.
        everything = tool(SOURCE, "pg_dumpall", "-U", "rattledb").stdout
        for needle in (b"CREATE DATABASE cdb_one", b"\\connect cdb_one", b"COPY public.t",
                       b"GRANT CONNECT,TEMPORARY ON DATABASE cdb_one TO cdb_reader;",
                       b"ALTER DATABASE cdb_one SET search_path",
                       b"ALTER ROLE cdb_reader IN DATABASE cdb_one SET extra_float_digits"):
            assert needle in everything, needle
        for name, client in (("PostgreSQL", REF), ("rattleDB", DEST)):
            psql(client, "DROP ROLE IF EXISTS cdb_reader;")
            # The bootstrap role and database already exist; psql reports
            # them and goes on.
            result = psql(client, everything.decode(), "postgres", stop=False)
            errors = [line for line in result.stderr.decode().splitlines() if "ERROR" in line]
            assert all("already exists" in e for e in errors), errors
            assert table(client, "cdb_one") == original, name
            rows = psql(client, "SELECT d.datname, s.setrole <> 0, s.setconfig FROM pg_db_role_setting s "
                        "JOIN pg_database d ON d.oid = s.setdatabase ORDER BY 2;", "cdb_one").stdout
            assert b"cdb_one" in rows and b"search_path" in rows and b"extra_float_digits=2" in rows, rows
            print("pg_dumpall restored into", name, "with", len(errors), "expected 'already exists' errors")
    finally:
        for client in (SOURCE, DEST, REF):
            cleanup(client)
            psql(client, "DROP ROLE IF EXISTS cdb_reader;", stop=False)


if __name__ == "__main__":
    main()
