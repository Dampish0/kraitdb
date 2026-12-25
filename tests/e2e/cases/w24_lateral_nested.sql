-- LATERAL items inside a parenthesised join.
-- setup
DROP SCHEMA IF EXISTS w24_lat CASCADE;
CREATE SCHEMA w24_lat;
SET search_path TO w24_lat;
CREATE TABLE l(a int, b int);
INSERT INTO l VALUES (1,1),(2,1),(3,2),(4,3);
SELECT * FROM l a JOIN (l b CROSS JOIN LATERAL (SELECT b.a + 1 AS x) c) ON a.a = b.a ORDER BY 1;
SELECT * FROM l a JOIN (l b CROSS JOIN LATERAL (SELECT a.a) c) ON a.a = b.a ORDER BY 1;
SELECT * FROM l a LEFT JOIN (l b JOIN LATERAL (SELECT a.a * 2 AS y) c ON b.a < 3) ON b.a = a.a ORDER BY 1;
SELECT * FROM l a JOIN (l b CROSS JOIN generate_series(1, a.a) g) ON b.a = a.a ORDER BY 1, g;
SELECT * FROM l a JOIN (l b LEFT JOIN (l d CROSS JOIN LATERAL (SELECT a.b + d.a AS s) e) ON d.a = b.a) ON b.a = a.a ORDER BY 1;
SELECT a.a, c.n FROM l a JOIN (l b CROSS JOIN LATERAL (SELECT count(*) AS n FROM l WHERE l.a < a.a) c) ON b.a = a.a ORDER BY 1;
SELECT a.a, (SELECT count(*) FROM l o JOIN (l b CROSS JOIN LATERAL (SELECT a.a + o.a AS z) c) ON b.a = o.a) FROM l a ORDER BY 1;
SELECT a.a, b.a, c.x FROM l a, l b CROSS JOIN LATERAL (SELECT a.a + b.a AS x) c ORDER BY 1, 2 LIMIT 5;
SELECT a.a, b.a, c.x FROM l a, (l b JOIN LATERAL (SELECT a.a AS x) c ON b.a = c.x) ORDER BY 1, 2;
SELECT a.a, b.a, g FROM l a, (l b JOIN generate_series(1, 2) g ON g = b.a) ORDER BY 1, 2, 3 LIMIT 5;
SELECT a.a, b.a, g FROM l a, (l b JOIN generate_series(1, a.a) g ON g = b.a) ORDER BY 1, 2, 3 LIMIT 5;
SELECT a.a, b.a, g FROM l a, l b JOIN unnest(ARRAY[b.a, b.a + 1]) g ON true ORDER BY 1, 2, 3 LIMIT 5;
SELECT a.a, b.a, g FROM l a, l b JOIN generate_series(1, a.a) g ON g = b.a ORDER BY 1, 2, 3 LIMIT 5;
SELECT * FROM l a RIGHT JOIN (l b CROSS JOIN LATERAL (SELECT a.a) c) ON true;
SELECT * FROM l a FULL JOIN (l b CROSS JOIN LATERAL (SELECT a.a) c) ON true;
SELECT * FROM l a RIGHT JOIN LATERAL (SELECT a.a) c ON true;
BEGIN;
SELECT * FROM l a JOIN (l b CROSS JOIN LATERAL (SELECT a.a AS x) c) ON a.a = b.a ORDER BY 1 FOR UPDATE OF a, b;
ROLLBACK;
-- teardown
DROP SCHEMA w24_lat CASCADE;
