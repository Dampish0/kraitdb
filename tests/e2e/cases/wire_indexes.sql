-- int2
-- setup
DROP TABLE IF EXISTS wi_int2;
CREATE TABLE wi_int2 (v int2 PRIMARY KEY, label text);
EXPLAIN (COSTS OFF) SELECT * FROM wi_int2 ORDER BY v LIMIT 1;
INSERT INTO wi_int2 VALUES ('13','second'), ('-32768','first');
INSERT INTO wi_int2 VALUES ('-32768','duplicate');
SELECT * FROM wi_int2 WHERE v='13';
SELECT * FROM wi_int2 ORDER BY v DESC;
CREATE UNIQUE INDEX wi_int2_d ON wi_int2(v DESC);
SELECT * FROM wi_int2 WHERE v >= '-32768' ORDER BY v;
UPDATE wi_int2 SET label='changed' WHERE v='-32768';
SELECT v::text,label FROM wi_int2 ORDER BY v;
SELECT '-32768'::int2 < '13'::int2, '-32768'::int2 = '13'::int2, '-32768'::int2 <> '13'::int2;
SELECT '-32768'::int2 IS DISTINCT FROM NULL::int2;
SELECT '13'::int2 = NULL::int2;
SELECT coalesce(NULL::int2,'13'::int2);
SELECT ARRAY['-32768'::int2,'13'::int2];
SELECT 'invalid'::int2 AS invalid_input;
DELETE FROM wi_int2 WHERE v = '-32768';
SELECT * FROM wi_int2 ORDER BY v;
DROP TABLE wi_int2;
SELECT int2 '13' AS literal;
SELECT (ARRAY['-32768'::int2,'13'::int2])[2];

-- float4
-- setup
DROP TABLE IF EXISTS wi_float4;
CREATE TABLE wi_float4 (v float4 PRIMARY KEY, label text);
EXPLAIN (COSTS OFF) SELECT * FROM wi_float4 ORDER BY v LIMIT 1;
INSERT INTO wi_float4 VALUES ('NaN','second'), ('-3.5','first');
INSERT INTO wi_float4 VALUES ('-3.5','duplicate');
SELECT * FROM wi_float4 WHERE v='NaN';
SELECT * FROM wi_float4 ORDER BY v DESC;
CREATE UNIQUE INDEX wi_float4_d ON wi_float4(v DESC);
SELECT * FROM wi_float4 WHERE v >= '-3.5' ORDER BY v;
UPDATE wi_float4 SET label='changed' WHERE v='-3.5';
SELECT v::text,label FROM wi_float4 ORDER BY v;
SELECT '-3.5'::float4 < 'NaN'::float4, '-3.5'::float4 = 'NaN'::float4, '-3.5'::float4 <> 'NaN'::float4;
SELECT '-3.5'::float4 IS DISTINCT FROM NULL::float4;
SELECT 'NaN'::float4 = NULL::float4;
SELECT coalesce(NULL::float4,'NaN'::float4);
SELECT ARRAY['-3.5'::float4,'NaN'::float4];
SELECT 'invalid'::float4 AS invalid_input;
DELETE FROM wi_float4 WHERE v = '-3.5';
SELECT * FROM wi_float4 ORDER BY v;
DROP TABLE wi_float4;
SELECT float4 'NaN' AS literal;
SELECT (ARRAY['-3.5'::float4,'NaN'::float4])[2];

-- bytea
-- setup
DROP TABLE IF EXISTS wi_bytea;
CREATE TABLE wi_bytea (v bytea PRIMARY KEY, label text);
EXPLAIN (COSTS OFF) SELECT * FROM wi_bytea ORDER BY v LIMIT 1;
INSERT INTO wi_bytea VALUES ('\x00ff','second'), ('\x0001','first');
INSERT INTO wi_bytea VALUES ('\x0001','duplicate');
SELECT * FROM wi_bytea WHERE v='\x00ff';
SELECT * FROM wi_bytea ORDER BY v DESC;
CREATE UNIQUE INDEX wi_bytea_d ON wi_bytea(v DESC);
SELECT * FROM wi_bytea WHERE v >= '\x0001' ORDER BY v;
UPDATE wi_bytea SET label='changed' WHERE v='\x0001';
SELECT v::text,label FROM wi_bytea ORDER BY v;
SELECT '\x0001'::bytea < '\x00ff'::bytea, '\x0001'::bytea = '\x00ff'::bytea, '\x0001'::bytea <> '\x00ff'::bytea;
SELECT '\x0001'::bytea IS DISTINCT FROM NULL::bytea;
SELECT '\x00ff'::bytea = NULL::bytea;
SELECT coalesce(NULL::bytea,'\x00ff'::bytea);
SELECT ARRAY['\x0001'::bytea,'\x00ff'::bytea];
SELECT '\xzz'::bytea AS invalid_input;
DELETE FROM wi_bytea WHERE v = '\x0001';
SELECT * FROM wi_bytea ORDER BY v;
DROP TABLE wi_bytea;
SELECT bytea '\x00ff' AS literal;
SELECT (ARRAY['\x0001'::bytea,'\x00ff'::bytea])[2];

-- uuid
-- setup
DROP TABLE IF EXISTS wi_uuid;
CREATE TABLE wi_uuid (v uuid PRIMARY KEY, label text);
EXPLAIN (COSTS OFF) SELECT * FROM wi_uuid ORDER BY v LIMIT 1;
INSERT INTO wi_uuid VALUES ('12345678-9abc-4def-9123-456789abcdef','second'), ('00224466-88aa-cc00-8000-0123456789ab','first');
INSERT INTO wi_uuid VALUES ('00224466-88aa-cc00-8000-0123456789ab','duplicate');
SELECT * FROM wi_uuid WHERE v='12345678-9abc-4def-9123-456789abcdef';
SELECT * FROM wi_uuid ORDER BY v DESC;
CREATE UNIQUE INDEX wi_uuid_d ON wi_uuid(v DESC);
SELECT * FROM wi_uuid WHERE v >= '00224466-88aa-cc00-8000-0123456789ab' ORDER BY v;
UPDATE wi_uuid SET label='changed' WHERE v='00224466-88aa-cc00-8000-0123456789ab';
SELECT v::text,label FROM wi_uuid ORDER BY v;
SELECT '00224466-88aa-cc00-8000-0123456789ab'::uuid < '12345678-9abc-4def-9123-456789abcdef'::uuid, '00224466-88aa-cc00-8000-0123456789ab'::uuid = '12345678-9abc-4def-9123-456789abcdef'::uuid, '00224466-88aa-cc00-8000-0123456789ab'::uuid <> '12345678-9abc-4def-9123-456789abcdef'::uuid;
SELECT '00224466-88aa-cc00-8000-0123456789ab'::uuid IS DISTINCT FROM NULL::uuid;
SELECT '12345678-9abc-4def-9123-456789abcdef'::uuid = NULL::uuid;
SELECT coalesce(NULL::uuid,'12345678-9abc-4def-9123-456789abcdef'::uuid);
SELECT ARRAY['00224466-88aa-cc00-8000-0123456789ab'::uuid,'12345678-9abc-4def-9123-456789abcdef'::uuid];
SELECT 'invalid'::uuid AS invalid_input;
DELETE FROM wi_uuid WHERE v = '00224466-88aa-cc00-8000-0123456789ab';
SELECT * FROM wi_uuid ORDER BY v;
DROP TABLE wi_uuid;
SELECT uuid '12345678-9abc-4def-9123-456789abcdef' AS literal;
SELECT (ARRAY['00224466-88aa-cc00-8000-0123456789ab'::uuid,'12345678-9abc-4def-9123-456789abcdef'::uuid])[2];

