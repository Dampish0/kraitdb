-- Derived from the PostgreSQL regression tests (PostgreSQL License)

-- feature base tables
CREATE TABLE rg_with (id int PRIMARY KEY, g int, n int, s text);
INSERT INTO rg_with VALUES (1,1,4,'a'),(2,1,2,'b'),(3,2,NULL,'a'),(4,2,4,NULL),(5,NULL,0,'c'),(6,1,2,'b');

-- feature CTEs
WITH a AS (SELECT id,n FROM rg_with) SELECT * FROM a ORDER BY id;
WITH a AS (SELECT id,n FROM rg_with) SELECT n FROM a ORDER BY n;
WITH a AS (SELECT id,n FROM rg_with) SELECT count(*) FROM a;
WITH a AS (SELECT id,n FROM rg_with) SELECT max(n) FROM a;
WITH a AS (SELECT id,n FROM rg_with) SELECT x.id,y.id FROM a x JOIN a y USING(id) ORDER BY 1,2;
WITH a AS (SELECT id,n FROM rg_with) SELECT * FROM a UNION SELECT * FROM a ORDER BY 1,2;
WITH a AS (SELECT id,n FROM rg_with) SELECT (SELECT min(n) FROM a);
WITH a AS (SELECT id,n FROM rg_with) SELECT id FROM a WHERE n IN (SELECT n FROM a) ORDER BY id;
WITH a(k,v) AS (SELECT id,n FROM rg_with), b AS (SELECT v,k FROM a) SELECT * FROM b ORDER BY k,v;
WITH a AS (SELECT id,n FROM rg_with WHERE g=1) SELECT * FROM a ORDER BY id;
WITH a AS (SELECT id,n FROM rg_with WHERE g=1) SELECT n FROM a ORDER BY n;
WITH a AS (SELECT id,n FROM rg_with WHERE g=1) SELECT count(*) FROM a;
WITH a AS (SELECT id,n FROM rg_with WHERE g=1) SELECT max(n) FROM a;
WITH a AS (SELECT id,n FROM rg_with WHERE g=1) SELECT x.id,y.id FROM a x JOIN a y USING(id) ORDER BY 1,2;
WITH a AS (SELECT id,n FROM rg_with WHERE g=1) SELECT * FROM a UNION SELECT * FROM a ORDER BY 1,2;
WITH a AS (SELECT id,n FROM rg_with WHERE g=1) SELECT (SELECT min(n) FROM a);
WITH a AS (SELECT id,n FROM rg_with WHERE g=1) SELECT id FROM a WHERE n IN (SELECT n FROM a) ORDER BY id;
WITH a(k,v) AS (SELECT id,n FROM rg_with WHERE g=1), b AS (SELECT v,k FROM a) SELECT * FROM b ORDER BY k,v;
WITH a AS (SELECT g AS id,sum(n) AS n FROM rg_with GROUP BY g) SELECT * FROM a ORDER BY id;
WITH a AS (SELECT g AS id,sum(n) AS n FROM rg_with GROUP BY g) SELECT n FROM a ORDER BY n;
WITH a AS (SELECT g AS id,sum(n) AS n FROM rg_with GROUP BY g) SELECT count(*) FROM a;
WITH a AS (SELECT g AS id,sum(n) AS n FROM rg_with GROUP BY g) SELECT max(n) FROM a;
WITH a AS (SELECT g AS id,sum(n) AS n FROM rg_with GROUP BY g) SELECT x.id,y.id FROM a x JOIN a y USING(id) ORDER BY 1,2;
WITH a AS (SELECT g AS id,sum(n) AS n FROM rg_with GROUP BY g) SELECT * FROM a UNION SELECT * FROM a ORDER BY 1,2;
WITH a AS (SELECT g AS id,sum(n) AS n FROM rg_with GROUP BY g) SELECT (SELECT min(n) FROM a);
WITH a AS (SELECT g AS id,sum(n) AS n FROM rg_with GROUP BY g) SELECT id FROM a WHERE n IN (SELECT n FROM a) ORDER BY id;
WITH a(k,v) AS (SELECT g AS id,sum(n) AS n FROM rg_with GROUP BY g), b AS (SELECT v,k FROM a) SELECT * FROM b ORDER BY k,v;
WITH a AS (SELECT 1 AS id,2 AS n) SELECT * FROM a ORDER BY id;
WITH a AS (SELECT 1 AS id,2 AS n) SELECT n FROM a ORDER BY n;
WITH a AS (SELECT 1 AS id,2 AS n) SELECT count(*) FROM a;
WITH a AS (SELECT 1 AS id,2 AS n) SELECT max(n) FROM a;
WITH a AS (SELECT 1 AS id,2 AS n) SELECT x.id,y.id FROM a x JOIN a y USING(id) ORDER BY 1,2;
WITH a AS (SELECT 1 AS id,2 AS n) SELECT * FROM a UNION SELECT * FROM a ORDER BY 1,2;
WITH a AS (SELECT 1 AS id,2 AS n) SELECT (SELECT min(n) FROM a);
WITH a AS (SELECT 1 AS id,2 AS n) SELECT id FROM a WHERE n IN (SELECT n FROM a) ORDER BY id;
WITH a(k,v) AS (SELECT 1 AS id,2 AS n), b AS (SELECT v,k FROM a) SELECT * FROM b ORDER BY k,v;

-- feature recursive and materialized CTEs
WITH a AS MATERIALIZED (SELECT * FROM rg_with) SELECT * FROM a ORDER BY id;
WITH a AS NOT MATERIALIZED (SELECT * FROM rg_with) SELECT * FROM a ORDER BY id;
WITH RECURSIVE a(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM a WHERE i<5) SELECT * FROM a ORDER BY i;
WITH changed AS (DELETE FROM rg_with WHERE id=2 RETURNING *) SELECT * FROM changed ORDER BY id;

-- feature base tables
DROP TABLE rg_with;
