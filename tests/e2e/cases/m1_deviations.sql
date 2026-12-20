-- Places where docs/milestones/M1.md says Krait deliberately differs from
-- PostgreSQL. Statements marked '-- expect: ERROR XXXXX' are not sent to
-- PostgreSQL; against Krait only their SQLSTATE is checked. Everything else
-- here is recorded from PostgreSQL as usual.

-- setup
DROP TABLE IF EXISTS dev_t;

-- Transactions: BEGIN is not supported yet. COMMIT and ROLLBACK outside a
-- transaction behave as in PostgreSQL (WARNING 25P01).
-- expect: ERROR 0A000
BEGIN;
COMMIT;
ROLLBACK;
-- expect: ERROR 0A000
BEGIN TRANSACTION;
SELECT 'not in a transaction' AS state;
COMMIT;

-- Types that are not supported yet give 0A000 instead of a silent substitute.
-- expect: ERROR 0A000
CREATE TABLE dev_t (x real);
-- expect: ERROR 0A000
CREATE TABLE dev_t (x float4);
-- expect: ERROR 0A000
CREATE TABLE dev_t (x smallint);
-- expect: ERROR 0A000
CREATE TABLE dev_t (x numeric);
-- expect: ERROR 0A000
CREATE TABLE dev_t (x numeric(10, 2));
-- expect: ERROR 0A000
CREATE TABLE dev_t (x date);
-- expect: ERROR 0A000
CREATE TABLE dev_t (x timestamp);
-- expect: ERROR 0A000
SELECT '1.5'::real;
-- expect: ERROR 0A000
SELECT CAST(1 AS smallint);
-- expect: ERROR 0A000
SELECT 1::numeric;
-- expect: ERROR 0A000
SELECT '2026-12-20'::date;
-- None of those created the table.
SELECT * FROM dev_t;

-- avg waits for numeric.
CREATE TABLE dev_t (i int, f float8);
INSERT INTO dev_t VALUES (1, 1.5), (2, 2.5);
-- expect: ERROR 0A000
SELECT avg(i) FROM dev_t;
-- expect: ERROR 0A000
SELECT avg(f) FROM dev_t;
-- sum(int8) is numeric, as in PostgreSQL.
SELECT sum(i::int8) FROM dev_t;

-- Expressions nested deeper than 200 levels give 54001 (PostgreSQL's limit
-- is the stack size, so it accepts these).
-- expect: ERROR 54001
SELECT ((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((1))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))));
-- expect: ERROR 54001
SELECT 1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))));

DROP TABLE dev_t;