-- inet
-- setup
DROP TABLE IF EXISTS wi_inet;
CREATE TABLE wi_inet (v inet PRIMARY KEY, label text);
EXPLAIN (COSTS OFF) SELECT * FROM wi_inet ORDER BY v LIMIT 1;
INSERT INTO wi_inet VALUES ('2001:db8::1/64','second'), ('10.0.0.12/24','first');
INSERT INTO wi_inet VALUES ('10.0.0.12/24','duplicate');
SELECT * FROM wi_inet WHERE v='2001:db8::1/64';
SELECT * FROM wi_inet ORDER BY v DESC;
CREATE UNIQUE INDEX wi_inet_d ON wi_inet(v DESC);
SELECT * FROM wi_inet WHERE v >= '10.0.0.12/24' ORDER BY v;
UPDATE wi_inet SET label='changed' WHERE v='10.0.0.12/24';
SELECT v::text,label FROM wi_inet ORDER BY v;
SELECT '10.0.0.12/24'::inet < '2001:db8::1/64'::inet, '10.0.0.12/24'::inet = '2001:db8::1/64'::inet, '10.0.0.12/24'::inet <> '2001:db8::1/64'::inet;
SELECT '10.0.0.12/24'::inet IS DISTINCT FROM NULL::inet;
SELECT '2001:db8::1/64'::inet = NULL::inet;
SELECT coalesce(NULL::inet,'2001:db8::1/64'::inet);
SELECT ARRAY['10.0.0.12/24'::inet,'2001:db8::1/64'::inet];
SELECT 'invalid'::inet AS invalid_input;
DELETE FROM wi_inet WHERE v = '10.0.0.12/24';
SELECT * FROM wi_inet ORDER BY v;
DROP TABLE wi_inet;
SELECT inet '2001:db8::1/64' AS literal;
SELECT (ARRAY['10.0.0.12/24'::inet,'2001:db8::1/64'::inet])[2];

-- cidr
-- setup
DROP TABLE IF EXISTS wi_cidr;
CREATE TABLE wi_cidr (v cidr PRIMARY KEY, label text);
EXPLAIN (COSTS OFF) SELECT * FROM wi_cidr ORDER BY v LIMIT 1;
INSERT INTO wi_cidr VALUES ('2001:db8::/32','second'), ('10.0.0.0/8','first');
INSERT INTO wi_cidr VALUES ('10.0.0.0/8','duplicate');
SELECT * FROM wi_cidr WHERE v='2001:db8::/32';
SELECT * FROM wi_cidr ORDER BY v DESC;
CREATE UNIQUE INDEX wi_cidr_d ON wi_cidr(v DESC);
SELECT * FROM wi_cidr WHERE v >= '10.0.0.0/8' ORDER BY v;
UPDATE wi_cidr SET label='changed' WHERE v='10.0.0.0/8';
SELECT v::text,label FROM wi_cidr ORDER BY v;
SELECT '10.0.0.0/8'::cidr < '2001:db8::/32'::cidr, '10.0.0.0/8'::cidr = '2001:db8::/32'::cidr, '10.0.0.0/8'::cidr <> '2001:db8::/32'::cidr;
SELECT '10.0.0.0/8'::cidr IS DISTINCT FROM NULL::cidr;
SELECT '2001:db8::/32'::cidr = NULL::cidr;
SELECT coalesce(NULL::cidr,'2001:db8::/32'::cidr);
SELECT ARRAY['10.0.0.0/8'::cidr,'2001:db8::/32'::cidr];
SELECT 'invalid'::cidr AS invalid_input;
DELETE FROM wi_cidr WHERE v = '10.0.0.0/8';
SELECT * FROM wi_cidr ORDER BY v;
DROP TABLE wi_cidr;
SELECT cidr '2001:db8::/32' AS literal;
SELECT (ARRAY['10.0.0.0/8'::cidr,'2001:db8::/32'::cidr])[2];

-- macaddr
-- setup
DROP TABLE IF EXISTS wi_macaddr;
CREATE TABLE wi_macaddr (v macaddr PRIMARY KEY, label text);
EXPLAIN (COSTS OFF) SELECT * FROM wi_macaddr ORDER BY v LIMIT 1;
INSERT INTO wi_macaddr VALUES ('08:00:2b:01:02:04','second'), ('08:00:2b:01:02:03','first');
INSERT INTO wi_macaddr VALUES ('08:00:2b:01:02:03','duplicate');
SELECT * FROM wi_macaddr WHERE v='08:00:2b:01:02:04';
SELECT * FROM wi_macaddr ORDER BY v DESC;
CREATE UNIQUE INDEX wi_macaddr_d ON wi_macaddr(v DESC);
SELECT * FROM wi_macaddr WHERE v >= '08:00:2b:01:02:03' ORDER BY v;
UPDATE wi_macaddr SET label='changed' WHERE v='08:00:2b:01:02:03';
SELECT v::text,label FROM wi_macaddr ORDER BY v;
SELECT '08:00:2b:01:02:03'::macaddr < '08:00:2b:01:02:04'::macaddr, '08:00:2b:01:02:03'::macaddr = '08:00:2b:01:02:04'::macaddr, '08:00:2b:01:02:03'::macaddr <> '08:00:2b:01:02:04'::macaddr;
SELECT '08:00:2b:01:02:03'::macaddr IS DISTINCT FROM NULL::macaddr;
SELECT '08:00:2b:01:02:04'::macaddr = NULL::macaddr;
SELECT coalesce(NULL::macaddr,'08:00:2b:01:02:04'::macaddr);
SELECT ARRAY['08:00:2b:01:02:03'::macaddr,'08:00:2b:01:02:04'::macaddr];
SELECT 'invalid'::macaddr AS invalid_input;
DELETE FROM wi_macaddr WHERE v = '08:00:2b:01:02:03';
SELECT * FROM wi_macaddr ORDER BY v;
DROP TABLE wi_macaddr;
SELECT macaddr '08:00:2b:01:02:04' AS literal;
SELECT (ARRAY['08:00:2b:01:02:03'::macaddr,'08:00:2b:01:02:04'::macaddr])[2];

-- macaddr8
-- setup
DROP TABLE IF EXISTS wi_macaddr8;
CREATE TABLE wi_macaddr8 (v macaddr8 PRIMARY KEY, label text);
EXPLAIN (COSTS OFF) SELECT * FROM wi_macaddr8 ORDER BY v LIMIT 1;
INSERT INTO wi_macaddr8 VALUES ('08:00:2b:01:02:03:04:06','second'), ('08:00:2b:01:02:03:04:05','first');
INSERT INTO wi_macaddr8 VALUES ('08:00:2b:01:02:03:04:05','duplicate');
SELECT * FROM wi_macaddr8 WHERE v='08:00:2b:01:02:03:04:06';
SELECT * FROM wi_macaddr8 ORDER BY v DESC;
CREATE UNIQUE INDEX wi_macaddr8_d ON wi_macaddr8(v DESC);
SELECT * FROM wi_macaddr8 WHERE v >= '08:00:2b:01:02:03:04:05' ORDER BY v;
UPDATE wi_macaddr8 SET label='changed' WHERE v='08:00:2b:01:02:03:04:05';
SELECT v::text,label FROM wi_macaddr8 ORDER BY v;
SELECT '08:00:2b:01:02:03:04:05'::macaddr8 < '08:00:2b:01:02:03:04:06'::macaddr8, '08:00:2b:01:02:03:04:05'::macaddr8 = '08:00:2b:01:02:03:04:06'::macaddr8, '08:00:2b:01:02:03:04:05'::macaddr8 <> '08:00:2b:01:02:03:04:06'::macaddr8;
SELECT '08:00:2b:01:02:03:04:05'::macaddr8 IS DISTINCT FROM NULL::macaddr8;
SELECT '08:00:2b:01:02:03:04:06'::macaddr8 = NULL::macaddr8;
SELECT coalesce(NULL::macaddr8,'08:00:2b:01:02:03:04:06'::macaddr8);
SELECT ARRAY['08:00:2b:01:02:03:04:05'::macaddr8,'08:00:2b:01:02:03:04:06'::macaddr8];
SELECT 'invalid'::macaddr8 AS invalid_input;
DELETE FROM wi_macaddr8 WHERE v = '08:00:2b:01:02:03:04:05';
SELECT * FROM wi_macaddr8 ORDER BY v;
DROP TABLE wi_macaddr8;
SELECT macaddr8 '08:00:2b:01:02:03:04:06' AS literal;
SELECT (ARRAY['08:00:2b:01:02:03:04:05'::macaddr8,'08:00:2b:01:02:03:04:06'::macaddr8])[2];

