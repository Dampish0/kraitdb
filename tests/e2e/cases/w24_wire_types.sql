-- The type of an expression where an oid, name or reg* value stands beside another type.
-- setup
DROP SCHEMA IF EXISTS w24_wire CASCADE;
CREATE SCHEMA w24_wire;
SET search_path TO w24_wire;
CREATE TABLE o(a oid, n name, c regclass, i int, t text);
INSERT INTO o VALUES (1,'n','pg_class',2,'t');
SELECT coalesce(a, i), coalesce(i, a), coalesce(t, n), coalesce(n, t), greatest(a, i), nullif(a, i), array[a, i], array[n, t] FROM o;
SELECT coalesce((SELECT a FROM o), 2), CASE WHEN true THEN (SELECT n FROM o) ELSE 'x' END, coalesce((VALUES (1::oid)), 2), ARRAY(SELECT a FROM o), ARRAY(SELECT n FROM o), ARRAY(SELECT c FROM o);
WITH w AS (SELECT a, n FROM o) SELECT coalesce((SELECT a FROM w), 1), ARRAY(SELECT a FROM w), CASE WHEN false THEN 'z' ELSE (SELECT n FROM w) END FROM w;
SELECT pg_typeof((SELECT a FROM o)), pg_typeof(coalesce((SELECT a FROM o), 2)), pg_typeof(ARRAY(SELECT n FROM o));
SELECT (SELECT c FROM o)::text;
-- teardown
DROP SCHEMA w24_wire CASCADE;
