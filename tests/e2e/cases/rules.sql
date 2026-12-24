-- CREATE, DROP, ALTER and COMMENT ON RULE: what a rewritten write does, what
-- the catalogs show of a rule, and what keeps or drops it.
DROP SCHEMA IF EXISTS w19_rules CASCADE;
DROP ROLE IF EXISTS w19_rules_r;
CREATE SCHEMA w19_rules;
SET search_path = w19_rules;
CREATE TABLE t (a int PRIMARY KEY, b text DEFAULT 'none', c int DEFAULT 7);
CREATE TABLE log (id serial, what text, a int, b text);
CREATE TABLE u (a int, b text);

-- DO ALSO on each event, and what NEW and OLD hold
CREATE RULE r_ins AS ON INSERT TO t DO ALSO INSERT INTO log (what, a, b) VALUES ('ins', new.a, new.b);
CREATE RULE r_upd AS ON UPDATE TO t WHERE old.a <> new.a DO INSERT INTO log (what, a) VALUES ('upd', old.a);
CREATE RULE r_del AS ON DELETE TO t DO ALSO (INSERT INTO log (what, a) VALUES ('del', old.a); INSERT INTO log (what, b) SELECT 'del2', old.b);
INSERT INTO t VALUES (1, 'x'), (2, 'y');
INSERT INTO t (a) VALUES (3);
INSERT INTO t SELECT a + 10, b FROM t WHERE a < 3;
UPDATE t SET b = 'z' WHERE a = 1;
UPDATE t SET a = a + 100 WHERE a > 10;
DELETE FROM t WHERE a > 100;
SELECT what, a, b FROM log ORDER BY id;
SELECT * FROM t ORDER BY a;

-- rules fire in the order of their names
CREATE RULE zz AS ON INSERT TO u DO INSERT INTO log (what) VALUES ('zz');
CREATE RULE aa AS ON INSERT TO u DO INSERT INTO log (what) VALUES ('aa');
INSERT INTO u VALUES (1, 'a');
SELECT what FROM log WHERE what IN ('aa', 'zz') ORDER BY id;
DROP RULE zz ON u;
DROP RULE aa ON u;

-- an action runs once over all the rows
CREATE TABLE counter (n int);
INSERT INTO counter VALUES (0);
CREATE RULE r_count AS ON INSERT TO u DO UPDATE counter SET n = n + 1;
INSERT INTO u VALUES (2, 'b'), (3, 'c'), (4, 'd');
SELECT n FROM counter;
DROP RULE r_count ON u;

-- DO INSTEAD, with and without a condition
CREATE RULE guard AS ON INSERT TO u WHERE new.a > 100 DO INSTEAD NOTHING;
INSERT INTO u VALUES (50, 'kept'), (500, 'left out'), (60, 'kept');
INSERT INTO u VALUES (600, 'left out');
CREATE RULE keep AS ON DELETE TO u WHERE old.a >= 50 DO INSTEAD NOTHING;
DELETE FROM u;
SELECT * FROM u ORDER BY a;
CREATE RULE frozen AS ON UPDATE TO u DO INSTEAD NOTHING;
UPDATE u SET b = 'changed';
SELECT * FROM u ORDER BY a;
CREATE OR REPLACE RULE frozen AS ON UPDATE TO u DO INSTEAD INSERT INTO log (what, a, b) VALUES ('frozen', old.a, new.b);
UPDATE u SET b = 'changed';
SELECT what, a, b FROM log WHERE what = 'frozen' ORDER BY a;
DROP RULE frozen ON u;
DROP RULE keep ON u;
DROP RULE guard ON u;

-- the count of a rule's own action of the same kind is reported
CREATE RULE moved AS ON DELETE TO t DO INSTEAD (DELETE FROM u WHERE u.a >= 0; INSERT INTO u VALUES (old.a, 'gone'));
DELETE FROM t WHERE a = 1;
SELECT count(*) FROM t WHERE a = 1;
DROP RULE moved ON t;

-- what the catalogs show
SELECT pg_get_ruledef(oid) FROM pg_rewrite WHERE ev_class = 't'::regclass ORDER BY rulename;
SELECT pg_get_ruledef(oid, true) FROM pg_rewrite WHERE ev_class = 't'::regclass AND rulename = 'r_upd';
SELECT rulename, ev_type, ev_enabled, is_instead FROM pg_rewrite WHERE ev_class = 't'::regclass ORDER BY rulename;
SELECT schemaname, tablename, rulename FROM pg_rules WHERE schemaname = 'w19_rules' ORDER BY 2, 3;
SELECT definition FROM pg_rules WHERE rulename = 'r_ins' AND schemaname = 'w19_rules';
SELECT relname, relhasrules FROM pg_class WHERE oid IN ('t'::regclass, 'log'::regclass) ORDER BY 1;