-- int4[]
-- setup
DROP TABLE IF EXISTS wi_int4_arr;
CREATE TABLE wi_int4_arr (v int4[] PRIMARY KEY, label text);
EXPLAIN (COSTS OFF) SELECT * FROM wi_int4_arr ORDER BY v LIMIT 1;
INSERT INTO wi_int4_arr VALUES ('{1,NULL}','second'), ('[0:1]={1,NULL}','first');
INSERT INTO wi_int4_arr VALUES ('[0:1]={1,NULL}','duplicate');
SELECT * FROM wi_int4_arr WHERE v='{1,NULL}';
SELECT * FROM wi_int4_arr ORDER BY v DESC;
CREATE UNIQUE INDEX wi_int4_arr_d ON wi_int4_arr(v DESC);
SELECT * FROM wi_int4_arr WHERE v >= '[0:1]={1,NULL}' ORDER BY v;
UPDATE wi_int4_arr SET label='changed' WHERE v='[0:1]={1,NULL}';
SELECT v::text,label FROM wi_int4_arr ORDER BY v;
SELECT '[0:1]={1,NULL}'::int4[] < '{1,NULL}'::int4[], '[0:1]={1,NULL}'::int4[] = '{1,NULL}'::int4[], '[0:1]={1,NULL}'::int4[] <> '{1,NULL}'::int4[];
SELECT '[0:1]={1,NULL}'::int4[] IS DISTINCT FROM NULL::int4[];
SELECT '{1,NULL}'::int4[] = NULL::int4[];
SELECT coalesce(NULL::int4[],'{1,NULL}'::int4[]);
SELECT ARRAY['[0:1]={1,NULL}'::int4[],'{1,NULL}'::int4[]];
SELECT 'invalid'::int4[] AS invalid_input;
DELETE FROM wi_int4_arr WHERE v = '[0:1]={1,NULL}';
SELECT * FROM wi_int4_arr ORDER BY v;
DROP TABLE wi_int4_arr;

-- text[]
-- setup
DROP TABLE IF EXISTS wi_text_arr;
CREATE TABLE wi_text_arr (v text[] PRIMARY KEY, label text);
EXPLAIN (COSTS OFF) SELECT * FROM wi_text_arr ORDER BY v LIMIT 1;
INSERT INTO wi_text_arr VALUES ('{a,b,NULL}','second'), ('{a,b}','first');
INSERT INTO wi_text_arr VALUES ('{a,b}','duplicate');
SELECT * FROM wi_text_arr WHERE v='{a,b,NULL}';
SELECT * FROM wi_text_arr ORDER BY v DESC;
CREATE UNIQUE INDEX wi_text_arr_d ON wi_text_arr(v DESC);
SELECT * FROM wi_text_arr WHERE v >= '{a,b}' ORDER BY v;
UPDATE wi_text_arr SET label='changed' WHERE v='{a,b}';
SELECT v::text,label FROM wi_text_arr ORDER BY v;
SELECT '{a,b}'::text[] < '{a,b,NULL}'::text[], '{a,b}'::text[] = '{a,b,NULL}'::text[], '{a,b}'::text[] <> '{a,b,NULL}'::text[];
SELECT '{a,b}'::text[] IS DISTINCT FROM NULL::text[];
SELECT '{a,b,NULL}'::text[] = NULL::text[];
SELECT coalesce(NULL::text[],'{a,b,NULL}'::text[]);
SELECT ARRAY['{a,b}'::text[],'{a,b,NULL}'::text[]];
SELECT 'invalid'::text[] AS invalid_input;
DELETE FROM wi_text_arr WHERE v = '{a,b}';
SELECT * FROM wi_text_arr ORDER BY v;
DROP TABLE wi_text_arr;

-- numeric[]
-- setup
DROP TABLE IF EXISTS wi_numeric_arr;
CREATE TABLE wi_numeric_arr (v numeric[] PRIMARY KEY, label text);
EXPLAIN (COSTS OFF) SELECT * FROM wi_numeric_arr ORDER BY v LIMIT 1;
INSERT INTO wi_numeric_arr VALUES ('{1.0,3}','second'), ('{1.00,2}','first');
INSERT INTO wi_numeric_arr VALUES ('{1.00,2}','duplicate');
SELECT * FROM wi_numeric_arr WHERE v='{1.0,3}';
SELECT * FROM wi_numeric_arr ORDER BY v DESC;
CREATE UNIQUE INDEX wi_numeric_arr_d ON wi_numeric_arr(v DESC);
SELECT * FROM wi_numeric_arr WHERE v >= '{1.00,2}' ORDER BY v;
UPDATE wi_numeric_arr SET label='changed' WHERE v='{1.00,2}';
SELECT v::text,label FROM wi_numeric_arr ORDER BY v;
SELECT '{1.00,2}'::numeric[] < '{1.0,3}'::numeric[], '{1.00,2}'::numeric[] = '{1.0,3}'::numeric[], '{1.00,2}'::numeric[] <> '{1.0,3}'::numeric[];
SELECT '{1.00,2}'::numeric[] IS DISTINCT FROM NULL::numeric[];
SELECT '{1.0,3}'::numeric[] = NULL::numeric[];
SELECT coalesce(NULL::numeric[],'{1.0,3}'::numeric[]);
SELECT ARRAY['{1.00,2}'::numeric[],'{1.0,3}'::numeric[]];
SELECT 'invalid'::numeric[] AS invalid_input;
DELETE FROM wi_numeric_arr WHERE v = '{1.00,2}';
SELECT * FROM wi_numeric_arr ORDER BY v;
DROP TABLE wi_numeric_arr;

-- date[]
-- setup
DROP TABLE IF EXISTS wi_date_arr;
CREATE TABLE wi_date_arr (v date[] PRIMARY KEY, label text);
EXPLAIN (COSTS OFF) SELECT * FROM wi_date_arr ORDER BY v LIMIT 1;
INSERT INTO wi_date_arr VALUES ('{2000-01-02}','second'), ('{2000-01-01}','first');
INSERT INTO wi_date_arr VALUES ('{2000-01-01}','duplicate');
SELECT * FROM wi_date_arr WHERE v='{2000-01-02}';
SELECT * FROM wi_date_arr ORDER BY v DESC;
CREATE UNIQUE INDEX wi_date_arr_d ON wi_date_arr(v DESC);
SELECT * FROM wi_date_arr WHERE v >= '{2000-01-01}' ORDER BY v;
UPDATE wi_date_arr SET label='changed' WHERE v='{2000-01-01}';
SELECT v::text,label FROM wi_date_arr ORDER BY v;
SELECT '{2000-01-01}'::date[] < '{2000-01-02}'::date[], '{2000-01-01}'::date[] = '{2000-01-02}'::date[], '{2000-01-01}'::date[] <> '{2000-01-02}'::date[];
SELECT '{2000-01-01}'::date[] IS DISTINCT FROM NULL::date[];
SELECT '{2000-01-02}'::date[] = NULL::date[];
SELECT coalesce(NULL::date[],'{2000-01-02}'::date[]);
SELECT ARRAY['{2000-01-01}'::date[],'{2000-01-02}'::date[]];
SELECT 'invalid'::date[] AS invalid_input;
DELETE FROM wi_date_arr WHERE v = '{2000-01-01}';
SELECT * FROM wi_date_arr ORDER BY v;
DROP TABLE wi_date_arr;

