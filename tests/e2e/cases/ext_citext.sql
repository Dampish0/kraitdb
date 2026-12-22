-- citext: a type whose comparisons ignore case.
-- setup
DROP TABLE IF EXISTS ci_t CASCADE;
-- setup
DROP TABLE IF EXISTS ci_u CASCADE;
-- setup
DROP EXTENSION IF EXISTS citext CASCADE;
CREATE TABLE ci_t (a citext);
SELECT 'x'::citext;
CREATE EXTENSION citext;
SELECT extname, extversion FROM pg_extension WHERE extname = 'citext';
SELECT typname, typtype, typcategory, typlen FROM pg_type WHERE typname IN ('citext', '_citext') ORDER BY typname;
SELECT format_type('citext'::regtype, NULL), format_type('citext[]'::regtype, NULL);
SELECT opcname, amname, opcdefault FROM pg_opclass c JOIN pg_am a ON a.oid = c.opcmethod WHERE opcname = 'citext_ops' ORDER BY amname;
CREATE TABLE ci_t (id int PRIMARY KEY, a citext, tags citext[]);
CREATE UNIQUE INDEX ci_t_a ON ci_t (a);
INSERT INTO ci_t VALUES (1, 'Hello', '{One,two}'), (2, 'World', '{THREE}'), (3, 'apple', NULL), (4, 'Banana', '{}');
INSERT INTO ci_t VALUES (5, 'HELLO', NULL);
INSERT INTO ci_t VALUES (5, 'hELLo', NULL) ON CONFLICT (a) DO UPDATE SET a = excluded.a RETURNING id, a::text;
-- An extension type's OID differs between servers, so results are cast.
SELECT id, a::text, tags::text[] FROM ci_t ORDER BY a;
SELECT id FROM ci_t WHERE a = 'WORLD';
SELECT id FROM ci_t WHERE a > 'APPLE' ORDER BY a DESC;
SELECT a = 'HELLO', a = 'HELLO'::text, a = 'HELLO'::varchar, a = 'HELLO'::citext, a <> 'hello' FROM ci_t WHERE id = 1;
SELECT a LIKE 'h%', a ILIKE 'H%', a NOT LIKE '%ELL%', a ~ '^h', a ~* '^H', a !~ 'ELL' FROM ci_t WHERE id = 1;
SELECT a::text = 'hello', upper(a), lower(a), length(a), substr(a, 2, 3), a || '!', pg_typeof(a || '!'), pg_typeof(lower(a)) FROM ci_t WHERE id = 1;
SELECT pg_typeof(coalesce(a, 'x')), pg_typeof(coalesce(a, 'x'::text)), pg_typeof(CASE WHEN true THEN a ELSE 'q'::text END), pg_typeof(max(a)) FROM ci_t GROUP BY a ORDER BY a LIMIT 1;
SELECT replace(a, 'h', 'J'), strpos(a, 'h'), split_part(a, 'L', 1), translate(a, 'h', 'j'), position('L' in a) FROM ci_t WHERE id = 1;
SELECT regexp_replace(a, 'h', 'J'), regexp_match(a, 'h'), regexp_split_to_array(a, 'L'), starts_with(a, 'h') FROM ci_t WHERE id = 1;
SELECT a = ANY (ARRAY['HELLO']), a IN ('x', 'HELLO'), a BETWEEN 'h' AND 'i' FROM ci_t WHERE id = 1;
SELECT max(a)::text, min(a)::text, count(DISTINCT a) FROM ci_t;
SELECT string_agg(a::text, ',' ORDER BY a) FROM (VALUES ('b'::citext), ('A'), ('C'), ('d')) v(a);
SELECT lower(a), count(*) FROM (VALUES ('A'::citext), ('a'), ('b'), ('B'), ('b')) v(a) GROUP BY a ORDER BY a;
SELECT count(*) FROM (SELECT DISTINCT a FROM (VALUES ('A'::citext), ('a'), ('b')) v(a)) d;
SELECT count(*) FROM (SELECT a FROM ci_t UNION SELECT 'HELLO'::citext) u;
SELECT tags @> '{ONE}', array_position(tags, 'TWO'), tags = '{one,TWO}', tags[1] = 'ONE' FROM ci_t WHERE id = 1;
SELECT array_agg(a ORDER BY a)::text[] FROM ci_t;
SELECT 'ß'::citext = 'SS', 'É'::citext = 'é', 'abc'::citext < 'ABD';
SELECT 'true'::citext::boolean, 1::int::citext::text, '42'::citext::int + 1, 'x  '::citext::char(4), pg_typeof('a'::citext::varchar);
SELECT a = 1 FROM ci_t;
SELECT json_build_object('k', a), to_json(tags), format('%s/%I', a, a), concat(a, 1) FROM ci_t WHERE id = 1;
CREATE TABLE ci_u (name citext PRIMARY KEY, n int);
INSERT INTO ci_u VALUES ('Alice', 1), ('bob', 2);
INSERT INTO ci_u VALUES ('ALICE', 3);
SELECT t.a::text, u.n FROM (VALUES ('ALICE'::citext), ('Bob')) t(a) JOIN ci_u u ON u.name = t.a ORDER BY t.a;
SELECT n FROM ci_u WHERE name = 'aLiCe';
UPDATE ci_u SET name = 'ALICE' WHERE name = 'alice';
SELECT name::text FROM ci_u ORDER BY name;
ALTER TABLE ci_u ADD CONSTRAINT ci_u_n CHECK (name <> 'root');
INSERT INTO ci_u VALUES ('ROOT', 9);
CREATE INDEX ci_u_hash ON ci_u USING hash (name);
SELECT pg_get_indexdef('ci_u_hash'::regclass), pg_get_indexdef('ci_t_a'::regclass);
DROP EXTENSION citext;
DROP TABLE ci_t;
DROP TABLE ci_u;
DROP EXTENSION citext;
SELECT 'x'::citext;
SELECT count(*) FROM pg_type WHERE typname = 'citext';
