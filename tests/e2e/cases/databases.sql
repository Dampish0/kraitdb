-- Databases: CREATE/ALTER/DROP DATABASE, login routing, isolation, catalogs
-- setup
DROP DATABASE IF EXISTS e2e_db1 WITH (FORCE);
-- setup
DROP DATABASE IF EXISTS e2e_db2 WITH (FORCE);
-- setup
DROP DATABASE IF EXISTS e2e_db3 WITH (FORCE);
-- setup
DROP DATABASE IF EXISTS e2e_tpl WITH (FORCE);
-- setup
DROP ROLE IF EXISTS e2e_dbuser;
SELECT current_database();
SELECT datname, encoding, datlocprovider, datcollate, datctype, datistemplate, datallowconn, datconnlimit, datacl
  FROM pg_database WHERE datname IN ('template0','template1','postgres') ORDER BY datname;
SELECT pg_get_userbyid(datdba) FROM pg_database WHERE datname='template1';
SELECT oid FROM pg_database WHERE datname IN ('template0','template1','postgres') ORDER BY oid;
-- validation
CREATE DATABASE e2e_db1 ENCODING 'LATIN1';
CREATE DATABASE e2e_db1 ENCODING 'xx';
CREATE DATABASE e2e_db1 LC_COLLATE 'en_US';
CREATE DATABASE e2e_db1 STRATEGY foo;
CREATE DATABASE e2e_db1 TEMPLATE nope;
CREATE DATABASE e2e_db1 CONNECTION LIMIT -2;
CREATE DATABASE e2e_db1 TABLESPACE foo;
CREATE DATABASE e2e_db1 OWNER nobody;
CREATE DATABASE e2e_db1 OID 100;
CREATE DATABASE e2e_db1 foo 1;
CREATE DATABASE e2e_db1 LOCALE_PROVIDER icu;
CREATE DATABASE e2e_db1 LOCALE_PROVIDER builtin;
CREATE DATABASE e2e_db1 LOCALE_PROVIDER builtin BUILTIN_LOCALE 'C';
CREATE DATABASE e2e_db1 CONNECTION LIMIT 1 CONNECTION LIMIT 2;
BEGIN;
CREATE DATABASE e2e_db1;
ROLLBACK;
-- multi
SELECT 1; CREATE DATABASE e2e_db1;
-- end
SELECT count(*) FROM pg_database WHERE datname='e2e_db1';
-- template contents are copied; template0 stays pristine
CREATE DATABASE e2e_tpl IS_TEMPLATE true;
-- connect e2e_tpl
CREATE TABLE e2e_tpl_marker(k int);
INSERT INTO e2e_tpl_marker VALUES (42);
CREATE SEQUENCE e2e_tpl_seq;
SELECT nextval('e2e_tpl_seq');
-- connect rattledb
CREATE DATABASE e2e_db1 TEMPLATE e2e_tpl ENCODING 'UTF8' LC_COLLATE 'C' LC_CTYPE 'C' STRATEGY wal_log;
CREATE DATABASE e2e_db1;
-- Django --keepdb continues only on 42P04, from any database
CREATE DATABASE "rattledb";
CREATE DATABASE rattledb TEMPLATE template0 ENCODING 'LATIN1' LOCALE 'C';
-- connect postgres
SELECT current_database();
CREATE DATABASE "rattledb";
CREATE DATABASE "postgres";
-- connect rattledb
CREATE DATABASE e2e_db2 TEMPLATE template0 ENCODING 'utf-8' LOCALE 'C' STRATEGY file_copy;
CREATE ROLE e2e_dbuser LOGIN;
CREATE DATABASE e2e_db3 OWNER e2e_dbuser CONNECTION LIMIT 5 ALLOW_CONNECTIONS true;
SELECT datname, pg_get_userbyid(datdba), encoding, datcollate, datctype, datistemplate, datallowconn, datconnlimit, datacl
  FROM pg_database WHERE datname LIKE 'e2e%' ORDER BY datname;
