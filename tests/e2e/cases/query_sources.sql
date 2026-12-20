-- Fixture
CREATE TABLE qa(id int PRIMARY KEY,g int,v int,s text);
INSERT INTO qa VALUES (1,1,1,'b'),(2,1,3,'b'),(3,2,3,'a'),(4,2,NULL,NULL),(5,1,5,'d'),(6,NULL,7,'e');

-- Lateral inputs and SRF projection
SELECT id,n FROM qa CROSS JOIN LATERAL (SELECT id+v AS n) q ORDER BY id;
SELECT q.id,t.v FROM qa q LEFT JOIN LATERAL (SELECT v FROM qa x WHERE x.id<q.id ORDER BY x.id DESC LIMIT 1) t ON true ORDER BY q.id;
SELECT q.id,t.n FROM qa q LEFT JOIN LATERAL generate_series(1,q.g) t(n) ON true ORDER BY 1,2;
SELECT q.id,x FROM qa q, LATERAL (SELECT q.v*2 AS x) f ORDER BY 1;
SELECT * FROM ROWS FROM(generate_series(1,3),unnest(ARRAY[2,3])) WITH ORDINALITY AS t(a,b,n) ORDER BY n;
SELECT unnest(ARRAY[9,8]),generate_series(1,4);
SELECT unnest(ARRAY[1,2,3]),generate_series(1,0);
SELECT generate_series(3,1),unnest(ARRAY[]::int[]);
SELECT id,generate_series(1,g),unnest(ARRAY[v,id]) FROM qa ORDER BY 1,2,3;
SELECT id,generate_series(1,2)+id AS x FROM qa ORDER BY id,x;
SELECT g,generate_series(1,count(*)) FROM qa GROUP BY g ORDER BY 1,2;
SELECT CASE WHEN true THEN generate_series(1,2) ELSE 1 END;
SELECT coalesce(unnest(ARRAY[1,2]),0);
SELECT sum(generate_series(1,3));
SELECT * FROM qa a FULL JOIN qa b ON a.id<b.id;
SELECT * FROM qa a FULL JOIN qa b ON a.v IS NOT DISTINCT FROM b.v;
SELECT a.id,b.id FROM qa a FULL JOIN qa b ON a.v=b.v AND a.id<b.id ORDER BY 1,2;

-- Recursive and shared inputs
WITH a AS MATERIALIZED (SELECT id FROM qa) SELECT a.id FROM a JOIN a b ON a.id=b.id ORDER BY 1;
WITH a AS NOT MATERIALIZED (SELECT id FROM qa) SELECT count(*) FROM a x,a y WHERE x.id=y.id;
WITH a AS (SELECT 2 AS x),b AS (WITH a AS (SELECT 3 AS x) SELECT x FROM a) SELECT * FROM a,b;
WITH RECURSIVE a(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM a WHERE i<5) SELECT * FROM a ORDER BY i;
WITH RECURSIVE a(i) AS (VALUES (1) UNION SELECT i%3+1 FROM a) SELECT i FROM a ORDER BY i;
WITH RECURSIVE a(i) AS (VALUES (1) UNION ALL SELECT i+1 FROM a WHERE i<3) SEARCH DEPTH FIRST BY i SET d SELECT i,d::text FROM a ORDER BY d;
WITH RECURSIVE a(i) AS (VALUES (1) UNION ALL SELECT i+1 FROM a WHERE i<3) SEARCH BREADTH FIRST BY i SET d SELECT i,d::text FROM a ORDER BY d;
WITH RECURSIVE a(i) AS (SELECT 1 UNION ALL SELECT i%3+1 FROM a) CYCLE i SET c USING path SELECT i,c,path::text FROM a ORDER BY path;
WITH RECURSIVE a(i) AS (SELECT 1 UNION ALL SELECT 1 FROM a) CYCLE i SET c TO 'y' DEFAULT 'n' USING path SELECT i,c,path::text FROM a ORDER BY path;
CREATE TABLE qe(src int,dst int);
INSERT INTO qe VALUES (1,2),(2,3),(3,1),(1,4);
WITH RECURSIVE r(x) AS (SELECT 1 UNION SELECT dst FROM r JOIN qe ON src=x) SELECT * FROM r ORDER BY x;
WITH RECURSIVE r(x) AS (SELECT 1 UNION ALL SELECT dst FROM r JOIN qe ON src=x) SEARCH DEPTH FIRST BY x SET ord CYCLE x SET mark USING path SELECT x,mark,path::text FROM r ORDER BY ord;
DROP TABLE qe;

