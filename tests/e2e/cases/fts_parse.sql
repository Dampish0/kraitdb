-- The default parser and the simple and english configurations.
-- setup
DROP SCHEMA IF EXISTS w18_fts CASCADE;
-- setup
CREATE SCHEMA w18_fts;
SET search_path = w18_fts;
SELECT * FROM ts_token_type('default');
SELECT * FROM ts_parse('default', 'The quick-brown fox_1 e-mail foo-bar-baz123 123abc abc123 x86-64 v1.2.3 1.2.3.4');
SELECT * FROM ts_parse('default', 'http://user@example.com:80/a/b.html?x=1&y=2#frag https://a.b.co.uk www.example.com/x me.you@mail-server.org /usr/local/lib ./rel/path ../up file.txt');
SELECT * FROM ts_parse('default', '1.5 -2 +3 3e10 -1.2E-5 007 4. .5 -.5 1,000 $12 50% a+b a<b>c <a href="x>y">link</a> <!-- c --> &nbsp; &#38; &#x1F; &bad don''t O''Neil');
SELECT * FROM ts_parse('default', 'Héllo wörld éàç-ünï Ünï1 日本語 テスト αβγ-δ привет мир');
SELECT * FROM ts_parse('default', E'tab\there\nnew...line -- dash - _under_ a--b c- -d e-1 1-e f-.g');
SELECT * FROM ts_parse('nope', 'x');
SELECT * FROM ts_debug('english', 'The cats sat on foo-bar 12 times! http://x.org/a me@x.org');
SELECT to_tsvector('english', 'The quick brown foxes jumped over the lazy dogs; foo-bar-baz123 http://example.com/a/b?x=1 me@x.org 1.5 -2 3e10 v1.2.3 ÉCOLE Straße &amp; <b>tag</b> /etc/passwd');
SELECT to_tsvector('simple', 'The Fat Cats'), to_tsvector('english'::regconfig, 'The Fat Cats'), to_tsvector('pg_catalog.english', 'The Fat Cats'), to_tsvector('The Fat Cats');
SELECT to_tsvector('english', ''), to_tsvector('english', 'the a of'), to_tsvector('english', NULL);
SELECT to_tsvector('english', 'generously communication arsenal skies dying news exceeding happiness relational conditional rationalize vietnamization predication operator feudalism decisiveness hopefulness callousness formaliti sensitiviti sensibiliti');
SELECT ts_lexize('english_stem', 'THE'), ts_lexize('english_stem', 'Running'), ts_lexize('simple', 'ÉCOLE'), ts_lexize('simple', 'The');
SELECT ts_lexize('nope', 'x');
SELECT to_tsvector('english', '{"a":"fat cats","b":["the rats",{"c":"sat"}],"d":5,"e":true}'::jsonb);
SELECT to_tsvector('english', '["a","b"]'::json), to_tsvector('simple', '["a b","c"]'::jsonb), to_tsvector('{"k":"Cats"}'::json), to_tsvector('"one"'::jsonb);
SELECT to_tsvector('simple', repeat('x', 3000));
SELECT to_tsvector('simple', string_agg('w', ' ')) FROM generate_series(1, 300);
SELECT length(to_tsvector('simple', string_agg('w' || g, ' ' ORDER BY g))) FROM generate_series(1, 17000) g;
DROP SCHEMA w18_fts CASCADE;
