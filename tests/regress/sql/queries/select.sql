-- Derived from the PostgreSQL regression tests (PostgreSQL License)

-- feature base tables
CREATE TABLE rg_select (id int PRIMARY KEY, g int, n int, s text);
INSERT INTO rg_select VALUES (1,1,4,'a'),(2,1,2,'b'),(3,2,NULL,'a'),(4,2,4,NULL),(5,NULL,0,'c'),(6,1,2,'b');

-- feature projection and predicates
SELECT id AS result FROM rg_select WHERE TRUE ORDER BY id;
SELECT id AS result FROM rg_select WHERE g=1 ORDER BY id;
SELECT id AS result FROM rg_select WHERE n IS NOT NULL AND id>2 ORDER BY id;
SELECT s AS result FROM rg_select WHERE TRUE ORDER BY id;
SELECT s AS result FROM rg_select WHERE g=1 ORDER BY id;
SELECT s AS result FROM rg_select WHERE n IS NOT NULL AND id>2 ORDER BY id;
SELECT n+1 AS result FROM rg_select WHERE TRUE ORDER BY id;
SELECT n+1 AS result FROM rg_select WHERE g=1 ORDER BY id;
SELECT n+1 AS result FROM rg_select WHERE n IS NOT NULL AND id>2 ORDER BY id;
SELECT -n AS result FROM rg_select WHERE TRUE ORDER BY id;
SELECT -n AS result FROM rg_select WHERE g=1 ORDER BY id;
SELECT -n AS result FROM rg_select WHERE n IS NOT NULL AND id>2 ORDER BY id;
SELECT n IS NULL AS result FROM rg_select WHERE TRUE ORDER BY id;
SELECT n IS NULL AS result FROM rg_select WHERE g=1 ORDER BY id;
SELECT n IS NULL AS result FROM rg_select WHERE n IS NOT NULL AND id>2 ORDER BY id;
SELECT n=2 AS result FROM rg_select WHERE TRUE ORDER BY id;
SELECT n=2 AS result FROM rg_select WHERE g=1 ORDER BY id;
SELECT n=2 AS result FROM rg_select WHERE n IS NOT NULL AND id>2 ORDER BY id;
SELECT n IS DISTINCT FROM g AS result FROM rg_select WHERE TRUE ORDER BY id;
SELECT n IS DISTINCT FROM g AS result FROM rg_select WHERE g=1 ORDER BY id;
SELECT n IS DISTINCT FROM g AS result FROM rg_select WHERE n IS NOT NULL AND id>2 ORDER BY id;
SELECT s || s AS result FROM rg_select WHERE TRUE ORDER BY id;
SELECT s || s AS result FROM rg_select WHERE g=1 ORDER BY id;
SELECT s || s AS result FROM rg_select WHERE n IS NOT NULL AND id>2 ORDER BY id;
SELECT length(s) AS result FROM rg_select WHERE TRUE ORDER BY id;
SELECT length(s) AS result FROM rg_select WHERE g=1 ORDER BY id;
SELECT length(s) AS result FROM rg_select WHERE n IS NOT NULL AND id>2 ORDER BY id;
SELECT coalesce(n,g) AS result FROM rg_select WHERE TRUE ORDER BY id;
SELECT coalesce(n,g) AS result FROM rg_select WHERE g=1 ORDER BY id;
SELECT coalesce(n,g) AS result FROM rg_select WHERE n IS NOT NULL AND id>2 ORDER BY id;
SELECT nullif(n,g) AS result FROM rg_select WHERE TRUE ORDER BY id;
SELECT nullif(n,g) AS result FROM rg_select WHERE g=1 ORDER BY id;
SELECT nullif(n,g) AS result FROM rg_select WHERE n IS NOT NULL AND id>2 ORDER BY id;
SELECT greatest(n,g) AS result FROM rg_select WHERE TRUE ORDER BY id;
SELECT greatest(n,g) AS result FROM rg_select WHERE g=1 ORDER BY id;
SELECT greatest(n,g) AS result FROM rg_select WHERE n IS NOT NULL AND id>2 ORDER BY id;
SELECT least(n,g) AS result FROM rg_select WHERE TRUE ORDER BY id;
SELECT least(n,g) AS result FROM rg_select WHERE g=1 ORDER BY id;
SELECT least(n,g) AS result FROM rg_select WHERE n IS NOT NULL AND id>2 ORDER BY id;
SELECT (n+g)*id AS result FROM rg_select WHERE TRUE ORDER BY id;
SELECT (n+g)*id AS result FROM rg_select WHERE g=1 ORDER BY id;
SELECT (n+g)*id AS result FROM rg_select WHERE n IS NOT NULL AND id>2 ORDER BY id;
SELECT n BETWEEN 2 AND 4 AS result FROM rg_select WHERE TRUE ORDER BY id;
SELECT n BETWEEN 2 AND 4 AS result FROM rg_select WHERE g=1 ORDER BY id;
SELECT n BETWEEN 2 AND 4 AS result FROM rg_select WHERE n IS NOT NULL AND id>2 ORDER BY id;
SELECT g IN (1,2,NULL) AS result FROM rg_select WHERE TRUE ORDER BY id;
SELECT g IN (1,2,NULL) AS result FROM rg_select WHERE g=1 ORDER BY id;
SELECT g IN (1,2,NULL) AS result FROM rg_select WHERE n IS NOT NULL AND id>2 ORDER BY id;
SELECT n=2 OR s IS NULL AS result FROM rg_select WHERE TRUE ORDER BY id;
SELECT n=2 OR s IS NULL AS result FROM rg_select WHERE g=1 ORDER BY id;
SELECT n=2 OR s IS NULL AS result FROM rg_select WHERE n IS NOT NULL AND id>2 ORDER BY id;
SELECT s LIKE 'a%' AS result FROM rg_select WHERE TRUE ORDER BY id;
SELECT s LIKE 'a%' AS result FROM rg_select WHERE g=1 ORDER BY id;
SELECT s LIKE 'a%' AS result FROM rg_select WHERE n IS NOT NULL AND id>2 ORDER BY id;
SELECT id,g,n,s FROM rg_select ORDER BY 1;
SELECT id,g,n,s FROM rg_select ORDER BY 2 DESC,1;
SELECT id,g,n,s FROM rg_select ORDER BY n DESC NULLS LAST,id;
SELECT id,g,n,s FROM rg_select ORDER BY g NULLS FIRST,n,id;
SELECT id,g,n,s FROM rg_select ORDER BY lower(s),id;
SELECT id,g,n,s FROM rg_select ORDER BY s COLLATE "C",id;
SELECT id,g,n,s FROM rg_select ORDER BY s DESC,id;
SELECT id,g,n,s FROM rg_select ORDER BY 0;
SELECT id,g,n,s FROM rg_select ORDER BY 5;
SELECT id,g,n,s FROM rg_select ORDER BY id+1;

-- feature base tables
DROP TABLE rg_select;
