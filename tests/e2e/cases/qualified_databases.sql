-- Three- and four-part names resolve against the connected database: the
-- relation check (parser) and the column check (binder) both use it.
-- setup
DROP DATABASE IF EXISTS e2e_qdb WITH (FORCE);
CREATE DATABASE e2e_qdb;
-- connect e2e_qdb
CREATE TABLE qd_t(a int, b text);
INSERT INTO qd_t VALUES (1,'x'),(2,'y');
SELECT current_database();
SELECT e2e_qdb.public.qd_t.a FROM qd_t ORDER BY 1;
SELECT e2e_qdb.public.qd_t.* FROM qd_t ORDER BY a;
SELECT count(*) FROM e2e_qdb.public.qd_t;
SELECT a FROM e2e_qdb.public.qd_t WHERE e2e_qdb.public.qd_t.b = 'y';
SELECT krait.public.qd_t.a FROM qd_t;
SELECT krait.public.qd_t.* FROM qd_t;
SELECT * FROM krait.public.qd_t;
SELECT   krait.public.qd_t.b FROM e2e_qdb.public.qd_t;
INSERT INTO krait.public.qd_t VALUES (3,'z');
-- the statements before a cross-database name run first
-- multi
SELECT 1 AS a; SELECT * FROM krait.public.qd_t; SELECT 2;
-- end
-- multi
SELECT 1 AS a; SELECT krait.public.qd_t.a FROM qd_t; SELECT 2;
-- end
SELECT count(*) FROM qd_t;
-- connect krait
CREATE TABLE qd_t(a int);
SELECT e2e_qdb.public.qd_t.a FROM qd_t;
SELECT * FROM e2e_qdb.public.qd_t;
SELECT krait.public.qd_t.a FROM qd_t;
DROP TABLE qd_t;
DROP DATABASE e2e_qdb;
