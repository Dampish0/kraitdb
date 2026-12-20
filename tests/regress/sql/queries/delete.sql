-- Derived from the PostgreSQL regression tests (PostgreSQL License)

-- feature base tables
CREATE TABLE rg_delete (id int PRIMARY KEY, g int, n int, s text);
INSERT INTO rg_delete VALUES (1,1,4,'a'),(2,1,2,'b'),(3,2,NULL,'a'),(4,2,4,NULL),(5,NULL,0,'c'),(6,1,2,'b');

-- feature DELETE
BEGIN;
DELETE FROM rg_delete WHERE FALSE;
SELECT * FROM rg_delete ORDER BY id;
ROLLBACK;
BEGIN;
DELETE FROM rg_delete WHERE id=3;
SELECT * FROM rg_delete ORDER BY id;
ROLLBACK;
BEGIN;
DELETE FROM rg_delete WHERE n IS NULL;
SELECT * FROM rg_delete ORDER BY id;
ROLLBACK;
BEGIN;
DELETE FROM rg_delete WHERE s IS NOT DISTINCT FROM NULL;
SELECT * FROM rg_delete ORDER BY id;
ROLLBACK;
BEGIN;
DELETE FROM rg_delete WHERE id IN (2,4);
SELECT * FROM rg_delete ORDER BY id;
ROLLBACK;
BEGIN;
DELETE FROM rg_delete WHERE g=1 AND n>1;
SELECT * FROM rg_delete ORDER BY id;
ROLLBACK;
BEGIN;
DELETE FROM rg_delete WHERE id BETWEEN 4 AND 6;
SELECT * FROM rg_delete ORDER BY id;
ROLLBACK;
BEGIN;
DELETE FROM rg_delete WHERE n=(SELECT max(n) FROM rg_delete);
SELECT * FROM rg_delete ORDER BY id;
ROLLBACK;
BEGIN;
DELETE FROM rg_delete WHERE id IN (SELECT id FROM rg_delete WHERE g=2);
SELECT * FROM rg_delete ORDER BY id;
ROLLBACK;
BEGIN;
DELETE FROM rg_delete WHERE id=99;
SELECT * FROM rg_delete ORDER BY id;
ROLLBACK;
BEGIN;
DELETE FROM rg_delete WHERE id=1 OR 1/0=0;
SELECT * FROM rg_delete ORDER BY id;
ROLLBACK;
BEGIN;
DELETE FROM rg_delete WHERE TRUE;
SELECT * FROM rg_delete ORDER BY id;
ROLLBACK;

-- feature DML joins
DELETE FROM rg_delete a USING rg_delete b WHERE a.id=b.id AND b.g=1;

-- feature base tables
DROP TABLE rg_delete;
