-- Derived from the PostgreSQL regression tests (PostgreSQL License)

-- feature base tables
CREATE TABLE rg_returning (id int PRIMARY KEY, g int, n int, s text);
INSERT INTO rg_returning VALUES (1,1,4,'a'),(2,1,2,'b'),(3,2,NULL,'a'),(4,2,4,NULL),(5,NULL,0,'c'),(6,1,2,'b');

-- feature RETURNING
INSERT INTO rg_returning VALUES (10,2,NULL,'y') RETURNING *;
UPDATE rg_returning SET n=3 WHERE id=10 RETURNING *;
DELETE FROM rg_returning WHERE id=10 RETURNING *;
INSERT INTO rg_returning VALUES (11,2,NULL,'y') RETURNING id;
UPDATE rg_returning SET n=3 WHERE id=11 RETURNING id;
DELETE FROM rg_returning WHERE id=11 RETURNING id;
INSERT INTO rg_returning VALUES (12,2,NULL,'y') RETURNING s,n;
UPDATE rg_returning SET n=3 WHERE id=12 RETURNING s,n;
DELETE FROM rg_returning WHERE id=12 RETURNING s,n;
INSERT INTO rg_returning VALUES (13,2,NULL,'y') RETURNING id+1 AS next_id;
UPDATE rg_returning SET n=3 WHERE id=13 RETURNING id+1 AS next_id;
DELETE FROM rg_returning WHERE id=13 RETURNING id+1 AS next_id;
INSERT INTO rg_returning VALUES (14,2,NULL,'y') RETURNING upper(s);
UPDATE rg_returning SET n=3 WHERE id=14 RETURNING upper(s);
DELETE FROM rg_returning WHERE id=14 RETURNING upper(s);
INSERT INTO rg_returning VALUES (15,2,NULL,'y') RETURNING n IS NULL;
UPDATE rg_returning SET n=3 WHERE id=15 RETURNING n IS NULL;
DELETE FROM rg_returning WHERE id=15 RETURNING n IS NULL;
INSERT INTO rg_returning VALUES (16,2,NULL,'y') RETURNING coalesce(g,0);
UPDATE rg_returning SET n=3 WHERE id=16 RETURNING coalesce(g,0);
DELETE FROM rg_returning WHERE id=16 RETURNING coalesce(g,0);
INSERT INTO rg_returning VALUES (17,2,NULL,'y') RETURNING missing;
UPDATE rg_returning SET n=3 WHERE id=17 RETURNING missing;
DELETE FROM rg_returning WHERE id=17 RETURNING missing;
INSERT INTO rg_returning VALUES (18,2,NULL,'y') RETURNING 1;
UPDATE rg_returning SET n=3 WHERE id=18 RETURNING 1;
DELETE FROM rg_returning WHERE id=18 RETURNING 1;
INSERT INTO rg_returning VALUES (19,2,NULL,'y') RETURNING id,id;
UPDATE rg_returning SET n=3 WHERE id=19 RETURNING id,id;
DELETE FROM rg_returning WHERE id=19 RETURNING id,id;
INSERT INTO rg_returning VALUES (20,2,NULL,'y') RETURNING NULL::int;
UPDATE rg_returning SET n=3 WHERE id=20 RETURNING NULL::int;
DELETE FROM rg_returning WHERE id=20 RETURNING NULL::int;
INSERT INTO rg_returning VALUES (21,2,NULL,'y') RETURNING s || s;
UPDATE rg_returning SET n=3 WHERE id=21 RETURNING s || s;
DELETE FROM rg_returning WHERE id=21 RETURNING s || s;

-- feature base tables
DROP TABLE rg_returning;
