-- WHERE and SQL's three-valued logic.

-- setup
DROP TABLE IF EXISTS wh_t;
-- setup
DROP TABLE IF EXISTS wh_b;

CREATE TABLE wh_t (id int, v int, s text);
INSERT INTO wh_t VALUES (1, 10, 'a'), (2, 20, 'b'), (3, NULL, 'c'), (4, 40, NULL), (5, NULL, NULL);

SELECT id FROM wh_t WHERE v = 10 ORDER BY id;
SELECT id FROM wh_t WHERE v <> 10 ORDER BY id;
SELECT id FROM wh_t WHERE v != 10 ORDER BY id;
SELECT id FROM wh_t WHERE v > 10 ORDER BY id;
SELECT id FROM wh_t WHERE v >= 20 ORDER BY id;
SELECT id FROM wh_t WHERE v < 40 ORDER BY id;
SELECT id FROM wh_t WHERE v <= 20 ORDER BY id;
SELECT id FROM wh_t WHERE v = NULL ORDER BY id;
SELECT id FROM wh_t WHERE v IS NULL ORDER BY id;
SELECT id FROM wh_t WHERE v IS NOT NULL ORDER BY id;
SELECT id FROM wh_t WHERE NOT (v = 10) ORDER BY id;
SELECT id FROM wh_t WHERE v = 10 OR s = 'c' ORDER BY id;
SELECT id FROM wh_t WHERE v > 5 AND s IS NOT NULL ORDER BY id;
SELECT id FROM wh_t WHERE v IS NULL OR s IS NULL ORDER BY id;
SELECT id FROM wh_t WHERE NULL ORDER BY id;
SELECT id FROM wh_t WHERE true ORDER BY id;
SELECT id FROM wh_t WHERE false ORDER BY id;
SELECT id FROM wh_t WHERE s = 'b' ORDER BY id;
SELECT id FROM wh_t WHERE s > 'a' ORDER BY id;
SELECT id FROM wh_t WHERE id = '3' ORDER BY id;
SELECT id FROM wh_t WHERE '2' < id ORDER BY id;
SELECT id FROM wh_t WHERE v + id > 20 ORDER BY id;
SELECT id FROM wh_t WHERE wh_t.v = 20 ORDER BY id;
SELECT id FROM wh_t WHERE (v = 10) = true ORDER BY id;
SELECT id FROM wh_t WHERE (v = 10) IS NULL ORDER BY id;

-- Truth tables over every pair of boolean values.
CREATE TABLE wh_b (a bool, b bool);
INSERT INTO wh_b VALUES (true, true), (true, false), (true, NULL),
    (false, true), (false, false), (false, NULL),
    (NULL, true), (NULL, false), (NULL, NULL);
SELECT a, b, a AND b AS "and", a OR b AS "or", NOT a AS "not", a = b AS eq, a <> b AS ne,
       a < b AS lt, a IS NULL AS isnull, (a AND b) IS NOT NULL AS known
FROM wh_b ORDER BY a, b;

-- NULL in expressions.
SELECT NULL = NULL, NULL <> 1, NULL AND false, NULL AND true, NULL OR true, NULL OR false, NOT NULL;
SELECT NULL IS NULL, NULL IS NOT NULL, 1 IS NULL, 1 + NULL, 'a' || NULL, -NULL::int;
SELECT (NULL::int = 1) IS NULL, NULL::bool IS NULL;

-- WHERE must be boolean.
SELECT id FROM wh_t WHERE 1;
SELECT id FROM wh_t WHERE v;
SELECT id FROM wh_t WHERE s;
SELECT id FROM wh_t WHERE 'true' ORDER BY id;
SELECT id FROM wh_t WHERE 'nope';
SELECT id FROM wh_t WHERE NULL::int;
SELECT id FROM wh_t WHERE id = 'x';

DROP TABLE wh_t;
DROP TABLE wh_b;
