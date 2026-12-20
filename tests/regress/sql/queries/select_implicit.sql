-- Derived from the PostgreSQL regression tests (PostgreSQL License)

-- feature base tables
CREATE TABLE rg_select_implicit (id int PRIMARY KEY, g int, n int, s text);
INSERT INTO rg_select_implicit VALUES (1,1,4,'a'),(2,1,2,'b'),(3,2,NULL,'a'),(4,2,4,NULL),(5,NULL,0,'c'),(6,1,2,'b');

-- feature grouping and HAVING
SELECT g AS bucket,count(*) FROM rg_select_implicit GROUP BY 1 ORDER BY 1;
SELECT g AS bucket FROM rg_select_implicit ORDER BY 1,id;
SELECT g AS bucket,count(*) FROM rg_select_implicit GROUP BY bucket ORDER BY 1;
SELECT g AS bucket FROM rg_select_implicit ORDER BY bucket,id;
SELECT g AS bucket,count(*) FROM rg_select_implicit GROUP BY g ORDER BY 1;
SELECT g AS bucket FROM rg_select_implicit ORDER BY g,id;
SELECT n AS bucket,count(*) FROM rg_select_implicit GROUP BY 1 ORDER BY 1;
SELECT n AS bucket FROM rg_select_implicit ORDER BY 1,id;
SELECT n AS bucket,count(*) FROM rg_select_implicit GROUP BY bucket ORDER BY 1;
SELECT n AS bucket FROM rg_select_implicit ORDER BY bucket,id;
SELECT n AS bucket,count(*) FROM rg_select_implicit GROUP BY n ORDER BY 1;
SELECT n AS bucket FROM rg_select_implicit ORDER BY n,id;
SELECT s AS bucket,count(*) FROM rg_select_implicit GROUP BY 1 ORDER BY 1;
SELECT s AS bucket FROM rg_select_implicit ORDER BY 1,id;
SELECT s AS bucket,count(*) FROM rg_select_implicit GROUP BY bucket ORDER BY 1;
SELECT s AS bucket FROM rg_select_implicit ORDER BY bucket,id;
SELECT s AS bucket,count(*) FROM rg_select_implicit GROUP BY s ORDER BY 1;
SELECT s AS bucket FROM rg_select_implicit ORDER BY s,id;
SELECT n+1 AS bucket,count(*) FROM rg_select_implicit GROUP BY 1 ORDER BY 1;
SELECT n+1 AS bucket FROM rg_select_implicit ORDER BY 1,id;
SELECT n+1 AS bucket,count(*) FROM rg_select_implicit GROUP BY bucket ORDER BY 1;
SELECT n+1 AS bucket FROM rg_select_implicit ORDER BY bucket,id;
SELECT n+1 AS bucket,count(*) FROM rg_select_implicit GROUP BY n+1 ORDER BY 1;
SELECT n+1 AS bucket FROM rg_select_implicit ORDER BY n+1,id;
SELECT lower(s) AS bucket,count(*) FROM rg_select_implicit GROUP BY 1 ORDER BY 1;
SELECT lower(s) AS bucket FROM rg_select_implicit ORDER BY 1,id;
SELECT lower(s) AS bucket,count(*) FROM rg_select_implicit GROUP BY bucket ORDER BY 1;
SELECT lower(s) AS bucket FROM rg_select_implicit ORDER BY bucket,id;
SELECT lower(s) AS bucket,count(*) FROM rg_select_implicit GROUP BY lower(s) ORDER BY 1;
SELECT lower(s) AS bucket FROM rg_select_implicit ORDER BY lower(s),id;
SELECT g+n AS bucket,count(*) FROM rg_select_implicit GROUP BY 1 ORDER BY 1;
SELECT g+n AS bucket FROM rg_select_implicit ORDER BY 1,id;
SELECT g+n AS bucket,count(*) FROM rg_select_implicit GROUP BY bucket ORDER BY 1;
SELECT g+n AS bucket FROM rg_select_implicit ORDER BY bucket,id;
SELECT g+n AS bucket,count(*) FROM rg_select_implicit GROUP BY g+n ORDER BY 1;
SELECT g+n AS bucket FROM rg_select_implicit ORDER BY g+n,id;
SELECT n AS g, count(*) FROM rg_select_implicit GROUP BY g ORDER BY g;
SELECT id AS key,id+1 AS key FROM rg_select_implicit ORDER BY key;
SELECT s,count(*) FROM rg_select_implicit;
SELECT count(*) FROM rg_select_implicit GROUP BY 1;
SELECT count(*) FROM rg_select_implicit WHERE sum(n)>1;

-- feature base tables
DROP TABLE rg_select_implicit;
