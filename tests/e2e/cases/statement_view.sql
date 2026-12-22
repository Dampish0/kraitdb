-- Subqueries in RETURNING, ON CONFLICT and MERGE read the tables as they
-- were when the statement began, whatever it has written since.
-- setup
DROP SCHEMA IF EXISTS w18_view CASCADE;
CREATE SCHEMA w18_view;
SET search_path = w18_view;
CREATE TABLE t(id int PRIMARY KEY, v int);
INSERT INTO t VALUES (1,1),(2,2),(3,3) RETURNING id, (SELECT count(*) FROM t);
INSERT INTO t VALUES (4,4) RETURNING id, (SELECT count(*) FROM t);
DELETE FROM t WHERE id = 4 RETURNING (SELECT max(id) FROM t);
UPDATE t SET v = v+10 RETURNING id, (SELECT sum(v) FROM t);
UPDATE t SET v = v+1 RETURNING id, (SELECT v FROM t x WHERE x.id = t.id+1);
UPDATE t a SET v = (SELECT sum(v) FROM t b WHERE b.id <= a.id);
SELECT * FROM t ORDER BY id;
INSERT INTO t VALUES (1,0),(2,0),(9,9) ON CONFLICT (id) DO UPDATE SET v = (SELECT sum(v) FROM t) RETURNING *, (SELECT sum(v) FROM t);
INSERT INTO t VALUES (1,0),(2,0) ON CONFLICT (id) DO UPDATE SET v = 0 WHERE (SELECT count(*) FROM t WHERE v = 0) = 0 RETURNING *;
DELETE FROM t WHERE id > 2 RETURNING id, (SELECT count(*) FROM t);
DELETE FROM t WHERE (SELECT count(*) FROM t) = 2;
SELECT count(*) FROM t;
INSERT INTO t SELECT g, (SELECT count(*) FROM t) FROM generate_series(1,3) g;
SELECT * FROM t ORDER BY id;
CREATE FUNCTION cnt() RETURNS bigint LANGUAGE sql VOLATILE AS 'SELECT count(*) FROM w18_view.t';
INSERT INTO t VALUES (11,1),(12,2) RETURNING id, cnt();
MERGE INTO t USING (VALUES (1,5),(40,6)) s(i,v) ON t.id = s.i WHEN MATCHED THEN UPDATE SET v = (SELECT count(*) FROM t) WHEN NOT MATCHED THEN INSERT VALUES (s.i,(SELECT count(*) FROM t)) RETURNING id, (SELECT count(*) FROM t);
SELECT * FROM t ORDER BY id;
CREATE VIEW tv AS SELECT id, v FROM t WHERE id < 100;
INSERT INTO tv VALUES (50,1),(51,1) RETURNING id, (SELECT count(*) FROM t), (SELECT count(*) FROM tv);
UPDATE tv SET v = 0 RETURNING (SELECT sum(v) FROM tv) > 0;
WITH w AS (INSERT INTO t VALUES (60,1),(61,1) RETURNING (SELECT count(*) FROM t) AS n) SELECT * FROM w;
CREATE FUNCTION note() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN NEW.v := (SELECT count(*) FROM t); RETURN NEW; END $$;
CREATE TRIGGER note BEFORE INSERT ON t FOR EACH ROW EXECUTE FUNCTION note();
INSERT INTO t VALUES (70,0),(71,0) RETURNING id, v, (SELECT count(*) FROM t);
CREATE TABLE empty(a int);
INSERT INTO empty VALUES (1),(2) RETURNING (SELECT max(a) FROM empty) IS NULL;
-- setup
DROP SCHEMA w18_view CASCADE;