-- jsonb[]
-- setup
DROP TABLE IF EXISTS wi_jsonb_arr;
CREATE TABLE wi_jsonb_arr (v jsonb[] PRIMARY KEY, label text);
EXPLAIN (COSTS OFF) SELECT * FROM wi_jsonb_arr ORDER BY v LIMIT 1;
INSERT INTO wi_jsonb_arr VALUES ('{1,3}','second'), ('{1,2}','first');
INSERT INTO wi_jsonb_arr VALUES ('{1,2}','duplicate');
SELECT * FROM wi_jsonb_arr WHERE v='{1,3}';
SELECT * FROM wi_jsonb_arr ORDER BY v DESC;
CREATE UNIQUE INDEX wi_jsonb_arr_d ON wi_jsonb_arr(v DESC);
SELECT * FROM wi_jsonb_arr WHERE v >= '{1,2}' ORDER BY v;
UPDATE wi_jsonb_arr SET label='changed' WHERE v='{1,2}';
SELECT v::text,label FROM wi_jsonb_arr ORDER BY v;
SELECT '{1,2}'::jsonb[] < '{1,3}'::jsonb[], '{1,2}'::jsonb[] = '{1,3}'::jsonb[], '{1,2}'::jsonb[] <> '{1,3}'::jsonb[];
SELECT '{1,2}'::jsonb[] IS DISTINCT FROM NULL::jsonb[];
SELECT '{1,3}'::jsonb[] = NULL::jsonb[];
SELECT coalesce(NULL::jsonb[],'{1,3}'::jsonb[]);
SELECT ARRAY['{1,2}'::jsonb[],'{1,3}'::jsonb[]];
SELECT 'invalid'::jsonb[] AS invalid_input;
DELETE FROM wi_jsonb_arr WHERE v = '{1,2}';
SELECT * FROM wi_jsonb_arr ORDER BY v;
DROP TABLE wi_jsonb_arr;

-- int4range
-- setup
DROP TABLE IF EXISTS wi_int4range;
CREATE TABLE wi_int4range (v int4range PRIMARY KEY, label text);
EXPLAIN (COSTS OFF) SELECT * FROM wi_int4range ORDER BY v LIMIT 1;
INSERT INTO wi_int4range VALUES ('[-1,4)','second'), ('empty','first');
INSERT INTO wi_int4range VALUES ('empty','duplicate');
SELECT * FROM wi_int4range WHERE v='[-1,4)';
SELECT * FROM wi_int4range ORDER BY v DESC;
CREATE UNIQUE INDEX wi_int4range_d ON wi_int4range(v DESC);
SELECT * FROM wi_int4range WHERE v >= 'empty' ORDER BY v;
UPDATE wi_int4range SET label='changed' WHERE v='empty';
SELECT v::text,label FROM wi_int4range ORDER BY v;
SELECT 'empty'::int4range < '[-1,4)'::int4range, 'empty'::int4range = '[-1,4)'::int4range, 'empty'::int4range <> '[-1,4)'::int4range;
SELECT 'empty'::int4range IS DISTINCT FROM NULL::int4range;
SELECT '[-1,4)'::int4range = NULL::int4range;
SELECT coalesce(NULL::int4range,'[-1,4)'::int4range);
SELECT ARRAY['empty'::int4range,'[-1,4)'::int4range];
SELECT 'invalid'::int4range AS invalid_input;
DELETE FROM wi_int4range WHERE v = 'empty';
SELECT * FROM wi_int4range ORDER BY v;
DROP TABLE wi_int4range;
SELECT int4range '[-1,4)' AS literal;
SELECT (ARRAY['empty'::int4range,'[-1,4)'::int4range])[2];
SELECT lower('[-1,4)'::int4range),upper('[-1,4)'::int4range),isempty('empty'::int4range);
SELECT lower_inc('[-1,4)'::int4range),upper_inc('[-1,4)'::int4range),lower_inf('[-1,4)'::int4range),upper_inf('[-1,4)'::int4range);
SELECT 'empty'::int4range && '[-1,4)'::int4range, '[-1,4)'::int4range @> 'empty'::int4range, 'empty'::int4range <@ '[-1,4)'::int4range;
SELECT 'empty'::int4range + '[-1,4)'::int4range, 'empty'::int4range * '[-1,4)'::int4range, '[-1,4)'::int4range - 'empty'::int4range;
SELECT range_agg('[-1,4)'::int4range),range_intersect_agg('[-1,4)'::int4range);

-- int4multirange
-- setup
DROP TABLE IF EXISTS wi_int4multirange;
CREATE TABLE wi_int4multirange (v int4multirange PRIMARY KEY, label text);
EXPLAIN (COSTS OFF) SELECT * FROM wi_int4multirange ORDER BY v LIMIT 1;
INSERT INTO wi_int4multirange VALUES ('{[-1,4)}','second'), ('{}','first');
INSERT INTO wi_int4multirange VALUES ('{}','duplicate');
SELECT * FROM wi_int4multirange WHERE v='{[-1,4)}';
SELECT * FROM wi_int4multirange ORDER BY v DESC;
CREATE UNIQUE INDEX wi_int4multirange_d ON wi_int4multirange(v DESC);
SELECT * FROM wi_int4multirange WHERE v >= '{}' ORDER BY v;
UPDATE wi_int4multirange SET label='changed' WHERE v='{}';
SELECT v::text,label FROM wi_int4multirange ORDER BY v;
SELECT '{}'::int4multirange < '{[-1,4)}'::int4multirange, '{}'::int4multirange = '{[-1,4)}'::int4multirange, '{}'::int4multirange <> '{[-1,4)}'::int4multirange;
SELECT '{}'::int4multirange IS DISTINCT FROM NULL::int4multirange;
SELECT '{[-1,4)}'::int4multirange = NULL::int4multirange;
SELECT coalesce(NULL::int4multirange,'{[-1,4)}'::int4multirange);
SELECT ARRAY['{}'::int4multirange,'{[-1,4)}'::int4multirange];
SELECT 'invalid'::int4multirange AS invalid_input;
DELETE FROM wi_int4multirange WHERE v = '{}';
SELECT * FROM wi_int4multirange ORDER BY v;
DROP TABLE wi_int4multirange;
SELECT int4multirange '{[-1,4)}' AS literal;
SELECT (ARRAY['{}'::int4multirange,'{[-1,4)}'::int4multirange])[2];
SELECT lower('{[-1,4)}'::int4multirange),upper('{[-1,4)}'::int4multirange),isempty('{}'::int4multirange);
SELECT lower_inc('{[-1,4)}'::int4multirange),upper_inc('{[-1,4)}'::int4multirange),lower_inf('{[-1,4)}'::int4multirange),upper_inf('{[-1,4)}'::int4multirange);
SELECT '{}'::int4multirange && '{[-1,4)}'::int4multirange, '{[-1,4)}'::int4multirange @> '{}'::int4multirange, '{}'::int4multirange <@ '{[-1,4)}'::int4multirange;
SELECT '{}'::int4multirange + '{[-1,4)}'::int4multirange, '{}'::int4multirange * '{[-1,4)}'::int4multirange, '{[-1,4)}'::int4multirange - '{}'::int4multirange;
SELECT range_agg('{[-1,4)}'::int4multirange),range_intersect_agg('{[-1,4)}'::int4multirange);

-- int8range
-- setup
DROP TABLE IF EXISTS wi_int8range;
CREATE TABLE wi_int8range (v int8range PRIMARY KEY, label text);
EXPLAIN (COSTS OFF) SELECT * FROM wi_int8range ORDER BY v LIMIT 1;
INSERT INTO wi_int8range VALUES ('[3000000000,4000000000)','second'), ('empty','first');
INSERT INTO wi_int8range VALUES ('empty','duplicate');
SELECT * FROM wi_int8range WHERE v='[3000000000,4000000000)';
SELECT * FROM wi_int8range ORDER BY v DESC;
CREATE UNIQUE INDEX wi_int8range_d ON wi_int8range(v DESC);
SELECT * FROM wi_int8range WHERE v >= 'empty' ORDER BY v;
UPDATE wi_int8range SET label='changed' WHERE v='empty';
SELECT v::text,label FROM wi_int8range ORDER BY v;
SELECT 'empty'::int8range < '[3000000000,4000000000)'::int8range, 'empty'::int8range = '[3000000000,4000000000)'::int8range, 'empty'::int8range <> '[3000000000,4000000000)'::int8range;
SELECT 'empty'::int8range IS DISTINCT FROM NULL::int8range;
SELECT '[3000000000,4000000000)'::int8range = NULL::int8range;
SELECT coalesce(NULL::int8range,'[3000000000,4000000000)'::int8range);
SELECT ARRAY['empty'::int8range,'[3000000000,4000000000)'::int8range];
SELECT 'invalid'::int8range AS invalid_input;
DELETE FROM wi_int8range WHERE v = 'empty';
SELECT * FROM wi_int8range ORDER BY v;
DROP TABLE wi_int8range;
SELECT int8range '[3000000000,4000000000)' AS literal;
SELECT (ARRAY['empty'::int8range,'[3000000000,4000000000)'::int8range])[2];
SELECT lower('[3000000000,4000000000)'::int8range),upper('[3000000000,4000000000)'::int8range),isempty('empty'::int8range);
SELECT lower_inc('[3000000000,4000000000)'::int8range),upper_inc('[3000000000,4000000000)'::int8range),lower_inf('[3000000000,4000000000)'::int8range),upper_inf('[3000000000,4000000000)'::int8range);
SELECT 'empty'::int8range && '[3000000000,4000000000)'::int8range, '[3000000000,4000000000)'::int8range @> 'empty'::int8range, 'empty'::int8range <@ '[3000000000,4000000000)'::int8range;
SELECT 'empty'::int8range + '[3000000000,4000000000)'::int8range, 'empty'::int8range * '[3000000000,4000000000)'::int8range, '[3000000000,4000000000)'::int8range - 'empty'::int8range;
SELECT range_agg('[3000000000,4000000000)'::int8range),range_intersect_agg('[3000000000,4000000000)'::int8range);