SELECT has_database_privilege('e2e_db1','connect'), has_database_privilege('e2e_dbuser','e2e_db3','create');
SELECT has_database_privilege('nosuchdb','connect');
SELECT pg_database_size('e2e_db1') > 0, pg_database_size('nosuchdb');
SELECT pg_database_size(4294967301);
SELECT has_database_privilege(4294967301, 'connect');
SELECT pg_database_size(-1);
-- ALTER DATABASE
ALTER DATABASE e2e_db2 RENAME TO e2e_db2b;
ALTER DATABASE e2e_db2b RENAME TO e2e_db2;
ALTER DATABASE e2e_db2 RENAME TO e2e_db1;
ALTER DATABASE rattledb RENAME TO e2e_other;
ALTER DATABASE rattledb ALLOW_CONNECTIONS false;
ALTER DATABASE nope OWNER TO rattledb;
ALTER DATABASE e2e_db2 CONNECTION LIMIT -5;
ALTER DATABASE e2e_db2 SET nosuch = 1;
ALTER DATABASE e2e_db2 SET search_path = a, b;
ALTER DATABASE e2e_db2 SET extra_float_digits = 2;
ALTER ROLE e2e_dbuser IN DATABASE e2e_db2 SET extra_float_digits = 3;
SELECT array_length(setconfig,1), setconfig FROM pg_db_role_setting s JOIN pg_database d ON d.oid=s.setdatabase
  WHERE d.datname='e2e_db2' ORDER BY setrole;
ALTER DATABASE e2e_db2 RESET extra_float_digits;
ALTER DATABASE e2e_db2 OWNER TO e2e_dbuser;
ALTER DATABASE e2e_db2 CONNECTION LIMIT 3 IS_TEMPLATE false ALLOW_CONNECTIONS true;
ALTER DATABASE e2e_db2 REFRESH COLLATION VERSION;
ALTER DATABASE e2e_db2 SET TABLESPACE pg_default;
SELECT datname, pg_get_userbyid(datdba), datconnlimit FROM pg_database WHERE datname='e2e_db2';
GRANT CONNECT, CREATE, TEMPORARY ON DATABASE e2e_db2 TO e2e_dbuser;
REVOKE CONNECT ON DATABASE e2e_db1 FROM PUBLIC;
SELECT datname, datacl FROM pg_database WHERE datname IN ('e2e_db1','e2e_db2') ORDER BY datname;
SELECT * FROM rattledb.public.nosuch_table;
SELECT * FROM e2e_db1.public.t;
-- login routing
-- connect nosuchdb
-- connect e2e_db1 e2e_dbuser
-- connect template0
-- connect e2e_db1
SELECT current_database();
SELECT * FROM e2e_tpl_marker;
SELECT nextval('e2e_tpl_seq');
CREATE TABLE shared_name(k int);
INSERT INTO shared_name VALUES (1);
SHOW search_path;
-- connect e2e_db2 e2e_dbuser
SELECT current_database(), current_user;
SHOW search_path;
SHOW extra_float_digits;
SELECT count(*) FROM pg_class WHERE relname IN ('e2e_tpl_marker','shared_name');
CREATE TABLE public.shared_name(k int);
INSERT INTO public.shared_name VALUES (2), (3);
SELECT * FROM e2e_db2.public.shared_name ORDER BY k;
-- connect e2e_db1
SELECT * FROM shared_name ORDER BY k;
-- the statements before a cross-database name run first
-- multi
SELECT 1 AS a; SELECT * FROM e2e_db2.public.shared_name; SELECT 2;
-- end
-- e2e_dbuser owns a table in e2e_db2
DROP ROLE e2e_dbuser;
SELECT datname FROM pg_stat_activity WHERE pid = pg_backend_pid();
SELECT d.datname = current_database() FROM pg_stat_activity a JOIN pg_database d ON d.oid=a.datid WHERE a.pid = pg_backend_pid();
SELECT datname FROM pg_stat_database WHERE datname IS NOT NULL AND datname LIKE 'e2e%' ORDER BY datname;
DROP DATABASE e2e_db1;
DROP DATABASE e2e_tpl;
-- connect rattledb
DROP DATABASE nope;
DROP DATABASE IF EXISTS nope;
DROP DATABASE template1;
DROP DATABASE rattledb;
ALTER DATABASE e2e_tpl IS_TEMPLATE false;
DROP DATABASE e2e_tpl;
DROP DATABASE e2e_db1;
DROP DATABASE IF EXISTS e2e_db2 WITH (FORCE);
DROP DATABASE e2e_db3;
SELECT count(*) FROM pg_database WHERE datname LIKE 'e2e%';
SELECT count(*) FROM pg_db_role_setting s WHERE NOT EXISTS (SELECT 1 FROM pg_database d WHERE d.oid = s.setdatabase) AND s.setdatabase <> 0;
DROP ROLE e2e_dbuser;
