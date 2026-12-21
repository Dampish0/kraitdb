-- DISCARD: what a pooler sends to hand a session to its next client.
-- setup
DROP SEQUENCE IF EXISTS dc_s;
-- setup
DROP TABLE IF EXISTS dc_t;
-- setup
DROP FUNCTION IF EXISTS dc_all();
-- setup
DROP FUNCTION IF EXISTS dc_plans();
-- setup
DROP ROLE IF EXISTS dc_user;
CREATE SEQUENCE dc_s;
CREATE TABLE dc_t(i int);
CREATE ROLE dc_user;

-- currval and lastval are forgotten, the sequence itself is not.
SELECT nextval('dc_s');
DISCARD SEQUENCES;
SELECT currval('dc_s');
SELECT lastval();
SELECT nextval('dc_s');
BEGIN;
DISCARD SEQUENCES;
ROLLBACK;
SELECT currval('dc_s');

-- Temporary tables, with their sequences, views and foreign keys.
CREATE TEMP TABLE dc_a(i serial PRIMARY KEY, v text);
CREATE TEMP TABLE dc_b(i int REFERENCES dc_a);
CREATE TEMP VIEW dc_v AS SELECT * FROM dc_a;
CREATE TEMP SEQUENCE dc_ts;
CREATE TEMP TABLE dc_c(i int) ON COMMIT DELETE ROWS;
INSERT INTO dc_a(v) VALUES ('one');
BEGIN;
DISCARD TEMP;
SELECT count(*) FROM pg_class WHERE relpersistence='t';
ROLLBACK;
SELECT * FROM dc_v;
BEGIN;
SAVEPOINT s;
DISCARD TEMPORARY;
ROLLBACK TO s;
SELECT * FROM dc_a;
COMMIT;
SELECT nextval('dc_ts');
DISCARD TEMP;
SELECT count(*) FROM pg_class WHERE relpersistence='t';
SELECT * FROM dc_a;
SELECT pg_my_temp_schema() <> 0;
CREATE TEMP TABLE dc_a(i int);
INSERT INTO dc_a VALUES (2);
SELECT * FROM dc_a;
DISCARD TEMP;

-- No ownership check, and no write in a read-only transaction is refused.
CREATE TEMP TABLE dc_a(i int);
SET ROLE dc_user;
DISCARD TEMP;
SELECT * FROM dc_a;
RESET ROLE;
CREATE TEMP TABLE dc_a(i int);
BEGIN READ ONLY;
DISCARD TEMP;
DISCARD PLANS;
DISCARD SEQUENCES;
COMMIT;
DISCARD PLANS;

-- DISCARD ALL also resets the role and every setting.
CREATE TEMP TABLE dc_a(i int);
PREPARE dc_p AS SELECT 1;
SELECT nextval('dc_s');
SET statement_timeout = '1min';
SET extra_float_digits = 0;
SET search_path = pg_catalog;
SET SESSION AUTHORIZATION dc_user;
SET default_transaction_read_only = on;
DISCARD ALL;
SELECT current_user = session_user, current_user <> 'dc_user';
SHOW statement_timeout;
SHOW extra_float_digits;
SHOW search_path;
SHOW transaction_read_only;
EXECUTE dc_p;
DEALLOCATE dc_p;
SELECT currval('dc_s');
SELECT * FROM dc_a;
SET ROLE dc_user;
DISCARD ALL;
SELECT current_user <> 'dc_user';
UPDATE dc_t SET i = 1;

-- Not inside a transaction block, a query of several statements or a function.
BEGIN;
DISCARD ALL;
SELECT 1;
ROLLBACK;
-- multi
DISCARD ALL; SELECT 1;
-- end
-- multi
SELECT 1; DISCARD ALL;
-- end
-- multi
DISCARD PLANS; DISCARD TEMP; DISCARD SEQUENCES;
-- end
DO $$ BEGIN DISCARD ALL; END $$;
DO $$ BEGIN DISCARD PLANS; DISCARD SEQUENCES; DISCARD TEMP; END $$;
CREATE FUNCTION dc_all() RETURNS void LANGUAGE sql AS 'DISCARD ALL';
SELECT dc_all();
CREATE FUNCTION dc_plans() RETURNS void LANGUAGE plpgsql AS 'begin discard plans; end';
SELECT dc_plans();

DISCARD;
DISCARD foo;
DISCARD ALL ALL;
DISCARD PLANS, TEMP;
EXPLAIN DISCARD ALL;
PREPARE dc_p AS DISCARD ALL;
-- UNLISTEN and advisory locks do not exist, so ALL has none of them to drop.
DISCARD ALL;

DROP FUNCTION dc_all();
DROP FUNCTION dc_plans();
DROP SEQUENCE dc_s;
DROP TABLE dc_t;
DROP ROLE dc_user;