-- int8multirange
-- setup
DROP TABLE IF EXISTS wi_int8multirange;
CREATE TABLE wi_int8multirange (v int8multirange PRIMARY KEY, label text);
EXPLAIN (COSTS OFF) SELECT * FROM wi_int8multirange ORDER BY v LIMIT 1;
INSERT INTO wi_int8multirange VALUES ('{[3000000000,4000000000)}','second'), ('{}','first');
INSERT INTO wi_int8multirange VALUES ('{}','duplicate');
SELECT * FROM wi_int8multirange WHERE v='{[3000000000,4000000000)}';
SELECT * FROM wi_int8multirange ORDER BY v DESC;
CREATE UNIQUE INDEX wi_int8multirange_d ON wi_int8multirange(v DESC);
SELECT * FROM wi_int8multirange WHERE v >= '{}' ORDER BY v;
UPDATE wi_int8multirange SET label='changed' WHERE v='{}';
SELECT v::text,label FROM wi_int8multirange ORDER BY v;
SELECT '{}'::int8multirange < '{[3000000000,4000000000)}'::int8multirange, '{}'::int8multirange = '{[3000000000,4000000000)}'::int8multirange, '{}'::int8multirange <> '{[3000000000,4000000000)}'::int8multirange;
SELECT '{}'::int8multirange IS DISTINCT FROM NULL::int8multirange;
SELECT '{[3000000000,4000000000)}'::int8multirange = NULL::int8multirange;
SELECT coalesce(NULL::int8multirange,'{[3000000000,4000000000)}'::int8multirange);
SELECT ARRAY['{}'::int8multirange,'{[3000000000,4000000000)}'::int8multirange];
SELECT 'invalid'::int8multirange AS invalid_input;
DELETE FROM wi_int8multirange WHERE v = '{}';
SELECT * FROM wi_int8multirange ORDER BY v;
DROP TABLE wi_int8multirange;
SELECT int8multirange '{[3000000000,4000000000)}' AS literal;
SELECT (ARRAY['{}'::int8multirange,'{[3000000000,4000000000)}'::int8multirange])[2];
SELECT lower('{[3000000000,4000000000)}'::int8multirange),upper('{[3000000000,4000000000)}'::int8multirange),isempty('{}'::int8multirange);
SELECT lower_inc('{[3000000000,4000000000)}'::int8multirange),upper_inc('{[3000000000,4000000000)}'::int8multirange),lower_inf('{[3000000000,4000000000)}'::int8multirange),upper_inf('{[3000000000,4000000000)}'::int8multirange);
SELECT '{}'::int8multirange && '{[3000000000,4000000000)}'::int8multirange, '{[3000000000,4000000000)}'::int8multirange @> '{}'::int8multirange, '{}'::int8multirange <@ '{[3000000000,4000000000)}'::int8multirange;
SELECT '{}'::int8multirange + '{[3000000000,4000000000)}'::int8multirange, '{}'::int8multirange * '{[3000000000,4000000000)}'::int8multirange, '{[3000000000,4000000000)}'::int8multirange - '{}'::int8multirange;
SELECT range_agg('{[3000000000,4000000000)}'::int8multirange),range_intersect_agg('{[3000000000,4000000000)}'::int8multirange);

-- numrange
-- setup
DROP TABLE IF EXISTS wi_numrange;
CREATE TABLE wi_numrange (v numrange PRIMARY KEY, label text);
EXPLAIN (COSTS OFF) SELECT * FROM wi_numrange ORDER BY v LIMIT 1;
INSERT INTO wi_numrange VALUES ('[-1.10,2.3)','second'), ('empty','first');
INSERT INTO wi_numrange VALUES ('empty','duplicate');
SELECT * FROM wi_numrange WHERE v='[-1.10,2.3)';
SELECT * FROM wi_numrange ORDER BY v DESC;
CREATE UNIQUE INDEX wi_numrange_d ON wi_numrange(v DESC);
SELECT * FROM wi_numrange WHERE v >= 'empty' ORDER BY v;
UPDATE wi_numrange SET label='changed' WHERE v='empty';
SELECT v::text,label FROM wi_numrange ORDER BY v;
SELECT 'empty'::numrange < '[-1.10,2.3)'::numrange, 'empty'::numrange = '[-1.10,2.3)'::numrange, 'empty'::numrange <> '[-1.10,2.3)'::numrange;
SELECT 'empty'::numrange IS DISTINCT FROM NULL::numrange;
SELECT '[-1.10,2.3)'::numrange = NULL::numrange;
SELECT coalesce(NULL::numrange,'[-1.10,2.3)'::numrange);
SELECT ARRAY['empty'::numrange,'[-1.10,2.3)'::numrange];
SELECT 'invalid'::numrange AS invalid_input;
DELETE FROM wi_numrange WHERE v = 'empty';
SELECT * FROM wi_numrange ORDER BY v;
DROP TABLE wi_numrange;
SELECT numrange '[-1.10,2.3)' AS literal;
SELECT (ARRAY['empty'::numrange,'[-1.10,2.3)'::numrange])[2];
SELECT lower('[-1.10,2.3)'::numrange),upper('[-1.10,2.3)'::numrange),isempty('empty'::numrange);
SELECT lower_inc('[-1.10,2.3)'::numrange),upper_inc('[-1.10,2.3)'::numrange),lower_inf('[-1.10,2.3)'::numrange),upper_inf('[-1.10,2.3)'::numrange);
SELECT 'empty'::numrange && '[-1.10,2.3)'::numrange, '[-1.10,2.3)'::numrange @> 'empty'::numrange, 'empty'::numrange <@ '[-1.10,2.3)'::numrange;
SELECT 'empty'::numrange + '[-1.10,2.3)'::numrange, 'empty'::numrange * '[-1.10,2.3)'::numrange, '[-1.10,2.3)'::numrange - 'empty'::numrange;
SELECT range_agg('[-1.10,2.3)'::numrange),range_intersect_agg('[-1.10,2.3)'::numrange);

