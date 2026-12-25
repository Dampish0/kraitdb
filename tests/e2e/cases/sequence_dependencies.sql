-- What DROP does to stored definitions that name a sequence, and DROP
-- FUNCTION lists. The case works in a database of its own.
-- setup
DROP DATABASE IF EXISTS sd_db;
-- setup
DROP ROLE IF EXISTS sd_role;
CREATE DATABASE sd_db;
-- connect sd_db

-- RESTRICT, CASCADE, several dependents and rollback
CREATE SEQUENCE s;
CREATE SEQUENCE s2;
CREATE TABLE t(k int, a int DEFAULT nextval('s'), b int DEFAULT nextval('s'::regclass) + nextval('s2'), c int CHECK (c > nextval('s')), d int DEFAULT nextval('s2'));
CREATE TABLE u(k int, x bigint DEFAULT currval('s'), y bigint DEFAULT 's'::regclass::oid::bigint);
DROP SEQUENCE s;
DROP SEQUENCE s RESTRICT;
DROP SEQUENCE s, s2;
DROP SEQUENCE s, nothere;
INSERT INTO t(k) VALUES (1);
SELECT k, a, b, c, d FROM t ORDER BY k;
BEGIN;
DROP SEQUENCE s CASCADE;
INSERT INTO t(k) VALUES (2);
INSERT INTO u(k) VALUES (2);
SELECT k, a, b, c, d FROM t ORDER BY k;
SELECT k, x, y IS NULL AS n FROM u ORDER BY k;
ROLLBACK;
INSERT INTO t(k) VALUES (3);
SELECT k, a, b, d FROM t ORDER BY k;
DROP SEQUENCE IF EXISTS nothere, s, s2 CASCADE;
INSERT INTO t(k, c) VALUES (4, -100);
INSERT INTO u(k) VALUES (4);
SELECT k, a, b, c, d FROM t WHERE k = 4;
SELECT k, x, y IS NULL AS n FROM u ORDER BY k;
CREATE SEQUENCE s;
DROP SEQUENCE s, s;

-- domains: a CHECK goes alone, a default takes the type and its columns
CREATE SEQUENCE ds;
CREATE DOMAIN dchk AS int CHECK (value < 'ds'::regclass::oid::int8 + 100000);
CREATE TABLE tchk(a dchk);
DROP SEQUENCE ds;
INSERT INTO tchk VALUES (2000000000);
DROP SEQUENCE ds CASCADE;
INSERT INTO tchk VALUES (2000000000);
SELECT a FROM tchk;
CREATE SEQUENCE ds2;
CREATE DOMAIN ddef AS int DEFAULT nextval('ds2');
CREATE TABLE tdef(k int, a ddef);
INSERT INTO tdef(k) VALUES (1);
DROP SEQUENCE ds2;
BEGIN;
DROP SEQUENCE ds2 CASCADE;
SELECT * FROM tdef;
ROLLBACK;
INSERT INTO tdef(k) VALUES (2);
SELECT k, a FROM tdef ORDER BY k;
DROP SEQUENCE ds2 CASCADE;
SELECT * FROM tdef ORDER BY k;
CREATE DOMAIN ddef AS int;

