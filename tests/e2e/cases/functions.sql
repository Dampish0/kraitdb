-- The M1 functions: version(), lower, upper, length, abs.

-- setup
DROP TABLE IF EXISTS fn_t;

-- version(): the text differs between servers, so check only its shape.
SELECT length(version()) > 10 AS has_version;
SELECT lower(version()) <> version() AS has_capitals;

SELECT lower('Hello World'), upper('Hello World'), lower(''), upper(''), lower(NULL), upper(NULL);
SELECT lower('ABC123xyz!'), upper('abc123XYZ!');
-- In the "C" locale only ASCII letters change case.
SELECT upper('héllo ß ü'), lower('HÉLLO Ü');
SELECT length('hello'), length(''), length(NULL), length('héllo'), length('✓✓'), length('a b ');
SELECT length('abc'::varchar(5)), length(' '), length('it''s');
SELECT abs(-5), abs(5), abs(0), abs(-9223372036854775807), abs(NULL::int), abs(-2147483647);
SELECT abs(-1.5::float8), abs('-Infinity'::float8), abs('-0'::float8), abs('NaN'::float8);
SELECT abs(-5::int8), abs('-3');
SELECT abs(-2147483648);
SELECT abs(-9223372036854775808);
-- Nesting and expressions.
SELECT upper(lower('MiXeD')), length(upper('abc') || lower('DEF')), abs(length('abc') - 10);
SELECT LOWER('X'), Upper('y'), LENGTH('zz'), ABS(-1);

-- On columns.
CREATE TABLE fn_t (id int, s text, n int, f float8);
INSERT INTO fn_t VALUES (1, 'Alpha', -3, -0.5), (2, 'beta', 4, 2), (3, NULL, NULL, NULL), (4, 'GAMMA ray', -2147483647, 'Infinity');
SELECT id, lower(s), upper(s), length(s), abs(n), abs(f) FROM fn_t ORDER BY id;
SELECT id FROM fn_t WHERE length(s) > 4 ORDER BY id;
SELECT id FROM fn_t WHERE upper(s) = 'BETA' ORDER BY id;

-- Errors: wrong argument types, wrong argument counts, unknown functions.
SELECT length(123);
SELECT upper(1);
SELECT lower(true);
SELECT abs('abc');
SELECT abs(true);
SELECT abs('x'::text);
SELECT length();
SELECT lower('a', 'b');
SELECT abs(1, 2);
SELECT version(1);
SELECT nosuchfunction(1);
SELECT nosuchfunction();
SELECT length(nope) FROM fn_t;

DROP TABLE fn_t;
