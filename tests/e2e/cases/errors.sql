-- One or more cases for each error kind M1 lists, with SQLSTATE, message
-- and (where PostgreSQL sends one) the 1-based character position.
-- A failed statement must not break the session: the next one works.

-- setup
DROP TABLE IF EXISTS err_t;

CREATE TABLE err_t (id int PRIMARY KEY, name text NOT NULL, x int);
INSERT INTO err_t VALUES (1, 'a', NULL);

-- 42601 syntax errors.
SELEC 1;
SELECT 1 +;
SELECT (1;
SELECT 1);
SELECT * FORM err_t;
SELECT id name FROM err_t WHERE;
SELECT 'unterminated;
SELECT "unterminated;
SELECT 1 /* unterminated comment;
SELECT "";
CREATE TABLE err_x (a);
CREATE TABLE err_x (a int,);
CREATE TABLE err_x;
INSERT INTO err_t VALUES;
INSERT INTO err_t VALUES 1;
UPDATE err_t SET;
DELETE err_t;
DROP TABLE;
SELECT 1 2;
SELECT , 1;
SELECT 1 AS;
SELECT * FROM;
SELECT id FROM err_t ORDER id;
SELECT id FROM err_t LIMIT;
CREATE TABLE err_x (select int);
-- Positions count characters, not bytes.
SELECT 'héllo wörld' AS s FROM;
SELECT 1 AS ok;

-- 42P01 undefined table.
SELECT * FROM err_nope;
SELECT err_nope.id FROM err_t;
INSERT INTO err_nope VALUES (1);
UPDATE err_nope SET a = 1;
DELETE FROM err_nope;
DROP TABLE err_nope;
SELECT * FROM "ERR_T";

-- 42P07 duplicate table.
CREATE TABLE err_t (a int);
CREATE TABLE ERR_T (a int);

-- 42703 undefined column.
SELECT nope FROM err_t;
SELECT err_t.nope FROM err_t;
SELECT id FROM err_t WHERE nope = 1;
SELECT nope;
SELECT "ID" FROM err_t;
SELECT id FROM err_t ORDER BY nope;
INSERT INTO err_t (nope) VALUES (1);
UPDATE err_t SET nope = 1;
UPDATE err_t SET x = nope;
DELETE FROM err_t WHERE nope IS NULL;

-- 42702 ambiguous column (the only way without joins: duplicate aliases in ORDER BY).
SELECT id AS k, x AS k FROM err_t ORDER BY k;
SELECT 1 AS a, 2 AS a ORDER BY a;

-- 42804 datatype mismatch.
SELECT id FROM err_t WHERE id;
SELECT id FROM err_t WHERE name;
INSERT INTO err_t VALUES (true, 'b', NULL);
INSERT INTO err_t VALUES (2, 'b', 'x'::text);
UPDATE err_t SET x = false;
UPDATE err_t SET x = 1 WHERE 5;
DELETE FROM err_t WHERE 'x'::text;

-- 42883 undefined function or operator.
SELECT nofunc();
SELECT nofunc(id) FROM err_t;
SELECT upper(1);
SELECT 1 || 2;
SELECT 'a'::text - 'b'::text;
SELECT true * false;
SELECT -true;

-- 22P02 invalid text representation.
SELECT 'x'::int;
SELECT 'x'::int8;
SELECT 'x'::float8;
SELECT 'x'::bool;
SELECT id FROM err_t WHERE id = 'one';
INSERT INTO err_t VALUES ('two', 'b', NULL);
SELECT 'abc'::text::int;

-- 22003 numeric value out of range.
SELECT 2147483647 + 1;
SELECT '3000000000'::int;
SELECT 9223372036854775807 + 1;
SELECT '1e999'::float8;

-- 22012 division by zero.
SELECT 1 / 0;
SELECT 1 % 0;
-- x is NULL, so x - x is NULL and there is no division by zero.
SELECT id / (x - x) FROM err_t;
SELECT 1 / (id - 1) FROM err_t;

-- 23502 not-null violation, 23505 unique violation.
INSERT INTO err_t VALUES (2, NULL, NULL);
INSERT INTO err_t VALUES (NULL, 'b', NULL);
INSERT INTO err_t VALUES (1, 'dup', NULL);
UPDATE err_t SET name = NULL;

-- The session is still usable and nothing above changed the table.
SELECT * FROM err_t ORDER BY id;

DROP TABLE err_t;
