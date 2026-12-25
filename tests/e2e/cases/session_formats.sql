-- DateStyle, IntervalStyle, extra_float_digits and bytea_output in every place text is made or read.

SET timezone = 'America/New_York';
SET datestyle = 'iso, mdy';
SHOW datestyle;
SELECT '2024-03-02 01:02:03.5+00'::timestamptz, '2024-03-02 01:02:03'::timestamp, '2024-03-02'::date, '0044-03-15 BC'::date, '0044-03-15 BC'::timestamp, '12345-01-02'::date, 'infinity'::date, '-infinity'::timestamptz;
SELECT ARRAY['2024-03-02'::date], ROW('2024-03-02 01:02'::timestamp, '2024-07-02'::timestamptz), daterange('2024-03-02', '2024-03-05'), tsrange('2024-03-02', '2024-03-05'), '12:34+02'::timetz, '12:34'::time;
SELECT to_json('2024-03-02'::date), to_jsonb('2024-03-02 01:02:03+00'::timestamptz), json_build_object('a', '2024-03-02'::timestamp), json_agg('2024-03-02 01:02'::timestamp);
SELECT '2024-03-02'::date::text, '2024-03-02'::date || '', concat('2024-03-02 1:02'::timestamp), format('%s', '2024-03-02'::date), to_char('2024-03-02'::date, 'YYYY-MM-DD'), string_agg('2024-03-02'::date::text, ',');

SET datestyle = 'sql, mdy';
SHOW datestyle;
SELECT '2024-03-02 01:02:03.5+00'::timestamptz, '2024-03-02 01:02:03'::timestamp, '2024-03-02'::date, '0044-03-15 BC'::date, '0044-03-15 BC'::timestamp, '12345-01-02'::date, 'infinity'::date, '-infinity'::timestamptz;
SELECT ARRAY['2024-03-02'::date], ROW('2024-03-02 01:02'::timestamp, '2024-07-02'::timestamptz), daterange('2024-03-02', '2024-03-05'), tsrange('2024-03-02', '2024-03-05'), '12:34+02'::timetz, '12:34'::time;
SELECT to_json('2024-03-02'::date), to_jsonb('2024-03-02 01:02:03+00'::timestamptz), json_build_object('a', '2024-03-02'::timestamp), json_agg('2024-03-02 01:02'::timestamp);
SELECT '2024-03-02'::date::text, '2024-03-02'::date || '', concat('2024-03-02 1:02'::timestamp), format('%s', '2024-03-02'::date), to_char('2024-03-02'::date, 'YYYY-MM-DD'), string_agg('2024-03-02'::date::text, ',');

SET datestyle = 'sql, dmy';
SHOW datestyle;
SELECT '2024-03-02 01:02:03.5+00'::timestamptz, '2024-03-02 01:02:03'::timestamp, '2024-03-02'::date, '0044-03-15 BC'::date, '0044-03-15 BC'::timestamp, '12345-01-02'::date, 'infinity'::date, '-infinity'::timestamptz;
SELECT ARRAY['2024-03-02'::date], ROW('2024-03-02 01:02'::timestamp, '2024-07-02'::timestamptz), daterange('2024-03-02', '2024-03-05'), tsrange('2024-03-02', '2024-03-05'), '12:34+02'::timetz, '12:34'::time;
SELECT to_json('2024-03-02'::date), to_jsonb('2024-03-02 01:02:03+00'::timestamptz), json_build_object('a', '2024-03-02'::timestamp), json_agg('2024-03-02 01:02'::timestamp);
SELECT '2024-03-02'::date::text, '2024-03-02'::date || '', concat('2024-03-02 1:02'::timestamp), format('%s', '2024-03-02'::date), to_char('2024-03-02'::date, 'YYYY-MM-DD'), string_agg('2024-03-02'::date::text, ',');

SET datestyle = 'sql, ymd';
SHOW datestyle;
SELECT '2024-03-02 01:02:03.5+00'::timestamptz, '2024-03-02 01:02:03'::timestamp, '2024-03-02'::date, '0044-03-15 BC'::date, '0044-03-15 BC'::timestamp, '12345-01-02'::date, 'infinity'::date, '-infinity'::timestamptz;
SELECT ARRAY['2024-03-02'::date], ROW('2024-03-02 01:02'::timestamp, '2024-07-02'::timestamptz), daterange('2024-03-02', '2024-03-05'), tsrange('2024-03-02', '2024-03-05'), '12:34+02'::timetz, '12:34'::time;
SELECT to_json('2024-03-02'::date), to_jsonb('2024-03-02 01:02:03+00'::timestamptz), json_build_object('a', '2024-03-02'::timestamp), json_agg('2024-03-02 01:02'::timestamp);
SELECT '2024-03-02'::date::text, '2024-03-02'::date || '', concat('2024-03-02 1:02'::timestamp), format('%s', '2024-03-02'::date), to_char('2024-03-02'::date, 'YYYY-MM-DD'), string_agg('2024-03-02'::date::text, ',');

