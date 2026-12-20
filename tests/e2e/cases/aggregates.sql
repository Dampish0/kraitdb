-- Aggregates without GROUP BY: count(*), count(x), sum, min, max.
-- (avg waits for numeric in M1: see m1_deviations.sql.)

-- setup
DROP TABLE IF EXISTS agg_t;
-- setup
DROP TABLE IF EXISTS agg_empty;
-- setup
DROP TABLE IF EXISTS agg_big;

CREATE TABLE agg_t (id int, i int, b bigint, f float8, s text, t bool);
INSERT INTO agg_t VALUES
    (1, 10, 100, 1.5, 'pear', true),
    (2, -3, -7, -2.25, 'Apple', false),
    (3, NULL, NULL, NULL, NULL, NULL),
    (4, 7, 9000000000, 0.25, 'apple', true),
    (5, 10, 1, 1e100, 'éclair', NULL);
CREATE TABLE agg_empty (i int, b bigint, f float8, s text);

-- Result types: count is int8, sum(int4) is int8, sum(int8) is numeric,
-- sum(float8) is float8, min/max keep their argument's type.
SELECT count(*), count(id), count(i), count(s), count(t) FROM agg_t;
SELECT sum(i), sum(b), sum(f), sum(id) FROM agg_t;
SELECT min(i), max(i), min(b), max(b), min(f), max(f) FROM agg_t;
SELECT min(s), max(s) FROM agg_t;
SELECT min(id), max(id) FROM agg_t WHERE i = 10;

-- Over no rows: count is 0, the others are NULL.
SELECT count(*), count(i), sum(i), sum(b), sum(f), min(s), max(f) FROM agg_empty;
SELECT count(*), sum(i), max(i) FROM agg_t WHERE false;
SELECT count(*), sum(i) FROM agg_t WHERE i IS NULL;

-- Without FROM, an aggregate sees one row.
SELECT count(*);
SELECT count(1), sum(5), min('x'), max(2.5::float8);
SELECT count(NULL::int), sum(NULL::int);

-- Expressions inside and around aggregates; aliases; LIMIT and ORDER BY.
SELECT sum(i * 2), sum(i) * 2, max(i) - min(i), count(*) + 1, sum(i + id), max(length(s)) FROM agg_t;
SELECT count(*) AS n, sum(i) AS total FROM agg_t WHERE id > 1;
SELECT max(upper(s)), min(-i), sum(abs(i)) FROM agg_t;
SELECT count(*) FROM agg_t ORDER BY 1;
SELECT count(*) FROM agg_t LIMIT 1;
SELECT count(*) FROM agg_t OFFSET 1;
SELECT COUNT(*), Sum(i), MAX(i) FROM agg_t;

-- float8 specials.
SELECT sum(f) FROM agg_t WHERE f < 1e99;

-- sum(int8) does not overflow: it is numeric.
CREATE TABLE agg_big (b bigint, i int, f float8);
INSERT INTO agg_big VALUES (9223372036854775807, 2147483647, 1e308), (9223372036854775807, 2147483647, 1e308), (1, 1, 'NaN');
SELECT sum(b), sum(i), min(b), max(i) FROM agg_big;
SELECT sum(f) FROM agg_big;
SELECT max(f), min(f) FROM agg_big;
SELECT sum(-b), min(-b) FROM agg_big;

-- Errors.
SELECT id, count(*) FROM agg_t;
SELECT count(*), i FROM agg_t;
SELECT count(*) FROM agg_t WHERE count(*) > 1;
SELECT sum(s) FROM agg_t;
SELECT sum(t) FROM agg_t;
SELECT min(t) FROM agg_t;
SELECT sum(*) FROM agg_t;
SELECT count(nope) FROM agg_t;
SELECT sum(count(*)) FROM agg_t;
SELECT count(*) FROM agg_t ORDER BY id;
UPDATE agg_t SET i = count(*);

DROP TABLE agg_t;
DROP TABLE agg_empty;
DROP TABLE agg_big;
