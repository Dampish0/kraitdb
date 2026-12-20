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
TABLES = ["public.goods", "warehouse.stock", "public.shipments", "public.goods_view", "public.goods_saved"]
CLEAN = b"DROP VIEW public.goods_view; DROP MATERIALIZED VIEW public.goods_saved; DROP TABLE public.shipments; DROP TYPE public.location_pair,public.shipping_state; DROP DOMAIN public.item_count; DROP TABLE public.goods, warehouse.stock; DROP FUNCTION public.price_plus(integer); DROP FUNCTION warehouse.stamp_goods(); DROP SCHEMA warehouse;"


def sql(client, script):
    return subprocess.run(client + ["psql", "-XAtq", "-U", "krait", "-v", "ON_ERROR_STOP=1",
                                    "-f", "-"], input=script, stdout=subprocess.PIPE,
                          check=True, timeout=90).stdout


def checksums(client, empty=False):
    hashes = {}
    for table in TABLES:
        if empty and table == "public.goods_saved":
            continue  # schema-only dumps leave materialized views unpopulated
        # COPY escapes delimiters and distinguishes empty strings and NULLs.
        data = sql(client, f"COPY (SELECT * FROM {table} ORDER BY 1) TO STDOUT;".encode())
        assert bool(data) != empty, (table, data)
        hashes[table] = hashlib.sha256(data).hexdigest()
    return hashes


def main():
    sql(SOURCE, (Path(__file__).parent / "psql" / "setup.sql").read_bytes())
    try:
        original = checksums(SOURCE)
        for args in (["--schema-only"], []):
            result = subprocess.run(SOURCE + ["pg_dump", *args], stdout=subprocess.PIPE,
                                    check=True, timeout=120)
            data = result.stdout
            assert b"CREATE SCHEMA warehouse" in data and b"COMMENT ON COLUMN" in data
            assert b"FUNCTION public.price_plus" in data and b"FUNCTION warehouse.stamp_goods" in data
            assert b"CREATE TRIGGER stamp_goods" in data
            for ddl in [b"TYPE public.shipping_state", b"DOMAIN public.item_count", b"TYPE public.location_pair",
                        b"VIEW public.goods_view", b"MATERIALIZED VIEW public.goods_saved"]:
                assert ddl in data, ddl
            assert b"ADD CONSTRAINT" in data and b"CREATE INDEX" in data
            assert (b"COPY public.goods" in data) == (not args)
            for name, client in [("PostgreSQL", REF), ("Krait", DEST)]:
                sql(client, data)
                try:
                    assert sql(client, b"SELECT public.price_plus(41);") == b"42\n"
                    assert sql(client, b"SELECT obj_description('public.goods'::regclass,'pg_class');") == b"Product directory\n"
                    assert sql(client, b"BEGIN; INSERT INTO public.goods VALUES (99,'Z','trigger',false) RETURNING enabled; ROLLBACK;") == b"t\n"
                    restored = checksums(client, empty=bool(args))
                    if not args:
                        assert restored == original, (original, restored)
                    print(name, args or "COPY", restored)
                finally:
                    sql(client, CLEAN)
    finally:
        sql(SOURCE, CLEAN)


if __name__ == "__main__":
    main()
