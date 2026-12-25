-- Event triggers. Everything is inside transactions that roll back, so none
-- of these triggers ever fires for another session.
BEGIN;
CREATE SCHEMA evs;
SET LOCAL search_path = evs;
CREATE TABLE evlog(n serial, line text);
-- multi
CREATE FUNCTION evf() RETURNS event_trigger LANGUAGE plpgsql AS $$
declare r record;
begin
  insert into evs.evlog(line) values (tg_event || ' ' || tg_tag);
  if tg_event = 'ddl_command_end' then
    for r in select * from pg_event_trigger_ddl_commands() loop
      insert into evs.evlog(line) values (concat_ws(' | ', '  ', r.command_tag, r.object_type,
        coalesce(r.schema_name, '-'), coalesce(r.object_identity, '-'), coalesce(r.objsubid::text, '-'), r.in_extension::text));
    end loop;
  elsif tg_event = 'sql_drop' then
    for r in select * from pg_event_trigger_dropped_objects()
        where schema_name is distinct from 'pg_toast' and object_identity not like '%RI_ConstraintTrigger%'
        order by object_identity collate "C", object_type collate "C" loop
      insert into evs.evlog(line) values (concat_ws(' | ', '  ', r.object_type, coalesce(r.schema_name, '-'),
        coalesce(r.object_name, '-'), r.object_identity, r.original::text, r.is_temporary::text,
        r.address_names::text, r.address_args::text));
    end loop;
  end if;
end $$;
-- end

-- What a function and a statement must be.
SAVEPOINT s;
CREATE EVENT TRIGGER x ON nope EXECUTE FUNCTION evf();
ROLLBACK TO s;
CREATE EVENT TRIGGER x ON ddl_command_start WHEN nope IN ('CREATE TABLE') EXECUTE FUNCTION evf();
ROLLBACK TO s;
CREATE EVENT TRIGGER x ON ddl_command_start WHEN tag IN ('nope') EXECUTE FUNCTION evf();
ROLLBACK TO s;
CREATE EVENT TRIGGER x ON ddl_command_start WHEN tag IN ('drop role') EXECUTE FUNCTION evf();
ROLLBACK TO s;
CREATE EVENT TRIGGER x ON ddl_command_start WHEN tag IN ('TRUNCATE TABLE') EXECUTE FUNCTION evf();
ROLLBACK TO s;
CREATE EVENT TRIGGER x ON table_rewrite WHEN tag IN ('CREATE TABLE') EXECUTE FUNCTION evf();
ROLLBACK TO s;
CREATE EVENT TRIGGER x ON ddl_command_start WHEN tag IN ('CREATE TABLE') AND tag IN ('DROP TABLE') EXECUTE FUNCTION evf();
ROLLBACK TO s;
CREATE EVENT TRIGGER x ON login WHEN tag IN ('LOGIN') EXECUTE FUNCTION evf();
ROLLBACK TO s;
CREATE EVENT TRIGGER x ON ddl_command_start EXECUTE FUNCTION nope();
ROLLBACK TO s;
CREATE FUNCTION f1() RETURNS int LANGUAGE sql AS 'select 1';
CREATE EVENT TRIGGER x ON ddl_command_start EXECUTE FUNCTION f1();
ROLLBACK TO s;
SELECT evf();
ROLLBACK TO s;
CREATE FUNCTION f2(a int) RETURNS event_trigger LANGUAGE plpgsql AS 'begin end';
ROLLBACK TO s;
CREATE FUNCTION f2() RETURNS event_trigger LANGUAGE sql AS 'select 1';
ROLLBACK TO s;
CREATE FUNCTION f2() RETURNS event_trigger LANGUAGE plpgsql AS 'begin return 1; end';
ROLLBACK TO s;
CREATE FUNCTION f2() RETURNS event_trigger LANGUAGE plpgsql AS 'begin return; end';
ROLLBACK TO s;
CREATE TABLE tt(a int);
CREATE TRIGGER tg BEFORE INSERT ON tt EXECUTE FUNCTION evf();
ROLLBACK TO s;
SELECT pg_event_trigger_table_rewrite_oid();
ROLLBACK TO s;
SELECT pg_event_trigger_table_rewrite_reason();
ROLLBACK TO s;
SELECT * FROM pg_event_trigger_ddl_commands();
ROLLBACK TO s;
SELECT * FROM pg_event_trigger_dropped_objects();
ROLLBACK TO s;

