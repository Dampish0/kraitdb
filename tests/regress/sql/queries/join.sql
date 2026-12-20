-- Derived from the PostgreSQL regression tests (PostgreSQL License)

-- feature base tables
CREATE TABLE rg_join (id int PRIMARY KEY, g int, n int, s text);
INSERT INTO rg_join VALUES (1,1,4,'a'),(2,1,2,'b'),(3,2,NULL,'a'),(4,2,4,NULL),(5,NULL,0,'c'),(6,1,2,'b');

-- feature joins
SELECT a.id,b.id FROM rg_join a JOIN rg_join b ON a.id=b.id ORDER BY a.id,b.id;
SELECT a.id,b.id FROM rg_join a JOIN rg_join b ON a.g=b.g ORDER BY a.id,b.id;
SELECT a.id,b.id FROM rg_join a JOIN rg_join b ON a.n=b.g ORDER BY a.id,b.id;
SELECT a.id,b.id FROM rg_join a JOIN rg_join b ON a.n IS NOT DISTINCT FROM b.n ORDER BY a.id,b.id;
SELECT a.id,b.id FROM rg_join a JOIN rg_join b ON a.id<b.id ORDER BY a.id,b.id;
SELECT a.id,b.id FROM rg_join a JOIN rg_join b ON a.id=b.id AND b.g=1 ORDER BY a.id,b.id;
SELECT a.id,b.id FROM rg_join a JOIN rg_join b ON FALSE ORDER BY a.id,b.id;
SELECT a.id,b.id FROM rg_join a JOIN rg_join b ON a.s=b.s AND a.id<>b.id ORDER BY a.id,b.id;
SELECT id,a.id,b.id FROM rg_join a JOIN rg_join b USING (id) ORDER BY a.id,b.id;
SELECT g,a.id,b.id FROM rg_join a JOIN rg_join b USING (g) ORDER BY a.id,b.id;
SELECT n,a.id,b.id FROM rg_join a JOIN rg_join b USING (n) ORDER BY a.id,b.id;
SELECT s,a.id,b.id FROM rg_join a JOIN rg_join b USING (s) ORDER BY a.id,b.id;
SELECT g,n,a.id,b.id FROM rg_join a JOIN rg_join b USING (g,n) ORDER BY a.id,b.id;
SELECT a.id,b.id FROM rg_join a LEFT JOIN rg_join b ON a.id=b.id ORDER BY a.id,b.id;
SELECT a.id,b.id FROM rg_join a LEFT JOIN rg_join b ON a.g=b.g ORDER BY a.id,b.id;
SELECT a.id,b.id FROM rg_join a LEFT JOIN rg_join b ON a.n=b.g ORDER BY a.id,b.id;
SELECT a.id,b.id FROM rg_join a LEFT JOIN rg_join b ON a.n IS NOT DISTINCT FROM b.n ORDER BY a.id,b.id;
SELECT a.id,b.id FROM rg_join a LEFT JOIN rg_join b ON a.id<b.id ORDER BY a.id,b.id;
SELECT a.id,b.id FROM rg_join a LEFT JOIN rg_join b ON a.id=b.id AND b.g=1 ORDER BY a.id,b.id;
SELECT a.id,b.id FROM rg_join a LEFT JOIN rg_join b ON FALSE ORDER BY a.id,b.id;
SELECT a.id,b.id FROM rg_join a LEFT JOIN rg_join b ON a.s=b.s AND a.id<>b.id ORDER BY a.id,b.id;
SELECT id,a.id,b.id FROM rg_join a LEFT JOIN rg_join b USING (id) ORDER BY a.id,b.id;
SELECT g,a.id,b.id FROM rg_join a LEFT JOIN rg_join b USING (g) ORDER BY a.id,b.id;
SELECT n,a.id,b.id FROM rg_join a LEFT JOIN rg_join b USING (n) ORDER BY a.id,b.id;
SELECT s,a.id,b.id FROM rg_join a LEFT JOIN rg_join b USING (s) ORDER BY a.id,b.id;
SELECT g,n,a.id,b.id FROM rg_join a LEFT JOIN rg_join b USING (g,n) ORDER BY a.id,b.id;
SELECT a.id,b.id FROM rg_join a RIGHT JOIN rg_join b ON a.id=b.id ORDER BY a.id,b.id;
SELECT a.id,b.id FROM rg_join a RIGHT JOIN rg_join b ON a.g=b.g ORDER BY a.id,b.id;
SELECT a.id,b.id FROM rg_join a RIGHT JOIN rg_join b ON a.n=b.g ORDER BY a.id,b.id;
SELECT a.id,b.id FROM rg_join a RIGHT JOIN rg_join b ON a.n IS NOT DISTINCT FROM b.n ORDER BY a.id,b.id;
SELECT a.id,b.id FROM rg_join a RIGHT JOIN rg_join b ON a.id<b.id ORDER BY a.id,b.id;
SELECT a.id,b.id FROM rg_join a RIGHT JOIN rg_join b ON a.id=b.id AND b.g=1 ORDER BY a.id,b.id;
SELECT a.id,b.id FROM rg_join a RIGHT JOIN rg_join b ON FALSE ORDER BY a.id,b.id;
SELECT a.id,b.id FROM rg_join a RIGHT JOIN rg_join b ON a.s=b.s AND a.id<>b.id ORDER BY a.id,b.id;
SELECT id,a.id,b.id FROM rg_join a RIGHT JOIN rg_join b USING (id) ORDER BY a.id,b.id;
SELECT g,a.id,b.id FROM rg_join a RIGHT JOIN rg_join b USING (g) ORDER BY a.id,b.id;
SELECT n,a.id,b.id FROM rg_join a RIGHT JOIN rg_join b USING (n) ORDER BY a.id,b.id;
SELECT s,a.id,b.id FROM rg_join a RIGHT JOIN rg_join b USING (s) ORDER BY a.id,b.id;
SELECT g,n,a.id,b.id FROM rg_join a RIGHT JOIN rg_join b USING (g,n) ORDER BY a.id,b.id;
SELECT a.id,b.id FROM rg_join a FULL OUTER JOIN rg_join b ON a.id=b.id ORDER BY a.id,b.id;
SELECT a.id,b.id FROM rg_join a FULL OUTER JOIN rg_join b ON a.g=b.g ORDER BY a.id,b.id;
SELECT a.id,b.id FROM rg_join a FULL OUTER JOIN rg_join b ON a.n=b.g ORDER BY a.id,b.id;
SELECT a.id,b.id FROM rg_join a FULL OUTER JOIN rg_join b ON a.n IS NOT DISTINCT FROM b.n ORDER BY a.id,b.id;
SELECT a.id,b.id FROM rg_join a FULL OUTER JOIN rg_join b ON a.id<b.id ORDER BY a.id,b.id;
SELECT a.id,b.id FROM rg_join a FULL OUTER JOIN rg_join b ON a.id=b.id AND b.g=1 ORDER BY a.id,b.id;
SELECT a.id,b.id FROM rg_join a FULL OUTER JOIN rg_join b ON FALSE ORDER BY a.id,b.id;
SELECT a.id,b.id FROM rg_join a FULL OUTER JOIN rg_join b ON a.s=b.s AND a.id<>b.id ORDER BY a.id,b.id;
SELECT id,a.id,b.id FROM rg_join a FULL OUTER JOIN rg_join b USING (id) ORDER BY a.id,b.id;
SELECT g,a.id,b.id FROM rg_join a FULL OUTER JOIN rg_join b USING (g) ORDER BY a.id,b.id;
SELECT n,a.id,b.id FROM rg_join a FULL OUTER JOIN rg_join b USING (n) ORDER BY a.id,b.id;
SELECT s,a.id,b.id FROM rg_join a FULL OUTER JOIN rg_join b USING (s) ORDER BY a.id,b.id;
SELECT g,n,a.id,b.id FROM rg_join a FULL OUTER JOIN rg_join b USING (g,n) ORDER BY a.id,b.id;
SELECT a.id,b.id FROM rg_join a NATURAL JOIN rg_join b ORDER BY a.id,b.id;
SELECT count(*) FROM rg_join a CROSS JOIN rg_join b;
SELECT id FROM rg_join a JOIN rg_join b ON TRUE;
SELECT * FROM rg_join a JOIN rg_join b USING (missing);

-- feature base tables
DROP TABLE rg_join;