SET datestyle = 'postgres, mdy';
SHOW datestyle;
SELECT '2024-03-02 01:02:03.5+00'::timestamptz, '2024-03-02 01:02:03'::timestamp, '2024-03-02'::date, '0044-03-15 BC'::date, '0044-03-15 BC'::timestamp, '12345-01-02'::date, 'infinity'::date, '-infinity'::timestamptz;
SELECT ARRAY['2024-03-02'::date], ROW('2024-03-02 01:02'::timestamp, '2024-07-02'::timestamptz), daterange('2024-03-02', '2024-03-05'), tsrange('2024-03-02', '2024-03-05'), '12:34+02'::timetz, '12:34'::time;
SELECT to_json('2024-03-02'::date), to_jsonb('2024-03-02 01:02:03+00'::timestamptz), json_build_object('a', '2024-03-02'::timestamp), json_agg('2024-03-02 01:02'::timestamp);
SELECT '2024-03-02'::date::text, '2024-03-02'::date || '', concat('2024-03-02 1:02'::timestamp), format('%s', '2024-03-02'::date), to_char('2024-03-02'::date, 'YYYY-MM-DD'), string_agg('2024-03-02'::date::text, ',');

SET datestyle = 'postgres, dmy';
SHOW datestyle;
SELECT '2024-03-02 01:02:03.5+00'::timestamptz, '2024-03-02 01:02:03'::timestamp, '2024-03-02'::date, '0044-03-15 BC'::date, '0044-03-15 BC'::timestamp, '12345-01-02'::date, 'infinity'::date, '-infinity'::timestamptz;
SELECT ARRAY['2024-03-02'::date], ROW('2024-03-02 01:02'::timestamp, '2024-07-02'::timestamptz), daterange('2024-03-02', '2024-03-05'), tsrange('2024-03-02', '2024-03-05'), '12:34+02'::timetz, '12:34'::time;
SELECT to_json('2024-03-02'::date), to_jsonb('2024-03-02 01:02:03+00'::timestamptz), json_build_object('a', '2024-03-02'::timestamp), json_agg('2024-03-02 01:02'::timestamp);
SELECT '2024-03-02'::date::text, '2024-03-02'::date || '', concat('2024-03-02 1:02'::timestamp), format('%s', '2024-03-02'::date), to_char('2024-03-02'::date, 'YYYY-MM-DD'), string_agg('2024-03-02'::date::text, ',');

SET datestyle = 'postgres, ymd';
SHOW datestyle;
SELECT '2024-03-02 01:02:03.5+00'::timestamptz, '2024-03-02 01:02:03'::timestamp, '2024-03-02'::date, '0044-03-15 BC'::date, '0044-03-15 BC'::timestamp, '12345-01-02'::date, 'infinity'::date, '-infinity'::timestamptz;
SELECT ARRAY['2024-03-02'::date], ROW('2024-03-02 01:02'::timestamp, '2024-07-02'::timestamptz), daterange('2024-03-02', '2024-03-05'), tsrange('2024-03-02', '2024-03-05'), '12:34+02'::timetz, '12:34'::time;
SELECT to_json('2024-03-02'::date), to_jsonb('2024-03-02 01:02:03+00'::timestamptz), json_build_object('a', '2024-03-02'::timestamp), json_agg('2024-03-02 01:02'::timestamp);
SELECT '2024-03-02'::date::text, '2024-03-02'::date || '', concat('2024-03-02 1:02'::timestamp), format('%s', '2024-03-02'::date), to_char('2024-03-02'::date, 'YYYY-MM-DD'), string_agg('2024-03-02'::date::text, ',');

