-- regcollation: input, output, casts, to_regcollation and columns.
-- setup
DROP SCHEMA IF EXISTS w20_rc CASCADE;
CREATE SCHEMA w20_rc;
SET search_path = w20_rc;
SELECT '"C"'::regcollation, 'pg_catalog."C"'::regcollation, 'pg_catalog.default'::regcollation, '"POSIX"'::regcollation, 'default'::regcollation, '950'::regcollation, 'ucs_basic'::regcollation;
SELECT 950::regcollation, 0::regcollation, 123456::regcollation, '-'::regcollation, 100::oid::regcollation, 951::bigint::regcollation;
SELECT ' "C" '::regcollation, 'PG_CATALOG."C"'::regcollation;
SELECT '"C"'::regcollation::oid, '"C"'::regcollation::text, '"default"'::regcollation::int, '"C"'::regcollation::bigint, pg_typeof('"C"'::regcollation);
SELECT '"C"'::text::regcollation, pg_typeof(to_regcollation('"C"'));
SELECT 'nope'::regcollation;
SELECT 'C'::regcollation;
SELECT 'x.y'::regcollation;
SELECT 'public."C"'::regcollation;
SELECT '"C'::regcollation;
SELECT '99999999999'::regcollation;
SELECT to_regcollation('"C"'), to_regcollation('nope'), to_regcollation('123'), to_regcollation('x.y'), to_regcollation('-'), to_regcollation('public."C"'), to_regcollation('"C'), to_regcollation(NULL);
SELECT '{"\"C\"",950}'::regcollation[], ARRAY['"C"'::regcollation]::oid[];
CREATE TABLE rc(c regcollation PRIMARY KEY, a regcollation[]);
INSERT INTO rc VALUES ('"C"', '{"\"POSIX\""}'), ('0', '{}'), (962, NULL);
SELECT * FROM rc ORDER BY c;
SELECT c FROM rc WHERE c = '"C"'::regcollation;
SELECT coalesce(c, 0), array[c, 950] FROM rc ORDER BY 1;
SELECT format_type(atttypid, atttypmod), atttypid, attlen, attbyval, attalign FROM pg_attribute WHERE attrelid = 'rc'::regclass AND attnum > 0 ORDER BY attnum;
SELECT to_regtype('regcollation'), '4191'::regtype, 'regcollation[]'::regtype;
CREATE VIEW rv AS SELECT '"C"'::regcollation AS x, c FROM rc;
SELECT * FROM rv ORDER BY c;
SELECT pg_get_viewdef('rv');
DROP SCHEMA w20_rc CASCADE;
