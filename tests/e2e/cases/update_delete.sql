-- UPDATE and DELETE: tags, WHERE, expressions over the old row, errors.

-- setup
DROP TABLE IF EXISTS ud_t;

CREATE TABLE ud_t (id int, a int, b int, s text);
INSERT INTO ud_t VALUES (1, 10, 100, 'x'), (2, 20, 200, 'y'), (3, 30, 300, NULL), (4, NULL, 400, 'z');

UPDATE ud_t SET a = a + 1 WHERE id = 1;
SELECT * FROM ud_t ORDER BY id;
UPDATE ud_t SET s = 'none' WHERE s IS NULL;
UPDATE ud_t SET s = 'never' WHERE false;
UPDATE ud_t SET a = 0 WHERE a = NULL;
SELECT * FROM ud_t ORDER BY id;
-- Every right-hand side sees the old row: this swaps a and b.
UPDATE ud_t SET a = b, b = a;
SELECT * FROM ud_t ORDER BY id;
-- Several columns, expressions, NULL, a string literal into an int column.
UPDATE ud_t SET a = id * 2, s = upper(s) || '!', b = NULL WHERE id >= 3;
UPDATE ud_t SET b = '7' WHERE id = 4;
SELECT * FROM ud_t ORDER BY id;
-- No WHERE: every row.
UPDATE ud_t SET id = id + 100;
SELECT * FROM ud_t ORDER BY id;

-- Errors leave the table unchanged.
UPDATE ud_t SET a = 'x';
UPDATE ud_t SET a = true;
UPDATE ud_t SET a = 1 / (id - 101);
UPDATE ud_t SET a = 2147483647 + id;
UPDATE ud_t SET nope = 1;
UPDATE ud_t SET a = nope;
UPDATE ud_t SET a = 1, a = 2;
UPDATE ud_t SET a = 1 WHERE 1;
UPDATE ud_nope SET a = 1;
SELECT * FROM ud_t ORDER BY id;

DELETE FROM ud_t WHERE id = 101;
DELETE FROM ud_t WHERE id = 101;
DELETE FROM ud_t WHERE s = 'Z!';
SELECT * FROM ud_t ORDER BY id;
DELETE FROM ud_t WHERE NULL;
DELETE FROM ud_t WHERE nope = 1;
DELETE FROM ud_t WHERE 1 / (id - 102) = 1;
DELETE FROM ud_nope;
DELETE FROM ud_t;
SELECT * FROM ud_t;
DELETE FROM ud_t;
INSERT INTO ud_t VALUES (1, 1, 1, 'again');
SELECT * FROM ud_t;

DROP TABLE ud_t;