SET datestyle = 'german';
SHOW datestyle;
SELECT '2024-03-02 01:02:03.5+00'::timestamptz, '2024-03-02 01:02:03'::timestamp, '2024-03-02'::date, '0044-03-15 BC'::date, '0044-03-15 BC'::timestamp, '12345-01-02'::date, 'infinity'::date, '-infinity'::timestamptz;
SELECT ARRAY['2024-03-02'::date], ROW('2024-03-02 01:02'::timestamp, '2024-07-02'::timestamptz), daterange('2024-03-02', '2024-03-05'), tsrange('2024-03-02', '2024-03-05'), '12:34+02'::timetz, '12:34'::time;
SELECT to_json('2024-03-02'::date), to_jsonb('2024-03-02 01:02:03+00'::timestamptz), json_build_object('a', '2024-03-02'::timestamp), json_agg('2024-03-02 01:02'::timestamp);
SELECT '2024-03-02'::date::text, '2024-03-02'::date || '', concat('2024-03-02 1:02'::timestamp), format('%s', '2024-03-02'::date), to_char('2024-03-02'::date, 'YYYY-MM-DD'), string_agg('2024-03-02'::date::text, ',');

SET datestyle = 'sql, mdy';
SET timezone = '5';
SELECT '2024-03-02 01:02:03.5+00'::timestamptz;
SET timezone = '5.5';
SELECT '2024-03-02 01:02:03.5+00'::timestamptz;
SET timezone = 'UTC';
SELECT '2024-03-02 01:02:03.5+00'::timestamptz;
SET timezone = 'Europe/Moscow';
SELECT '2024-03-02 01:02:03.5+00'::timestamptz;
SET timezone = 'Asia/Dubai';
SELECT '2024-03-02 01:02:03.5+00'::timestamptz;
SET timezone = '<+03>-3';
SELECT '2024-03-02 01:02:03.5+00'::timestamptz;
SET timezone = 'GMT';
SELECT '2024-03-02 01:02:03.5+00'::timestamptz;
RESET timezone;

SET datestyle = 'iso, mdy';
SELECT '02/03/04'::date;
SELECT '2/3/2004'::date;
SELECT '13/02/2004'::date;
SELECT '02/13/2004'::date;
SELECT '02-03-04'::date;
SELECT '2-3-2004'::date;
SELECT '99/02/03'::date;
SELECT '2004/2/3'::date;
SELECT '02.03.2004'::date;
SELECT '02.03.04'::date;
SELECT '2-Mar-04'::date;
SELECT '04-Mar-02'::date;
SELECT 'Mar 2 04'::date;
SELECT '2 Mar 2004'::date;
SELECT '2004 Mar 2'::date;
SELECT '20040302'::date;
SELECT '040302'::date;
SELECT '99-Mar-02'::date;
SELECT '02/2004/03'::date;
SELECT '1/2/3'::date;
SELECT '32/1/2004'::date;
SELECT '2004-13-01'::date;
SELECT '2004-02-30'::date;
SELECT 'Mar-02-2004'::date;
SELECT '02 03 04'::date;
SELECT '02/Mar/04'::date;
SELECT 'Sat Mar 02 01:02:03 2024'::date;
SELECT '02.03.2024 01:02:03 UTC'::date;
SELECT '02/03/04 05:06'::timestamp, '02/03/04 05:06+00'::timestamptz;

SET datestyle = 'iso, dmy';
SELECT '02/03/04'::date;
SELECT '2/3/2004'::date;
SELECT '13/02/2004'::date;
SELECT '02/13/2004'::date;
SELECT '02-03-04'::date;
SELECT '2-3-2004'::date;
SELECT '99/02/03'::date;
SELECT '2004/2/3'::date;
SELECT '02.03.2004'::date;
SELECT '02.03.04'::date;
SELECT '2-Mar-04'::date;
SELECT '04-Mar-02'::date;
SELECT 'Mar 2 04'::date;
SELECT '2 Mar 2004'::date;
SELECT '2004 Mar 2'::date;
SELECT '20040302'::date;
SELECT '040302'::date;
SELECT '99-Mar-02'::date;
SELECT '02/2004/03'::date;
SELECT '1/2/3'::date;
SELECT '32/1/2004'::date;
SELECT '2004-13-01'::date;
SELECT '2004-02-30'::date;
SELECT 'Mar-02-2004'::date;
SELECT '02 03 04'::date;
SELECT '02/Mar/04'::date;
SELECT 'Sat Mar 02 01:02:03 2024'::date;
SELECT '02.03.2024 01:02:03 UTC'::date;
SELECT '02/03/04 05:06'::timestamp, '02/03/04 05:06+00'::timestamptz;

