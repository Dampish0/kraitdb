-- Operators and precedence: arithmetic, comparison, logic, ||, unary minus,
-- parentheses, type promotion between int4, int8 and float8.

-- setup
DROP TABLE IF EXISTS expr_t;

-- Arithmetic and precedence.
SELECT 2 + 3 * 4, (2 + 3) * 4, 2 * 3 + 4, 10 - 4 - 3, 100 / 10 / 5, 2 - -3, - 2 * 3;
SELECT 7 / 2, -7 / 2, 7 / -2, 7 % 3, -7 % 3, 7 % -3, -7 % -3, 0 % 5;
SELECT 1 + 2 * 3 % 4 - 5 / 2;
SELECT -(-5), -(3 - 10), - - 5;
-- Comparisons.
SELECT 1 < 2, 2 < 1, 1 <= 1, 1 >= 2, 1 = 1, 1 <> 1, 1 != 2, 2 > 1;
SELECT 'abc' < 'abd', 'abc' < 'ab', 'B' < 'a', 'a' = 'a', 'a' = 'A', '' < 'a';
SELECT true > false, true = true, false <> false;
-- Logic precedence: NOT > AND > OR, and comparison binds tighter than NOT.
SELECT true OR false AND false, (true OR false) AND false, NOT true = false, NOT false AND false;
SELECT 1 + NULL IS NULL, NOT NULL IS NULL, 1 = 1 IS NOT NULL;
-- Comparison operators do not chain.
SELECT 1 < 2 = true;
SELECT 1 = 1 = true;
-- Concatenation.
SELECT 'a' || 'b' || 'c', 'a' || 'b' = 'ab', 'x' || '', '' || '';
SELECT 'n' || 1, 1 || 'n', 'f' || 1.5::float8, 'b' || true;
SELECT 2 + 3 || 'x';
SELECT 1 || 2;
-- Unary minus binds tighter than * but looser than ::.
SELECT -2 * -3, -2 * 3 + 1;
SELECT -'1'::int;
SELECT -5::text;

-- Type promotion: the result types matter as much as the values.
SELECT 1 + 1, 1 + 1::int8, 1::int8 + 1, 1 + 1.5::float8, 1::int8 * 2.5::float8;
SELECT 2147483647 + 1::int8, 2147483647::int8 * 2, 5 / 2::float8, 5::float8 / 2;
SELECT 3 - 1::int8, 3 % 2::int8, 10::int8 / 4, -(1::int8);

-- Columns in expressions.
CREATE TABLE expr_t (i int, b bigint, f float8, s text, t bool);
INSERT INTO expr_t VALUES (3, 4000000000, 0.5, 'abc', true), (-2, -1, -1.25, '', false), (NULL, NULL, NULL, NULL, NULL);
SELECT i + b, i * f, b / i, i % 2, -f, s || s, NOT t, t AND i > 0, f > i FROM expr_t ORDER BY i;
-- i * 1000000000 overflows int4 for i = 3, even though b is bigint.
SELECT i, b FROM expr_t WHERE b > i * 1000000000 ORDER BY i;
SELECT i, b FROM expr_t WHERE b > i::int8 * 1000000000 ORDER BY i;
SELECT expr_t.i + expr_t.i FROM expr_t ORDER BY 1;

-- Operators that do not exist for these types.
SELECT 'a' + 1;
SELECT 'a'::text + 'b'::text;
SELECT true + 1;
SELECT 1 = 'x'::text;
SELECT NOT 1;
SELECT 1 AND true;
SELECT -'abc'::text;
SELECT 5.5::float8 % 2;
SELECT i FROM expr_t WHERE s = 1;

-- Parentheses nesting: 50 levels is fine for both PostgreSQL and rattleDB.
SELECT ((((((((((((((((((((((((((((((((((((((((((((((((((1))))))))))))))))))))))))))))))))))))))))))))))))));
SELECT 1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1+(1)))))))))))))))))))))))))))))))))))))))))))))))));

DROP TABLE expr_t;
