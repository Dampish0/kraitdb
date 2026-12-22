-- Large objects: the server functions, descriptors, savepoints, privileges and catalogs.
-- setup
DROP TABLE IF EXISTS lobs_rows;
-- setup
SELECT lo_unlink(oid) FROM pg_largeobject_metadata WHERE oid BETWEEN 900000 AND 900099;
-- setup
DROP ROLE IF EXISTS lobs_a;
-- setup
DROP ROLE IF EXISTS lobs_b;

-- creation
SELECT lo_create(900001);
SELECT lo_create(900001);
SELECT lo_from_bytea(900002, 'hello world');
SELECT lo_from_bytea(900002, 'again');
SELECT lo_get(900002);
SELECT lo_get(900002, 6, 3);
SELECT lo_get(900002, 6, 100);
SELECT lo_get(900002, 100, 3);
SELECT lo_get(900002, 0, -1);
SELECT lo_get(900002, -1, 1);
SELECT lo_get(900099);
SELECT lo_get(900099, 0, -1);
SELECT lo_put(900002, 6, 'THERE');
SELECT lo_get(900002);
SELECT lo_put(900002, 14, 'x');
SELECT lo_get(900002);
SELECT lo_put(900002, -1, 'x');
SELECT lo_put(900099, 0, 'x');
SELECT lo_creat(-1) > 0 AS made;
SELECT lo_unlink(oid) FROM pg_largeobject_metadata WHERE oid NOT IN (900001, 900002);
SELECT lo_get(NULL::oid), lo_create(NULL);

-- pages: only written ones are stored
SELECT lo_put(900001, 4096, 'abc');
SELECT loid, pageno, length(data) FROM pg_largeobject WHERE loid = 900001 ORDER BY pageno;
SELECT length(lo_get(900001)), lo_get(900001, 2040, 12), lo_get(900001, 4090, 20);
SELECT lo_put(900001, 2040, decode(repeat('ab', 16), 'hex'));
SELECT pageno, length(data) FROM pg_largeobject WHERE loid = 900001 ORDER BY pageno;
SELECT lo_get(900001, 2036, 24);

-- descriptors belong to the transaction
SELECT lo_open(900002, 262144);
SELECT loread(0, 10);
BEGIN;
SELECT lo_open(900002, 393216);
SELECT loread(0, 5);
SELECT lo_tell(0);
SELECT lowrite(0, ',,,');
SELECT lo_tell64(0);
SELECT lo_lseek(0, 0, 0);
SELECT loread(0, 100);
SELECT lo_lseek(0, -5, 2);
SELECT loread(0, -1);
SELECT loread(0, 2);
SELECT lo_lseek64(0, 1, 1);
SELECT lo_open(900002, 262144);
SELECT lo_close(0);
SELECT lo_open(900001, 262144);
SELECT lo_close(0);
SELECT lo_close(1);
COMMIT;
BEGIN;
SELECT loread(0, 1);
ROLLBACK;
BEGIN;
SELECT lo_close(7);
ROLLBACK;
BEGIN;
SELECT lo_open(900002, 0);
ROLLBACK;
BEGIN;
SELECT lo_open(900099, 0);
ROLLBACK;
BEGIN;
SELECT lo_open(900099, 262144);
ROLLBACK;
BEGIN;
SELECT lo_open(900002, 262144);
SELECT lowrite(0, 'x');
ROLLBACK;
BEGIN;
SELECT lo_open(900002, 262144);
SELECT lo_truncate(0, 1);
ROLLBACK;
BEGIN;
SELECT lo_open(900002, 131072);
SELECT lo_lseek(0, 0, 7);
ROLLBACK;
BEGIN;
SELECT lo_open(900002, 131072);
SELECT lo_lseek(0, -1, 0);
ROLLBACK;
BEGIN;
SELECT lo_open(900002, 131072);
SELECT lo_truncate(0, -1);
ROLLBACK;
BEGIN;
SELECT lo_open(900002, 393216);
SELECT lo_lseek64(0, 4398046509056, 0);
SELECT lo_tell64(0);
SELECT lo_tell(0);
ROLLBACK;
BEGIN;
SELECT lo_open(900002, 393216);
SELECT lo_lseek64(0, 4398046511104, 0);
ROLLBACK;
BEGIN;
SELECT lo_open(900002, 393216);
SELECT lo_lseek(0, 2147483647, 0);
SELECT lo_lseek(0, 1, 1);
ROLLBACK;

