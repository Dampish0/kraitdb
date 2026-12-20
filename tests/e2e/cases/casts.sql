-- CAST(x AS type) and x::type between the M1 types, and text input parsing.

-- Text to integer: whitespace and a sign are allowed, a decimal point is not.
SELECT '42'::int, ' 42 '::int, '+7'::int, '-7'::int, '007'::int, '-2147483648'::int, CAST('5' AS integer);
SELECT '9223372036854775807'::int8, '-9223372036854775808'::bigint, ' 12 '::int8;
SELECT '0x1A'::int, '0o17'::int, '0b101'::int, '1_000'::int;
SELECT '1.5'::int;
SELECT ''::int;
SELECT ' '::int;
SELECT 'abc'::int;
SELECT '1 2'::int;
SELECT '2147483648'::int;
SELECT '-2147483649'::integer;
SELECT '9223372036854775808'::int8;
SELECT '99999999999999999999'::bigint;

-- Text to boolean.
SELECT 't'::bool, 'true'::bool, 'TRUE'::bool, ' true '::bool, 'yes'::bool, 'y'::bool, 'on'::bool, '1'::bool;
SELECT 'f'::bool, 'false'::bool, 'False'::boolean, 'no'::bool, 'n'::bool, 'off'::bool, '0'::bool;
SELECT 'tr'::bool, 'fal'::bool, 'of'::bool;
SELECT 'o'::bool;
SELECT 'maybe'::bool;
SELECT ''::bool;
SELECT '2'::bool;

-- Text to float8.
SELECT '1.5'::float8, ' -2.25 '::float8, '1e3'::float8, '1E-3'::float8, '.5'::float8, '5.'::float8, '-0'::float8;
SELECT 'Infinity'::float8, '-Infinity'::float8, 'inf'::float8, '-inf'::float8, 'infinity'::float8, 'NaN'::float8, 'nan'::float8;
SELECT '1.7976931348623157e308'::float8, '5e-324'::float8, '4.9e-324'::float8;
SELECT '1.5x'::float8;
SELECT 'e5'::float8;
SELECT ''::double precision;
SELECT '1e400'::float8;
SELECT '-1e400'::float8;
SELECT '1e-400'::float8;

-- Between numeric types. float8 to integer rounds half to even.
SELECT 1::int8, 1::float8, 1::int8::int, 3000000000::int8::float8;
SELECT 2.5::float8::int, 3.5::float8::int, -2.5::float8::int, '-3.5'::float8::int, 2.4999::float8::int, '0.5'::float8::int8;
SELECT 1e9::float8::int, '-2147483648.4'::float8::int, '9.2e18'::float8::int8;
SELECT 3000000000::int;
SELECT (-3000000000)::int;
SELECT '2147483647.5'::float8::int;
SELECT 1e10::float8::int;
SELECT 1e19::float8::int8;
SELECT 'NaN'::float8::int;
SELECT 'Infinity'::float8::int8;

-- To and from text.
SELECT 123::text, (-5)::text, 9223372036854775807::text, 1.5::float8::text, 1e100::float8::text, '-0'::float8::text;
SELECT true::text, false::text, CAST(true AS varchar), NULL::text;
SELECT 'abc'::text::varchar, 'abc'::varchar::text, '12'::text::int, ' 1.25 '::text::float8, 'yes'::text::bool;
SELECT 'abc'::text::int;
-- Explicit cast to varchar(n) truncates silently.
SELECT 'abcdef'::varchar(3), CAST('héllo' AS varchar(2)), 'ab'::varchar(5), length('abcdef'::varchar(3));

-- Between boolean and integer.
SELECT 1::bool, 0::bool, 5::bool, (-1)::bool, true::int, false::int, true::int + 1;
SELECT 1::int8::bool;
SELECT true::int8;
SELECT 1.5::float8::bool;
SELECT true::float8;

-- NULL casts keep their type.
SELECT NULL::int, NULL::bool, NULL::float8, CAST(NULL AS bigint), NULL::varchar(2);
SELECT NULL::int IS NULL, NULL::int + 1;

-- Unknown types.
SELECT 1::nosuchtype;
SELECT CAST(1 AS nosuchtype);
