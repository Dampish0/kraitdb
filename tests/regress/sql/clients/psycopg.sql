-- Derived from the PostgreSQL regression tests (PostgreSQL License)

-- feature connect
SELECT 1 AS ok;
SELECT version();

-- feature session settings
BEGIN;
COMMIT;
SET client_encoding TO 'UTF8';
SHOW transaction_isolation;
SHOW standard_conforming_strings;
SHOW DateStyle;
SHOW TimeZone;

-- feature session identity
SELECT current_schema();
SELECT current_database();
SELECT current_user;
SELECT session_user;
SELECT current_schemas(false);
SELECT current_setting('server_version_num');
SELECT pg_backend_pid() > 0;

-- feature type catalogs
SELECT typname,typdelim FROM pg_type WHERE typname='hstore' ORDER BY 1;
SELECT t.typname,t.oid::regtype::text,t.typarray::regtype::text,t.typdelim FROM pg_type t WHERE t.oid=to_regtype('jsonb');
SELECT typname FROM pg_catalog.pg_type WHERE typname IN ('json','jsonb','uuid') ORDER BY typname;
SELECT t.typname,a.attname,a.atttypid::regtype::text FROM pg_type t JOIN pg_attribute a ON t.typrelid=a.attrelid WHERE t.typname='pg_class' AND a.attnum>0 ORDER BY a.attnum;