-- truncation
BEGIN;
SELECT lo_open(900001, 393216);
SELECT lo_truncate(0, 2050);
SELECT pageno, length(data) FROM pg_largeobject WHERE loid = 900001 ORDER BY pageno;
SELECT lo_truncate64(0, 6144);
SELECT pageno, length(data) FROM pg_largeobject WHERE loid = 900001 ORDER BY pageno;
SELECT lo_truncate(0, 0);
SELECT pageno, length(data) FROM pg_largeobject WHERE loid = 900001 ORDER BY pageno;
ROLLBACK;
SELECT length(lo_get(900001));

-- a read-only descriptor sees the object as it was opened
BEGIN;
SELECT lo_put(900002, 0, 'ORIGINAL!!');
SELECT lo_open(900002, 262144);
SELECT lo_open(900002, 393216);
SELECT lowrite(1, 'changed');
SELECT loread(0, 7);
SELECT lo_lseek(0, 0, 0);
SELECT lo_lseek(1, 0, 0);
SELECT loread(1, 7);
SELECT lo_truncate(1, 2);
SELECT loread(0, 20);
ROLLBACK;

-- savepoints
BEGIN;
SELECT lo_open(900002, 393216);
SELECT lowrite(0, 'AB');
SAVEPOINT s;
SELECT lo_open(900001, 262144);
SELECT lowrite(0, 'CD');
SELECT lo_create(900003);
SELECT lo_unlink(900001);
ROLLBACK TO s;
SELECT lo_tell(0);
SELECT lo_get(900002, 0, 4);
SELECT count(*) FROM pg_largeobject_metadata WHERE oid IN (900001, 900003);
SELECT lo_close(1);
ROLLBACK;
SELECT lo_get(900002, 0, 5);
BEGIN;
SELECT lo_open(900001, 262144);
SELECT lo_unlink(900001);
SELECT loread(0, 1);
ROLLBACK;

-- read-only transactions
BEGIN READ ONLY;
SELECT lo_get(900002, 0, 2);
SELECT lo_open(900002, 262144);
SELECT loread(0, 3);
SELECT lo_lseek(0, 0, 2);
SELECT lo_close(0);
COMMIT;
BEGIN READ ONLY;
SELECT lo_create(900004);
ROLLBACK;
BEGIN READ ONLY;
SELECT lo_open(900002, 131072);
ROLLBACK;
BEGIN READ ONLY;
SELECT lo_put(900002, 0, 'x');
ROLLBACK;
BEGIN READ ONLY;
SELECT lo_unlink(900002);
ROLLBACK;
BEGIN READ ONLY;
SELECT lo_from_bytea(0, 'x');
ROLLBACK;
BEGIN READ ONLY;
SELECT lowrite(0, 'x');
ROLLBACK;
BEGIN READ ONLY;
SELECT lo_truncate(0, 1);
ROLLBACK;