-- nummultirange
-- setup
DROP TABLE IF EXISTS wi_nummultirange;
CREATE TABLE wi_nummultirange (v nummultirange PRIMARY KEY, label text);
EXPLAIN (COSTS OFF) SELECT * FROM wi_nummultirange ORDER BY v LIMIT 1;
INSERT INTO wi_nummultirange VALUES ('{[-1.10,2.3)}','second'), ('{}','first');
INSERT INTO wi_nummultirange VALUES ('{}','duplicate');
SELECT * FROM wi_nummultirange WHERE v='{[-1.10,2.3)}';
SELECT * FROM wi_nummultirange ORDER BY v DESC;
CREATE UNIQUE INDEX wi_nummultirange_d ON wi_nummultirange(v DESC);
SELECT * FROM wi_nummultirange WHERE v >= '{}' ORDER BY v;
UPDATE wi_nummultirange SET label='changed' WHERE v='{}';
SELECT v::text,label FROM wi_nummultirange ORDER BY v;
SELECT '{}'::nummultirange < '{[-1.10,2.3)}'::nummultirange, '{}'::nummultirange = '{[-1.10,2.3)}'::nummultirange, '{}'::nummultirange <> '{[-1.10,2.3)}'::nummultirange;
SELECT '{}'::nummultirange IS DISTINCT FROM NULL::nummultirange;
SELECT '{[-1.10,2.3)}'::nummultirange = NULL::nummultirange;
SELECT coalesce(NULL::nummultirange,'{[-1.10,2.3)}'::nummultirange);
SELECT ARRAY['{}'::nummultirange,'{[-1.10,2.3)}'::nummultirange];
SELECT 'invalid'::nummultirange AS invalid_input;
DELETE FROM wi_nummultirange WHERE v = '{}';
SELECT * FROM wi_nummultirange ORDER BY v;
DROP TABLE wi_nummultirange;
SELECT nummultirange '{[-1.10,2.3)}' AS literal;
SELECT (ARRAY['{}'::nummultirange,'{[-1.10,2.3)}'::nummultirange])[2];
SELECT lower('{[-1.10,2.3)}'::nummultirange),upper('{[-1.10,2.3)}'::nummultirange),isempty('{}'::nummultirange);
SELECT lower_inc('{[-1.10,2.3)}'::nummultirange),upper_inc('{[-1.10,2.3)}'::nummultirange),lower_inf('{[-1.10,2.3)}'::nummultirange),upper_inf('{[-1.10,2.3)}'::nummultirange);
SELECT '{}'::nummultirange && '{[-1.10,2.3)}'::nummultirange, '{[-1.10,2.3)}'::nummultirange @> '{}'::nummultirange, '{}'::nummultirange <@ '{[-1.10,2.3)}'::nummultirange;
SELECT '{}'::nummultirange + '{[-1.10,2.3)}'::nummultirange, '{}'::nummultirange * '{[-1.10,2.3)}'::nummultirange, '{[-1.10,2.3)}'::nummultirange - '{}'::nummultirange;
SELECT range_agg('{[-1.10,2.3)}'::nummultirange),range_intersect_agg('{[-1.10,2.3)}'::nummultirange);

-- daterange
-- setup
DROP TABLE IF EXISTS wi_daterange;
CREATE TABLE wi_daterange (v daterange PRIMARY KEY, label text);
EXPLAIN (COSTS OFF) SELECT * FROM wi_daterange ORDER BY v LIMIT 1;
INSERT INTO wi_daterange VALUES ('[2000-01-01,2000-01-05)','second'), ('empty','first');
INSERT INTO wi_daterange VALUES ('empty','duplicate');
SELECT * FROM wi_daterange WHERE v='[2000-01-01,2000-01-05)';
SELECT * FROM wi_daterange ORDER BY v DESC;
CREATE UNIQUE INDEX wi_daterange_d ON wi_daterange(v DESC);
SELECT * FROM wi_daterange WHERE v >= 'empty' ORDER BY v;
UPDATE wi_daterange SET label='changed' WHERE v='empty';
SELECT v::text,label FROM wi_daterange ORDER BY v;
SELECT 'empty'::daterange < '[2000-01-01,2000-01-05)'::daterange, 'empty'::daterange = '[2000-01-01,2000-01-05)'::daterange, 'empty'::daterange <> '[2000-01-01,2000-01-05)'::daterange;
SELECT 'empty'::daterange IS DISTINCT FROM NULL::daterange;
SELECT '[2000-01-01,2000-01-05)'::daterange = NULL::daterange;
SELECT coalesce(NULL::daterange,'[2000-01-01,2000-01-05)'::daterange);
SELECT ARRAY['empty'::daterange,'[2000-01-01,2000-01-05)'::daterange];
SELECT 'invalid'::daterange AS invalid_input;
DELETE FROM wi_daterange WHERE v = 'empty';
SELECT * FROM wi_daterange ORDER BY v;
DROP TABLE wi_daterange;
SELECT daterange '[2000-01-01,2000-01-05)' AS literal;
SELECT (ARRAY['empty'::daterange,'[2000-01-01,2000-01-05)'::daterange])[2];
SELECT lower('[2000-01-01,2000-01-05)'::daterange),upper('[2000-01-01,2000-01-05)'::daterange),isempty('empty'::daterange);
SELECT lower_inc('[2000-01-01,2000-01-05)'::daterange),upper_inc('[2000-01-01,2000-01-05)'::daterange),lower_inf('[2000-01-01,2000-01-05)'::daterange),upper_inf('[2000-01-01,2000-01-05)'::daterange);
SELECT 'empty'::daterange && '[2000-01-01,2000-01-05)'::daterange, '[2000-01-01,2000-01-05)'::daterange @> 'empty'::daterange, 'empty'::daterange <@ '[2000-01-01,2000-01-05)'::daterange;
SELECT 'empty'::daterange + '[2000-01-01,2000-01-05)'::daterange, 'empty'::daterange * '[2000-01-01,2000-01-05)'::daterange, '[2000-01-01,2000-01-05)'::daterange - 'empty'::daterange;
SELECT range_agg('[2000-01-01,2000-01-05)'::daterange),range_intersect_agg('[2000-01-01,2000-01-05)'::daterange);

-- datemultirange
-- setup
DROP TABLE IF EXISTS wi_datemultirange;
CREATE TABLE wi_datemultirange (v datemultirange PRIMARY KEY, label text);
EXPLAIN (COSTS OFF) SELECT * FROM wi_datemultirange ORDER BY v LIMIT 1;
INSERT INTO wi_datemultirange VALUES ('{[2000-01-01,2000-01-05)}','second'), ('{}','first');
INSERT INTO wi_datemultirange VALUES ('{}','duplicate');
SELECT * FROM wi_datemultirange WHERE v='{[2000-01-01,2000-01-05)}';
SELECT * FROM wi_datemultirange ORDER BY v DESC;
CREATE UNIQUE INDEX wi_datemultirange_d ON wi_datemultirange(v DESC);
SELECT * FROM wi_datemultirange WHERE v >= '{}' ORDER BY v;
UPDATE wi_datemultirange SET label='changed' WHERE v='{}';
SELECT v::text,label FROM wi_datemultirange ORDER BY v;
SELECT '{}'::datemultirange < '{[2000-01-01,2000-01-05)}'::datemultirange, '{}'::datemultirange = '{[2000-01-01,2000-01-05)}'::datemultirange, '{}'::datemultirange <> '{[2000-01-01,2000-01-05)}'::datemultirange;
SELECT '{}'::datemultirange IS DISTINCT FROM NULL::datemultirange;
SELECT '{[2000-01-01,2000-01-05)}'::datemultirange = NULL::datemultirange;
SELECT coalesce(NULL::datemultirange,'{[2000-01-01,2000-01-05)}'::datemultirange);
SELECT ARRAY['{}'::datemultirange,'{[2000-01-01,2000-01-05)}'::datemultirange];
SELECT 'invalid'::datemultirange AS invalid_input;
DELETE FROM wi_datemultirange WHERE v = '{}';
SELECT * FROM wi_datemultirange ORDER BY v;
DROP TABLE wi_datemultirange;
SELECT datemultirange '{[2000-01-01,2000-01-05)}' AS literal;
SELECT (ARRAY['{}'::datemultirange,'{[2000-01-01,2000-01-05)}'::datemultirange])[2];
SELECT lower('{[2000-01-01,2000-01-05)}'::datemultirange),upper('{[2000-01-01,2000-01-05)}'::datemultirange),isempty('{}'::datemultirange);
SELECT lower_inc('{[2000-01-01,2000-01-05)}'::datemultirange),upper_inc('{[2000-01-01,2000-01-05)}'::datemultirange),lower_inf('{[2000-01-01,2000-01-05)}'::datemultirange),upper_inf('{[2000-01-01,2000-01-05)}'::datemultirange);
SELECT '{}'::datemultirange && '{[2000-01-01,2000-01-05)}'::datemultirange, '{[2000-01-01,2000-01-05)}'::datemultirange @> '{}'::datemultirange, '{}'::datemultirange <@ '{[2000-01-01,2000-01-05)}'::datemultirange;
SELECT '{}'::datemultirange + '{[2000-01-01,2000-01-05)}'::datemultirange, '{}'::datemultirange * '{[2000-01-01,2000-01-05)}'::datemultirange, '{[2000-01-01,2000-01-05)}'::datemultirange - '{}'::datemultirange;
SELECT range_agg('{[2000-01-01,2000-01-05)}'::datemultirange),range_intersect_agg('{[2000-01-01,2000-01-05)}'::datemultirange);