-- What fires, and what it is told.
CREATE EVENT TRIGGER b_start ON ddl_command_start EXECUTE FUNCTION evf();
CREATE EVENT TRIGGER c_end ON ddl_command_end EXECUTE PROCEDURE evf();
CREATE EVENT TRIGGER d_drop ON sql_drop EXECUTE FUNCTION evf();
CREATE TABLE t(a int primary key, b text unique, c serial CHECK (c > 0));
SELECT line FROM evlog ORDER BY n;
DELETE FROM evlog;
CREATE TABLE u(x int REFERENCES t);
CREATE TABLE IF NOT EXISTS u(x int);
ALTER TABLE IF EXISTS nope ADD COLUMN x int;
ALTER TABLE u ADD COLUMN y serial;
ALTER TABLE u ADD CONSTRAINT q UNIQUE (x);
ALTER TABLE u RENAME COLUMN x TO z;
ALTER TABLE u RENAME TO u2;
ALTER TABLE u2 ADD COLUMN d int DEFAULT 1;
CREATE INDEX ti ON t(c);
ALTER INDEX ti RENAME TO ti2;
CREATE VIEW v AS SELECT a, b FROM t;
CREATE OR REPLACE VIEW v AS SELECT a, b FROM t;
ALTER VIEW v RENAME TO v2;
SELECT line FROM evlog ORDER BY n;
DELETE FROM evlog;
CREATE TABLE cta AS SELECT 1 AS one;
SELECT 2 AS two INTO si;
CREATE MATERIALIZED VIEW mv AS SELECT 1 AS one;
REFRESH MATERIALIZED VIEW mv;
CREATE SEQUENCE sq;
ALTER SEQUENCE sq INCREMENT 2;
CREATE TYPE ty AS ENUM ('a');
ALTER TYPE ty ADD VALUE 'b';
CREATE DOMAIN dm AS int CHECK (value > 0);
CREATE FUNCTION g(a int, b text) RETURNS int LANGUAGE sql AS 'select 1';
CREATE OR REPLACE FUNCTION g(a int, b text) RETURNS int LANGUAGE sql AS 'select 2';
ALTER FUNCTION g(int, text) IMMUTABLE;
CREATE PROCEDURE pr() LANGUAGE sql AS 'select 1';
SELECT line FROM evlog ORDER BY n;
DELETE FROM evlog;
CREATE FUNCTION trf() RETURNS trigger LANGUAGE plpgsql AS 'begin return new; end';
CREATE TRIGGER tg BEFORE INSERT ON t FOR EACH ROW EXECUTE FUNCTION trf();
CREATE POLICY pol ON t USING (true);
COMMENT ON TABLE t IS 'a table';
COMMENT ON COLUMN t.a IS 'a column';
COMMENT ON FUNCTION g(int, text) IS 'a function';
GRANT SELECT ON t TO public;
REVOKE SELECT ON t FROM public;
CREATE SCHEMA other;
CREATE CAST (ty AS text) WITH INOUT;
CREATE OPERATOR @@@ (leftarg = int, rightarg = text, function = g);
CREATE AGGREGATE total(int) (sfunc = int4pl, stype = int);
TRUNCATE si;
ANALYZE si;
SELECT line FROM evlog ORDER BY n;
DELETE FROM evlog;
DROP OPERATOR @@@ (int, text);
DROP CAST (ty AS text);
DROP AGGREGATE total(int);
DROP TRIGGER tg ON t;
DROP POLICY pol ON t;
DROP INDEX ti2;
DROP FUNCTION g(int, text);
DROP PROCEDURE pr;
DROP TABLE IF EXISTS nope;
DROP SEQUENCE sq;
DROP TYPE ty;
DROP DOMAIN dm;
DROP MATERIALIZED VIEW mv;
ALTER TABLE u2 DROP COLUMN d;
ALTER TABLE u2 DROP CONSTRAINT q;
SELECT line FROM evlog ORDER BY n;
DELETE FROM evlog;
DROP TABLE t CASCADE;
SELECT line FROM evlog ORDER BY n;
DELETE FROM evlog;
DROP SCHEMA other;
SELECT line FROM evlog ORDER BY n;
ROLLBACK;

-- Tags, order, state, and the statements on event triggers.
BEGIN;
CREATE SCHEMA evs;
SET LOCAL search_path = evs;
CREATE TABLE evlog(n serial, line text);
CREATE FUNCTION a() RETURNS event_trigger LANGUAGE plpgsql AS
  $$ begin insert into evs.evlog(line) values ('a ' || tg_tag); end $$;
CREATE FUNCTION b() RETURNS event_trigger LANGUAGE plpgsql AS
  $$ begin insert into evs.evlog(line) values ('b ' || tg_tag); end $$;
CREATE EVENT TRIGGER e2 ON ddl_command_start WHEN tag IN ('create table', 'DROP TABLE') EXECUTE FUNCTION a();
CREATE EVENT TRIGGER e1 ON ddl_command_start EXECUTE FUNCTION b();
COMMENT ON EVENT TRIGGER e1 IS 'first';
SELECT evtname, evtevent, pg_get_userbyid(evtowner) = current_user AS mine, evtfoid::regproc, evtenabled, evttags
  FROM pg_event_trigger ORDER BY evtname;
