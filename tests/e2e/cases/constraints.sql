-- NOT NULL and PRIMARY KEY (implies NOT NULL, enforces uniqueness);
-- varchar(n) length enforcement on assignment.

-- setup
DROP TABLE IF EXISTS con_nn;
-- setup
DROP TABLE IF EXISTS con_pk;
-- setup
DROP TABLE IF EXISTS con_tpk;
-- setup
DROP TABLE IF EXISTS con_vc;
-- setup
DROP TABLE IF EXISTS con_two;

CREATE TABLE con_nn (id int NOT NULL, note text);
INSERT INTO con_nn VALUES (1, 'a');
INSERT INTO con_nn VALUES (NULL, 'b');
INSERT INTO con_nn (note) VALUES ('c');
INSERT INTO con_nn VALUES (2, 'd'), (NULL, 'e');
UPDATE con_nn SET id = NULL WHERE id = 1;
UPDATE con_nn SET id = NULL WHERE false;
INSERT INTO con_nn VALUES (1, NULL);
SELECT * FROM con_nn ORDER BY id, note;

CREATE TABLE con_pk (id int PRIMARY KEY, name text NOT NULL);
INSERT INTO con_pk VALUES (1, 'one'), (2, 'two');
INSERT INTO con_pk VALUES (1, 'uno');
INSERT INTO con_pk VALUES (NULL, 'null');
INSERT INTO con_pk VALUES (3, NULL);
-- A duplicate inside one statement: nothing is inserted.
INSERT INTO con_pk VALUES (3, 'three'), (4, 'four'), (3, 'tres');
-- A duplicate created by UPDATE.
UPDATE con_pk SET id = 2 WHERE id = 1;
UPDATE con_pk SET id = 5;
-- Moving a key to a free value is fine.
UPDATE con_pk SET id = 10 WHERE id = 1;
INSERT INTO con_pk VALUES (1, 'one again');
-- After a DELETE the key can be reused.
DELETE FROM con_pk WHERE id = 2;
INSERT INTO con_pk VALUES (2, 'two again');
-- The literal is coerced before comparison: '02' is the integer 2.
INSERT INTO con_pk VALUES ('02', 'dup');
SELECT * FROM con_pk ORDER BY id;
SELECT * FROM con_pk WHERE id = 10;

-- Text primary key: byte comparison, so case and trailing spaces matter.
CREATE TABLE con_tpk (k text PRIMARY KEY, v int);
INSERT INTO con_tpk VALUES ('a', 1), ('A', 2), ('a ', 3), ('', 4);
INSERT INTO con_tpk VALUES ('a', 5);
INSERT INTO con_tpk VALUES ('', 6);
SELECT * FROM con_tpk ORDER BY k;

-- Two primary keys on one table.
CREATE TABLE con_two (a int PRIMARY KEY, b int PRIMARY KEY);
SELECT * FROM con_two;
-- PRIMARY KEY together with NOT NULL is allowed.
CREATE TABLE con_two (a int PRIMARY KEY NOT NULL, b int NOT NULL PRIMARY KEY);
CREATE TABLE con_two (a int NOT NULL PRIMARY KEY, b int);
INSERT INTO con_two VALUES (1, NULL);
SELECT * FROM con_two;
DROP TABLE con_two;

-- varchar(n) is checked on INSERT and UPDATE, counting characters.
CREATE TABLE con_vc (id int, v varchar(3), w varchar);
INSERT INTO con_vc VALUES (1, 'abc', 'unlimited length text here');
INSERT INTO con_vc VALUES (2, 'héé', NULL);
INSERT INTO con_vc VALUES (3, 'abcd', NULL);
INSERT INTO con_vc VALUES (4, '✓✓✓✓', NULL);
-- Trailing spaces beyond the limit are trimmed instead of rejected.
INSERT INTO con_vc VALUES (5, 'ab    ', NULL);
INSERT INTO con_vc VALUES (6, 'abc ', NULL);
INSERT INTO con_vc VALUES (7, 12, NULL);
INSERT INTO con_vc VALUES (8, 1234, NULL);
INSERT INTO con_vc VALUES (9, 'a' || 'bcd', NULL);
UPDATE con_vc SET v = 'wxyz' WHERE id = 1;
UPDATE con_vc SET v = v || 'z' WHERE id = 1;
UPDATE con_vc SET v = 'xy' WHERE id = 1;
SELECT id, v, length(v), w FROM con_vc ORDER BY id;

DROP TABLE con_nn;
DROP TABLE con_pk;
DROP TABLE con_tpk;
DROP TABLE con_vc;
