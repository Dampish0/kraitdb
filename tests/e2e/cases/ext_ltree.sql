-- The ltree extension: values, patterns, operators and functions.
DROP TABLE IF EXISTS lt_paths, lt_stored;
DROP VIEW IF EXISTS lt_view;
DROP EXTENSION IF EXISTS ltree CASCADE;
SELECT 'a'::ltree;
CREATE EXTENSION ltree;
CREATE EXTENSION IF NOT EXISTS ltree;
SELECT typname, typtype, typcategory, typlen FROM pg_type WHERE typname IN ('ltree','_ltree','lquery','_lquery','ltxtquery','_ltxtquery') ORDER BY typname::text COLLATE "C";
SELECT extname, extversion FROM pg_extension WHERE extname = 'ltree';
SELECT default_version, comment FROM pg_available_extensions WHERE name = 'ltree';

-- paths
SELECT ''::ltree::text, 'a.b-c_d.9'::ltree::text, nlevel(''), nlevel('a.b.c');
SELECT '.'::ltree;
SELECT 'a.'::ltree;
SELECT '.a'::ltree;
SELECT 'a..b'::ltree;
SELECT 'ab cd'::ltree;
SELECT 'a.b!'::ltree;
SELECT (repeat('x',1001))::ltree;
SELECT nlevel(repeat('x',1000)::ltree), nlevel((repeat('a.',65534)||'a')::ltree);
SELECT nlevel((repeat('a.',65535)||'a')::ltree);
SELECT '{a.b,c}'::ltree[]::text, ARRAY['a'::ltree, NULL]::text, pg_typeof('{a}'::ltree[])::text;

-- patterns
SELECT '*'::lquery::text, '*{1}'::lquery::text, '*{1,}'::lquery::text, '*{,2}'::lquery::text, '*{1,2}'::lquery::text, '*{0,}'::lquery::text;
SELECT 'a{,}'::lquery::text, 'a{1,1}'::lquery::text, 'a@*%'::lquery::text, '!a@|b*{2}'::lquery::text, 'a{1}.!b|c{,3}.*{2}'::lquery::text;
SELECT ''::lquery;
SELECT 'a|!b'::lquery;
SELECT '!*'::lquery;
SELECT '!a|'::lquery;
SELECT 'a.!'::lquery;
SELECT '**'::lquery;
SELECT 'a{2,1}'::lquery;
SELECT '*{65536}'::lquery;
SELECT 'a{1,65536}'::lquery;
SELECT '*{}'::lquery;
SELECT '*{1'::lquery;
SELECT 'a@b'::lquery;
SELECT 'a{1}b'::lquery;
SELECT ('a.'||repeat('x',1001))::lquery;
SELECT (repeat('a.',65535)||'a')::lquery;

-- searches
SELECT 'a & b | c'::ltxtquery::text, 'a&(b|c)&!d'::ltxtquery::text, 'a|b|c'::ltxtquery::text, 'a|(b|c)'::ltxtquery::text;
SELECT '!!a'::ltxtquery::text, '!(a&b)'::ltxtquery::text, 'a@*%'::ltxtquery::text, '((a))'::ltxtquery::text;
SELECT ''::ltxtquery;
SELECT 'a b'::ltxtquery;
SELECT 'a&'::ltxtquery;
SELECT '()'::ltxtquery;
SELECT '(a'::ltxtquery;
SELECT 'a@b'::ltxtquery;
SELECT repeat('x',256)::ltxtquery;
SELECT (repeat('!',33)||'a')::ltxtquery;
SELECT (repeat('abcdefghij|',5959)||'a')::ltxtquery;

