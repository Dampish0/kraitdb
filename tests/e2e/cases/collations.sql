-- Collations: the server compares bytes, so those that do are accepted and
-- their names kept.
DROP TABLE IF EXISTS coll, coll_like, coll_part, coll_dom;
DROP VIEW IF EXISTS coll_view;
DROP DOMAIN IF EXISTS coll_text;
DROP COLLATION IF EXISTS coll_a, coll_b, coll_c, coll_d, coll_e;
SELECT 'b' COLLATE "C" < 'a' COLLATE "C", 'B' < 'a' COLLATE "POSIX";
SELECT x FROM (VALUES ('b'), ('B'), ('a'), ('_')) v(x) ORDER BY x COLLATE "C";
SELECT x FROM (VALUES ('b'), ('B'), ('a')) v(x) ORDER BY x COLLATE pg_catalog."POSIX" DESC;
SELECT 'a' COLLATE "default", 'a' COLLATE "ucs_basic", 'a' COLLATE "pg_c_utf8", lower('A' COLLATE "C");
SELECT 'a' COLLATE "en_US.nope";
SELECT 'a' COLLATE c;
SELECT 'a' COLLATE nowhere."C";
SELECT 'a' COLLATE public."C";
SELECT 1 COLLATE "C";
SELECT ARRAY['a'] COLLATE "C";
SELECT 'a' COLLATE "C" = 'a' COLLATE "POSIX";
SELECT 'a' COLLATE "C" || 'b' COLLATE "POSIX";
SELECT lower('a' COLLATE "C") < 'b' COLLATE "POSIX";
SELECT 'a' COLLATE "C" = 'a' COLLATE "C", 'a' COLLATE "C" COLLATE "POSIX" = 'a';
SELECT length('a' COLLATE "C") = length('b' COLLATE "POSIX");
SELECT collation for ('a'), collation for ('a'::text), collation for ('a' COLLATE "C"), collation for (NULL);
SELECT collation for (1);

CREATE TABLE coll (id int PRIMARY KEY, a text COLLATE "C", b varchar(10) COLLATE "POSIX", c text COLLATE "default",
    d char(3) COLLATE ucs_basic, e text COLLATE pg_catalog."pg_c_utf8", f text, g text[] COLLATE "C" NOT NULL DEFAULT '{}');
CREATE TABLE coll_bad (n int COLLATE "C");
CREATE TABLE coll_bad (n text COLLATE "nope");
INSERT INTO coll VALUES (1, 'b', 'b', 'b', 'b', 'b', 'b'), (2, 'B', 'B', 'B', 'B', 'B', 'B'), (3, 'a', 'a', 'a', 'a', 'a', 'a');
SELECT a, b FROM coll ORDER BY a;
SELECT a FROM coll WHERE a = 'a' COLLATE "C";
SELECT collation for (a), collation for (b), collation for (c), collation for (e), collation for (f) FROM coll WHERE id = 1;
SELECT a.attname, c.collname FROM pg_attribute a LEFT JOIN pg_collation c ON c.oid = a.attcollation
    WHERE a.attrelid = 'coll'::regclass AND a.attnum > 0 ORDER BY a.attnum;
SELECT column_name, collation_catalog IS NOT NULL, collation_schema, collation_name FROM information_schema.columns
    WHERE table_name = 'coll' ORDER BY ordinal_position;
CREATE INDEX coll_ix ON coll (a, b COLLATE "C", f COLLATE "C" DESC, lower(f) COLLATE "POSIX");
CREATE INDEX coll_ix2 ON coll (f, a COLLATE "POSIX");
CREATE INDEX coll_ix3 ON coll (a COLLATE "C", c COLLATE "default");
CREATE INDEX coll_bad_ix ON coll (id COLLATE "C");
CREATE UNIQUE INDEX coll_uq ON coll (f COLLATE "C");
INSERT INTO coll (id, f) VALUES (9, 'a');
SELECT pg_get_indexdef(indexrelid), indcollation FROM pg_index WHERE indrelid = 'coll'::regclass ORDER BY indexrelid;
CREATE VIEW coll_view AS SELECT a, b, f, f COLLATE "C" AS g FROM coll;
SELECT pg_get_viewdef('coll_view'::regclass);
CREATE TABLE coll_like (id int, a text COLLATE "C", b varchar(10) COLLATE "POSIX", c text, d char(3) COLLATE ucs_basic,
    e text COLLATE "pg_c_utf8", f text, g text[] COLLATE "C");