-- tsrange
-- setup
DROP TABLE IF EXISTS wi_tsrange;
CREATE TABLE wi_tsrange (v tsrange PRIMARY KEY, label text);
EXPLAIN (COSTS OFF) SELECT * FROM wi_tsrange ORDER BY v LIMIT 1;
INSERT INTO wi_tsrange VALUES ('[2000-01-01 01:00,2000-01-02 02:00)','second'), ('empty','first');
INSERT INTO wi_tsrange VALUES ('empty','duplicate');
SELECT * FROM wi_tsrange WHERE v='[2000-01-01 01:00,2000-01-02 02:00)';
SELECT * FROM wi_tsrange ORDER BY v DESC;
CREATE UNIQUE INDEX wi_tsrange_d ON wi_tsrange(v DESC);
SELECT * FROM wi_tsrange WHERE v >= 'empty' ORDER BY v;
UPDATE wi_tsrange SET label='changed' WHERE v='empty';
SELECT v::text,label FROM wi_tsrange ORDER BY v;
SELECT 'empty'::tsrange < '[2000-01-01 01:00,2000-01-02 02:00)'::tsrange, 'empty'::tsrange = '[2000-01-01 01:00,2000-01-02 02:00)'::tsrange, 'empty'::tsrange <> '[2000-01-01 01:00,2000-01-02 02:00)'::tsrange;
SELECT 'empty'::tsrange IS DISTINCT FROM NULL::tsrange;
SELECT '[2000-01-01 01:00,2000-01-02 02:00)'::tsrange = NULL::tsrange;
SELECT coalesce(NULL::tsrange,'[2000-01-01 01:00,2000-01-02 02:00)'::tsrange);
SELECT ARRAY['empty'::tsrange,'[2000-01-01 01:00,2000-01-02 02:00)'::tsrange];
SELECT 'invalid'::tsrange AS invalid_input;
DELETE FROM wi_tsrange WHERE v = 'empty';
SELECT * FROM wi_tsrange ORDER BY v;
DROP TABLE wi_tsrange;
SELECT tsrange '[2000-01-01 01:00,2000-01-02 02:00)' AS literal;
SELECT (ARRAY['empty'::tsrange,'[2000-01-01 01:00,2000-01-02 02:00)'::tsrange])[2];
SELECT lower('[2000-01-01 01:00,2000-01-02 02:00)'::tsrange),upper('[2000-01-01 01:00,2000-01-02 02:00)'::tsrange),isempty('empty'::tsrange);
SELECT lower_inc('[2000-01-01 01:00,2000-01-02 02:00)'::tsrange),upper_inc('[2000-01-01 01:00,2000-01-02 02:00)'::tsrange),lower_inf('[2000-01-01 01:00,2000-01-02 02:00)'::tsrange),upper_inf('[2000-01-01 01:00,2000-01-02 02:00)'::tsrange);
SELECT 'empty'::tsrange && '[2000-01-01 01:00,2000-01-02 02:00)'::tsrange, '[2000-01-01 01:00,2000-01-02 02:00)'::tsrange @> 'empty'::tsrange, 'empty'::tsrange <@ '[2000-01-01 01:00,2000-01-02 02:00)'::tsrange;
SELECT 'empty'::tsrange + '[2000-01-01 01:00,2000-01-02 02:00)'::tsrange, 'empty'::tsrange * '[2000-01-01 01:00,2000-01-02 02:00)'::tsrange, '[2000-01-01 01:00,2000-01-02 02:00)'::tsrange - 'empty'::tsrange;
SELECT range_agg('[2000-01-01 01:00,2000-01-02 02:00)'::tsrange),range_intersect_agg('[2000-01-01 01:00,2000-01-02 02:00)'::tsrange);

-- tsmultirange
-- setup
DROP TABLE IF EXISTS wi_tsmultirange;
CREATE TABLE wi_tsmultirange (v tsmultirange PRIMARY KEY, label text);
EXPLAIN (COSTS OFF) SELECT * FROM wi_tsmultirange ORDER BY v LIMIT 1;
INSERT INTO wi_tsmultirange VALUES ('{[2000-01-01 01:00,2000-01-02 02:00)}','second'), ('{}','first');
INSERT INTO wi_tsmultirange VALUES ('{}','duplicate');
SELECT * FROM wi_tsmultirange WHERE v='{[2000-01-01 01:00,2000-01-02 02:00)}';
SELECT * FROM wi_tsmultirange ORDER BY v DESC;
CREATE UNIQUE INDEX wi_tsmultirange_d ON wi_tsmultirange(v DESC);
SELECT * FROM wi_tsmultirange WHERE v >= '{}' ORDER BY v;
UPDATE wi_tsmultirange SET label='changed' WHERE v='{}';
SELECT v::text,label FROM wi_tsmultirange ORDER BY v;
SELECT '{}'::tsmultirange < '{[2000-01-01 01:00,2000-01-02 02:00)}'::tsmultirange, '{}'::tsmultirange = '{[2000-01-01 01:00,2000-01-02 02:00)}'::tsmultirange, '{}'::tsmultirange <> '{[2000-01-01 01:00,2000-01-02 02:00)}'::tsmultirange;
SELECT '{}'::tsmultirange IS DISTINCT FROM NULL::tsmultirange;
SELECT '{[2000-01-01 01:00,2000-01-02 02:00)}'::tsmultirange = NULL::tsmultirange;
SELECT coalesce(NULL::tsmultirange,'{[2000-01-01 01:00,2000-01-02 02:00)}'::tsmultirange);
SELECT ARRAY['{}'::tsmultirange,'{[2000-01-01 01:00,2000-01-02 02:00)}'::tsmultirange];
SELECT 'invalid'::tsmultirange AS invalid_input;
DELETE FROM wi_tsmultirange WHERE v = '{}';
SELECT * FROM wi_tsmultirange ORDER BY v;
DROP TABLE wi_tsmultirange;
SELECT tsmultirange '{[2000-01-01 01:00,2000-01-02 02:00)}' AS literal;
SELECT (ARRAY['{}'::tsmultirange,'{[2000-01-01 01:00,2000-01-02 02:00)}'::tsmultirange])[2];
SELECT lower('{[2000-01-01 01:00,2000-01-02 02:00)}'::tsmultirange),upper('{[2000-01-01 01:00,2000-01-02 02:00)}'::tsmultirange),isempty('{}'::tsmultirange);
SELECT lower_inc('{[2000-01-01 01:00,2000-01-02 02:00)}'::tsmultirange),upper_inc('{[2000-01-01 01:00,2000-01-02 02:00)}'::tsmultirange),lower_inf('{[2000-01-01 01:00,2000-01-02 02:00)}'::tsmultirange),upper_inf('{[2000-01-01 01:00,2000-01-02 02:00)}'::tsmultirange);
SELECT '{}'::tsmultirange && '{[2000-01-01 01:00,2000-01-02 02:00)}'::tsmultirange, '{[2000-01-01 01:00,2000-01-02 02:00)}'::tsmultirange @> '{}'::tsmultirange, '{}'::tsmultirange <@ '{[2000-01-01 01:00,2000-01-02 02:00)}'::tsmultirange;
SELECT '{}'::tsmultirange + '{[2000-01-01 01:00,2000-01-02 02:00)}'::tsmultirange, '{}'::tsmultirange * '{[2000-01-01 01:00,2000-01-02 02:00)}'::tsmultirange, '{[2000-01-01 01:00,2000-01-02 02:00)}'::tsmultirange - '{}'::tsmultirange;
SELECT range_agg('{[2000-01-01 01:00,2000-01-02 02:00)}'::tsmultirange),range_intersect_agg('{[2000-01-01 01:00,2000-01-02 02:00)}'::tsmultirange);

