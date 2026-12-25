-- COMMENT ON for every kind of object, what the catalogs show of it, what a
-- rename keeps and a drop removes, and who may comment.
DROP SCHEMA IF EXISTS w18_com CASCADE;
DROP ROLE IF EXISTS w18_com_r;
CREATE SCHEMA w18_com;
SET search_path = w18_com;
CREATE TABLE t (a int PRIMARY KEY, b int CHECK (b > 0), c text UNIQUE);
CREATE VIEW v AS SELECT 1 AS x;
CREATE MATERIALIZED VIEW mv AS SELECT 1 AS x;
CREATE SEQUENCE s;
CREATE INDEX ti ON t (b);
CREATE FUNCTION f(int) RETURNS int LANGUAGE sql AS 'select 1';
CREATE FUNCTION f(text) RETURNS int LANGUAGE sql AS 'select 1';
CREATE PROCEDURE p() LANGUAGE sql AS 'select 1';
CREATE TYPE ty AS (a int, b int);
CREATE DOMAIN d AS int CONSTRAINT dpos CHECK (value > 0);
CREATE FUNCTION tf() RETURNS trigger LANGUAGE plpgsql AS 'begin return new; end';
CREATE TRIGGER tg BEFORE INSERT ON t FOR EACH ROW EXECUTE FUNCTION tf();
ALTER TABLE t ENABLE ROW LEVEL SECURITY;
CREATE POLICY pol ON t USING (true);

COMMENT ON VIEW v IS 'view';
COMMENT ON MATERIALIZED VIEW mv IS 'matview';
COMMENT ON SEQUENCE s IS 'sequence';
COMMENT ON SEQUENCE w18_com.s IS E'sequence\ttwo';
COMMENT ON TABLE w18_com.t IS 'table';
COMMENT ON INDEX ti IS 'index';
COMMENT ON COLUMN t.b IS 'column';
COMMENT ON COLUMN w18_com.v.x IS 'view column';
COMMENT ON COLUMN ty.b IS 'field';
COMMENT ON FUNCTION f(int) IS 'f of int';
COMMENT ON ROUTINE f(text) IS 'f of text';
COMMENT ON PROCEDURE p IS 'procedure';
COMMENT ON TYPE ty IS 'composite';
COMMENT ON DOMAIN d IS 'domain';
COMMENT ON TYPE t IS 'row type';
COMMENT ON TRIGGER tg ON t IS 'trigger';
COMMENT ON CONSTRAINT t_pkey ON t IS 'primary key';
COMMENT ON CONSTRAINT t_b_check ON t IS 'check';
COMMENT ON CONSTRAINT dpos ON DOMAIN d IS 'domain check';
COMMENT ON POLICY pol ON t IS 'policy';
COMMENT ON SCHEMA w18_com IS 'schema';

COMMENT ON VIEW t IS 'x';
COMMENT ON TABLE v IS 'x';
COMMENT ON SEQUENCE t IS 'x';
COMMENT ON MATERIALIZED VIEW v IS 'x';
COMMENT ON INDEX t IS 'x';
COMMENT ON TABLE ty IS 'x';
COMMENT ON VIEW nope IS 'x';
COMMENT ON SEQUENCE w18_com.nope IS 'x';
COMMENT ON FUNCTION f IS 'x';
COMMENT ON FUNCTION p IS 'x';
COMMENT ON FUNCTION g() IS 'x';
COMMENT ON FUNCTION g IS 'x';
COMMENT ON FUNCTION f(nope) IS 'x';
COMMENT ON PROCEDURE f(int) IS 'x';
COMMENT ON DOMAIN ty IS 'x';
COMMENT ON TYPE nope IS 'x';
COMMENT ON DOMAIN nope IS 'x';
COMMENT ON EXTENSION nope IS 'x';
COMMENT ON ROLE nope IS 'x';
COMMENT ON DATABASE nope IS 'x';
COMMENT ON SCHEMA nope IS 'x';
COMMENT ON TRIGGER nope ON t IS 'x';
COMMENT ON TRIGGER tg ON nope IS 'x';
COMMENT ON CONSTRAINT nope ON t IS 'x';
COMMENT ON CONSTRAINT nope ON DOMAIN d IS 'x';
COMMENT ON CONSTRAINT nope ON DOMAIN nope IS 'x';
COMMENT ON POLICY nope ON t IS 'x';
COMMENT ON COLUMN s.last_value IS 'x';
COMMENT ON COLUMN ti.b IS 'x';
COMMENT ON COLUMN t.nope IS 'x';
COMMENT ON COLUMN ty.nope IS 'x';

