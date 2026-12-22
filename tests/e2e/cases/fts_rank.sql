-- ts_rank, ts_rank_cd and ts_headline.
-- setup
DROP SCHEMA IF EXISTS w18_fts CASCADE;
-- setup
CREATE SCHEMA w18_fts;
SET search_path = w18_fts;
SELECT ts_rank('a:1 b:5', 'a&b'), ts_rank_cd('a:1 b:5', 'a&b'), ts_rank_cd('a:1 b:5 c:7 a:9', 'a&b', 1), ts_rank_cd('a:1 b:5', 'a&b', 63);
SELECT pg_typeof(ts_rank('a', 'a')), ts_rank(ARRAY[0.1,0.2,0.4,1], 'a', 'a'), ts_rank('{0.5,0.5,0.5,0.5}'::real[], 'a', 'a'), ts_rank(ARRAY[-1,-1,-1,-1]::real[], 'a:1A', 'a');
SELECT ts_rank('{1,1}', 'a', 'a');
SELECT ts_rank(ARRAY[1,1]::real[], 'a', 'a');
SELECT ts_rank(ARRAY[1,1,NULL,1]::real[], 'a', 'a');
SELECT ts_rank(ARRAY[1,1,1,2]::real[], 'a', 'a');
CREATE TABLE r (id int, v tsvector);
INSERT INTO r VALUES (1, 'a:1 b:2'), (2, 'a:1,3,5 b:100'), (3, 'a:1A b:2B c:3C d:4'), (4, 'a b'), (5, 'abc:1 abd:2 b:3'), (6, 'b:1 a:2 b:3 a:10 c:11 b:30'), (7, ''), (8, 'a:16000 b:1');
SELECT id, q, ts_rank(v, q::tsquery), ts_rank_cd(v, q::tsquery) FROM r, (VALUES ('a'), ('a & b'), ('a | b'), ('a | b | c'), ('a & b & c'), ('a <-> b'), ('a:A | b:BC'), ('ab:*'), ('a & !c'), ('x')) t(q) ORDER BY q, id;
SELECT id, m, ts_rank(v, 'a & b', m), ts_rank_cd(v, 'a & b', m) FROM r, (VALUES (1), (2), (4), (8), (16), (32), (3), (63)) t(m) WHERE id IN (3, 6) ORDER BY id, m;
SELECT id, ts_rank(v, 'a | c', 1), ts_rank_cd('{0.2,0.4,0.6,0.8}', v, 'a | c', 2) FROM r ORDER BY id;
CREATE TABLE h (d text);
INSERT INTO h VALUES ('The quick brown fox jumped over the lazy dog. The dog slept all day in the warm sun and did not care about foxes.');
SELECT ts_headline('english', d, to_tsquery('english', 'fox & dog')) FROM h;
SELECT ts_headline('english', d, to_tsquery('english', 'fox'), 'MaxFragments=2, MaxWords=7, MinWords=3, StartSel=<<, StopSel=>>') FROM h;
SELECT ts_headline('english', d, to_tsquery('english', 'sun'), 'MaxWords=8, MinWords=4') FROM h;
SELECT ts_headline('english', d, to_tsquery('english', 'quick <-> brown')) FROM h;
SELECT ts_headline('english', d, to_tsquery('english', 'slept | care'), 'MaxWords=10, MinWords=5, ShortWord=2') FROM h;
SELECT ts_headline('english', d, to_tsquery('english', 'absent'), 'MaxWords=8, MinWords=4') FROM h;
SELECT ts_headline(d, plainto_tsquery('dogs'), 'HighlightAll=true, StartSel="[ ", StopSel=" ]"') FROM h;
SELECT ts_headline(d, plainto_tsquery('dogs'), 'MaxFragments=3, MaxWords=5, MinWords=2, FragmentDelimiter=" / "') FROM h;
SELECT ts_headline('simple'::regconfig, 'a <b>bold</b> word and http://x.org/a with foo-bar here', 'bar | bold');
SELECT ts_headline('english', 'abc', 'abc', 'MaxWords=2, MinWords=3');
SELECT ts_headline('english', 'abc', 'abc', 'MinWords=0');
SELECT ts_headline('english', 'abc', 'abc', 'ShortWord=-1');
SELECT ts_headline('english', 'abc', 'abc', 'MaxFragments=-1');
SELECT ts_headline('english', 'abc', 'abc', 'Nope=1');
SELECT ts_headline('english', 'abc', 'abc', 'MaxWords');
SELECT ts_headline('', 'abc'), ts_headline('abc def', '');
SELECT ts_headline('english', 'abc def', '');
DROP SCHEMA w18_fts CASCADE;
