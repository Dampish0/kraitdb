"""Dump rattleDB with pg_dump 17 and restore into empty PostgreSQL and rattleDB.

Provide disposable, empty servers on RATTLEDB_PORT (source), RATTLEDB_RESTORE_PORT,
and RATTLEDB_REF_NAME (the PostgreSQL reference container). No files are staged.
"""
import hashlib
import os
from pathlib import Path
import subprocess
from psql.run import docker

SOURCE = docker(os.getenv("RATTLEDB_PORT", "47391"))
DEST = docker(os.getenv("RATTLEDB_RESTORE_PORT", "47392"))
REF = ["docker", "exec", "-i", os.getenv("RATTLEDB_REF_NAME", "rattledb-ref-catalog")]
TABLES = ["public.directory", "public.goods", "warehouse.stock", "public.orders", "public.shipments", "public.goods_view", "public.goods_saved",
          "public.readings", "public.readings_new", "public.notes", "public.knobs", "public.knobs_copy",
          "public.beast", "ONLY public.beast", "public.cat", "public.lynx", "public.herd", "public.pride"]
PARTITIONS = b"""
CREATE TABLE readings (id integer, taken date, label text DEFAULT 'none' CHECK (label <> ''), PRIMARY KEY (id, taken)) PARTITION BY RANGE (taken);
CREATE TABLE readings_old PARTITION OF readings FOR VALUES FROM (MINVALUE) TO ('2026-01-01');
CREATE TABLE readings_new PARTITION OF readings FOR VALUES FROM ('2026-01-01') TO ('2027-01-01') PARTITION BY LIST (id);
CREATE TABLE readings_few PARTITION OF readings_new (label DEFAULT 'few') FOR VALUES IN (1, 2, 3);
CREATE TABLE readings_many PARTITION OF readings_new DEFAULT;
CREATE FUNCTION note_row() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN NULL; END $$;
CREATE INDEX readings_label ON readings (lower(label));
CREATE TRIGGER stamp_readings AFTER INSERT ON readings FOR EACH ROW EXECUTE FUNCTION note_row();
ALTER TABLE readings DISABLE TRIGGER stamp_readings;
CREATE TABLE notes (part integer, id integer, taken date, body text, FOREIGN KEY (id, taken) REFERENCES readings) PARTITION BY HASH (part);
CREATE TABLE notes_even PARTITION OF notes FOR VALUES WITH (MODULUS 2, REMAINDER 0);
CREATE TABLE notes_odd PARTITION OF notes FOR VALUES WITH (MODULUS 2, REMAINDER 1);
INSERT INTO readings SELECT n, date '2025-12-28' + n FROM generate_series(1, 9) n;
INSERT INTO notes SELECT n, n, date '2025-12-28' + n, 'note ' || n FROM generate_series(1, 9) n;
"""
SETTINGS = b"""
CREATE TABLE knobs (id integer PRIMARY KEY, body text NOT NULL, pay bytea, CONSTRAINT short CHECK (length(body) < 90)) WITH (fillfactor = 70);
ALTER TABLE knobs SET (autovacuum_enabled = false), ALTER body SET STORAGE external, ALTER pay SET STORAGE plain;
ALTER TABLE knobs ALTER id SET (n_distinct = -0.5);
COMMENT ON CONSTRAINT short ON knobs IS 'keeps rows small';
CREATE INDEX knobs_body ON knobs (body) WITH (fillfactor = 80);
CREATE TABLE knobs_copy (LIKE knobs INCLUDING ALL);
ALTER TABLE knobs_copy REPLICA IDENTITY FULL;
CREATE VIEW knobs_seen WITH (security_barrier = true) AS SELECT id, body FROM knobs WHERE id > 0 WITH LOCAL CHECK OPTION;
INSERT INTO knobs VALUES (1, 'one', '\\x01'), (2, 'two', NULL);
INSERT INTO knobs_copy SELECT * FROM knobs;
"""
FAMILY = b"""
CREATE TABLE beast (id integer PRIMARY KEY, name text NOT NULL DEFAULT 'nobody', legs integer DEFAULT 4 CONSTRAINT walks CHECK (legs >= 0));
CREATE TABLE owned (keeper text DEFAULT 'zoo', CONSTRAINT kept CHECK (keeper <> '') NO INHERIT);
CREATE TABLE cat (claws integer, name text DEFAULT 'tom', PRIMARY KEY (id)) INHERITS (beast);
CREATE TABLE lynx (id integer CHECK (id > 100)) INHERITS (cat, owned);
CREATE TABLE stray (legs integer CONSTRAINT walks CHECK (legs >= 0), name text NOT NULL, id integer NOT NULL);
ALTER TABLE stray INHERIT beast;
ALTER TABLE ONLY cat ALTER legs SET DEFAULT 3;
INSERT INTO beast VALUES (1, 'ant', 6);
INSERT INTO cat (id, claws) VALUES (2, 18), (3, 20);
INSERT INTO lynx (id, claws) VALUES (101, 18);
INSERT INTO stray VALUES (4, 'emu', 5);
CREATE VIEW herd AS SELECT b.id, b.name, o.keeper, count(*) OVER (PARTITION BY b.legs) AS alike
  FROM beast b LEFT JOIN (lynx o JOIN ONLY cat c ON c.claws >= o.claws) ON o.id = b.id;
CREATE VIEW pride AS WITH RECURSIVE up(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM up WHERE n < 3)
  SELECT u.n, sum(b.legs) FILTER (WHERE b.id > u.n) AS legs, array_agg(b.name ORDER BY b.id DESC) AS names
  FROM up u CROSS JOIN beast b GROUP BY u.n HAVING count(*) > 1;
"""
# pg_dump reads the data through lo_open and loread, and the script writes it with lowrite.
LARGE = b"""
SELECT lo_from_bytea(900200, decode(repeat('00ff41', 3000), 'hex'));
ALTER LARGE OBJECT 900200 OWNER TO dump_owner;
GRANT SELECT ON LARGE OBJECT 900200 TO dump_reader;
COMMENT ON LARGE OBJECT 900200 IS 'Dumped object';
"""
LARGE_SEEN = b"""SELECT md5(lo_get(oid)), pg_get_userbyid(lomowner), lomacl, obj_description(oid, 'pg_largeobject')
    FROM pg_largeobject_metadata WHERE oid = 900200;"""