SELECT obj_description('v'::regclass), obj_description('v'::regclass, 'pg_class'), col_description('v'::regclass, 1);
SELECT obj_description('mv'::regclass), obj_description('s'::regclass, 'pg_class'), obj_description('ti'::regclass);
SELECT obj_description('t'::regclass), col_description('t'::regclass, 2), col_description('t'::regclass, 1);
SELECT obj_description((SELECT oid FROM pg_proc WHERE proname = 'f' AND pronamespace = 'w18_com'::regnamespace AND proargtypes::text = '23'), 'pg_proc'), obj_description((SELECT oid FROM pg_proc WHERE proname = 'f' AND pronamespace = 'w18_com'::regnamespace AND proargtypes::text = '25')), obj_description('p'::regproc, 'pg_proc');
SELECT obj_description('ty'::regtype, 'pg_type'), obj_description('d'::regtype, 'pg_type'), obj_description((SELECT oid FROM pg_type WHERE typname = 't' AND typnamespace = 'w18_com'::regnamespace), 'pg_type');
SELECT obj_description('w18_com'::regnamespace, 'pg_namespace'), obj_description('v'::regclass, 'pg_proc');
SELECT c.conname, d.description FROM pg_description d JOIN pg_constraint c ON c.oid = d.objoid
 WHERE d.classoid = 'pg_constraint'::regclass AND c.connamespace = 'w18_com'::regnamespace ORDER BY 1;
SELECT t.tgname, d.description FROM pg_description d JOIN pg_trigger t ON t.oid = d.objoid
 WHERE d.classoid = 'pg_trigger'::regclass AND t.tgname = 'tg';
SELECT p.polname, d.description FROM pg_description d JOIN pg_policy p ON p.oid = d.objoid
 WHERE d.classoid = 'pg_policy'::regclass AND p.polname = 'pol';
SELECT c.relname, a.attname, d.description FROM pg_description d JOIN pg_class c ON c.oid = d.objoid
 JOIN pg_attribute a ON a.attrelid = c.oid AND a.attnum = d.objsubid
 WHERE d.classoid = 'pg_class'::regclass AND c.relnamespace = 'w18_com'::regnamespace ORDER BY 1, 2;

-- A rename keeps the comment.
ALTER INDEX ti RENAME TO ti2;
ALTER FUNCTION f(int) RENAME TO f2;
ALTER TYPE ty RENAME TO ty2;
ALTER TYPE ty2 RENAME ATTRIBUTE b TO bee;
ALTER TABLE t RENAME CONSTRAINT t_b_check TO bpos;
ALTER TABLE t RENAME CONSTRAINT t_pkey TO pk;
SELECT obj_description('ti2'::regclass), obj_description((SELECT oid FROM pg_proc WHERE proname = 'f2' AND pronamespace = 'w18_com'::regnamespace AND proargtypes::text = '23')), obj_description('ty2'::regtype);
SELECT c.conname, d.description FROM pg_description d JOIN pg_constraint c ON c.oid = d.objoid
 WHERE d.classoid = 'pg_constraint'::regclass AND c.connamespace = 'w18_com'::regnamespace ORDER BY 1;
ALTER TYPE ty2 DROP ATTRIBUTE a;
SELECT a.attname, col_description(a.attrelid, a.attnum) FROM pg_attribute a JOIN pg_class c ON c.oid = a.attrelid
 WHERE c.relname = 'ty2' AND a.attnum > 0 AND NOT a.attisdropped;

