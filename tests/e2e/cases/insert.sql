-- INSERT: VALUES lists, column lists, missing columns, tags, literal typing.

-- setup
DROP TABLE IF EXISTS ins_t;
-- setup
DROP TABLE IF EXISTS ins_f;

CREATE TABLE ins_t (id int, name text, big bigint, ok boolean);

INSERT INTO ins_t VALUES (1, 'one', 10, true);
INSERT INTO ins_t VALUES (2, 'two', 20, false), (3, 'three', 30, NULL), (4, NULL, NULL, NULL);
-- Column list in a different order.
INSERT INTO ins_t (ok, big, name, id) VALUES (true, 50, 'five', 5);
-- Columns left out are NULL.
INSERT INTO ins_t (id) VALUES (6);
-- Fewer values than columns: the rest are NULL too.
INSERT INTO ins_t VALUES (7, 'seven');
SELECT * FROM ins_t ORDER BY id;

-- String literals have unknown type until the column fixes it.
INSERT INTO ins_t VALUES ('8', 'eight', '80', 't');
INSERT INTO ins_t VALUES (' 9 ', 'nine', '-90', 'yes');
-- Integer literals into bigint, and a value that only fits bigint.
INSERT INTO ins_t (id, big) VALUES (10, 9223372036854775807);
INSERT INTO ins_t (id, big) VALUES (11, -9223372036854775808);
-- Expressions in VALUES.
INSERT INTO ins_t VALUES (6 * 2, 'tw' || 'elve', 2 + 3 * 4, 1 < 2);
-- An integer goes into a text column (assignment cast).
INSERT INTO ins_t (id, name) VALUES (13, 13);
SELECT * FROM ins_t WHERE id >= 8 ORDER BY id;

-- Errors: nothing is inserted by a failing statement.
INSERT INTO ins_t VALUES ('x');
INSERT INTO ins_t VALUES (1.5::float8::int, 'ok'), ('bad', 'no');
INSERT INTO ins_t (id) VALUES (2147483648);
INSERT INTO ins_t (id) VALUES (1), (2147483648);
INSERT INTO ins_t (id) VALUES (true);
INSERT INTO ins_t (ok) VALUES (1);
INSERT INTO ins_t (ok) VALUES ('maybe');
INSERT INTO ins_t (id, nope) VALUES (1, 2);
INSERT INTO ins_t (id, id) VALUES (1, 2);
INSERT INTO ins_t VALUES (1, 'a', 2, true, 'extra');
INSERT INTO ins_t (id, name) VALUES (1);
INSERT INTO ins_t (id) VALUES (1, 2);
INSERT INTO ins_t VALUES (id);
INSERT INTO ins_nope VALUES (1);
SELECT count(*) FROM ins_t;

-- Float columns: decimal literals are coerced to float8 by the column.
CREATE TABLE ins_f (id int, f float8);
INSERT INTO ins_f VALUES (1, 1.5), (2, -0.25), (3, 1e10), (4, '1e-5'), (5, 7), (6, '  2.5  ');
-- float8 into an integer column rounds half to even.
INSERT INTO ins_t (id) VALUES ('2.5'::float8), ('3.5'::float8);
SELECT * FROM ins_f ORDER BY id;
SELECT id FROM ins_t WHERE id < 5 ORDER BY id;
INSERT INTO ins_f VALUES (7, 'abc');

DROP TABLE ins_t;
DROP TABLE ins_f;
