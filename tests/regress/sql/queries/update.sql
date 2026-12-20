-- Derived from the PostgreSQL regression tests (PostgreSQL License)

-- feature base tables
CREATE TABLE rg_update (id int PRIMARY KEY, g int, n int, s text);
INSERT INTO rg_update VALUES (1,1,4,'a'),(2,1,2,'b'),(3,2,NULL,'a'),(4,2,4,NULL),(5,NULL,0,'c'),(6,1,2,'b');

-- feature UPDATE
BEGIN;
UPDATE rg_update SET n=n+1 WHERE FALSE;
SELECT * FROM rg_update ORDER BY id;
ROLLBACK;
BEGIN;
UPDATE rg_update SET s=upper(s) WHERE id=3;
SELECT * FROM rg_update ORDER BY id;
ROLLBACK;
BEGIN;
UPDATE rg_update SET g=n,n=g WHERE n IS NULL;
SELECT * FROM rg_update ORDER BY id;
ROLLBACK;
BEGIN;
UPDATE rg_update SET n=DEFAULT WHERE s IS NOT DISTINCT FROM NULL;
SELECT * FROM rg_update ORDER BY id;
ROLLBACK;
BEGIN;
UPDATE rg_update SET id=1 WHERE id IN (2,4);
SELECT * FROM rg_update ORDER BY id;
ROLLBACK;
BEGIN;
UPDATE rg_update SET s=s || s WHERE g=1 AND n>1;
SELECT * FROM rg_update ORDER BY id;
ROLLBACK;
BEGIN;
UPDATE rg_update SET n=n+1 WHERE id BETWEEN 4 AND 6;
SELECT * FROM rg_update ORDER BY id;
ROLLBACK;
BEGIN;
UPDATE rg_update SET s=upper(s) WHERE n=(SELECT max(n) FROM rg_update);
SELECT * FROM rg_update ORDER BY id;
ROLLBACK;
BEGIN;
UPDATE rg_update SET g=n,n=g WHERE id IN (SELECT id FROM rg_update WHERE g=2);
SELECT * FROM rg_update ORDER BY id;
ROLLBACK;
BEGIN;
UPDATE rg_update SET n=DEFAULT WHERE id=99;
SELECT * FROM rg_update ORDER BY id;
ROLLBACK;
BEGIN;
UPDATE rg_update SET id=1 WHERE id=1 OR 1/0=0;
SELECT * FROM rg_update ORDER BY id;
ROLLBACK;
BEGIN;
UPDATE rg_update SET s=s || s WHERE TRUE;
SELECT * FROM rg_update ORDER BY id;
ROLLBACK;

-- feature DML joins
UPDATE rg_update a SET n=b.g FROM rg_update b WHERE a.id=b.id;
UPDATE rg_update SET (g,n)=(n,g);

-- feature base tables
DROP TABLE rg_update;
