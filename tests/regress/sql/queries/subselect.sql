-- Derived from the PostgreSQL regression tests (PostgreSQL License)

-- feature base tables
CREATE TABLE rg_subselect (id int PRIMARY KEY, g int, n int, s text);
INSERT INTO rg_subselect VALUES (1,1,4,'a'),(2,1,2,'b'),(3,2,NULL,'a'),(4,2,4,NULL),(5,NULL,0,'c'),(6,1,2,'b');

-- feature subqueries
SELECT a.id,EXISTS (SELECT b.n FROM rg_subselect b WHERE b.g=a.g) FROM rg_subselect a ORDER BY a.id;
SELECT a.id,NOT EXISTS (SELECT b.n FROM rg_subselect b WHERE b.g=a.g) FROM rg_subselect a ORDER BY a.id;
SELECT a.id,a.n IN (SELECT b.n FROM rg_subselect b WHERE b.g=a.g) FROM rg_subselect a ORDER BY a.id;
SELECT a.id,a.n NOT IN (SELECT b.n FROM rg_subselect b WHERE b.g=a.g) FROM rg_subselect a ORDER BY a.id;
SELECT a.id,a.n = ANY (SELECT b.n FROM rg_subselect b WHERE b.g=a.g) FROM rg_subselect a ORDER BY a.id;
SELECT a.id,a.id > ALL (SELECT b.n FROM rg_subselect b WHERE b.g=a.g) FROM rg_subselect a ORDER BY a.id;
SELECT a.id,(SELECT b.n FROM rg_subselect b WHERE b.g=a.g) FROM rg_subselect a ORDER BY a.id;
SELECT a.id,(SELECT max(b.n) FROM rg_subselect b WHERE b.g=a.g) FROM rg_subselect a ORDER BY a.id;
SELECT a.id,EXISTS (SELECT b.n FROM rg_subselect b WHERE b.n=a.n) FROM rg_subselect a ORDER BY a.id;
SELECT a.id,NOT EXISTS (SELECT b.n FROM rg_subselect b WHERE b.n=a.n) FROM rg_subselect a ORDER BY a.id;
SELECT a.id,a.n IN (SELECT b.n FROM rg_subselect b WHERE b.n=a.n) FROM rg_subselect a ORDER BY a.id;
SELECT a.id,a.n NOT IN (SELECT b.n FROM rg_subselect b WHERE b.n=a.n) FROM rg_subselect a ORDER BY a.id;
SELECT a.id,a.n = ANY (SELECT b.n FROM rg_subselect b WHERE b.n=a.n) FROM rg_subselect a ORDER BY a.id;
SELECT a.id,a.id > ALL (SELECT b.n FROM rg_subselect b WHERE b.n=a.n) FROM rg_subselect a ORDER BY a.id;
SELECT a.id,(SELECT b.n FROM rg_subselect b WHERE b.n=a.n) FROM rg_subselect a ORDER BY a.id;
SELECT a.id,(SELECT max(b.n) FROM rg_subselect b WHERE b.n=a.n) FROM rg_subselect a ORDER BY a.id;
SELECT a.id,EXISTS (SELECT b.n FROM rg_subselect b WHERE b.id<a.id) FROM rg_subselect a ORDER BY a.id;
SELECT a.id,NOT EXISTS (SELECT b.n FROM rg_subselect b WHERE b.id<a.id) FROM rg_subselect a ORDER BY a.id;
SELECT a.id,a.n IN (SELECT b.n FROM rg_subselect b WHERE b.id<a.id) FROM rg_subselect a ORDER BY a.id;
SELECT a.id,a.n NOT IN (SELECT b.n FROM rg_subselect b WHERE b.id<a.id) FROM rg_subselect a ORDER BY a.id;
SELECT a.id,a.n = ANY (SELECT b.n FROM rg_subselect b WHERE b.id<a.id) FROM rg_subselect a ORDER BY a.id;
SELECT a.id,a.id > ALL (SELECT b.n FROM rg_subselect b WHERE b.id<a.id) FROM rg_subselect a ORDER BY a.id;
SELECT a.id,(SELECT b.n FROM rg_subselect b WHERE b.id<a.id) FROM rg_subselect a ORDER BY a.id;
SELECT a.id,(SELECT max(b.n) FROM rg_subselect b WHERE b.id<a.id) FROM rg_subselect a ORDER BY a.id;
SELECT a.id,EXISTS (SELECT b.n FROM rg_subselect b WHERE FALSE) FROM rg_subselect a ORDER BY a.id;
SELECT a.id,NOT EXISTS (SELECT b.n FROM rg_subselect b WHERE FALSE) FROM rg_subselect a ORDER BY a.id;
SELECT a.id,a.n IN (SELECT b.n FROM rg_subselect b WHERE FALSE) FROM rg_subselect a ORDER BY a.id;
SELECT a.id,a.n NOT IN (SELECT b.n FROM rg_subselect b WHERE FALSE) FROM rg_subselect a ORDER BY a.id;
SELECT a.id,a.n = ANY (SELECT b.n FROM rg_subselect b WHERE FALSE) FROM rg_subselect a ORDER BY a.id;
SELECT a.id,a.id > ALL (SELECT b.n FROM rg_subselect b WHERE FALSE) FROM rg_subselect a ORDER BY a.id;
SELECT a.id,(SELECT b.n FROM rg_subselect b WHERE FALSE) FROM rg_subselect a ORDER BY a.id;
SELECT a.id,(SELECT max(b.n) FROM rg_subselect b WHERE FALSE) FROM rg_subselect a ORDER BY a.id;
SELECT a.id,EXISTS (SELECT b.n FROM rg_subselect b WHERE b.id=3) FROM rg_subselect a ORDER BY a.id;
SELECT a.id,NOT EXISTS (SELECT b.n FROM rg_subselect b WHERE b.id=3) FROM rg_subselect a ORDER BY a.id;
SELECT a.id,a.n IN (SELECT b.n FROM rg_subselect b WHERE b.id=3) FROM rg_subselect a ORDER BY a.id;
SELECT a.id,a.n NOT IN (SELECT b.n FROM rg_subselect b WHERE b.id=3) FROM rg_subselect a ORDER BY a.id;
SELECT a.id,a.n = ANY (SELECT b.n FROM rg_subselect b WHERE b.id=3) FROM rg_subselect a ORDER BY a.id;
SELECT a.id,a.id > ALL (SELECT b.n FROM rg_subselect b WHERE b.id=3) FROM rg_subselect a ORDER BY a.id;
SELECT a.id,(SELECT b.n FROM rg_subselect b WHERE b.id=3) FROM rg_subselect a ORDER BY a.id;
SELECT a.id,(SELECT max(b.n) FROM rg_subselect b WHERE b.id=3) FROM rg_subselect a ORDER BY a.id;
SELECT a.id,EXISTS (SELECT b.n FROM rg_subselect b WHERE b.s IS NULL) FROM rg_subselect a ORDER BY a.id;
SELECT a.id,NOT EXISTS (SELECT b.n FROM rg_subselect b WHERE b.s IS NULL) FROM rg_subselect a ORDER BY a.id;
SELECT a.id,a.n IN (SELECT b.n FROM rg_subselect b WHERE b.s IS NULL) FROM rg_subselect a ORDER BY a.id;
SELECT a.id,a.n NOT IN (SELECT b.n FROM rg_subselect b WHERE b.s IS NULL) FROM rg_subselect a ORDER BY a.id;
SELECT a.id,a.n = ANY (SELECT b.n FROM rg_subselect b WHERE b.s IS NULL) FROM rg_subselect a ORDER BY a.id;
SELECT a.id,a.id > ALL (SELECT b.n FROM rg_subselect b WHERE b.s IS NULL) FROM rg_subselect a ORDER BY a.id;
SELECT a.id,(SELECT b.n FROM rg_subselect b WHERE b.s IS NULL) FROM rg_subselect a ORDER BY a.id;
SELECT a.id,(SELECT max(b.n) FROM rg_subselect b WHERE b.s IS NULL) FROM rg_subselect a ORDER BY a.id;
SELECT a.id,EXISTS (SELECT b.n FROM rg_subselect b WHERE b.id=a.id) FROM rg_subselect a ORDER BY a.id;
SELECT a.id,NOT EXISTS (SELECT b.n FROM rg_subselect b WHERE b.id=a.id) FROM rg_subselect a ORDER BY a.id;
SELECT a.id,a.n IN (SELECT b.n FROM rg_subselect b WHERE b.id=a.id) FROM rg_subselect a ORDER BY a.id;
SELECT a.id,a.n NOT IN (SELECT b.n FROM rg_subselect b WHERE b.id=a.id) FROM rg_subselect a ORDER BY a.id;
SELECT a.id,a.n = ANY (SELECT b.n FROM rg_subselect b WHERE b.id=a.id) FROM rg_subselect a ORDER BY a.id;
SELECT a.id,a.id > ALL (SELECT b.n FROM rg_subselect b WHERE b.id=a.id) FROM rg_subselect a ORDER BY a.id;
SELECT a.id,(SELECT b.n FROM rg_subselect b WHERE b.id=a.id) FROM rg_subselect a ORDER BY a.id;
SELECT a.id,(SELECT max(b.n) FROM rg_subselect b WHERE b.id=a.id) FROM rg_subselect a ORDER BY a.id;

-- feature LATERAL
SELECT a.id,b.n FROM rg_subselect a CROSS JOIN LATERAL (SELECT a.n+1 AS n) b ORDER BY a.id;
SELECT a.id,b.id FROM rg_subselect a LEFT JOIN LATERAL (SELECT id FROM rg_subselect WHERE id<a.id ORDER BY id LIMIT 1) b ON TRUE ORDER BY a.id;

-- feature base tables
DROP TABLE rg_subselect;
