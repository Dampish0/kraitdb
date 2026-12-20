-- ORDER BY (ASC/DESC, several keys, expressions, aliases, positions,
-- NULL placement, byte-order text), LIMIT and OFFSET.

-- setup
DROP TABLE IF EXISTS ord_t;
-- setup
DROP TABLE IF EXISTS ord_s;

CREATE TABLE ord_t (id int, grp int, name text, f float8, b bool);
INSERT INTO ord_t VALUES
    (1, 2, 'pear', 1.5, true),
    (2, 1, 'Apple', -3, false),
    (3, NULL, 'apple', NULL, NULL),
    (4, 2, NULL, 'Infinity', true),
    (5, 1, 'banana', '-Infinity', false),
    (6, NULL, 'Zebra', 'NaN', true),
    (7, 3, 'éclair', 0, NULL),
    (8, 3, '', '-0', false);

-- NULLs sort last ascending and first descending.
SELECT id, grp FROM ord_t ORDER BY grp, id;
SELECT id, grp FROM ord_t ORDER BY grp ASC, id ASC;
SELECT id, grp FROM ord_t ORDER BY grp DESC, id;
SELECT id, grp FROM ord_t ORDER BY grp DESC, id DESC;
-- Text order is byte order ("C" collation): '' < 'A' < 'Z' < 'a' < 'é'.
SELECT id, name FROM ord_t ORDER BY name, id;
SELECT id, name FROM ord_t ORDER BY name DESC, id;
-- float8: -Infinity < ... < Infinity < NaN; -0 and 0 are equal.
SELECT id, f FROM ord_t ORDER BY f, id;
SELECT id, f FROM ord_t ORDER BY f DESC, id;
-- Booleans: false < true.
SELECT id, b FROM ord_t ORDER BY b, id;
SELECT id, b FROM ord_t ORDER BY b DESC, id DESC;

-- Expressions, columns not in the target list, aliases, positions.
SELECT id FROM ord_t ORDER BY -id;
SELECT id, grp FROM ord_t ORDER BY grp * 10 - id, id;
SELECT name FROM ord_t ORDER BY id DESC;
SELECT id AS k, name FROM ord_t ORDER BY k DESC;
SELECT name, id FROM ord_t ORDER BY 2;
SELECT name, id FROM ord_t ORDER BY 2 DESC;
SELECT id, upper(name) AS u FROM ord_t ORDER BY u, id;
SELECT id, length(name) FROM ord_t ORDER BY length(name), id;
SELECT id FROM ord_t ORDER BY id IS NULL, grp IS NULL, id;

-- LIMIT and OFFSET.
SELECT id FROM ord_t ORDER BY id LIMIT 3;
SELECT id FROM ord_t ORDER BY id LIMIT 3 OFFSET 2;
SELECT id FROM ord_t ORDER BY id OFFSET 6;
SELECT id FROM ord_t ORDER BY id OFFSET 8;
SELECT id FROM ord_t ORDER BY id OFFSET 100;
SELECT id FROM ord_t ORDER BY id LIMIT 0;
SELECT id FROM ord_t ORDER BY id LIMIT 100;
SELECT id FROM ord_t ORDER BY id DESC LIMIT 1;
SELECT id FROM ord_t WHERE grp IS NOT NULL ORDER BY grp DESC, id LIMIT 2 OFFSET 1;
SELECT id FROM ord_t ORDER BY id LIMIT 9223372036854775807;
SELECT 1 AS x LIMIT 1;
SELECT 1 AS x LIMIT 0;
SELECT 1 AS x OFFSET 1;

-- Errors.
SELECT id FROM ord_t ORDER BY id LIMIT -1;
SELECT id FROM ord_t ORDER BY id OFFSET -1;
SELECT id FROM ord_t ORDER BY id LIMIT 'x';
SELECT id FROM ord_t ORDER BY nope;
SELECT id FROM ord_t ORDER BY 3;
SELECT id FROM ord_t ORDER BY 0;
SELECT id AS x, grp AS x FROM ord_t ORDER BY x;

-- Ties broken by a second key keep the output deterministic.
CREATE TABLE ord_s (k int, v text);
INSERT INTO ord_s VALUES (1, 'b'), (1, 'a'), (2, 'c'), (1, 'c'), (2, 'a');
SELECT k, v FROM ord_s ORDER BY k, v;
SELECT k, v FROM ord_s ORDER BY k DESC, v DESC;
SELECT k, v FROM ord_s ORDER BY v, k DESC;

DROP TABLE ord_t;
DROP TABLE ord_s;
