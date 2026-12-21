-- Login settings: role in database > role > database > default, and RESET
-- (single parameter or ALL) returns to that resolved value.
-- setup
DROP DATABASE IF EXISTS e2e_setdb WITH (FORCE);
-- setup
DROP ROLE IF EXISTS e2e_setr;
CREATE ROLE e2e_setr LOGIN;
CREATE DATABASE e2e_setdb;
ALTER DATABASE e2e_setdb SET extra_float_digits = 1;
ALTER DATABASE e2e_setdb SET search_path = db_path;
ALTER DATABASE e2e_setdb SET statement_timeout = '11s';
ALTER DATABASE e2e_setdb SET lock_timeout = '5s';
ALTER DATABASE e2e_setdb SET TimeZone = 'America/Chicago';
ALTER ROLE e2e_setr SET extra_float_digits = 2;
ALTER ROLE e2e_setr SET search_path = role_path;
ALTER ROLE e2e_setr SET lock_timeout = '7s';
ALTER ROLE e2e_setr IN DATABASE e2e_setdb SET extra_float_digits = 3;
ALTER ROLE e2e_setr IN DATABASE e2e_setdb SET TimeZone = 'Asia/Tokyo';
-- connect e2e_setdb e2e_setr
SHOW extra_float_digits;
SHOW search_path;
SHOW statement_timeout;
SHOW lock_timeout;
SHOW TimeZone;
SET extra_float_digits = 0;
SET search_path = elsewhere;
SET statement_timeout = 0;
SET TimeZone = 'UTC';
RESET extra_float_digits;
RESET search_path;
RESET statement_timeout;
RESET TimeZone;
SHOW extra_float_digits;
SHOW search_path;
SHOW statement_timeout;
SHOW TimeZone;
SET lock_timeout = '1s';
SET extra_float_digits = 0;
RESET ALL;
SHOW lock_timeout;
SHOW extra_float_digits;
SET TimeZone TO DEFAULT;
SHOW TimeZone;
-- connect e2e_setdb
SHOW extra_float_digits;
SHOW search_path;
SHOW TimeZone;
SET extra_float_digits = 0;
RESET extra_float_digits;
SHOW extra_float_digits;
-- connect rattledb e2e_setr
SHOW extra_float_digits;
SHOW search_path;
SHOW statement_timeout;
SHOW lock_timeout;
-- connect rattledb
ALTER ROLE e2e_setr IN DATABASE e2e_setdb RESET ALL;
-- connect e2e_setdb e2e_setr
SHOW extra_float_digits;
SHOW TimeZone;
-- connect rattledb
DROP DATABASE e2e_setdb;
ALTER ROLE e2e_setr RESET ALL;
DROP ROLE e2e_setr;