SET datestyle = 'iso, ymd';
SELECT '02/03/04'::date;
SELECT '2/3/2004'::date;
SELECT '13/02/2004'::date;
SELECT '02/13/2004'::date;
SELECT '02-03-04'::date;
SELECT '2-3-2004'::date;
SELECT '99/02/03'::date;
SELECT '2004/2/3'::date;
SELECT '02.03.2004'::date;
SELECT '02.03.04'::date;
SELECT '2-Mar-04'::date;
SELECT '04-Mar-02'::date;
SELECT 'Mar 2 04'::date;
SELECT '2 Mar 2004'::date;
SELECT '2004 Mar 2'::date;
SELECT '20040302'::date;
SELECT '040302'::date;
SELECT '99-Mar-02'::date;
SELECT '02/2004/03'::date;
SELECT '1/2/3'::date;
SELECT '32/1/2004'::date;
SELECT '2004-13-01'::date;
SELECT '2004-02-30'::date;
SELECT 'Mar-02-2004'::date;
SELECT '02 03 04'::date;
SELECT '02/Mar/04'::date;
SELECT 'Sat Mar 02 01:02:03 2024'::date;
SELECT '02.03.2024 01:02:03 UTC'::date;
SELECT '02/03/04 05:06'::timestamp, '02/03/04 05:06+00'::timestamptz;

-- Which words DateStyle takes.
SET datestyle = 'us';
SHOW datestyle;
SET datestyle = 'european';
SHOW datestyle;
SET datestyle = 'noneuro';
SHOW datestyle;
SET datestyle = 'default';
SHOW datestyle;
SET datestyle = 'sql';
SHOW datestyle;
SET datestyle = 'euro, german';
SHOW datestyle;
SET datestyle = 'sql, iso';
SHOW datestyle;
SET datestyle = 'mdy, dmy';
SHOW datestyle;
SET datestyle = 'german, mdy';
SHOW datestyle;
SET datestyle = '';
SHOW datestyle;
SET datestyle = 'ISO, iso';
SHOW datestyle;
SET datestyle = 'postgresql';
SHOW datestyle;
SET datestyle = 'nope';
SHOW datestyle;
SET datestyle = 'iso;';
SHOW datestyle;
SET datestyle = 'postgres_x, iso';
SHOW datestyle;
SET datestyle = 'iso,,mdy';
SHOW datestyle;
SET datestyle = iso, 'dmy';
SHOW datestyle;
SET datestyle TO DEFAULT;
SHOW datestyle;

-- Values stored under one order mean the same under another.
-- setup
DROP TABLE IF EXISTS style_z;
-- setup
DROP TABLE IF EXISTS style_g;
-- setup
DROP DOMAIN IF EXISTS style_d;
-- setup
DROP TABLE IF EXISTS style_t CASCADE;
-- setup
DROP VIEW IF EXISTS style_v;
SET datestyle = 'sql, dmy';
CREATE TABLE style_t (id int PRIMARY KEY, d date DEFAULT '02/03/2004', CHECK (d > '01/02/2000'::date));
CREATE VIEW style_v AS SELECT d FROM style_t WHERE d = '02/03/2004';
CREATE INDEX style_i ON style_t (id) WHERE d = '02/03/2004';
CREATE DOMAIN style_d AS date DEFAULT '02/03/2004' CHECK (VALUE < '03/12/2020');
CREATE TABLE style_g (d style_d, late bool GENERATED ALWAYS AS (d > '02/03/2005'::date) STORED, r daterange DEFAULT '[01/02/2003,03/04/2005)', a date[] DEFAULT '{01/02/2003,NULL}');
SET timezone = 'Asia/Tokyo';
CREATE TABLE style_z (id int, at timestamptz DEFAULT '2024-03-02 12:00', fixed timestamptz DEFAULT 'epoch', seen timestamptz DEFAULT 'now');
RESET timezone;
SET datestyle = 'iso, mdy';
SELECT array_to_string(ARRAY['2024-03-02'::date, NULL], ',', '-'), quote_literal('2024-03-02'::date), quote_nullable('1 day'::interval);
INSERT INTO style_g DEFAULT VALUES;
INSERT INTO style_g VALUES ('2006-01-01'), ('2020-12-02');
INSERT INTO style_g VALUES ('2020-12-04');
SELECT * FROM style_g ORDER BY d;
INSERT INTO style_z VALUES (1);
INSERT INTO style_z VALUES (2);
SELECT id, at, fixed, seen < now(), seen = (SELECT min(seen) FROM style_z) FROM style_z ORDER BY id;
INSERT INTO style_t VALUES (9, '2004-03-02') ON CONFLICT (id) DO NOTHING;
DELETE FROM style_t;
INSERT INTO style_t VALUES (1), (2);
INSERT INTO style_t VALUES (3, '02/03/2004'), (4, '2000-01-02');
SELECT * FROM style_t ORDER BY id;
SELECT * FROM style_v;
SELECT id FROM style_t WHERE d = '2004-03-02' ORDER BY id;
DROP VIEW style_v;
DROP TABLE style_t;
DROP TABLE style_z;
DROP TABLE style_g;
DROP DOMAIN style_d;