-- a view's writes
CREATE VIEW v AS SELECT a, b FROM t;
CREATE RULE v_ins AS ON INSERT TO v DO INSTEAD INSERT INTO t (a, b) VALUES (new.a, new.b) RETURNING a, b;
CREATE RULE v_upd AS ON UPDATE TO v DO INSTEAD UPDATE t SET a = new.a, b = new.b WHERE t.a = old.a RETURNING t.a, t.b;
CREATE RULE v_del AS ON DELETE TO v DO INSTEAD DELETE FROM t WHERE t.a = old.a RETURNING t.a, t.b;
INSERT INTO v VALUES (20, 'view') RETURNING *;
INSERT INTO v VALUES (21, 'view') RETURNING a + 1 AS next, v.b, b;
INSERT INTO v VALUES (22, 'view');
UPDATE v SET b = 'seen' WHERE a >= 20 RETURNING a, b;
DELETE FROM v WHERE a = 22 RETURNING *;
DELETE FROM v WHERE a = 21;
SELECT * FROM v WHERE a >= 20 ORDER BY a;
SELECT pg_get_ruledef(oid) FROM pg_rewrite WHERE ev_class = 'v'::regclass AND rulename LIKE 'v%' ORDER BY rulename;
CREATE VIEW ro AS SELECT a, count(*) AS n FROM u GROUP BY a;
CREATE RULE ro_ins AS ON INSERT TO ro DO INSTEAD NOTHING;
INSERT INTO ro VALUES (1, 1);
-- expect: ERROR 0A000
INSERT INTO ro VALUES (1, 1) RETURNING a;
DROP RULE ro_ins ON ro;
CREATE RULE ro_ins AS ON INSERT TO ro WHERE new.a > 0 DO INSTEAD NOTHING;
-- expect: ERROR 55000
INSERT INTO ro VALUES (1, 1);
CREATE OR REPLACE RULE "_RETURN" AS ON SELECT TO ro DO INSTEAD SELECT a, count(*) AS n FROM u WHERE a > 0 GROUP BY a;
SELECT * FROM ro ORDER BY a;
-- expect: ERROR 55000
CREATE RULE "_RETURN" AS ON SELECT TO ro DO INSTEAD SELECT a, count(*) AS n FROM u GROUP BY a;
-- expect: ERROR 2BP01
DROP RULE "_RETURN" ON ro;

-- recursion
CREATE TABLE s (a int);
CREATE RULE self AS ON INSERT TO s DO INSERT INTO s VALUES (new.a);
-- expect: ERROR 42P17
INSERT INTO s VALUES (1);
DROP RULE self ON s;
CREATE TABLE s2 (a int);
CREATE RULE there AS ON INSERT TO s DO INSERT INTO s2 VALUES (new.a);
CREATE RULE back AS ON INSERT TO s2 DO INSERT INTO s VALUES (new.a);
-- expect: ERROR 42P17
INSERT INTO s VALUES (1);
SELECT count(*) FROM s;
DROP RULE back ON s2;

-- enable and disable; a REPLICA rule waits for a role that no session here has
ALTER TABLE s DISABLE RULE there;
INSERT INTO s VALUES (2);
SELECT count(*) FROM s2;
ALTER TABLE s ENABLE REPLICA RULE there;
INSERT INTO s VALUES (3);
SELECT ev_enabled FROM pg_rewrite WHERE rulename = 'there' AND ev_class = 's'::regclass;
ALTER TABLE s ENABLE ALWAYS RULE there;
INSERT INTO s VALUES (5);
SELECT ev_enabled FROM pg_rewrite WHERE rulename = 'there' AND ev_class = 's'::regclass;
SELECT a FROM s2 ORDER BY a;
ALTER TABLE s ENABLE RULE there;

-- renames are followed
ALTER RULE there ON s RENAME TO forward;
ALTER TABLE s RENAME COLUMN a TO x;
ALTER TABLE s2 RENAME COLUMN a TO y;
ALTER TABLE s2 RENAME TO s3;
INSERT INTO s VALUES (6);
SELECT y FROM s3 WHERE y = 6;
SELECT pg_get_ruledef(oid) FROM pg_rewrite WHERE rulename = 'forward' AND ev_class = 's'::regclass;

-- comments
COMMENT ON RULE forward ON s IS 'copies';
SELECT obj_description(oid, 'pg_rewrite') FROM pg_rewrite WHERE rulename = 'forward' AND ev_class = 's'::regclass;
COMMENT ON RULE forward ON s IS NULL;
SELECT obj_description(oid, 'pg_rewrite') FROM pg_rewrite WHERE rulename = 'forward' AND ev_class = 's'::regclass;

-- what depends on what
-- expect: ERROR 2BP01
DROP TABLE s3;
-- expect: ERROR 2BP01
ALTER TABLE s3 DROP COLUMN y;
DROP TABLE s3 CASCADE;
SELECT count(*) FROM pg_rules WHERE schemaname = 'w19_rules' AND tablename = 's';
INSERT INTO s VALUES (7);
CREATE RULE gone AS ON INSERT TO s DO ALSO NOTHING;
DROP TABLE s;
SELECT count(*) FROM pg_rewrite WHERE rulename = 'gone';

