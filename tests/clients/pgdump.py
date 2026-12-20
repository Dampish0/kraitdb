"""Dump Krait with pg_dump 17 and restore into empty PostgreSQL and Krait.

Provide disposable, empty servers on KRAIT_PORT (source), KRAIT_RESTORE_PORT,
and KRAIT_REF_NAME (the PostgreSQL reference container). No files are staged.
"""
import hashlib
import os
from pathlib import Path
import subprocess
from psql.run import docker

SOURCE = docker(os.getenv("KRAIT_PORT", "47391"))
DEST = docker(os.getenv("KRAIT_RESTORE_PORT", "47392"))
REF = ["docker", "exec", "-i", os.getenv("KRAIT_REF_NAME", "krait-ref-catalog")]
TABLES = ["public.goods", "warehouse.stock"]
CLEAN = b"DROP TABLE public.goods, warehouse.stock; DROP FUNCTION public.price_plus(integer); DROP FUNCTION warehouse.stamp_goods(); DROP SCHEMA warehouse;"


def sql(client, script):
    return subprocess.run(client + ["psql", "-XAtq", "-U", "krait", "-v", "ON_ERROR_STOP=1",
                                    "-f", "-"], input=script, stdout=subprocess.PIPE,
                          check=True, timeout=90).stdout


def checksums(client, empty=False):
    hashes = {}
    for table in TABLES:
        # COPY escapes delimiters and distinguishes empty strings and NULLs.
        data = sql(client, f"COPY (SELECT * FROM {table} ORDER BY 1) TO STDOUT;".encode())
        assert bool(data) != empty, (table, data)
        hashes[table] = hashlib.sha256(data).hexdigest()
    return hashes


def main():
    for client in (SOURCE, DEST, REF):
        sql(client, b"CREATE ROLE dump_owner; CREATE ROLE dump_reader;")
    sql(SOURCE, (Path(__file__).parent / "psql" / "setup.sql").read_bytes())
    try:
        sql(SOURCE, b"""ALTER TABLE goods OWNER TO dump_owner;
            GRANT SELECT ON goods TO dump_reader;
            ALTER TABLE goods ENABLE ROW LEVEL SECURITY;
            CREATE POLICY visible_goods ON goods FOR SELECT TO dump_reader USING (id = 1);""")
        roles = subprocess.run(SOURCE + ["pg_dumpall", "--roles-only"], stdout=subprocess.PIPE,
                               check=True, timeout=90).stdout
        assert b"CREATE ROLE dump_reader" in roles and b"CREATE ROLE dump_owner" in roles
        original = checksums(SOURCE)
        for args in (["--schema-only"], []):
            result = subprocess.run(SOURCE + ["pg_dump", *args], stdout=subprocess.PIPE,
                                    check=True, timeout=120)
            data = result.stdout
            assert b"CREATE SCHEMA warehouse" in data and b"COMMENT ON COLUMN" in data
            assert b"FUNCTION public.price_plus" in data and b"FUNCTION warehouse.stamp_goods" in data
            assert b"OWNER TO dump_owner" in data and b"GRANT SELECT" in data
            assert b"CREATE POLICY visible_goods" in data and b"ENABLE ROW LEVEL SECURITY" in data
            assert b"CREATE TRIGGER stamp_goods" in data
            assert b"ADD CONSTRAINT" in data and b"CREATE INDEX" in data
            assert (b"COPY public.goods" in data) == (not args)
            for name, client in [("PostgreSQL", REF), ("Krait", DEST)]:
                sql(client, data)
                try:
                    assert sql(client, b"SELECT tableowner FROM pg_tables WHERE tablename='goods';") == b"dump_owner\n"
                    assert sql(client, b"SET ROLE dump_reader; SELECT id FROM goods;") == (b"" if args else b"1\n")
                    assert sql(client, b"SELECT public.price_plus(41);") == b"42\n"
                    assert sql(client, b"SELECT obj_description('public.goods'::regclass,'pg_class');") == b"Product directory\n"
                    assert sql(client, b"BEGIN; INSERT INTO public.goods VALUES (99,'Z','trigger',false) RETURNING enabled; ROLLBACK;") == b"t\n"
                    assert sql(client, b"""SELECT pg_get_userbyid(g.grantor), g.privilege_type
                        FROM pg_class c CROSS JOIN aclexplode(c.relacl) g
                        WHERE c.relname='goods' AND pg_get_userbyid(g.grantee)='dump_reader';""") == b"dump_owner|SELECT\n"
                    restored = checksums(client, empty=bool(args))
                    if not args:
                        assert restored == original, (original, restored)
                    print(name, args or "COPY", restored)
                finally:
                    sql(client, CLEAN)
    finally:
        sql(SOURCE, CLEAN)
        for client in (SOURCE, DEST, REF):
            sql(client, b"DROP ROLE dump_reader,dump_owner;")


if __name__ == "__main__":
    main()
