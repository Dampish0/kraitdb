-- setup
DROP TABLE IF EXISTS m_srf;

SET TIME ZONE 'UTC';
CREATE TABLE m_srf(b jsonb);
INSERT INTO m_srf VALUES ('[1,2,null]'),('[3]');
UPDATE m_srf SET b=b||'[4]';
SELECT b,e.v,e.i FROM m_srf,jsonb_array_elements_text(b) WITH ORDINALITY AS e(v,i) ORDER BY b,e.i;
SELECT * FROM jsonb_each('{"a":1,"b":true}') ORDER BY key;
SELECT * FROM json_each_text('{"a":1,"b":null}') ORDER BY key;
SELECT * FROM json_object_keys('{"a":1,"b":2}') AS k ORDER BY k;
SELECT * FROM generate_series(3,1,-1) AS g(i) ORDER BY i;
SELECT * FROM generate_series(1.0,2.0,0.5) AS g ORDER BY g;
SELECT * FROM generate_series(timestamp '2024-02-28',timestamp '2024-03-01',interval '1 day') AS g ORDER BY g;
SELECT * FROM unnest(ARRAY['c d','a',NULL]) AS t(v) ORDER BY v;
SELECT * FROM generate_series(1,2,0);
SELECT e.v FROM m_srf CROSS JOIN LATERAL jsonb_array_elements(b) AS e(v) ORDER BY e.v;
DROP TABLE m_srf;
