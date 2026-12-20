-- setup
DROP TABLE IF EXISTS m_builder;

CREATE TABLE m_builder(id int,b jsonb);
INSERT INTO m_builder VALUES (1,jsonb_build_object('a',1,'b',NULL)),(2,jsonb_build_array(1,true,NULL,'x'));
UPDATE m_builder SET b=jsonb_strip_nulls(b);
SELECT jsonb_typeof(b),jsonb_pretty(b),jsonb_set(b,'{a}','2') FROM m_builder WHERE id=1 ORDER BY b;
SELECT jsonb_insert(b,'{0}','5'),jsonb_array_length(b) FROM m_builder WHERE id=2;
SELECT json_agg(b),jsonb_agg(b),json_object_agg(id,b),jsonb_object_agg(id,b) FROM m_builder;
SELECT json_build_array(1,'x',NULL),json_build_object('a',true),jsonb_object('{a,b}'),to_jsonb(42);
SELECT jsonb_array_length('{}');
DROP TABLE m_builder;
