-- setup
DROP TABLE IF EXISTS m_doc;

CREATE TABLE m_doc(j json,b jsonb);
INSERT INTO m_doc VALUES ('{ "a": 1, "b": [2,3] }','{"b":[2,3],"a":1}'),('null','null');
UPDATE m_doc SET b=b || '{"c":true}' WHERE b ? 'a';
SELECT j,j->'a',j->>'a',j#>'{b,0}',b,b#>>'{b,1}',b->'b'->-1 FROM m_doc ORDER BY b;
SELECT b @> '{"a":1}',b <@ '{}',b ?| ARRAY['a','b'],b ?& '{a,c}' FROM m_doc ORDER BY b;
SELECT b-'a', b#-'{b,0}',(b->'c')::boolean,(b->'a')::int,(b->'a')::numeric FROM m_doc WHERE b ? 'a';
SELECT '"abc"'::jsonb::int;
DROP TABLE m_doc;