-- privileges
CREATE ROLE lobs_a;
CREATE ROLE lobs_b;
SELECT lo_from_bytea(900005, 'secret');
SET ROLE lobs_a;
SELECT lo_get(900005);
SELECT lo_put(900005, 0, 'x');
SELECT lo_unlink(900005);
BEGIN;
SELECT lo_open(900005, 262144);
ROLLBACK;
SELECT lo_import('/nonexistent');
SELECT lo_export(900005, '/nonexistent');
GRANT SELECT ON LARGE OBJECT 900005 TO lobs_a;
SELECT count(*) FROM pg_largeobject;
SELECT count(*) > 0 FROM pg_largeobject_metadata;
ALTER LARGE OBJECT 900005 OWNER TO lobs_a;
COMMENT ON LARGE OBJECT 900005 IS 'no';
SELECT lo_from_bytea(900006, 'mine');
RESET ROLE;
SELECT lomacl FROM pg_largeobject_metadata WHERE oid = 900005;
GRANT INSERT ON LARGE OBJECT 900005 TO lobs_a;
GRANT SELECT ON LARGE OBJECT 900099 TO lobs_a;
GRANT SELECT ON LARGE OBJECT 900005 TO lobs_a;
SELECT lomowner::regrole, lomacl FROM pg_largeobject_metadata WHERE oid = 900005;
SET ROLE lobs_a;
SELECT lo_get(900005);
SELECT lo_put(900005, 0, 'x');
GRANT SELECT ON LARGE OBJECT 900005 TO lobs_b;
RESET ROLE;
GRANT ALL ON LARGE OBJECT 900005, 900006 TO lobs_b WITH GRANT OPTION;
SELECT oid, lomacl FROM pg_largeobject_metadata WHERE oid IN (900005, 900006) ORDER BY oid;
REVOKE UPDATE ON LARGE OBJECT 900006 FROM lobs_b;
SELECT lomacl FROM pg_largeobject_metadata WHERE oid = 900006;
DROP ROLE lobs_a;
ALTER LARGE OBJECT 900099 OWNER TO lobs_a;
COMMENT ON LARGE OBJECT 900099 IS 'none';
COMMENT ON LARGE OBJECT 900005 IS 'a secret';
SELECT objoid, classoid::regclass, objsubid, description FROM pg_description WHERE objoid = 900005;
SELECT obj_description(900005, 'pg_largeobject');
COMMENT ON LARGE OBJECT 900005 IS NULL;
SELECT obj_description(900005, 'pg_largeobject');
ALTER LARGE OBJECT 900005 OWNER TO lobs_a;
SELECT lomowner::regrole, lomacl FROM pg_largeobject_metadata WHERE oid = 900005;
REASSIGN OWNED BY lobs_a TO lobs_b;
SELECT oid, lomowner::regrole, lomacl FROM pg_largeobject_metadata WHERE oid IN (900005, 900006) ORDER BY oid;
DROP ROLE lobs_b;
DROP OWNED BY lobs_b;
SELECT count(*) FROM pg_largeobject_metadata WHERE oid IN (900005, 900006);
DROP ROLE lobs_a;
DROP ROLE lobs_b;
SELECT acldefault('L', 10);

-- a scan of a table calls the functions row by row
CREATE TABLE lobs_rows (o bigint);
INSERT INTO lobs_rows VALUES (900011), (900012);
SELECT lo_create(o) FROM lobs_rows;
SELECT lo_put(o, 0, 'x') FROM lobs_rows;
SELECT length(lo_get(o)) FROM lobs_rows;
UPDATE lobs_rows SET o = o + 0 * lo_unlink(o);
SELECT lo_from_bytea(o, 'abc') FROM lobs_rows WHERE o > 0;
DELETE FROM lobs_rows WHERE lo_unlink(o) = 1;
SELECT count(*) FROM pg_largeobject_metadata WHERE oid IN (900011, 900012);
INSERT INTO lobs_rows VALUES (lo_from_bytea(900013, 'v'));
SELECT o, lo_get(o) FROM lobs_rows;
BEGIN;
SELECT lo_open(o, 393216) FROM lobs_rows;
SELECT lowrite(0, 'abc') FROM lobs_rows;
SELECT lo_get(900013);
ROLLBACK;
SELECT lo_unlink(o) FROM lobs_rows;
DROP TABLE lobs_rows;

-- catalogs and signatures
SELECT oid, proname, proargtypes, prorettype::regtype FROM pg_proc WHERE proname IN ('lo_open', 'loread', 'lowrite', 'lo_get', 'lo_put', 'lo_create') ORDER BY oid;

-- cleanup
SELECT lo_unlink(oid) FROM pg_largeobject_metadata WHERE oid BETWEEN 900000 AND 900099;