-- matching
SELECT 'a.b.c'::ltree ~ 'a.*', 'a.b.c'::ltree ~ '*.c', 'a.b.c'::ltree ~ '*.b.*', 'a.b.c'::ltree ~ 'a.b', 'a.b.c'::ltree ~ '*{3}', 'a.b.c'::ltree ~ '*{2}';
SELECT ''::ltree ~ '*', ''::ltree ~ 'a{0}', ''::ltree ~ '!a', 'a.a.b'::ltree ~ 'a{2}.b', 'b'::ltree ~ 'a{,}.b', 'x.a'::ltree ~ '!a{2}';
SELECT 'b.c'::ltree ~ '!a.!b', 'b'::ltree ~ '!a|b', 'a.c'::ltree ~ 'a.!b{0,}.c', 'a.c'::ltree ~ 'a.!b.c', 'ab'::ltree ~ 'a*', 'AB'::ltree ~ 'ab', 'ABc'::ltree ~ 'ab@*';
SELECT 'foo_bar_baz'::ltree ~ 'foo_bar%', 'foo_barbaz'::ltree ~ 'foo_bar%', 'foo1_bar2_baz'::ltree ~ 'foo_bar%*', 'baz_bar_foo'::ltree ~ 'foo_bar%', 'a'::ltree ~ '_a%', 'abc'::ltree ~ 'a_%';
SELECT 'b_a.c'::ltree @ 'a%&c', 'ab.cd'::ltree @ 'a*', 'ab.cd'::ltree @ 'a', 'a.b'::ltree @ 'a&!b', ''::ltree @ '!a', 'a'::ltree @ '(x|a)&!(y)';
SELECT 'a.*'::lquery ~ 'a.b'::ltree, 'b'::ltxtquery @ 'a.b'::ltree;

-- containment, comparison and concatenation
SELECT 'a'::ltree @> 'a.b', 'a.b'::ltree @> 'a', 'a.b'::ltree <@ 'a', 'a.b'::ltree @> 'a.b', 'a.b'::ltree = 'a.b', 'a.b'::ltree <> 'a.c';
SELECT 'a'::ltree < 'a.a', 'a.b'::ltree > 'a-b', 'A'::ltree <= 'a', ''::ltree >= '0';
SELECT string_agg(x::text, ' ' ORDER BY x) FROM unnest('{b,a.b,a,a-b,a_b,A,aa,1,a.a,"",a.B,ab}'::ltree[]) x;
SELECT ('a'::ltree || 'b')::text, ('a'::ltree || 'b'::text)::text, ('x'::text || 'a'::ltree)::text, ('a' || 'b'::ltree)::text, (''::ltree || 'a'::ltree)::text;
SELECT 'a'::ltree || 'b c'::text;
SELECT 'a'::ltree @> 'a'::text;
SELECT 'a'::ltree ~ 'a'::text;
SELECT 'a'::lquery = 'a'::lquery;

-- arrays
SELECT '{a.b,c}'::ltree[] @> 'a.b.c', '{a.b,c}'::ltree[] <@ 'a', 'a'::ltree @> '{a.b,c}'::ltree[], 'a.b'::ltree <@ '{x,a}'::ltree[];
SELECT '{a.b,c}'::ltree[] ~ 'a.*', 'a.*'::lquery ~ '{a.b,c}'::ltree[], '{a.b,c}'::ltree[] @ 'c', 'c'::ltxtquery @ '{a.b,c}'::ltree[];
SELECT 'a.b'::ltree ? '{x,a.*}', '{x,a.*}'::lquery[] ? 'a.b'::ltree, '{a.b,c}'::ltree[] ? '{x,c}'::lquery[], '{x}'::lquery[] ? '{a.b,c}'::ltree[], 'a'::ltree ? '{}'::lquery[];
SELECT ('{x,a,a.b}'::ltree[] ?@> 'a.b.c')::text, ('{x,a.b.c,a}'::ltree[] ?<@ 'a')::text, ('{x,a.b,a.c}'::ltree[] ?~ 'a.*')::text, ('{x,a.b}'::ltree[] ?@ 'b')::text, ('{x}'::ltree[] ?@> 'a') IS NULL;
SELECT ARRAY['a',NULL]::ltree[] @> 'a'::ltree;
SELECT '{{a},{b}}'::ltree[] @> 'a'::ltree;
SELECT 'a'::ltree ? ARRAY['a',NULL]::lquery[];
SELECT '{}'::ltree[] @> 'a'::ltree, '{}'::ltree[] ~ 'a';
SELECT 'a'::ltree ^@> 'a.b', 'a.b'::ltree ^<@ 'a', 'a.b'::ltree ^~ 'a.*', 'a'::ltree ^? '{a}', 'a'::ltree ^@ 'a';

