-- Columns renamed, added and dropped under views, checks, keys, triggers and policies.
-- setup
DROP SCHEMA IF EXISTS w18_names CASCADE;
-- setup
DROP ROLE IF EXISTS cn_role;
CREATE SCHEMA w18_names;
SET search_path = w18_names;
CREATE TABLE cn_a (id int PRIMARY KEY, name text, qty int);
CREATE TABLE cn_b (id int PRIMARY KEY, a_id int, note text);
INSERT INTO cn_a VALUES (1, 'one', 10), (2, 'two', 20);
INSERT INTO cn_b VALUES (1, 1, 'x'), (2, 2, 'y'), (3, 1, 'z');
-- a star keeps the columns that it had
CREATE VIEW cn_star AS SELECT * FROM cn_a;
CREATE VIEW cn_alias AS SELECT t.*, 1 AS one FROM cn_a t WHERE t.qty > 5;
CREATE VIEW cn_join AS SELECT a.*, b.note FROM cn_a a JOIN cn_b b ON b.a_id = a.id;
CREATE VIEW cn_using AS SELECT * FROM cn_a JOIN cn_b USING (id);
CREATE VIEW cn_natural AS SELECT * FROM cn_a NATURAL JOIN cn_b;
CREATE VIEW cn_sub AS SELECT s.* FROM (SELECT * FROM cn_a) s;
CREATE VIEW cn_cte AS WITH w AS (SELECT * FROM cn_a) SELECT * FROM w;
CREATE VIEW cn_top AS SELECT * FROM cn_star WHERE qty > 5;
CREATE VIEW cn_count AS SELECT count(*) AS n, sum(qty * 2) AS s FROM cn_a;
CREATE VIEW cn_whole AS SELECT to_json(cn_a) AS j FROM cn_a;
CREATE MATERIALIZED VIEW cn_mat AS SELECT * FROM cn_a;
ALTER TABLE cn_a ADD COLUMN note text DEFAULT 'new';
SELECT * FROM cn_star ORDER BY 1;
SELECT * FROM cn_alias ORDER BY 1;
SELECT * FROM cn_join ORDER BY 1, 4;
SELECT * FROM cn_using ORDER BY 1;
SELECT * FROM cn_natural ORDER BY 1;
SELECT * FROM cn_sub ORDER BY 1;
SELECT * FROM cn_cte ORDER BY 1;
SELECT * FROM cn_top ORDER BY 1;
SELECT * FROM cn_whole;
-- a rename reaches the stored definitions
ALTER TABLE cn_a RENAME COLUMN name TO title;
ALTER TABLE cn_a RENAME COLUMN qty TO amount;
SELECT * FROM cn_star ORDER BY 1;
SELECT * FROM cn_alias ORDER BY 1;
SELECT * FROM cn_join ORDER BY 1, 4;
SELECT * FROM cn_using ORDER BY 1;
SELECT * FROM cn_natural ORDER BY 1;
SELECT * FROM cn_sub ORDER BY 1;
SELECT * FROM cn_cte ORDER BY 1;
SELECT * FROM cn_top ORDER BY 1;
SELECT * FROM cn_count;
SELECT * FROM cn_whole;
SELECT pg_get_viewdef('cn_star'::regclass);
SELECT pg_get_viewdef('cn_alias'::regclass);
REFRESH MATERIALIZED VIEW cn_mat;
SELECT * FROM cn_mat ORDER BY 1;
-- a new column may take the old name
ALTER TABLE cn_a ADD COLUMN name int DEFAULT 7;
SELECT * FROM cn_star ORDER BY 1;
SELECT * FROM cn_using ORDER BY 1;
SELECT name FROM cn_a ORDER BY id;
-- through the view
INSERT INTO cn_star (id, name, qty) VALUES (3, 'three', 30);
UPDATE cn_star SET name = 'THREE', qty = qty + 1 WHERE name = 'three';
SELECT * FROM cn_a ORDER BY id;
UPDATE cn_alias SET qty = 99 WHERE id = 3 RETURNING *;
DELETE FROM cn_star WHERE qty = 99 RETURNING name, qty;
-- names swapped
ALTER TABLE cn_a DROP COLUMN name;
ALTER TABLE cn_a RENAME COLUMN title TO tmp;
ALTER TABLE cn_a RENAME COLUMN note TO title;
ALTER TABLE cn_a RENAME COLUMN tmp TO note;
SELECT * FROM cn_star ORDER BY 1;
SELECT * FROM cn_natural ORDER BY 1;
SELECT * FROM cn_a ORDER BY 1;
ALTER TABLE cn_a DROP COLUMN note;
ALTER TABLE cn_a DROP COLUMN amount;
-- a column that no view uses
ALTER TABLE cn_a DROP COLUMN title;
SELECT * FROM cn_star ORDER BY 1;
SELECT * FROM cn_join ORDER BY 1, 4;
SELECT * FROM cn_natural ORDER BY 1;
-- a view's own column
CREATE VIEW cn_over AS SELECT id, qty FROM cn_star;
ALTER VIEW cn_star RENAME COLUMN qty TO total;
SELECT * FROM cn_over ORDER BY 1;
SELECT * FROM cn_top ORDER BY 1;
SELECT * FROM cn_star ORDER BY 1;
ALTER TABLE cn_a RENAME COLUMN nope TO x;
ALTER TABLE cn_a RENAME COLUMN note TO amount;
-- in a transaction that's rolled back
BEGIN;
ALTER TABLE cn_a RENAME COLUMN note TO gone;
SELECT * FROM cn_star ORDER BY 1;
ROLLBACK;
SELECT * FROM cn_star ORDER BY 1;
SELECT note FROM cn_a ORDER BY id;
-- column lists of table aliases
CREATE VIEW cn_list AS SELECT x, z FROM cn_a AS t (x, y, z);
ALTER TABLE cn_a RENAME COLUMN amount TO total;
SELECT * FROM cn_list ORDER BY 1;
-- two columns of one name
CREATE VIEW cn_two AS SELECT l.*, r.id AS rid FROM cn_b l JOIN cn_b r ON l.id = r.id;
ALTER TABLE cn_b ADD COLUMN extra int;
SELECT * FROM cn_two ORDER BY 1;
-- checks
CREATE TABLE cn_check (lo int, hi int, CONSTRAINT ok CHECK (lo < hi), CHECK (lo > 0));
ALTER TABLE cn_check RENAME COLUMN lo TO "from";
SELECT conname, pg_get_constraintdef(oid) FROM pg_constraint WHERE conrelid = 'cn_check'::regclass ORDER BY 1;
INSERT INTO cn_check VALUES (5, 4);
INSERT INTO cn_check VALUES (3, 4);
ALTER TABLE cn_check RENAME TO cn_checked;
UPDATE cn_checked SET "from" = 9;
-- keys
CREATE TABLE cn_p (a int, b int, PRIMARY KEY (a, b));
CREATE TABLE cn_c (x int, y int, FOREIGN KEY (x, y) REFERENCES cn_p (a, b) ON UPDATE CASCADE ON DELETE CASCADE);
CREATE TABLE cn_self (id int PRIMARY KEY, up int REFERENCES cn_self);
INSERT INTO cn_p VALUES (1, 2);
INSERT INTO cn_c VALUES (1, 2);
INSERT INTO cn_self VALUES (1, NULL), (2, 1);
ALTER TABLE cn_p RENAME COLUMN a TO a2;
ALTER TABLE cn_c RENAME COLUMN x TO x2;
ALTER TABLE cn_self RENAME COLUMN id TO key;
ALTER TABLE cn_self RENAME COLUMN up TO parent;
SELECT conname, pg_get_constraintdef(oid) FROM pg_constraint WHERE conrelid IN ('cn_c'::regclass, 'cn_self'::regclass) ORDER BY 1;
INSERT INTO cn_c VALUES (1, 3);
UPDATE cn_p SET a2 = 5;
SELECT * FROM cn_c;
DELETE FROM cn_p;
SELECT * FROM cn_c;
INSERT INTO cn_self VALUES (3, 9);
DELETE FROM cn_self WHERE key = 1;
-- triggers
CREATE TABLE cn_t (id int, val int, other int);
CREATE FUNCTION cn_f() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE NOTICE '%', TG_NAME; RETURN NEW; END $$;
CREATE TRIGGER cn_of BEFORE UPDATE OF val ON cn_t FOR EACH ROW EXECUTE FUNCTION cn_f();
CREATE TRIGGER cn_when BEFORE UPDATE ON cn_t FOR EACH ROW WHEN (OLD.val IS DISTINCT FROM NEW.val) EXECUTE FUNCTION cn_f();
INSERT INTO cn_t VALUES (1, 1, 1);
ALTER TABLE cn_t RENAME COLUMN val TO "new val";
SELECT pg_get_triggerdef(oid) FROM pg_trigger WHERE tgrelid = 'cn_t'::regclass ORDER BY tgname;
UPDATE cn_t SET other = 2;
UPDATE cn_t SET "new val" = 1;
UPDATE cn_t SET "new val" = 2;
-- policies
CREATE TABLE cn_docs (id int, owner text, team int);
CREATE TABLE cn_team (team int, member text);
INSERT INTO cn_docs VALUES (1, 'a', 1), (2, 'b', 2), (3, 'c', 1);
INSERT INTO cn_team VALUES (1, 'cn_role');
CREATE ROLE cn_role;
GRANT USAGE ON SCHEMA w18_names TO cn_role;
GRANT SELECT ON cn_docs, cn_team TO cn_role;
ALTER TABLE cn_docs ENABLE ROW LEVEL SECURITY;
CREATE POLICY cn_member ON cn_docs FOR SELECT USING (EXISTS (SELECT * FROM cn_team t WHERE t.team = cn_docs.team AND member = current_user));
CREATE POLICY cn_owner ON cn_docs FOR SELECT USING (owner = 'b');
ALTER TABLE cn_docs RENAME COLUMN team TO squad;
ALTER TABLE cn_docs RENAME COLUMN owner TO holder;
ALTER TABLE cn_team RENAME COLUMN team TO squad;
ALTER TABLE cn_team RENAME COLUMN member TO person;
ALTER TABLE cn_team ADD COLUMN holder text;
SET ROLE cn_role;
SELECT * FROM cn_docs ORDER BY 1;
RESET ROLE;
ALTER TABLE cn_team DROP COLUMN squad;
ALTER TABLE cn_docs DROP COLUMN squad;
ALTER TABLE cn_team DROP COLUMN holder;
ALTER TABLE cn_docs DROP COLUMN id;
SET ROLE cn_role;
SELECT * FROM cn_docs ORDER BY 1;
RESET ROLE;
CREATE TABLE cn_up(k int PRIMARY KEY);
CREATE TABLE cn_down(k int REFERENCES cn_up(k) ON DELETE SET NULL (k), v int);
ALTER TABLE cn_down RENAME k TO pk;
ALTER TABLE cn_up RENAME k TO kk;
INSERT INTO cn_up VALUES (1);
INSERT INTO cn_down VALUES (1, 2);
DELETE FROM cn_up;
SELECT * FROM cn_down;
SELECT pg_get_constraintdef(oid) FROM pg_constraint WHERE conrelid = 'cn_down'::regclass;
CREATE TYPE cn_pair AS (m int, n int);
CREATE VIEW cn_field AS SELECT (row(1, 2)::cn_pair).m;
-- expect: ERROR 0A000
ALTER TYPE cn_pair RENAME ATTRIBUTE m TO mm;
ALTER TYPE cn_pair RENAME ATTRIBUTE n TO nn;
SELECT * FROM cn_field;
SET client_min_messages = warning;
DROP SCHEMA w18_names CASCADE;
DROP ROLE cn_role;