CLEAN = b"SELECT lo_unlink(oid) FROM pg_largeobject_metadata WHERE oid = 900200; DROP VIEW public.herd, public.pride; DROP TABLE public.stray, public.lynx, public.cat, public.owned, public.beast; DROP VIEW public.knobs_seen; DROP TABLE public.knobs, public.knobs_copy; DROP TABLE public.notes, public.readings; DROP FUNCTION public.note_row(); DROP VIEW public.goods_view; DROP MATERIALIZED VIEW public.goods_saved; DROP TABLE public.shipments, public.directory; DROP TYPE public.location_pair,public.shipping_state; DROP DOMAIN public.item_count; DROP SEQUENCE warehouse.batch_no; DROP TABLE public.orders, public.goods, warehouse.stock; DROP FUNCTION public.price_plus(integer); DROP FUNCTION warehouse.stamp_goods(); DROP SCHEMA warehouse;"


def sql(client, script):
    return subprocess.run(client + ["psql", "-XAtq", "-U", "rattledb", "-v", "ON_ERROR_STOP=1",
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
    sql(SOURCE, b"CREATE ROLE dump_owner; CREATE ROLE dump_reader;")
    sql(SOURCE, (Path(__file__).parent / "psql" / "setup.sql").read_bytes())
    sql(SOURCE, PARTITIONS)
    sql(SOURCE, SETTINGS)
    sql(SOURCE, FAMILY)
    try:
        sql(SOURCE, b"""ALTER TABLE goods OWNER TO dump_owner;
            GRANT SELECT ON goods,goods_view,goods_saved TO dump_reader;
            REVOKE USAGE ON TYPE shipping_state,item_count,location_pair FROM PUBLIC;
            GRANT USAGE ON TYPE shipping_state,item_count,location_pair TO dump_reader;
            ALTER TABLE goods ENABLE ROW LEVEL SECURITY;
            CREATE POLICY visible_goods ON goods FOR SELECT TO dump_reader USING (id = 1);""")
        roles = subprocess.run(SOURCE + ["pg_dumpall", "--roles-only"], stdout=subprocess.PIPE,
                               check=True, timeout=90).stdout
        assert b"CREATE ROLE dump_reader" in roles and b"CREATE ROLE dump_owner" in roles
        # The bootstrap login already exists on the restore servers.
        # Replay the fixture roles from pg_dumpall before restoring grants.
        fixture = b"\n".join(line for line in roles.splitlines()
                             if line.startswith((b"CREATE ROLE dump_", b"ALTER ROLE dump_")))
        for client in (DEST, REF):
            sql(client, fixture)
            assert sql(client, b"SELECT rolname,rolcanlogin FROM pg_roles WHERE rolname IN ('dump_reader','dump_owner') ORDER BY 1;") == b"dump_owner|f\ndump_reader|f\n"
        print("pg_dumpall restored two fixture roles on both servers")
        sql(SOURCE, LARGE)
        large = sql(SOURCE, LARGE_SEEN)
        assert b"|dump_owner|" in large and large.endswith(b"|Dumped object\n"), large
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
            for ddl in [b"TYPE public.shipping_state", b"DOMAIN public.item_count", b"TYPE public.location_pair",
                        b"VIEW public.goods_view", b"MATERIALIZED VIEW public.goods_saved"]:
                assert ddl in data, ddl
            for ddl in [b"GENERATED ALWAYS AS (lower(email)) STORED", b"CREATE UNIQUE INDEX directory_live",
                        b"INCLUDE (id) WHERE (removed IS NULL)", b"DEFERRABLE INITIALLY DEFERRED", b"EXCLUDE USING btree",
                        b"USING gin (tags) WITH (fastupdate=off)", b"USING gist (span)", b"USING hash (code)",
                        b"EXCLUDE USING gist (span WITH &&) WHERE ((quantity > 0))"]:
                assert ddl in data, (ddl, [line for line in data.splitlines() if b"directory" in line or b"folded" in line])
            assert b"ADD CONSTRAINT" in data and b"CREATE INDEX" in data
            assert b"CREATE SEQUENCE warehouse.batch_no" in data
            assert b"GENERATED ALWAYS AS IDENTITY" in data
            assert b"orders_qty_check" in data and b"UNIQUE (ref)" in data
            assert b"orders_sku_fk" in data and b"ON DELETE CASCADE" in data
            if not args:
                assert b"setval" in data and data.index(b"COPY public.orders") < data.index(b"ADD CONSTRAINT orders_sku_fk")
            for ddl in [b"PARTITION BY RANGE (taken)", b"PARTITION BY LIST (id)", b"PARTITION BY HASH (part)",
                        b"ATTACH PARTITION public.readings_many DEFAULT", b"FOR VALUES FROM (MINVALUE) TO ('2026-01-01')",
                        b"ON ONLY public.readings", b"ALTER INDEX public.readings_pkey ATTACH PARTITION public.readings_old_pkey"]:
                assert ddl in data, (ddl, [line for line in data.splitlines() if b"readings" in line])
            for ddl in [b"WITH (fillfactor='70', autovacuum_enabled='false')", b"ALTER COLUMN body SET STORAGE EXTERNAL", b"ALTER COLUMN pay SET STORAGE PLAIN",
                        b"ALTER COLUMN id SET (n_distinct=-0.5)", b"COMMENT ON CONSTRAINT short ON public.knobs_copy", b"public.knobs_copy REPLICA IDENTITY FULL",
                        b"WITH (security_barrier='true')", b"WITH LOCAL CHECK OPTION"]:
                assert ddl in data, (ddl, [line for line in data.splitlines() if b"knobs" in line or b"STORAGE" in line])
            assert (b"COPY public.goods" in data) == (not args)
            assert (b"lo_create('900200')" in data) == (not args)
            for name, client in [("PostgreSQL", REF), ("rattleDB", DEST)]:
                sql(client, data)
                try:
                    assert sql(client, b"SELECT tableowner FROM pg_tables WHERE tablename='goods';") == b"dump_owner\n"
                    assert sql(client, LARGE_SEEN) == (b"" if args else large)
                    assert sql(client, b"SET ROLE dump_reader; SELECT id FROM goods;") == (b"" if args else b"1\n")
                    assert sql(client, b"""SELECT has_table_privilege('dump_reader','goods_view','SELECT'),
                        has_table_privilege('dump_reader','goods_saved','SELECT'),
                        has_type_privilege('dump_reader','shipping_state','USAGE'),
                        has_type_privilege('dump_reader','item_count','USAGE'),
                        has_type_privilege('dump_reader','location_pair','USAGE'),
                        has_type_privilege('dump_owner','shipping_state','USAGE');""") == b"t|t|t|t|t|f\n"
                    assert sql(client, b"SELECT public.price_plus(41);") == b"42\n"
                    assert sql(client, b"SELECT obj_description('public.goods'::regclass,'pg_class');") == b"Product directory\n"
                    assert sql(client, b"BEGIN; INSERT INTO public.goods VALUES (99,'Z','trigger',false) RETURNING enabled; ROLLBACK;") == b"t\n"
                    assert sql(client, b"""SELECT pg_get_userbyid(g.grantor), g.privilege_type
                        FROM pg_class c CROSS JOIN aclexplode(c.relacl) g
                        WHERE c.relname='goods' AND pg_get_userbyid(g.grantee)='dump_reader';""") == b"dump_owner|SELECT\n"
                    assert sql(client, b"""BEGIN; INSERT INTO public.directory(id,email) VALUES(3,'CHECK') RETURNING folded;
                        SELECT count(*) FROM public.directory WHERE lower(email)='check' AND removed IS NULL; ROLLBACK;""") == b"check\n1\n"
                    assert sql(client, b"""SELECT c.relname, a.amname FROM pg_class c JOIN pg_am a ON a.oid=c.relam
                        WHERE c.relname IN ('stock_tags','stock_span','goods_code_hash','stock_span_excl') ORDER BY 1;""") == \
                        b"goods_code_hash|hash\nstock_span|gist\nstock_span_excl|gist\nstock_tags|gin\n"
                    assert sql(client, b"SET enable_seqscan=off; SELECT sku FROM warehouse.stock WHERE tags && '{3}' AND span && '[2,3)';") == \
                        (b"" if args else b"1\n")
                    assert sql(client, b"""SELECT count(*), bool_and(i.indisvalid) FROM pg_partition_tree('readings') t
                        JOIN pg_index i ON i.indrelid = t.relid;""") == b"10|t\n"
                    assert sql(client, b"""BEGIN; INSERT INTO readings VALUES (3,'2026-05-05'),(50,'2026-05-05')
                        RETURNING tableoid::regclass, label; ROLLBACK;""") == b"readings_few|none\nreadings_many|none\n"
                    restored = checksums(client, empty=bool(args))
                    if not args:
                        assert restored == original, (original, restored)
                        assert sql(client, b"SELECT nextval('warehouse.batch_no'),nextval('public.orders_id_seq'),nextval('public.orders_ref_seq');") == b"66|16|12\n"
                        assert sql(client, b"BEGIN; DELETE FROM warehouse.stock WHERE sku=1; SELECT count(*) FROM public.orders; ROLLBACK;") == b"1\n"
                    print(name, args or "COPY", restored)
                finally:
                    sql(client, CLEAN)
    finally:
        sql(SOURCE, CLEAN)
        for client in (SOURCE, DEST, REF):
            sql(client, b"DROP ROLE dump_reader,dump_owner;")


if __name__ == "__main__":
    main()