-- An empty comment or NULL removes it.
COMMENT ON VIEW v IS '';
COMMENT ON TRIGGER tg ON t IS NULL;
COMMENT ON PROCEDURE p() IS NULL;
SELECT obj_description('v'::regclass), obj_description('p'::regproc);
CREATE OR REPLACE FUNCTION f(text) RETURNS int LANGUAGE sql AS 'select 2';
SELECT obj_description((SELECT oid FROM pg_proc WHERE proname = 'f' AND pronamespace = 'w18_com'::regnamespace AND proargtypes::text = '25'));
BEGIN;
COMMENT ON VIEW v IS 'rolled back';
ROLLBACK;
SELECT obj_description('v'::regclass);

-- Shared objects, and owners.
CREATE ROLE w18_com_r;
COMMENT ON ROLE w18_com_r IS 'role';
SELECT shobj_description('w18_com_r'::regrole, 'pg_authid');
COMMENT ON DATABASE rattledb IS 'db';
SELECT shobj_description(oid, 'pg_database') FROM pg_database WHERE datname = 'rattledb';
SELECT d.description FROM pg_shdescription d JOIN pg_roles r ON r.oid = d.objoid WHERE r.rolname = 'w18_com_r';
COMMENT ON DATABASE rattledb IS NULL;
SELECT shobj_description(oid, 'pg_database') FROM pg_database WHERE datname = 'rattledb';
SELECT shobj_description(1, 'pg_database');
GRANT USAGE ON SCHEMA w18_com TO w18_com_r;
SET ROLE w18_com_r;
COMMENT ON VIEW v IS 'x';
COMMENT ON MATERIALIZED VIEW mv IS 'x';
COMMENT ON SEQUENCE s IS 'x';
COMMENT ON TABLE t IS 'x';
COMMENT ON COLUMN v.x IS 'x';
COMMENT ON INDEX ti2 IS 'x';
COMMENT ON FUNCTION f(text) IS 'x';
COMMENT ON PROCEDURE p() IS 'x';
COMMENT ON TYPE ty2 IS 'x';
COMMENT ON DOMAIN d IS 'x';
COMMENT ON TYPE int IS 'x';
COMMENT ON EXTENSION plpgsql IS 'x';
COMMENT ON ROLE w18_com_r IS 'x';
COMMENT ON ROLE rattledb IS 'x';
COMMENT ON DATABASE rattledb IS 'x';
COMMENT ON TRIGGER tg ON t IS 'x';
COMMENT ON CONSTRAINT pk ON t IS 'x';
COMMENT ON CONSTRAINT dpos ON DOMAIN d IS 'x';
COMMENT ON POLICY pol ON t IS 'x';
COMMENT ON SCHEMA w18_com IS 'x';
RESET ROLE;

-- A drop removes the comments, so a new object starts without one.
CREATE TABLE gone (a int CONSTRAINT gc CHECK (a > 0));
COMMENT ON CONSTRAINT gc ON gone IS 'old';
ALTER TABLE gone DROP CONSTRAINT gc;
ALTER TABLE gone ADD CONSTRAINT gc CHECK (a > 1);
SELECT count(*) FROM pg_description WHERE description = 'old';
DROP FUNCTION f2(int);
DROP TRIGGER tg ON t;
DROP POLICY pol ON t;
DROP SEQUENCE s;
ALTER DOMAIN d DROP CONSTRAINT dpos;
SELECT description FROM pg_description WHERE description IN ('f of int', 'trigger', 'policy', 'domain check', E'sequence\ttwo');
DROP SCHEMA w18_com CASCADE;
SELECT count(*) FROM pg_description WHERE description IN ('view', 'matview', 'index', 'domain', 'composite', 'field', 'f of text', 'primary key', 'check');
DROP ROLE w18_com_r;
SELECT count(*) FROM pg_shdescription WHERE description = 'role';
