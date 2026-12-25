-- Settings: units, ranges, SET LOCAL, set_config, custom names and pg_settings.

-- setup
DROP ROLE IF EXISTS set_r1;

-- Numbers take units and print in the largest whole one.
SET work_mem = '64MB';
SHOW work_mem;
SET work_mem = '1.5GB';
SHOW work_mem;
SET work_mem = 70000;
SHOW work_mem;
SET work_mem = '0x100';
SHOW work_mem;
SET work_mem = '100.5';
SHOW work_mem;
SET work_mem = ' 5 MB ';
SHOW work_mem;
SET temp_buffers = 100;
SHOW temp_buffers;
SET effective_cache_size = '1TB';
SHOW effective_cache_size;
SET statement_timeout = '90min';
SHOW statement_timeout;
SET statement_timeout = 0;
SHOW statement_timeout;
SET vacuum_cost_delay = '2.5';
SHOW vacuum_cost_delay;
SET vacuum_cost_delay = '1500us';
SHOW vacuum_cost_delay;
SET random_page_cost = 1.1;
SHOW random_page_cost;
SET seq_page_cost = '1e10';
SHOW seq_page_cost;
SET geqo_seed = 0.33333333333;
SHOW geqo_seed;
SET work_mem = 1;
SET work_mem = 'abc';
SET work_mem = '1gb';
SET work_mem = '5000TB';
SET statement_timeout = '1 hour';
SET geqo_effort = '5kB';
SET geqo_effort = 11;
SET seq_page_cost = -1;
SET geqo_seed = 'nan';
SET work_mem = '1MB', '2MB';
RESET work_mem;
SHOW work_mem;
SET work_mem TO DEFAULT;
SHOW work_mem;

-- Booleans take unique prefixes, enums any case.
SET enable_hashjoin = off;
SHOW enable_hashjoin;
SET enable_hashjoin = 'tr';
SHOW enable_hashjoin;
SET enable_hashjoin = 'of';
SHOW enable_hashjoin;
SET enable_hashjoin = 1;
SHOW enable_hashjoin;
SET enable_hashjoin = 'o';
SET enable_hashjoin = 2;
SET plan_cache_mode = 'FORCE_custom_plan';
SHOW plan_cache_mode;
SET plan_cache_mode = 'nope';
SET synchronous_commit = off;
SHOW synchronous_commit;
SET synchronous_commit = 'true';
SHOW synchronous_commit;
SET synchronous_commit = 'nope';
SET default_transaction_isolation = 'nope';
SET client_min_messages = 'debug';
SHOW client_min_messages;
RESET ALL;
SHOW enable_hashjoin;
SHOW plan_cache_mode;
SHOW client_min_messages;

-- What a session cannot change.
SET shared_buffers = '1GB';
SET fsync = off;
SET block_size = 1;
RESET block_size;
SET server_version = '1';
SET is_superuser = off;
SET nosuch = 1;
SHOW nosuch;
RESET nosuch;
SHOW block_size;
SHOW max_identifier_length;
SHOW integer_datetimes;
SHOW wal_level;

-- Custom names.
SHOW a.b;
SELECT current_setting('a.b', true), current_setting('nosuch', true);
SELECT current_setting('a.b');
SET a.b = 'x y';
SHOW a.b;
SET A.B = 12;
SELECT current_setting('a.B');
RESET a.b;
SHOW a.b;
SELECT current_setting('a.b') = '';
SET a.b.c = 'deep';
SHOW a.b.c;
SET session.x = 1;
SHOW session.x;
SET local.x = 2;
SHOW local.x;
SELECT set_config('a b.c', '1', false);
SELECT set_config('a.', '1', false);