-- Types and diagnostics
SELECT CASE WHEN id=1 THEN id ELSE g END,CASE WHEN id=2 THEN 1 ELSE 0 END FROM qa ORDER BY id;
SELECT CASE WHEN id=1 THEN id ELSE s END FROM qa;
SELECT 0xff,0o17,0b101,1_000,0xF_F,0b_111,0o7_7;
SELECT 0XABCD,0B10,0O12,-0x80,1_2_3;
SELECT E'\000';
SELECT '{1,2'::int[];
SELECT nonexistent_query_fn(1);
START TRANSACTION;
COMMIT;
CREATE TABLE qu(a int[],u uuid PRIMARY KEY);
INSERT INTO qu VALUES(ARRAY[1,2,3],md5('5')::uuid);
UPDATE qu SET a[2]=a[1],a[5]=a[2];
SELECT * FROM qu WHERE u=md5('5')::uuid;
EXPLAIN (COSTS OFF) SELECT * FROM qu WHERE u=md5('5')::uuid;
EXPLAIN (COSTS OFF) SELECT * FROM qa WHERE id=abs(-3)+1;
DROP TABLE qu;
CREATE TABLE qtime(ts timestamptz PRIMARY KEY, payload text);
EXPLAIN (COSTS OFF) SELECT * FROM qtime WHERE ts=now()-interval '1 day';
INSERT INTO qtime VALUES ('2000-01-01','old'),('infinity','future');
SELECT payload FROM qtime WHERE ts>now()-interval '1 day';
DROP TABLE qtime;

-- Type identity and null counting
SELECT pg_typeof(NULL),count(*),count(NULL) FROM qa;
SELECT pg_typeof('abc'),count(*),count('abc') FROM qa;
SELECT pg_typeof(true),count(*),count(true) FROM qa;
SELECT pg_typeof(1::int2),count(*),count(1::int2) FROM qa;
SELECT pg_typeof(1),count(*),count(1) FROM qa;
SELECT pg_typeof(1::bigint),count(*),count(1::bigint) FROM qa;
SELECT pg_typeof(1::real),count(*),count(1::real) FROM qa;
SELECT pg_typeof(1::float8),count(*),count(1::float8) FROM qa;
SELECT pg_typeof(1.5),count(*),count(1.5) FROM qa;
SELECT pg_typeof('abc'::text),count(*),count('abc'::text) FROM qa;
SELECT pg_typeof('abc'::varchar),count(*),count('abc'::varchar) FROM qa;
SELECT pg_typeof('abc'::char(3)),count(*),count('abc'::char(3)) FROM qa;
SELECT pg_typeof('x'::bytea),count(*),count('x'::bytea) FROM qa;
SELECT pg_typeof(md5('x')::uuid),count(*),count(md5('x')::uuid) FROM qa;
SELECT pg_typeof('{}'::json),count(*),count('{}'::json) FROM qa;
SELECT pg_typeof('{}'::jsonb),count(*),count('{}'::jsonb) FROM qa;
SELECT pg_typeof(date '2024-01-01'),count(*),count(date '2024-01-01') FROM qa;
SELECT pg_typeof(timestamp '2024-01-01'),count(*),count(timestamp '2024-01-01') FROM qa;
SELECT pg_typeof(time '00:00'),count(*),count(time '00:00') FROM qa;
SELECT pg_typeof(interval '1 day'),count(*),count(interval '1 day') FROM qa;
SELECT pg_typeof(ARRAY[1,2]),count(*),count(ARRAY[1,2]) FROM qa;
SELECT pg_typeof('[1,3)'::int4range),count(*),count('[1,3)'::int4range) FROM qa;
SELECT pg_typeof('127.0.0.1'::inet),count(*),count('127.0.0.1'::inet) FROM qa;

-- Cleanup
DROP TABLE qa;
