-- setup
DROP TABLE IF EXISTS m_path;

CREATE TABLE m_path(b jsonb,p jsonpath);
INSERT INTO m_path VALUES ('{"a":[1,2,3]}','$.a[*]'),('{"a":[0]}','$.a[*]');
UPDATE m_path SET b=jsonb_set(b,'{a,0}','2');
SELECT b,p,b @? '$.a[*] ? (@ > 2)', b @@ '$.a[0] == 2',jsonb_path_query_first(b,p),jsonb_path_query_array(b,p) FROM m_path ORDER BY b;
SELECT jsonb_path_exists('{"a":1}','$.a'),jsonb_path_match('{"a":1}','$.a == 1');
SELECT * FROM jsonb_path_query('[1,2]','$[*]') WITH ORDINALITY AS q(v,i) ORDER BY i;
SELECT jsonb_path_exists('{}','$missing');
DROP TABLE m_path;