-- SET LOCAL ends with the transaction.
SET LOCAL work_mem = '3MB';
SHOW work_mem;
BEGIN;
SET LOCAL work_mem = '9MB';
SHOW work_mem;
COMMIT;
SHOW work_mem;
SET work_mem = '10MB';
BEGIN;
SET work_mem = '11MB';
SET LOCAL work_mem = '12MB';
SHOW work_mem;
COMMIT;
SHOW work_mem;
BEGIN;
SET LOCAL work_mem = '12MB';
SET work_mem = '13MB';
SHOW work_mem;
COMMIT;
SHOW work_mem;
BEGIN;
SET LOCAL work_mem = '14MB';
RESET work_mem;
SHOW work_mem;
COMMIT;
SHOW work_mem;
BEGIN;
SET work_mem = '15MB';
SHOW work_mem;
ROLLBACK;
SHOW work_mem;
BEGIN;
SET LOCAL a.l = 'one';
SAVEPOINT s;
SET LOCAL a.l = 'two';
SHOW a.l;
ROLLBACK TO s;
SHOW a.l;
SAVEPOINT s;
SET LOCAL a.l = 'three';
RELEASE s;
SHOW a.l;
COMMIT;
SHOW a.l;
BEGIN;
SET a.r = '1';
ROLLBACK;
SHOW a.r;

-- set_config is SET, evaluated in place.
SELECT set_config('work_mem', '2MB', false), current_setting('work_mem');
SHOW work_mem;
SELECT set_config('a.n', '', false);
SELECT i, set_config('a.n', i::text, false), current_setting('a.n') FROM generate_series(1, 3) i;
SHOW a.n;
SELECT set_config('a.n', NULL, false);
SHOW a.n;
SELECT set_config('work_mem', NULL, false);
SELECT set_config(NULL, '1', false);
SELECT set_config('work_mem', 'abc', false);
SELECT set_config('nosuch', '1', false);
BEGIN;
SELECT set_config('a.n', 'tx', true);
SHOW a.n;
COMMIT;
SHOW a.n;
BEGIN;
SELECT set_config('a.n', 'gone', false);
ROLLBACK;
SHOW a.n;
SELECT set_config('a.n', 'lost', false), 1 / (length(current_setting('a.n')) - 4);
SHOW a.n;
SELECT count(set_config('a.w', 'where', false)) FROM generate_series(1, 2) WHERE set_config('a.w', 'x', false) = 'x';
SHOW a.w;

-- Functions change the caller's settings, unless they set them themselves.
CREATE FUNCTION setter(v text) RETURNS text LANGUAGE plpgsql AS $$
BEGIN
    PERFORM set_config('a.f', v, false);
    SET a.g = 'fixed';
    RETURN current_setting('a.f') || current_setting('a.g');
END $$;
SELECT setter('in'), current_setting('a.f');
SHOW a.f;
SHOW a.g;
CREATE FUNCTION pathed() RETURNS text LANGUAGE plpgsql SET search_path = pg_catalog AS $$
BEGIN
    PERFORM set_config('a.p', current_setting('search_path'), false);
    RETURN current_setting('a.p');
END $$;
SELECT pathed();
SHOW search_path;
SHOW a.p;
CREATE FUNCTION caught() RETURNS text LANGUAGE plpgsql AS $$
BEGIN
    BEGIN
        PERFORM set_config('a.c', 'inner', false);
        RAISE EXCEPTION 'stop';
    EXCEPTION WHEN OTHERS THEN NULL;
    END;
    RETURN current_setting('a.c', true);
END $$;
SELECT caught() = '';
CREATE FUNCTION sqlset() RETURNS text LANGUAGE sql AS $$ SELECT set_config('a.s', 'sql', true) $$;
BEGIN;
SELECT sqlset();
SHOW a.s;
COMMIT;
SHOW a.s;
DO $$ BEGIN SET LOCAL a.d = '1'; SET a.e = '2'; END $$;
SHOW a.d;
SHOW a.e;
DROP FUNCTION setter(text);
DROP FUNCTION pathed();
DROP FUNCTION caught();
DROP FUNCTION sqlset();

-- Lists of names.
SHOW search_path;
SET search_path = 'B c', a;
SHOW search_path;
SET search_path = 'a, b';
SHOW search_path;
SET search_path = '';
SHOW search_path;
SELECT set_config('search_path', 'a, public', false);
SHOW search_path;
SET search_path TO "$user", public;
SHOW search_path;
RESET search_path;