-- tstzrange
-- setup
DROP TABLE IF EXISTS wi_tstzrange;
CREATE TABLE wi_tstzrange (v tstzrange PRIMARY KEY, label text);
EXPLAIN (COSTS OFF) SELECT * FROM wi_tstzrange ORDER BY v LIMIT 1;
INSERT INTO wi_tstzrange VALUES ('[2000-01-01 01:00+02,2000-01-02 02:00+02)','second'), ('empty','first');
INSERT INTO wi_tstzrange VALUES ('empty','duplicate');
SELECT * FROM wi_tstzrange WHERE v='[2000-01-01 01:00+02,2000-01-02 02:00+02)';
SELECT * FROM wi_tstzrange ORDER BY v DESC;
CREATE UNIQUE INDEX wi_tstzrange_d ON wi_tstzrange(v DESC);
SELECT * FROM wi_tstzrange WHERE v >= 'empty' ORDER BY v;
UPDATE wi_tstzrange SET label='changed' WHERE v='empty';
SELECT v::text,label FROM wi_tstzrange ORDER BY v;
SELECT 'empty'::tstzrange < '[2000-01-01 01:00+02,2000-01-02 02:00+02)'::tstzrange, 'empty'::tstzrange = '[2000-01-01 01:00+02,2000-01-02 02:00+02)'::tstzrange, 'empty'::tstzrange <> '[2000-01-01 01:00+02,2000-01-02 02:00+02)'::tstzrange;
SELECT 'empty'::tstzrange IS DISTINCT FROM NULL::tstzrange;
SELECT '[2000-01-01 01:00+02,2000-01-02 02:00+02)'::tstzrange = NULL::tstzrange;
SELECT coalesce(NULL::tstzrange,'[2000-01-01 01:00+02,2000-01-02 02:00+02)'::tstzrange);
SELECT ARRAY['empty'::tstzrange,'[2000-01-01 01:00+02,2000-01-02 02:00+02)'::tstzrange];
SELECT 'invalid'::tstzrange AS invalid_input;
DELETE FROM wi_tstzrange WHERE v = 'empty';
SELECT * FROM wi_tstzrange ORDER BY v;
DROP TABLE wi_tstzrange;
SELECT tstzrange '[2000-01-01 01:00+02,2000-01-02 02:00+02)' AS literal;
SELECT (ARRAY['empty'::tstzrange,'[2000-01-01 01:00+02,2000-01-02 02:00+02)'::tstzrange])[2];
SELECT lower('[2000-01-01 01:00+02,2000-01-02 02:00+02)'::tstzrange),upper('[2000-01-01 01:00+02,2000-01-02 02:00+02)'::tstzrange),isempty('empty'::tstzrange);
SELECT lower_inc('[2000-01-01 01:00+02,2000-01-02 02:00+02)'::tstzrange),upper_inc('[2000-01-01 01:00+02,2000-01-02 02:00+02)'::tstzrange),lower_inf('[2000-01-01 01:00+02,2000-01-02 02:00+02)'::tstzrange),upper_inf('[2000-01-01 01:00+02,2000-01-02 02:00+02)'::tstzrange);
SELECT 'empty'::tstzrange && '[2000-01-01 01:00+02,2000-01-02 02:00+02)'::tstzrange, '[2000-01-01 01:00+02,2000-01-02 02:00+02)'::tstzrange @> 'empty'::tstzrange, 'empty'::tstzrange <@ '[2000-01-01 01:00+02,2000-01-02 02:00+02)'::tstzrange;
SELECT 'empty'::tstzrange + '[2000-01-01 01:00+02,2000-01-02 02:00+02)'::tstzrange, 'empty'::tstzrange * '[2000-01-01 01:00+02,2000-01-02 02:00+02)'::tstzrange, '[2000-01-01 01:00+02,2000-01-02 02:00+02)'::tstzrange - 'empty'::tstzrange;
SELECT range_agg('[2000-01-01 01:00+02,2000-01-02 02:00+02)'::tstzrange),range_intersect_agg('[2000-01-01 01:00+02,2000-01-02 02:00+02)'::tstzrange);

-- tstzmultirange
-- setup
DROP TABLE IF EXISTS wi_tstzmultirange;
CREATE TABLE wi_tstzmultirange (v tstzmultirange PRIMARY KEY, label text);
EXPLAIN (COSTS OFF) SELECT * FROM wi_tstzmultirange ORDER BY v LIMIT 1;
INSERT INTO wi_tstzmultirange VALUES ('{[2000-01-01 01:00+02,2000-01-02 02:00+02)}','second'), ('{}','first');
INSERT INTO wi_tstzmultirange VALUES ('{}','duplicate');
SELECT * FROM wi_tstzmultirange WHERE v='{[2000-01-01 01:00+02,2000-01-02 02:00+02)}';
SELECT * FROM wi_tstzmultirange ORDER BY v DESC;
CREATE UNIQUE INDEX wi_tstzmultirange_d ON wi_tstzmultirange(v DESC);
SELECT * FROM wi_tstzmultirange WHERE v >= '{}' ORDER BY v;
UPDATE wi_tstzmultirange SET label='changed' WHERE v='{}';
SELECT v::text,label FROM wi_tstzmultirange ORDER BY v;
SELECT '{}'::tstzmultirange < '{[2000-01-01 01:00+02,2000-01-02 02:00+02)}'::tstzmultirange, '{}'::tstzmultirange = '{[2000-01-01 01:00+02,2000-01-02 02:00+02)}'::tstzmultirange, '{}'::tstzmultirange <> '{[2000-01-01 01:00+02,2000-01-02 02:00+02)}'::tstzmultirange;
SELECT '{}'::tstzmultirange IS DISTINCT FROM NULL::tstzmultirange;
SELECT '{[2000-01-01 01:00+02,2000-01-02 02:00+02)}'::tstzmultirange = NULL::tstzmultirange;
SELECT coalesce(NULL::tstzmultirange,'{[2000-01-01 01:00+02,2000-01-02 02:00+02)}'::tstzmultirange);
SELECT ARRAY['{}'::tstzmultirange,'{[2000-01-01 01:00+02,2000-01-02 02:00+02)}'::tstzmultirange];
SELECT 'invalid'::tstzmultirange AS invalid_input;
DELETE FROM wi_tstzmultirange WHERE v = '{}';
SELECT * FROM wi_tstzmultirange ORDER BY v;
DROP TABLE wi_tstzmultirange;
SELECT tstzmultirange '{[2000-01-01 01:00+02,2000-01-02 02:00+02)}' AS literal;
SELECT (ARRAY['{}'::tstzmultirange,'{[2000-01-01 01:00+02,2000-01-02 02:00+02)}'::tstzmultirange])[2];
SELECT lower('{[2000-01-01 01:00+02,2000-01-02 02:00+02)}'::tstzmultirange),upper('{[2000-01-01 01:00+02,2000-01-02 02:00+02)}'::tstzmultirange),isempty('{}'::tstzmultirange);
SELECT lower_inc('{[2000-01-01 01:00+02,2000-01-02 02:00+02)}'::tstzmultirange),upper_inc('{[2000-01-01 01:00+02,2000-01-02 02:00+02)}'::tstzmultirange),lower_inf('{[2000-01-01 01:00+02,2000-01-02 02:00+02)}'::tstzmultirange),upper_inf('{[2000-01-01 01:00+02,2000-01-02 02:00+02)}'::tstzmultirange);
SELECT '{}'::tstzmultirange && '{[2000-01-01 01:00+02,2000-01-02 02:00+02)}'::tstzmultirange, '{[2000-01-01 01:00+02,2000-01-02 02:00+02)}'::tstzmultirange @> '{}'::tstzmultirange, '{}'::tstzmultirange <@ '{[2000-01-01 01:00+02,2000-01-02 02:00+02)}'::tstzmultirange;
SELECT '{}'::tstzmultirange + '{[2000-01-01 01:00+02,2000-01-02 02:00+02)}'::tstzmultirange, '{}'::tstzmultirange * '{[2000-01-01 01:00+02,2000-01-02 02:00+02)}'::tstzmultirange, '{[2000-01-01 01:00+02,2000-01-02 02:00+02)}'::tstzmultirange - '{}'::tstzmultirange;
SELECT range_agg('{[2000-01-01 01:00+02,2000-01-02 02:00+02)}'::tstzmultirange),range_intersect_agg('{[2000-01-01 01:00+02,2000-01-02 02:00+02)}'::tstzmultirange);
