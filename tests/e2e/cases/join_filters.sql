-- setup
DROP SCHEMA IF EXISTS joinf CASCADE;
CREATE SCHEMA joinf;
-- setup
SET search_path = joinf;
CREATE TABLE a(id int PRIMARY KEY, x int, note text);
CREATE TABLE b(id int PRIMARY KEY, aid int, v int);
CREATE TABLE c(id int, bid int, w text);
INSERT INTO a SELECT g, g % 10, 'a' || g FROM generate_series(1, 200) g;
INSERT INTO b SELECT g, g % 150, g % 4 FROM generate_series(1, 300) g WHERE g % 3 <> 0;
INSERT INTO c SELECT g, g % 90, 'c' || g FROM generate_series(1, 120) g WHERE g % 5 <> 0;
-- A condition on the left side is applied before the joins.
SELECT * FROM a LEFT JOIN b ON b.aid = a.id WHERE a.id = 7 ORDER BY b.id;
SELECT * FROM a LEFT JOIN b ON b.aid = a.id WHERE a.id = 6;
SELECT * FROM a JOIN b ON b.aid = a.id LEFT JOIN c ON c.bid = b.id WHERE a.id IN (4, 8) AND b.v = 0 ORDER BY b.id, c.id;
SELECT a.id, b.id, c.w FROM a LEFT JOIN b ON b.aid = a.id LEFT JOIN c ON c.bid = b.id WHERE a.id BETWEEN 10 AND 14 AND b.v IS NOT NULL ORDER BY 1, 2, 3;
SELECT a.id, b.id, c.w FROM a LEFT JOIN b ON b.aid = a.id LEFT JOIN c ON c.bid = b.id WHERE a.id BETWEEN 10 AND 14 AND b.v IS NULL ORDER BY 1, 2, 3;
SELECT a.id, b.id FROM a LEFT JOIN b ON b.aid = a.id WHERE a.id < 9 AND (b.id IS NULL OR b.v = a.x) ORDER BY 1, 2;
-- A later RIGHT or FULL JOIN can turn its columns to NULL.
SELECT a.id, b.id FROM a RIGHT JOIN b ON b.aid = a.id WHERE a.id IS NULL ORDER BY 2;
SELECT a.id, b.id FROM a FULL JOIN b ON b.aid = a.id AND a.id < 3 WHERE a.id IS NULL AND b.id < 5 ORDER BY 2;
SELECT a.id, b.id, c.id FROM a LEFT JOIN b ON b.aid = a.id RIGHT JOIN c ON c.bid = b.id WHERE a.id IS NOT DISTINCT FROM NULL AND c.id < 20 ORDER BY 3;
SELECT a.id, b.id, c.id FROM a FULL JOIN b ON b.aid = a.id LEFT JOIN c ON c.bid = b.id WHERE a.id = 2 ORDER BY 1, 2, 3;
SELECT a.id, b.id, c.id FROM a RIGHT JOIN b ON b.aid = a.id JOIN c ON c.bid = b.id WHERE a.x = 1 AND b.id < 40 ORDER BY 1, 2, 3;
-- Merged columns, lateral items and subqueries.
SELECT id, x, v FROM a LEFT JOIN b USING (id) WHERE id = 9;
SELECT id, x, v FROM a FULL JOIN b USING (id) WHERE id IN (9, 10) ORDER BY 1;
SELECT a.id, s.n FROM a LEFT JOIN LATERAL (SELECT count(*) AS n FROM b WHERE b.aid = a.id) s ON true WHERE a.id IN (3, 4) ORDER BY 1;
SELECT o.id, (SELECT count(b.id) FROM a LEFT JOIN b ON b.aid = a.id WHERE a.id = o.id) FROM a o WHERE o.id < 5 ORDER BY 1;
SELECT count(*) FROM c, a LEFT JOIN b ON b.aid = a.id WHERE a.id = 5 AND c.id = a.x;
SELECT count(*) FROM (a JOIN b ON b.aid = a.id) LEFT JOIN c ON c.bid = b.id WHERE a.id = 5;
-- An expression that fails runs only on rows that are left.
SELECT a.id, b.id FROM a LEFT JOIN b ON b.aid = a.id AND 10 / (a.id - 1) > 0 WHERE a.id = 2 ORDER BY 2;
-- System columns, inheritance and partitions.
SELECT a.id, a.tableoid::regclass, b.id FROM a LEFT JOIN b ON b.aid = a.id WHERE a.id = 5 AND a.tableoid = 'a'::regclass ORDER BY 3;
CREATE TABLE kid(extra int) INHERITS (a);
INSERT INTO kid VALUES (5, 5, 'kid', 1), (201, 1, 'kid', 2);
SELECT a.id, a.note, b.id FROM a LEFT JOIN b ON b.aid = a.id WHERE a.id = 5 ORDER BY 2, 3;
SELECT a.id, a.note, b.id FROM ONLY a LEFT JOIN b ON b.aid = a.id WHERE a.id = 5 ORDER BY 2, 3;
CREATE TABLE pt(id int, k int) PARTITION BY RANGE (id);
CREATE TABLE pt1 PARTITION OF pt FOR VALUES FROM (0) TO (100);
CREATE TABLE pt2 (k int, id int);
ALTER TABLE pt ATTACH PARTITION pt2 FOR VALUES FROM (100) TO (200);
INSERT INTO pt SELECT g, g * 2 FROM generate_series(1, 199) g;
SELECT pt.*, b.id FROM pt LEFT JOIN b ON b.aid = pt.id WHERE pt.id IN (99, 101) ORDER BY 1, 3;
SELECT pt.*, b.id FROM pt LEFT JOIN b ON b.aid = pt.id WHERE pt.k = 220 ORDER BY 1, 3;
-- setup
RESET search_path;
DROP SCHEMA joinf CASCADE;