-- policies, views, routine defaults and trigger conditions
CREATE SEQUENCE ps;
CREATE TABLE p(a int CHECK (a <> 'ps'::regclass::oid::int), b int);
CREATE POLICY pol ON p USING (b > nextval('ps')) WITH CHECK (b > 0);
CREATE POLICY pol2 ON p FOR INSERT WITH CHECK (b > currval('ps'::regclass));
DROP SEQUENCE ps;
DROP SEQUENCE ps CASCADE;
DROP POLICY pol ON p;
CREATE SEQUENCE vs;
CREATE VIEW v AS SELECT nextval('vs') AS n;
CREATE VIEW v2 AS SELECT n FROM v;
DROP SEQUENCE vs;
BEGIN;
DROP SEQUENCE vs CASCADE;
SELECT * FROM v2;
ROLLBACK;
SELECT * FROM v2;
DROP SEQUENCE vs CASCADE;
CREATE SEQUENCE fs;
CREATE FUNCTION f(x bigint DEFAULT nextval('fs')) RETURNS bigint LANGUAGE sql AS 'select x';
CREATE TABLE tg(a int);
CREATE FUNCTION tf() RETURNS trigger LANGUAGE plpgsql AS 'begin return new; end';
CREATE TRIGGER tr BEFORE INSERT ON tg FOR EACH ROW WHEN (new.a > nextval('fs')) EXECUTE FUNCTION tf();
DROP SEQUENCE fs;
DROP SEQUENCE fs CASCADE;
SELECT f();
INSERT INTO tg VALUES (1);

-- sequences owned by columns
CREATE TABLE o(id serial, z int);
CREATE TABLE o2(k int, a int DEFAULT nextval('o_id_seq'), b int DEFAULT nextval('o_id_seq'));
DROP SEQUENCE o_id_seq;
DROP TABLE o;
ALTER TABLE o DROP COLUMN id;
BEGIN;
DROP TABLE o CASCADE;
INSERT INTO o2(k) VALUES (1);
SELECT k, a, b FROM o2;
ROLLBACK;
ALTER TABLE o DROP COLUMN id CASCADE;
INSERT INTO o2(k) VALUES (2);
SELECT k, a, b FROM o2;
CREATE TABLE oi(id int GENERATED ALWAYS AS IDENTITY);
CREATE TABLE oi2(k int, a int DEFAULT nextval('oi_id_seq'));
DROP SEQUENCE oi_id_seq;
DROP SEQUENCE oi_id_seq CASCADE;
DROP TABLE oi;
ALTER TABLE oi ALTER id DROP IDENTITY;
DROP TABLE oi CASCADE;
INSERT INTO oi2(k) VALUES (1);
SELECT k, a FROM oi2;
CREATE TABLE q(id serial PRIMARY KEY);
CREATE TABLE q2(a int REFERENCES q, b int DEFAULT nextval('q_id_seq'));
CREATE VIEW qv AS SELECT id FROM q;
DROP TABLE q;
DROP TABLE q CASCADE;
INSERT INTO q2(a) VALUES (7);
SELECT a, b FROM q2;
CREATE TABLE q(id serial);
CREATE TABLE q3(a int DEFAULT nextval('q_id_seq'));
DROP TABLE q, q3;
CREATE TABLE se(id serial, b int);
ALTER TABLE se ALTER b SET DEFAULT currval('se_id_seq');
DROP SEQUENCE se_id_seq;
DROP SEQUENCE se_id_seq CASCADE;
INSERT INTO se(id) VALUES (1);
SELECT id, b FROM se;

-- DROP SCHEMA
CREATE SCHEMA sc;
CREATE SEQUENCE sc.s;
CREATE TABLE sct(k int, a int DEFAULT nextval('sc.s'), b int CHECK (b <> 'sc.s'::regclass::oid::int));
CREATE TABLE sc.t2(a int, id serial);
CREATE TABLE sct3(k int, x int DEFAULT nextval('sc.t2_id_seq'));
DROP SCHEMA sc;
BEGIN;
DROP SCHEMA sc CASCADE;
INSERT INTO sct(k) VALUES (1);
INSERT INTO sct3(k) VALUES (1);
SELECT k, a FROM sct;
SELECT k, x FROM sct3;
ROLLBACK;
DROP SCHEMA sc CASCADE;
INSERT INTO sct(k) VALUES (2);
INSERT INTO sct3(k) VALUES (2);
SELECT k, a FROM sct;
SELECT k, x FROM sct3;

