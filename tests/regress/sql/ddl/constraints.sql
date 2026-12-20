-- Derived from the PostgreSQL regression tests (PostgreSQL License)

-- feature base tables
CREATE TABLE rg_parent (id int PRIMARY KEY);
INSERT INTO rg_parent VALUES (1),(2);

-- feature CHECK
CREATE TABLE rg_child (id int PRIMARY KEY, v int CHECK (v>0));
INSERT INTO rg_child VALUES (0,1);
INSERT INTO rg_child VALUES (1,2);
INSERT INTO rg_child VALUES (2,1);
INSERT INTO rg_child VALUES (3,NULL);
INSERT INTO rg_child VALUES (4,NULL);
INSERT INTO rg_child VALUES (5,-1);
INSERT INTO rg_child VALUES (6,0);
INSERT INTO rg_child VALUES (7,99);
UPDATE rg_child SET v=2 WHERE id=0;
SELECT * FROM rg_child ORDER BY id;
DROP TABLE rg_child;

-- feature foreign keys
CREATE TABLE rg_child (id int PRIMARY KEY, v int REFERENCES rg_parent(id) ON DELETE CASCADE);
INSERT INTO rg_child VALUES (0,1);
INSERT INTO rg_child VALUES (1,2);
INSERT INTO rg_child VALUES (2,1);
INSERT INTO rg_child VALUES (3,NULL);
INSERT INTO rg_child VALUES (4,NULL);
INSERT INTO rg_child VALUES (5,-1);
INSERT INTO rg_child VALUES (6,0);
INSERT INTO rg_child VALUES (7,99);
UPDATE rg_child SET v=2 WHERE id=0;
SELECT * FROM rg_child ORDER BY id;
DELETE FROM rg_parent WHERE id=1;
SELECT * FROM rg_child ORDER BY id;
DROP TABLE rg_child;

-- feature UNIQUE
CREATE TABLE rg_child (id int PRIMARY KEY, v int UNIQUE);
INSERT INTO rg_child VALUES (0,1);
INSERT INTO rg_child VALUES (1,2);
INSERT INTO rg_child VALUES (2,1);
INSERT INTO rg_child VALUES (3,NULL);
INSERT INTO rg_child VALUES (4,NULL);
INSERT INTO rg_child VALUES (5,-1);
INSERT INTO rg_child VALUES (6,0);
INSERT INTO rg_child VALUES (7,99);
UPDATE rg_child SET v=2 WHERE id=0;
SELECT * FROM rg_child ORDER BY id;
DROP TABLE rg_child;

-- feature UNIQUE
CREATE TABLE rg_child (id int PRIMARY KEY, v int UNIQUE NULLS NOT DISTINCT);
INSERT INTO rg_child VALUES (0,1);
INSERT INTO rg_child VALUES (1,2);
INSERT INTO rg_child VALUES (2,1);
INSERT INTO rg_child VALUES (3,NULL);
INSERT INTO rg_child VALUES (4,NULL);
INSERT INTO rg_child VALUES (5,-1);
INSERT INTO rg_child VALUES (6,0);
INSERT INTO rg_child VALUES (7,99);
UPDATE rg_child SET v=2 WHERE id=0;
SELECT * FROM rg_child ORDER BY id;
DROP TABLE rg_child;

-- feature EXCLUDE
CREATE TABLE rg_child (id int PRIMARY KEY, v int, EXCLUDE USING btree (v WITH =));
INSERT INTO rg_child VALUES (0,1);
INSERT INTO rg_child VALUES (1,2);
INSERT INTO rg_child VALUES (2,1);
INSERT INTO rg_child VALUES (3,NULL);
INSERT INTO rg_child VALUES (4,NULL);
INSERT INTO rg_child VALUES (5,-1);
INSERT INTO rg_child VALUES (6,0);
INSERT INTO rg_child VALUES (7,99);
UPDATE rg_child SET v=2 WHERE id=0;
SELECT * FROM rg_child ORDER BY id;
DROP TABLE rg_child;

-- feature base tables
DROP TABLE rg_parent;
