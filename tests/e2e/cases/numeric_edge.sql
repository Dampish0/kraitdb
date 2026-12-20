-- Integer overflow, division by zero, and float8 text output: shortest
-- round-trip digits, exponents, -0, NaN, Infinity.

-- setup
DROP TABLE IF EXISTS num_f;
-- setup
DROP TABLE IF EXISTS num_i;

-- int4 limits.
SELECT 2147483647 AS max4, -2147483647 - 1 AS min4;
SELECT 2147483647 + 1;
SELECT -2147483648 - 1;
SELECT 46341 * 46341;
SELECT 46340 * 46340;
SELECT -2147483648 * -1;
SELECT -2147483648 / -1;
SELECT -2147483648 % -1;
SELECT -(-2147483647 - 1);
-- int8 limits.
SELECT 9223372036854775807 AS max8, -9223372036854775807 - 1 AS min8;
SELECT 9223372036854775807 + 1;
SELECT -9223372036854775808 - 1;
SELECT 4294967296 * 4294967296;
SELECT 3037000499 * 3037000499;
SELECT -9223372036854775808 / -1;
SELECT -9223372036854775808 % -1;
SELECT -9223372036854775808 * -1;
SELECT 2147483647 * 2147483647::int8;
-- Mixed widths promote before the operation, so these do not overflow.
SELECT 2147483647 + 1::int8, 2147483647::int8 + 2147483647;

-- Division by zero, for each type.
SELECT 1 / 0;
SELECT 0 / 0;
SELECT 1 % 0;
SELECT 1::int8 / 0;
SELECT 1::int8 % 0::int8;
SELECT 1.5::float8 / 0;
SELECT 0::float8 / 0::float8;
SELECT 'Infinity'::float8 / 0;
SELECT 'NaN'::float8 / 0;
SELECT 1 / 0::float8;

-- float8 overflow and underflow are errors; Infinity and NaN propagate.
SELECT 1e308::float8 * 10;
SELECT -1e308::float8 * 10;
SELECT 1e308::float8 + 1e308::float8;
SELECT 1e-308::float8 * 1e-308::float8;
SELECT 1e-300::float8 / 1e300::float8;
SELECT 'Infinity'::float8 + 1, 'Infinity'::float8 * -2, 'Infinity'::float8 - 'Infinity'::float8, 0 * 'Infinity'::float8, 1 / 'Infinity'::float8, -1 / 'Infinity'::float8;
SELECT 'NaN'::float8 + 1, 'NaN'::float8 * 0, -'NaN'::float8, abs('NaN'::float8);

-- NaN equals NaN and sorts above everything; -0 equals 0.
SELECT 'NaN'::float8 = 'NaN'::float8, 'NaN'::float8 > 'Infinity'::float8, 'NaN'::float8 <> 1, 'NaN'::float8 < 1;
SELECT '-0'::float8 = 0, '-0'::float8 < 0, 0 * -1::float8, -0::float8, -(0::float8), '-0'::float8 + 0, '-0'::float8 * '-0'::float8;
SELECT 'Infinity'::float8 = 'Infinity'::float8, '-Infinity'::float8 < -1e308::float8;

-- float8 output format.
SELECT 1e100::float8, 1e-100::float8, 1e15::float8, 1e16::float8, 123456789012345::float8, 1234567890123456::float8;
SELECT 0.1::float8, 0.1::float8 + 0.2::float8, 1::float8 / 3, 2::float8 / 3, 100::float8, 1.0::float8;
SELECT 0.0001::float8, 0.00001::float8, 0.000123::float8, 123.456::float8, -1.5e-10::float8, '12345678901234567890'::float8;
SELECT 9223372036854775807::float8, 2147483647::float8, 4.35::float8, 1.005::float8, 3.14159265358979::float8;
SELECT 5e-324::float8, 2.2250738585072014e-308::float8, 1.7976931348623157e308::float8, 1e22::float8, 1e21::float8;
SELECT 1e14::float8, 99999999999999.9::float8, 999999999999999::float8, 0.1e-3::float8, 1.5e300::float8 * 1e5::float8;

-- Stored values come back unchanged.
CREATE TABLE num_f (id int, f float8);
INSERT INTO num_f VALUES (1, '1e100'), (2, '-0'), (3, 'NaN'), (4, 'Infinity'), (5, '-Infinity'),
    (6, '0.1'), (7, '123456789012345678'), (8, '1.5e-10'), (9, '5e-324'), (10, '-1.7976931348623157e308'),
    (11, '0'), (12, '1e15'), (13, '-12.5'), (14, '0.30000000000000004'), (15, '1e-5');
SELECT id, f, -f, f::text FROM num_f ORDER BY id;
-- Doubling the most negative finite value overflows.
SELECT id, f * 2 FROM num_f ORDER BY id;
SELECT id, f * 2 FROM num_f WHERE id <> 10 ORDER BY id;
SELECT id, f FROM num_f ORDER BY f, id;
SELECT count(*), min(f), max(f) FROM num_f;
SELECT sum(f) FROM num_f WHERE id = 6 OR id = 14;
SELECT id FROM num_f WHERE f = 0 ORDER BY id;
SELECT id FROM num_f WHERE f > 1e300 ORDER BY id;

-- Integer columns.
CREATE TABLE num_i (a int, b bigint);
INSERT INTO num_i VALUES (2147483647, 9223372036854775807), (-2147483648, -9223372036854775808);
SELECT a + 0, b + 0, -a::int8, a::int8 * 2 FROM num_i ORDER BY a;
SELECT a + 1 FROM num_i WHERE a > 0;
SELECT -a FROM num_i WHERE a < 0;
SELECT abs(a) FROM num_i WHERE a < 0;
SELECT b - 1 FROM num_i WHERE b < 0;
SELECT b / -1 FROM num_i WHERE b < 0;
SELECT sum(a), sum(b) FROM num_i;
INSERT INTO num_i (a) VALUES (2147483648);
INSERT INTO num_i (a) VALUES (-2147483649);
INSERT INTO num_i (b) VALUES ('9223372036854775808');
UPDATE num_i SET a = a + 1;

DROP TABLE num_f;
DROP TABLE num_i;
