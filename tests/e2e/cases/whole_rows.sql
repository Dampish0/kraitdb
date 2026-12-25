-- setup
DROP VIEW IF EXISTS wr_v;
DROP TABLE IF EXISTS wr_t, wr_u, wr_p, wr_ck, wr_e, wr_d;
DROP TYPE IF EXISTS wr_c;
CREATE TABLE wr_t (a int, b text, c timestamp);
INSERT INTO wr_t VALUES (1, 'x y', '2024-03-02 1:2'), (2, NULL, NULL);
CREATE TABLE wr_u (a int, t int);
INSERT INTO wr_u VALUES (7, 8);
CREATE VIEW wr_v AS SELECT a, b FROM wr_t;
-- whole rows of tables, views, subqueries, CTEs, VALUES and functions
SELECT t::text FROM wr_t t ORDER BY a;
SELECT wr_t::text FROM wr_t ORDER BY a;
SELECT pg_typeof(t), pg_typeof(t.*) FROM wr_t t LIMIT 1;
SELECT pg_typeof(wr_v) FROM wr_v LIMIT 1;
SELECT s, pg_typeof(s) FROM (SELECT 1 AS x, 'a'::text AS y) s;
WITH w AS (SELECT 1 AS x) SELECT w, pg_typeof(w) FROM w;
SELECT v, pg_typeof(v) FROM (VALUES (1, 2)) v(p, q);
SELECT g, pg_typeof(g) FROM generate_series(1, 2) g;
SELECT g FROM generate_series(1, 2) WITH ORDINALITY g;
SELECT s FROM unnest(ARRAY['a', 'b']) s;
SELECT s, pg_typeof(s) FROM jsonb_each('{"a":1}') s;
-- columns win over relations, inner scope over outer
SELECT t FROM wr_u AS t;
SELECT x FROM (SELECT 1) AS x(x);
SELECT (SELECT t FROM wr_u) FROM wr_t t WHERE a = 1;
SELECT (SELECT count(t.*) FROM wr_u u) FROM wr_t t WHERE a = 1;
SELECT (SELECT u::text FROM wr_u u WHERE u.a > t.a AND t = t) FROM wr_t t ORDER BY a;
SELECT t FROM wr_t AS z;
SELECT nothing FROM wr_t;
SELECT public.wr_t FROM public.wr_t;
SELECT count(public.wr_t.*), count(wr_t.*), count(wr_t) FROM public.wr_t;
SELECT public.wr_t.* FROM public.wr_t ORDER BY a;
SELECT zz.* FROM wr_t;
SELECT t.nocol FROM wr_t t;
-- the padded side of an outer join is NULL
SELECT t::text, u::text FROM wr_u u LEFT JOIN wr_t t ON t.a = u.a;
SELECT t IS NULL, count(t.*), count(u.*) FROM wr_u u LEFT JOIN wr_t t ON false GROUP BY 1;
SELECT t::text, u::text FROM wr_t t FULL JOIN wr_u u ON t.a = u.a ORDER BY t.a, u.a;
SELECT t::text, u::text FROM wr_t t RIGHT JOIN wr_u u ON t.a = u.a;
SELECT t::text, s FROM wr_t t LEFT JOIN (SELECT 1 AS a, NULL::int AS n) s USING (a) ORDER BY t.a;
SELECT a, t::text, u::text, v FROM wr_t t LEFT JOIN wr_u u USING (a) FULL JOIN (VALUES (2)) v(a) USING (a) ORDER BY a;
-- fields, expansion, ROW and functions of a row
SELECT (t).a, (t).b FROM wr_t t ORDER BY (t).a;
SELECT (t).* FROM wr_t t ORDER BY a;
SELECT (s).x, (s).* FROM (SELECT 1 AS x, 2 AS y) s;
SELECT (row(1, 2)).f1, (row(1, 2)).*;
SELECT row(t.*) FROM wr_t t ORDER BY a;
SELECT row(t.*, 9) FROM wr_t t ORDER BY a;
SELECT t.*::text FROM wr_t t ORDER BY a;
SELECT t::text, coalesce(t, NULL)::text FROM wr_t t ORDER BY a;
SELECT (t).zz FROM wr_t t;
SELECT (s).zz FROM (SELECT 1 AS x) s;
SELECT (1).x;
-- comparison, NULL tests, DISTINCT, grouping, ordering and aggregates
SELECT t = t, t < t, t <> s FROM wr_t t, wr_t s WHERE t.a = 1 AND s.a = 2;
SELECT a, t IS NULL, t IS NOT NULL, t.* IS NULL, t.* IS NOT NULL FROM wr_t t ORDER BY a;
SELECT t.* IS NULL FROM wr_t t ORDER BY a;
SELECT s::text FROM (SELECT DISTINCT t FROM wr_t t ORDER BY t) x(s);
SELECT t::text, count(*) FROM wr_t t GROUP BY t ORDER BY t DESC;
SELECT (t).a, count(*) FROM wr_t t GROUP BY t ORDER BY 1;
SELECT t, count(*) FROM wr_t t GROUP BY a;
SELECT a FROM wr_t t GROUP BY t;
CREATE TABLE wr_p (id int PRIMARY KEY, v int);
INSERT INTO wr_p VALUES (1, 2);
SELECT p::text, count(*) FROM wr_p p GROUP BY id;
SELECT count(t.*), count(t), count(*) FROM wr_t t;
SELECT array_agg(t ORDER BY a)::text FROM wr_t t;
SELECT pg_typeof(array_agg(t)) FROM wr_t t;
SELECT (array[t])::text FROM wr_t t WHERE a = 1;
SELECT a FROM wr_t t WHERE t = (SELECT s FROM wr_t s WHERE s.a = 1);
SELECT (SELECT t FROM wr_t t WHERE a = 1) IS NULL;
SELECT t.a FROM wr_t t, wr_t s WHERE t = s ORDER BY 1;
-- casts to a relation's row type
SELECT row(1, 'a', NULL)::wr_t::text, pg_typeof(row(1, 'a', NULL)::wr_t);
SELECT '(5,hi,)'::wr_t::text;
SELECT (NULL::wr_t).a, NULL::wr_t IS NULL;
SELECT ('(5,hi,"2024-01-01 00:00:00")'::wr_t).*;
SELECT row(1)::wr_t;
-- RETURNING, CHECK and policies
INSERT INTO wr_u VALUES (1, 2) RETURNING wr_u::text;
UPDATE wr_u SET t = 3 WHERE a = 1 RETURNING wr_u.*, wr_u::text;
DELETE FROM wr_u WHERE wr_u = row(1, 3)::wr_u RETURNING wr_u::text;
CREATE TABLE wr_ck (x int, y int, CHECK (NOT (wr_ck IS NULL)));
INSERT INTO wr_ck VALUES (NULL, NULL);
INSERT INTO wr_ck VALUES (NULL, 1);
-- column aliases, no columns, system and dropped columns
SELECT x::text FROM wr_t AS x(p) ORDER BY 1;
CREATE TABLE wr_e ();
SELECT e::text FROM wr_e e;
CREATE TABLE wr_d (a int, gone int, b int);
ALTER TABLE wr_d DROP COLUMN gone;
INSERT INTO wr_d VALUES (1, 2);
SELECT d::text FROM wr_d d;
-- composite columns still work
CREATE TYPE wr_c AS (p int, q text);
SELECT (row(1, 'x')::wr_c).q, (row(1, 'x')::wr_c).*;
SELECT (row(1, 'x')::wr_c).zz;
DROP VIEW wr_v;
DROP TABLE wr_t, wr_u, wr_p, wr_ck, wr_e, wr_d;
DROP TYPE wr_c;
