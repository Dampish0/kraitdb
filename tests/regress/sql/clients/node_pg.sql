-- Derived from the PostgreSQL regression tests (PostgreSQL License)

-- feature connect
SELECT 1 AS ok;
SELECT version();

-- feature session settings
SET application_name TO 'node-postgres';
SHOW client_encoding;
SHOW search_path;
SHOW transaction_isolation;
SHOW standard_conforming_strings;

-- feature session identity
SELECT current_schema();
SELECT current_database();
SELECT current_user;
SELECT session_user;
SELECT current_schemas(false);
SELECT current_setting('server_version_num');
SELECT pg_backend_pid() > 0;

-- feature type catalogs
SELECT typname FROM pg_type WHERE typname IN ('int8','numeric','timestamp','timestamptz','jsonb') ORDER BY 1;
SELECT typname,typarray::regtype::text FROM pg_catalog.pg_type WHERE typname='text';
SELECT typname FROM pg_catalog.pg_type WHERE oid IN (16,20,23,25) ORDER BY 1;

-- feature transactions
BEGIN;
SELECT 42 AS answer;
ROLLBACK;