SELECT obj_description(oid, 'pg_event_trigger') FROM pg_event_trigger WHERE evtname = 'e1';
CREATE TABLE t(a int);
CREATE VIEW v AS SELECT 1;
SELECT line FROM evlog ORDER BY n;
DELETE FROM evlog;
SAVEPOINT s;
CREATE EVENT TRIGGER e1 ON sql_drop EXECUTE FUNCTION a();
ROLLBACK TO s;
ALTER EVENT TRIGGER e1 RENAME TO e2;
ROLLBACK TO s;
ALTER EVENT TRIGGER nope DISABLE;
ROLLBACK TO s;
DROP EVENT TRIGGER nope;
ROLLBACK TO s;
DROP EVENT TRIGGER IF EXISTS nope;
DROP FUNCTION a();
ROLLBACK TO s;
ALTER EVENT TRIGGER e1 DISABLE;
DROP TABLE t;
ALTER EVENT TRIGGER e1 ENABLE REPLICA;
CREATE TABLE t(a int);
ALTER EVENT TRIGGER e1 ENABLE ALWAYS;
DROP TABLE t;
ALTER EVENT TRIGGER e1 ENABLE;
ALTER EVENT TRIGGER e1 RENAME TO e3;
CREATE TABLE t(a int);
SELECT line FROM evlog ORDER BY n;
SELECT evtname, evtenabled FROM pg_event_trigger ORDER BY evtname;
DELETE FROM evlog;
SET LOCAL event_triggers = off;
DROP TABLE t;
SET LOCAL event_triggers = on;
SELECT line FROM evlog ORDER BY n;
DROP FUNCTION a() CASCADE;
SELECT evtname FROM pg_event_trigger ORDER BY evtname;
DROP EVENT TRIGGER e3;
SELECT count(*) FROM pg_event_trigger;
ROLLBACK;

-- An error undoes the statement, and only superusers own event triggers.
BEGIN;
CREATE SCHEMA evs;
SET LOCAL search_path = evs;
CREATE ROLE ev_role;
GRANT USAGE, CREATE ON SCHEMA evs TO ev_role;
CREATE FUNCTION no() RETURNS event_trigger LANGUAGE plpgsql AS
  $$ begin raise exception 'no % allowed', tg_tag; end $$;
CREATE EVENT TRIGGER keep ON sql_drop EXECUTE FUNCTION no();
CREATE TABLE t(a int);
SAVEPOINT s;
DROP TABLE t;
ROLLBACK TO s;
SELECT count(*) FROM t;
SET LOCAL ROLE ev_role;
CREATE EVENT TRIGGER mine ON sql_drop EXECUTE FUNCTION no();
ROLLBACK TO s;
SET LOCAL ROLE ev_role;
ALTER EVENT TRIGGER keep DISABLE;
ROLLBACK TO s;
SET LOCAL ROLE ev_role;
DROP EVENT TRIGGER keep;
ROLLBACK TO s;
ALTER EVENT TRIGGER keep OWNER TO ev_role;
ROLLBACK TO s;
ROLLBACK;

-- Rewrites.
BEGIN;
CREATE SCHEMA evs;
SET LOCAL search_path = evs;
CREATE TABLE evlog(n serial, line text);
CREATE FUNCTION rw() RETURNS event_trigger LANGUAGE plpgsql AS
  $$ begin insert into evs.evlog(line) values (concat_ws(' ', tg_tag,
     pg_event_trigger_table_rewrite_oid()::regclass::text, pg_event_trigger_table_rewrite_reason())); end $$;
CREATE TABLE t(a int, b varchar(5), c text);
INSERT INTO t VALUES (1, 'x', 'y');
CREATE EVENT TRIGGER rw ON table_rewrite EXECUTE FUNCTION rw();
ALTER TABLE t ADD COLUMN d int DEFAULT 1;
CREATE FUNCTION vf() RETURNS float LANGUAGE plpgsql AS 'begin return 1; end';
ALTER TABLE t ADD COLUMN e float DEFAULT vf();
ALTER TABLE t ALTER COLUMN a TYPE bigint;
ALTER TABLE t ALTER COLUMN a TYPE bigint;
ALTER TABLE t ALTER COLUMN b TYPE varchar(10);
ALTER TABLE t ALTER COLUMN b TYPE text;
ALTER TABLE t ALTER COLUMN c TYPE varchar(3);
ALTER TABLE t ADD COLUMN f serial;
ALTER TABLE t SET UNLOGGED;
ALTER TABLE t SET LOGGED;
SELECT line FROM evlog ORDER BY n;
ROLLBACK;
