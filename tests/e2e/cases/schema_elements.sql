-- CREATE SCHEMA AUTHORIZATION, and CREATE SCHEMA with the objects to make in it.
CREATE ROLE se_a;
CREATE ROLE se_b;
CREATE FUNCTION se_keep() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN NEW; END $$;
CREATE SCHEMA se1 CREATE TABLE t (id serial PRIMARY KEY, v text) CREATE VIEW w AS SELECT * FROM t CREATE INDEX ti ON t (v) CREATE SEQUENCE q;
SELECT c.oid::regclass::text, c.relkind FROM pg_class c WHERE relnamespace = 'se1'::regnamespace ORDER BY 1;
SHOW search_path;
INSERT INTO se1.t (v) VALUES ('a'), ('b');
SELECT * FROM se1.w ORDER BY id;
SELECT pg_get_viewdef('se1.w'::regclass);
-- The schema takes the name of the role.
CREATE SCHEMA AUTHORIZATION se_a;
CREATE SCHEMA IF NOT EXISTS AUTHORIZATION se_a;
CREATE SCHEMA AUTHORIZATION se_a;
CREATE SCHEMA AUTHORIZATION se_nobody;
CREATE SCHEMA se8 AUTHORIZATION se_nobody;
-- What it makes belongs to the owner of the schema.
CREATE SCHEMA se2 AUTHORIZATION se_a CREATE TABLE t (id int) GRANT SELECT ON t TO se_b WITH GRANT OPTION CREATE VIEW v AS SELECT 1 AS one;
SELECT nspname, nspowner::regrole::text = 'se_a' AS a FROM pg_namespace WHERE nspname IN ('se1', 'se2', 'se_a') ORDER BY 1;
SELECT relname, relowner::regrole::text, relacl::text FROM pg_class WHERE relnamespace = 'se2'::regnamespace ORDER BY 1;
SELECT current_user = session_user AS same;
-- The order is sequences, tables, views, indexes, triggers and rights.
CREATE SCHEMA se3 GRANT SELECT ON v TO se_b CREATE VIEW v AS SELECT * FROM tt CREATE TABLE tt (id int DEFAULT nextval('q')) CREATE SEQUENCE q;
INSERT INTO se3.tt DEFAULT VALUES RETURNING id;
CREATE SCHEMA se5 CREATE TABLE a (id int REFERENCES b (id)) CREATE TABLE b (id int PRIMARY KEY);
CREATE SCHEMA se5 CREATE TABLE a (id int) CREATE TABLE a (id int);
CREATE SCHEMA se5 CREATE TABLE IF NOT EXISTS a (id int) CREATE TABLE IF NOT EXISTS a (id int);
CREATE SCHEMA se6 CREATE TABLE a (id int) PARTITION BY LIST (id) CREATE TABLE b PARTITION OF a DEFAULT CREATE TABLE c (LIKE a);
CREATE SCHEMA se7 CREATE TABLE t (id int) CREATE TRIGGER tr BEFORE UPDATE ON t FOR EACH ROW EXECUTE FUNCTION se_keep() GRANT USAGE, CREATE ON SCHEMA se7 TO se_b;
SELECT tgname, tgrelid::regclass::text FROM pg_trigger WHERE tgrelid = 'se7.t'::regclass;
SELECT has_schema_privilege('se_b', 'se7', 'create');
CREATE SCHEMA "se 9" CREATE TABLE "se 9".t (id int) CREATE UNIQUE INDEX ON t (id);
SELECT c.oid::regclass::text FROM pg_class c WHERE relnamespace = '"se 9"'::regnamespace ORDER BY 1;
-- Nothing is left of one that fails.
CREATE SCHEMA se10 CREATE TABLE public.t (id int);
CREATE SCHEMA se10 CREATE SEQUENCE public.q;
CREATE SCHEMA se10 CREATE VIEW public.v AS SELECT 1;
CREATE SCHEMA se10 CREATE INDEX ON se1.t (v);
CREATE SCHEMA se10 CREATE TRIGGER tr BEFORE INSERT ON se1.t FOR EACH ROW EXECUTE FUNCTION se_keep();
CREATE SCHEMA se10 CREATE UNIQUE INDEX ON nope (id);
CREATE SCHEMA IF NOT EXISTS se1 CREATE TABLE z (id int);
CREATE SCHEMA se10 CREATE FUNCTION f() RETURNS int LANGUAGE sql AS 'select 1';
CREATE SCHEMA se10 CREATE MATERIALIZED VIEW m AS SELECT 1;
CREATE SCHEMA se10 CREATE DOMAIN d AS int;
CREATE SCHEMA se10 CREATE TEMP TABLE t (id int);
CREATE SCHEMA se10 CREATE TABLE t AS SELECT 1 AS x;
CREATE SCHEMA se10 DROP TABLE t;
SELECT count(*) FROM pg_namespace WHERE nspname = 'se10';
BEGIN;
CREATE SCHEMA se11 CREATE TABLE t (id int);
SHOW search_path;
ROLLBACK;
DO $$ BEGIN CREATE SCHEMA se11 CREATE TABLE t1 (id int) CREATE TABLE t2 (id int); END $$;
SELECT tablename FROM pg_tables WHERE schemaname = 'se11' ORDER BY 1;
-- A role that may only make schemas.
GRANT CREATE ON DATABASE rattledb TO se_b;
SET ROLE se_b;
CREATE SCHEMA AUTHORIZATION CURRENT_USER CREATE TABLE t (id int);
CREATE SCHEMA AUTHORIZATION se_a;
CREATE SCHEMA se12 CREATE TABLE t (id int REFERENCES se1.t);
RESET ROLE;
SELECT nspname, nspowner::regrole::text FROM pg_namespace WHERE nspname IN ('se_b', 'se12');
-- Event triggers see one command.
CREATE FUNCTION se_ev() RETURNS event_trigger LANGUAGE plpgsql AS $$ DECLARE r record; BEGIN RAISE NOTICE '% %', tg_event, tg_tag; IF tg_event = 'ddl_command_end' THEN FOR r IN SELECT * FROM pg_event_trigger_ddl_commands() WHERE command_tag NOT LIKE '%SEQUENCE' LOOP RAISE NOTICE '  % % %', r.command_tag, r.object_type, r.object_identity; END LOOP; END IF; END $$;
CREATE EVENT TRIGGER se_start ON ddl_command_start EXECUTE FUNCTION se_ev();
CREATE EVENT TRIGGER se_end ON ddl_command_end EXECUTE FUNCTION se_ev();
CREATE SCHEMA se13 CREATE VIEW w AS SELECT * FROM t CREATE TABLE t (id int PRIMARY KEY, v text) CREATE INDEX ti ON t (v);
DROP EVENT TRIGGER se_start;
DROP EVENT TRIGGER se_end;
DROP FUNCTION se_ev();
SET client_min_messages = warning;
DROP SCHEMA se1, se2, se3, se5, se6, se7, "se 9", se11, se13, se_a, se_b CASCADE;
RESET client_min_messages;
REVOKE CREATE ON DATABASE rattledb FROM se_b;
DROP FUNCTION se_keep();
DROP ROLE se_a;
DROP ROLE se_b;
