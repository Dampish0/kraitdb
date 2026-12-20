-- Derived from the PostgreSQL regression tests (PostgreSQL License)

-- feature connect
SELECT 1 AS ok;
SELECT version();

-- feature session settings
SET extra_float_digits = 3;
SET application_name = 'PostgreSQL JDBC Driver';
SHOW transaction_isolation;
SHOW read_only;
SHOW default_transaction_read_only;

-- feature session identity
SELECT current_schema();
SELECT current_database();
SELECT current_user;
SELECT session_user;
SELECT current_schemas(false);
SELECT current_setting('server_version_num');
SELECT pg_backend_pid() > 0;

-- feature type catalogs
SELECT typname FROM pg_catalog.pg_type WHERE oid=23;
SELECT typname,typdelim,typtype FROM pg_catalog.pg_type WHERE typname='varchar';
SELECT t.typname,n.nspname,t.typcategory FROM pg_catalog.pg_type t JOIN pg_catalog.pg_namespace n ON t.typnamespace=n.oid WHERE t.typname='int4' ORDER BY 2;
SELECT t.typname,e.typname FROM pg_catalog.pg_type t JOIN pg_catalog.pg_type e ON e.oid=t.typelem WHERE t.typname='_int4' ORDER BY 1;