-- functions
SELECT subltree('a.b.c.d',1,2)::text, subltree('a.b.c',0,100)::text;
SELECT subltree('a.b.c',3,4);
SELECT subltree('',0,0);
SELECT subpath('a.b.c.d',1,2)::text, subpath('a.b.c.d',-2)::text, subpath('a.b.c.d',1,-1)::text, subpath('a.b.c.d',-5)::text, subpath('a.b.c.d',-6)::text, subpath('a.b.c.d',1,0)::text, subpath('a.b.c.d',0,-4)::text;
SELECT subpath('a.b.c.d',4);
SELECT subpath('a.b.c.d',-9);
SELECT subpath('a.b.c.d',2,-3);
SELECT subpath('a.b.c.d',1,2147483647);
SELECT index('0.1.2.3.5.4.5.6.8.5.6.8','5.6'), index('0.1.2.3.5.4.5.6.8.5.6.8','5.6',-4), index('a.b','x'), index('a.b',''), index('a.b.a','a',1), index('a.b.a','a',-10), index('a.b.a','a',10), index('a','a.b');
SELECT ltree2text('a.b'), text2ltree('a.b')::text;
SELECT text2ltree('a b');
SELECT lca('1.2.3','1.2.3.4.5.6')::text, lca('1.2.3','1.2.3')::text, lca('1.2','1.3','2')::text, lca(ARRAY['1.2.3'::ltree,'1.2.3.4'])::text, lca('a','') IS NULL, lca('a','b') IS NULL, lca('{}'::ltree[]) IS NULL;
SELECT lca(ARRAY['a',NULL]::ltree[]);
SELECT hash_ltree(''), hash_ltree('a'), hash_ltree('Top.Child1.x-y_z'), hash_ltree_extended('a.b',0), hash_ltree_extended('a.b',42);
SELECT nlevel(NULL), ('a'::ltree || NULL::ltree) IS NULL, ('a'::ltree ~ NULL) IS NULL;

-- tables, stored expressions and casts
CREATE TABLE lt_paths (id int PRIMARY KEY, path ltree DEFAULT 'top', query lquery, search ltxtquery, list ltree[], CHECK (path <@ 'top'));
INSERT INTO lt_paths VALUES (1, 'top.a.b', '*.a.*', 'a & !c', '{top,top.a}');
INSERT INTO lt_paths (id) VALUES (2);
INSERT INTO lt_paths (id, path) VALUES (3, 'other');
SELECT id, path::text, query::text, search::text, list::text FROM lt_paths ORDER BY id;
SELECT format_type(atttypid, atttypmod) FROM pg_attribute WHERE attrelid = 'lt_paths'::regclass AND attnum > 0 ORDER BY attnum;
CREATE VIEW lt_view AS SELECT id, subpath(path, 0, 1) AS head, path ~ 'top.*' AS under FROM lt_paths WHERE path <@ 'top';
SELECT id, head::text, under FROM lt_view ORDER BY id;
SELECT path::text, count(*) FROM lt_paths GROUP BY path ORDER BY path;
SELECT DISTINCT 'a'::ltree::text FROM generate_series(1,3);
SELECT p.id, q.id FROM lt_paths p JOIN lt_paths q ON p.path @> q.path ORDER BY 1, 2;
SELECT 'a.b'::text::ltree::text, 'a.b'::varchar::ltree::text, '{a,b.c}'::text::ltree[]::text, '{a,b}'::text[]::ltree[]::text;
DROP EXTENSION ltree;
DROP VIEW lt_view;
DROP TABLE lt_paths;
CREATE SCHEMA lt_space;
ALTER EXTENSION ltree SET SCHEMA lt_space;
SELECT 'a'::ltree;
SELECT 'a'::lt_space.ltree::text;
ALTER EXTENSION ltree SET SCHEMA public;
DROP SCHEMA lt_space;
CREATE TABLE lt_stored (p ltree);
DROP EXTENSION ltree CASCADE;
SELECT count(*) FROM information_schema.columns WHERE table_name = 'lt_stored';
DROP TABLE lt_stored;
SELECT 'a'::ltree;