-- inside a transaction and a function
CREATE TABLE p (a int);
BEGIN;
CREATE RULE p_log AS ON INSERT TO p DO INSERT INTO log (what, a) VALUES ('p', new.a);
INSERT INTO p VALUES (1);
ROLLBACK;
INSERT INTO p VALUES (2);
SELECT count(*) FROM log WHERE what = 'p';
CREATE FUNCTION add_p(n int) RETURNS void LANGUAGE plpgsql AS 'begin insert into p values (n); end';
SELECT add_p(3);
CREATE RULE p_log AS ON INSERT TO p DO INSERT INTO log (what, a) VALUES ('p', new.a);
SELECT add_p(4);
SELECT a FROM log WHERE what = 'p';

-- WITH, DEFAULT and whole rows in actions, and a column that a rule uses
CREATE TABLE w (a int, b text DEFAULT 'd');
CREATE TABLE w2 (a int, b text);
CREATE VIEW wv AS SELECT a, b FROM w;
CREATE RULE w_ins AS ON INSERT TO w DO INSERT INTO w2 VALUES (new.a, DEFAULT);
-- expect: ERROR 0A000
WITH x AS (INSERT INTO w VALUES (1) RETURNING *) SELECT * FROM x;
CREATE RULE wv_ins AS ON INSERT TO wv DO INSTEAD INSERT INTO w2 VALUES (new.*) RETURNING w2.a, w2.b;
WITH x AS (INSERT INTO wv VALUES (2, 'two') RETURNING *) SELECT * FROM x;
SELECT * FROM w2 ORDER BY a;
CREATE RULE w_del AS ON DELETE TO w DO (SELECT old.a, old.b AS bee);
SELECT pg_get_ruledef(oid) FROM pg_rewrite WHERE ev_class IN ('w'::regclass, 'wv'::regclass) AND rulename LIKE 'w%' ORDER BY rulename;
-- expect: ERROR 2BP01
ALTER TABLE w2 DROP COLUMN b;
ALTER TABLE w2 DROP COLUMN b CASCADE;
SELECT rulename FROM pg_rules WHERE schemaname = 'w19_rules' AND tablename IN ('w', 'wv') ORDER BY 1;

-- refusals
-- expect: ERROR 42710
CREATE RULE p_log AS ON INSERT TO p DO NOTHING;
-- expect: ERROR 42P01
CREATE RULE r AS ON INSERT TO nosuch DO NOTHING;
-- expect: ERROR 42P17
CREATE RULE r AS ON INSERT TO p DO INSERT INTO log (a) VALUES (old.a);
-- expect: ERROR 42P17
CREATE RULE r AS ON DELETE TO p DO INSERT INTO log (a) VALUES (new.a);
-- expect: ERROR 42703
CREATE RULE r AS ON INSERT TO p DO INSERT INTO log (a) VALUES (new.nosuch);
-- expect: ERROR 0A000
CREATE RULE r AS ON INSERT TO p DO ALSO INSERT INTO log (a) VALUES (1) RETURNING *;
-- expect: ERROR 42P17
CREATE RULE r AS ON INSERT TO p DO INSTEAD INSERT INTO log (a) VALUES (1) RETURNING what;
-- expect: ERROR 42601
CREATE RULE r AS ON INSERT TO p DO TRUNCATE log;
-- expect: ERROR 42809
CREATE RULE r AS ON SELECT TO p DO INSTEAD SELECT 1;
-- expect: ERROR 42704
DROP RULE nosuch ON p;
DROP RULE IF EXISTS nosuch ON p;
-- expect: ERROR 0A000
MERGE INTO p USING u ON p.a = u.a WHEN MATCHED THEN DELETE;
-- expect: ERROR 0A000
INSERT INTO p VALUES (1) ON CONFLICT DO NOTHING;

-- the actions run as the relation's owner
CREATE ROLE w19_rules_r;
GRANT USAGE ON SCHEMA w19_rules TO w19_rules_r;
GRANT INSERT ON p TO w19_rules_r;
SET ROLE w19_rules_r;
INSERT INTO p VALUES (8);
-- expect: ERROR 42501
INSERT INTO log (what) VALUES ('no');
-- expect: ERROR 42501
UPDATE p SET a = 1;
-- expect: ERROR 42501
INSERT INTO p SELECT a FROM log;
-- expect: ERROR 42501
CREATE RULE r AS ON INSERT TO p DO NOTHING;
-- expect: ERROR 42501
DROP RULE p_log ON p;
RESET ROLE;
SELECT a FROM log WHERE what = 'p' ORDER BY a;

DROP SCHEMA w19_rules CASCADE;
DROP ROLE w19_rules_r;
