-- SELECT: target lists, aliases, column names PostgreSQL derives, *,
-- qualified columns, SELECT without FROM.

-- setup
DROP TABLE IF EXISTS sel_t;
-- setup
DROP TABLE IF EXISTS sel_empty;

CREATE TABLE sel_t (id int, name text, score float8, active bool);
INSERT INTO sel_t VALUES (1, 'alice', 9.5, true), (2, 'bob', 7.25, false), (3, 'carol', NULL, true);
CREATE TABLE sel_empty (x int);

SELECT * FROM sel_t ORDER BY id;
SELECT name, id FROM sel_t ORDER BY id;
SELECT sel_t.id, sel_t.name FROM sel_t ORDER BY sel_t.id;
SELECT id AS ident, name AS "Name", id + 1 AS next FROM sel_t ORDER BY id;
SELECT id, id, id * 10 FROM sel_t ORDER BY id;
SELECT * FROM sel_empty;
SELECT x + 1 AS y FROM sel_empty;
SELECT 42 FROM sel_t ORDER BY id;

-- Derived column names.
SELECT 1;
SELECT 1 + 1;
SELECT 'abc';
SELECT NULL;
SELECT true, false;
SELECT -id FROM sel_t WHERE id = 1;
SELECT CAST(1 AS bigint), 1::int8, '1'::text, 2::integer, CAST(3 AS double precision);
SELECT 'x'::varchar, 'y'::varchar(3), 'z'::character varying;
SELECT upper(name), length(name), abs(id) FROM sel_t WHERE id = 1;
SELECT id IS NULL, name || '!' FROM sel_t WHERE id = 1;
SELECT name AS id FROM sel_t WHERE id = 2;

-- Literal types: integer literals are int4 if they fit, else int8.
SELECT 2147483647, 2147483648, 9223372036854775807, -2147483648, -2147483649, -9223372036854775808;
SELECT 0, 007, -0;

-- Strings: '' escapes, standard_conforming_strings (backslash is literal),
-- UTF-8.
SELECT 'it''s', '', 'a\b', 'tab	here', 'héllo wörld ✓', '"quoted"', 'pipe|bar', 'NULL';
SELECT 'multi
line';
-- Comments in the middle of a statement.
SELECT /* block comment */ 1 AS one -- line comment
, 2 AS two;
SELECT /* nested /* block */ comment */ 3 AS three;

-- A target list is optional in PostgreSQL.
SELECT;
SELECT FROM sel_t ORDER BY id;

DROP TABLE sel_t;
DROP TABLE sel_empty;