ALTER TABLE coll_like ALTER COLUMN a TYPE text, ALTER COLUMN f TYPE varchar(20) COLLATE "C";
ALTER TABLE coll_like ADD COLUMN h text COLLATE "POSIX";
ALTER TABLE coll_like ALTER COLUMN id TYPE bigint COLLATE "C";
SELECT column_name, collation_name FROM information_schema.columns WHERE table_name = 'coll_like' ORDER BY ordinal_position;
CREATE DOMAIN coll_text AS text COLLATE "C" NOT NULL;
CREATE DOMAIN coll_bad_dom AS int COLLATE "C";
CREATE TABLE coll_dom (x coll_text, y coll_text COLLATE "POSIX");
SELECT column_name, collation_name FROM information_schema.columns WHERE table_name = 'coll_dom' ORDER BY ordinal_position;
SELECT typname, typcollation FROM pg_type WHERE typname = 'coll_text';
CREATE TABLE coll_part (k text COLLATE "C", n int) PARTITION BY RANGE (k COLLATE "C");
CREATE TABLE coll_part_1 PARTITION OF coll_part FOR VALUES FROM ('A') TO ('n');
INSERT INTO coll_part VALUES ('B', 1), ('a', 2);
SELECT * FROM coll_part ORDER BY k;
SELECT attcollation FROM pg_attribute WHERE attrelid = 'coll_part_1'::regclass AND attname = 'k';

SELECT oid, collname, collnamespace, collprovider, collisdeterministic, collencoding, collcollate, collctype, colllocale
    FROM pg_collation WHERE oid IN (100, 950, 951, 962, 811) ORDER BY oid;
CREATE COLLATION coll_a (locale = 'C');
CREATE COLLATION coll_b (provider = builtin, locale = 'C.UTF-8');
CREATE COLLATION coll_c FROM "C";
CREATE COLLATION coll_d (lc_collate = 'C', lc_ctype = 'POSIX');
CREATE COLLATION coll_a (locale = 'C');
CREATE COLLATION IF NOT EXISTS coll_a (locale = 'C');
CREATE COLLATION coll_bad (provider = builtin, locale = 'en');
-- expect: ERROR 42601
CREATE COLLATION coll_bad ();
-- expect: ERROR 42601
CREATE COLLATION coll_bad (locale = 'C', foo = 'x');
CREATE COLLATION coll_bad (lc_collate = 'C');
CREATE COLLATION coll_bad (provider = xyz, locale = 'C');
CREATE COLLATION coll_bad (locale = 'C', deterministic = false);
CREATE COLLATION coll_bad (locale = 'C', lc_ctype = 'C');
SELECT collname, collprovider, collisdeterministic, collencoding, collcollate, collctype, colllocale
    FROM pg_collation WHERE collname LIKE 'coll\_%' ORDER BY collname;
COMMENT ON COLLATION coll_a IS 'bytes';
SELECT obj_description(oid, 'pg_collation') FROM pg_collation WHERE collname = 'coll_a';
ALTER COLLATION coll_a RENAME TO coll_c;
ALTER COLLATION coll_a RENAME TO coll_e;
ALTER COLLATION coll_e OWNER TO CURRENT_USER;
ALTER COLLATION coll_e REFRESH VERSION;
ALTER TABLE coll ADD COLUMN h text COLLATE coll_e;
SELECT collation for (h) FROM coll WHERE id = 1;
DROP COLLATION coll_e;
DROP COLLATION "C";
DROP COLLATION coll_nope;
DROP COLLATION IF EXISTS coll_nope;
DROP COLLATION coll_e CASCADE;
SELECT column_name FROM information_schema.columns WHERE table_name = 'coll' ORDER BY ordinal_position;
DROP COLLATION coll_b, coll_c, coll_d;
DROP VIEW coll_view;
DROP TABLE coll, coll_like, coll_part, coll_dom;
DROP DOMAIN coll_text;
SELECT count(*) FROM pg_collation WHERE collname LIKE 'coll\_%';