-- DROP OWNED
CREATE ROLE sd_role;
GRANT CREATE, USAGE ON SCHEMA public TO sd_role;
SET ROLE sd_role;
CREATE SEQUENCE os;
RESET ROLE;
CREATE TABLE ot(k int, a int DEFAULT nextval('os'));
DROP OWNED BY sd_role;
INSERT INTO ot(k) VALUES (1);
SELECT k, a FROM ot;
BEGIN;
DROP OWNED BY sd_role CASCADE;
INSERT INTO ot(k) VALUES (2);
SELECT k, a FROM ot ORDER BY k;
ROLLBACK;
DROP OWNED BY sd_role CASCADE;
INSERT INTO ot(k) VALUES (3);
SELECT k, a FROM ot ORDER BY k;
DROP ROLE sd_role;

-- temporary sequences
CREATE TEMP SEQUENCE tmps;
CREATE TABLE tm(k int, a int DEFAULT nextval('tmps'), c int DEFAULT 1);
CREATE TEMP TABLE tt(a int DEFAULT nextval('tmps'));
DROP SEQUENCE tmps;
CREATE TEMP TABLE tq(id serial);
ALTER TABLE tm ALTER c SET DEFAULT nextval('tq_id_seq');
DROP TABLE tq;
BEGIN;
DISCARD TEMP;
INSERT INTO tm(k) VALUES (1);
SELECT k, a, c FROM tm;
ROLLBACK;
INSERT INTO tm(k) VALUES (2);
SELECT k, a, c FROM tm;
DISCARD TEMP;
INSERT INTO tm(k) VALUES (3);
SELECT k, a, c FROM tm ORDER BY k;
-- ... and the end of a session
CREATE TEMP SEQUENCE tmps;
ALTER TABLE tm ALTER a SET DEFAULT nextval('tmps');
CREATE TEMP TABLE tq(id serial);
ALTER TABLE tm ALTER c SET DEFAULT nextval('tq_id_seq');
-- connect sd_db
-- setup
SELECT pg_sleep(1);
INSERT INTO tm(k) VALUES (4);
SELECT k, a, c FROM tm ORDER BY k;

-- DROP FUNCTION, PROCEDURE and ROUTINE lists
CREATE FUNCTION a() RETURNS int LANGUAGE sql AS 'select 1';
CREATE FUNCTION b(int) RETURNS int LANGUAGE sql AS 'select 2';
CREATE FUNCTION b(text) RETURNS int LANGUAGE sql AS 'select 3';
CREATE PROCEDURE pr() LANGUAGE sql AS 'select 1';
DROP FUNCTION a(), nothere();
DROP FUNCTION a(), b;
SELECT a();
DROP FUNCTION a(), pr();
DROP PROCEDURE pr(), a();
DROP FUNCTION a, b(int);
SELECT a();
DROP FUNCTION IF EXISTS nothere(text), a, b(text), zz;
DROP FUNCTION nothere;
DROP PROCEDURE nothere;
DROP ROUTINE nothere(text);
DROP FUNCTION pr();
CREATE FUNCTION a() RETURNS int LANGUAGE sql AS 'select 1';
DROP ROUTINE IF EXISTS nothere(text), a, pr, nothere2;
SELECT a();
CREATE FUNCTION a() RETURNS int LANGUAGE sql AS 'select 1';
BEGIN;
DROP ROUTINE a(), a();
ROLLBACK;
SELECT a();
CREATE FUNCTION tf2() RETURNS trigger LANGUAGE plpgsql AS 'begin return new; end';
CREATE TRIGGER t1 BEFORE INSERT ON tg FOR EACH ROW EXECUTE FUNCTION tf();
CREATE TRIGGER t2 BEFORE INSERT ON tg FOR EACH ROW EXECUTE FUNCTION tf2();
DROP FUNCTION tf(), tf2();
DROP FUNCTION tf(), a(), tf2() CASCADE;
SELECT a();
INSERT INTO tg VALUES (2);

-- teardown
-- connect postgres
-- setup
SELECT pg_sleep(1);
DROP DATABASE sd_db;