-- The role.
CREATE ROLE set_r1;
SHOW role;
BEGIN;
SET LOCAL ROLE set_r1;
SELECT current_user;
SHOW role;
COMMIT;
SHOW role;
SET ROLE set_r1;
SELECT current_user, current_setting('role'), current_setting('is_superuser');
SET log_statement = 'all';
SHOW data_directory;
SELECT count(*) FROM pg_settings WHERE name = 'data_directory';
SET work_mem = '7MB';
SHOW work_mem;
RESET ALL;
SELECT current_user;
SET ROLE NONE;
SELECT current_user = session_user;
SELECT set_config('role', 'set_r1', false), current_user = 'set_r1';
SELECT current_user;
RESET ROLE;
SET ROLE nosuch_role;
SET LOCAL SESSION AUTHORIZATION set_r1;
SHOW session_authorization;
SELECT set_config('session_authorization', 'set_r1', false);
SELECT session_user;
RESET SESSION AUTHORIZATION;
SELECT session_user = current_user;
ALTER ROLE set_r1 SET work_mem = '8MB';
ALTER ROLE set_r1 SET a.z = '1';
ALTER ROLE set_r1 SET nosuch = 1;
ALTER ROLE set_r1 SET plan_cache_mode = 'nope';
ALTER ROLE set_r1 SET shared_buffers = 1;
DROP ROLE set_r1;

-- Transaction modes.
SET TRANSACTION READ ONLY;
BEGIN;
SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY;
SHOW transaction_isolation;
SHOW transaction_read_only;
COMMIT;
BEGIN;
SET TRANSACTION ISOLATION LEVEL SERIALIZABLE READ WRITE NOT DEFERRABLE;
SHOW TRANSACTION ISOLATION LEVEL;
ROLLBACK;
BEGIN;
SELECT 1;
SET TRANSACTION ISOLATION LEVEL SERIALIZABLE;
ROLLBACK;
BEGIN;
SELECT 1;
SELECT set_config('transaction_isolation', 'serializable', false);
ROLLBACK;
SET SESSION CHARACTERISTICS AS TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY;
SHOW default_transaction_isolation;
SHOW transaction_isolation;
SHOW transaction_read_only;
SET SESSION CHARACTERISTICS AS TRANSACTION READ WRITE, ISOLATION LEVEL READ COMMITTED;
SHOW default_transaction_isolation;
SHOW default_transaction_read_only;

-- client_min_messages filters what the client is sent.
SET client_min_messages = warning;
DO $$ BEGIN RAISE NOTICE 'hidden'; RAISE WARNING 'shown'; RAISE INFO 'always'; END $$;
SET client_min_messages = error;
DO $$ BEGIN RAISE WARNING 'hidden'; END $$;
SET client_min_messages = debug1;
DO $$ BEGIN RAISE DEBUG 'debug shown'; RAISE LOG 'log shown'; END $$;
RESET client_min_messages;
DO $$ BEGIN RAISE DEBUG 'hidden'; RAISE LOG 'hidden'; RAISE NOTICE 'shown'; END $$;

-- bytea_output.
SET bytea_output = escape;
SELECT '\x01ff5c41'::bytea, ARRAY['\x0141'::bytea], ROW('\x01ff'::bytea), '\x01'::bytea || 'a'::bytea;
SELECT '\x01ff'::bytea::text, format('%s', '\x01ff'::bytea);
SET bytea_output = hex;
SELECT '\x01ff5c41'::bytea;

-- pg_settings shows base units.
SET work_mem = '64MB';
SELECT * FROM pg_settings WHERE name = 'work_mem';
SELECT name, setting, unit, context, vartype, source, min_val, max_val, enumvals, boot_val, reset_val FROM pg_settings
    WHERE name IN ('enable_hashjoin', 'seq_page_cost', 'plan_cache_mode', 'statement_timeout', 'vacuum_cost_delay', 'block_size',
        'effective_cache_size', 'default_transaction_isolation', 'check_function_bodies', 'temp_buffers') ORDER BY name;
SELECT name, short_desc, extra_desc, category FROM pg_settings WHERE name IN ('geqo_threshold', 'lock_timeout', 'cursor_tuple_fraction') ORDER BY name;
RESET work_mem;
SELECT setting, reset_val, source FROM pg_settings WHERE name = 'work_mem';

-- search_path is a list of identifiers.
SET search_path = public;
SELECT set_config('search_path', 'a,,b', false);
SELECT set_config('search_path', 'a, b,', false);
SELECT set_config('search_path', '"a', false);
SELECT set_config('search_path', 'a b', false);
SELECT set_config('search_path', ' "$user" , Public, a-b', false);
SELECT current_schemas(false);
SELECT set_config('search_path', '', false);
SELECT current_schemas(false);
RESET search_path;