-- IntervalStyle.
SET intervalstyle = postgres;
SELECT '1 day 2:03'::interval, ARRAY['1 year 2 mons'::interval], ROW('-1 day'::interval), to_json('1 day 2:03'::interval), '1 day'::interval || '', json_build_array('1:02'::interval);
SELECT '-1 2:03:04'::interval, '-1 day 2:03:04'::interval;
SET intervalstyle = sql_standard;
SELECT '1 day 2:03'::interval, ARRAY['1 year 2 mons'::interval], ROW('-1 day'::interval), to_json('1 day 2:03'::interval), '1 day'::interval || '', json_build_array('1:02'::interval);
SELECT '-1 2:03:04'::interval, '-1 day 2:03:04'::interval;
SET intervalstyle = postgres_verbose;
SELECT '1 day 2:03'::interval, ARRAY['1 year 2 mons'::interval], ROW('-1 day'::interval), to_json('1 day 2:03'::interval), '1 day'::interval || '', json_build_array('1:02'::interval);
SELECT '-1 2:03:04'::interval, '-1 day 2:03:04'::interval;
SET intervalstyle = iso_8601;
SELECT '1 day 2:03'::interval, ARRAY['1 year 2 mons'::interval], ROW('-1 day'::interval), to_json('1 day 2:03'::interval), '1 day'::interval || '', json_build_array('1:02'::interval);
SELECT '-1 2:03:04'::interval, '-1 day 2:03:04'::interval;
RESET intervalstyle;

-- extra_float_digits.
SET extra_float_digits = 0;
SELECT 0.1::float8 + 0.2, 1 / 3.0::float8, ARRAY[1 / 3.0::float8], (1 / 3.0::float8)::text, 1e20::float8, 123456789012345680::float8, 123.456::float8;
SELECT 1.1::float4 / 3, ARRAY[1.1::float4 / 3], to_json(1 / 3.0::float8), 'nan'::float8, '-inf'::float4, 0::float8, 1e-7::float8;
SET extra_float_digits = 1;
SELECT 0.1::float8 + 0.2, 1 / 3.0::float8, ARRAY[1 / 3.0::float8], (1 / 3.0::float8)::text, 1e20::float8, 123456789012345680::float8, 123.456::float8;
SELECT 1.1::float4 / 3, ARRAY[1.1::float4 / 3], to_json(1 / 3.0::float8), 'nan'::float8, '-inf'::float4, 0::float8, 1e-7::float8;
SET extra_float_digits = 3;
SELECT 0.1::float8 + 0.2, 1 / 3.0::float8, ARRAY[1 / 3.0::float8], (1 / 3.0::float8)::text, 1e20::float8, 123456789012345680::float8, 123.456::float8;
SELECT 1.1::float4 / 3, ARRAY[1.1::float4 / 3], to_json(1 / 3.0::float8), 'nan'::float8, '-inf'::float4, 0::float8, 1e-7::float8;
SET extra_float_digits = -3;
SELECT 0.1::float8 + 0.2, 1 / 3.0::float8, ARRAY[1 / 3.0::float8], (1 / 3.0::float8)::text, 1e20::float8, 123456789012345680::float8, 123.456::float8;
SELECT 1.1::float4 / 3, ARRAY[1.1::float4 / 3], to_json(1 / 3.0::float8), 'nan'::float8, '-inf'::float4, 0::float8, 1e-7::float8;
SET extra_float_digits = -15;
SELECT 0.1::float8 + 0.2, 1 / 3.0::float8, ARRAY[1 / 3.0::float8], (1 / 3.0::float8)::text, 1e20::float8, 123456789012345680::float8, 123.456::float8;
SELECT 1.1::float4 / 3, ARRAY[1.1::float4 / 3], to_json(1 / 3.0::float8), 'nan'::float8, '-inf'::float4, 0::float8, 1e-7::float8;
SET extra_float_digits = 4;
RESET extra_float_digits;

-- bytea_output.
SET bytea_output = escape;
SELECT '\x01ff5c41'::bytea, ARRAY['\x0141'::bytea], ROW('\x01ff'::bytea), to_json('\x01ff'::bytea), concat('\x01ff'::bytea, 1), '\x01ff'::bytea::text;
RESET bytea_output;
SELECT '\x01ff5c41'::bytea;
