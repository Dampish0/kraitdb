-- setup
CREATE SCHEMA commaj;
-- setup
SET search_path = commaj;
CREATE TABLE a (id int, x int, t text);
CREATE TABLE b (id bigint, aid int, v varchar(9));
CREATE TABLE c (bid int, w numeric);
INSERT INTO a SELECT i, i % 7, 't' || i FROM generate_series(1, 300) i;
INSERT INTO b SELECT i, i % 50, 'v' || (i % 9) FROM generate_series(1, 400) i;
INSERT INTO c SELECT i % 60, i * 1.50 FROM generate_series(1, 200) i;
INSERT INTO a VALUES (NULL, NULL, NULL);
INSERT INTO b VALUES (NULL, NULL, NULL);
SELECT count(*), sum(a.id), sum(b.id) FROM a, b WHERE a.id = b.aid;
SELECT count(*) FROM a, b, c WHERE a.id = b.aid AND b.id = c.bid AND a.x < 3;
SELECT count(*) FROM a, b, c WHERE a.id = b.aid AND c.bid = a.x AND b.v = 'v3';
SELECT a.id, b.id, c.w FROM a, b, c WHERE a.id = b.aid AND b.id = c.bid AND a.x = 2 ORDER BY 1, 2, 3 LIMIT 8;
SELECT count(*) FROM a, b WHERE a.id = b.aid OR a.id = 5;
SELECT count(*) FROM a LEFT JOIN b ON a.id = b.aid AND b.v = 'v1', c WHERE c.bid = a.id;
SELECT count(*) FROM a LEFT JOIN b ON a.id = b.aid, c WHERE b.id IS NULL AND c.bid = a.x;
SELECT count(*) FROM a FULL JOIN b ON a.id = b.aid;
SELECT count(*) FROM a RIGHT JOIN b ON a.id = b.aid;
SELECT count(*) FROM a, LATERAL (SELECT * FROM b WHERE b.aid = a.id) q, c WHERE c.bid = q.id;
SELECT count(*) FROM a, generate_series(1, a.x) g WHERE g = a.id;
SELECT count(*) FROM a WHERE EXISTS (SELECT 1 FROM b, c WHERE b.aid = a.id AND c.bid = b.id);
SELECT a.id, (SELECT sum(c.w) FROM b, c WHERE b.aid = a.id AND c.bid = b.id) FROM a WHERE a.id < 6 ORDER BY 1;
SELECT count(*) FROM a, b b1, b b2 WHERE a.id = b1.aid AND b1.id = b2.aid;
SELECT count(*) FROM (SELECT 1 AS k, NULL::int AS n UNION ALL SELECT 2, 3) s, (VALUES (1, 3), (2, 3), (NULL, NULL)) v(k, n) WHERE s.n = v.n;
SELECT count(*) FROM a, b, c, a a2, b b2 WHERE a.id = 3 AND b.id = 4 AND c.bid = 5 AND a2.id = a.id AND b2.id = b.id;
UPDATE a SET x = 100 FROM b, c WHERE a.id = b.aid AND b.id = c.bid AND c.w > 100;
SELECT sum(x), count(*) FROM a;
DELETE FROM a USING b WHERE a.id = b.aid AND b.v = 'v2';
SELECT count(*) FROM a;
CREATE INDEX ON b (aid);
SELECT count(*), sum(b.id) FROM a, b WHERE a.id = b.aid;
SELECT i.relname, t.relname, m.amname FROM pg_index x, pg_class i, pg_class t, pg_am m WHERE x.indexrelid = i.oid AND x.indrelid = t.oid AND i.relam = m.oid AND t.relname = 'b' AND t.relnamespace = 'commaj'::regnamespace;
-- setup
DROP SCHEMA commaj CASCADE;
