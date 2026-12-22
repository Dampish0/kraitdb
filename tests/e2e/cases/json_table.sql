-- JSON_TABLE.
SELECT * FROM json_table(jsonb '[{"a":1,"b":"x","n":[1,2],"m":[3]},{"a":2}]', '$[*]' COLUMNS (id FOR ORDINALITY, a int,
    b text PATH '$.b', ex boolean EXISTS PATH '$.b', exi int EXISTS PATH '$.b', j jsonb PATH '$',
    NESTED PATH '$.n[*]' COLUMNS (nid FOR ORDINALITY, n int PATH '$'), NESTED '$.m[*]' COLUMNS (m int PATH '$')));
SELECT * FROM json_table(jsonb '[{"n":[{"k":[1,2]},{"k":[]}]}]', '$[*]' COLUMNS (NESTED '$.n[*]' COLUMNS (i FOR ORDINALITY, NESTED '$.k[*]' COLUMNS (k int PATH '$')), z FOR ORDINALITY));
SELECT * FROM json_table(jsonb '1', '$' COLUMNS (a int PATH 'strict $.x'));
SELECT * FROM json_table(jsonb '1', '$' COLUMNS (a int PATH 'strict $.x') ERROR ON ERROR);
SELECT * FROM json_table(jsonb '1', '$' COLUMNS (a int PATH 'strict $.x' ERROR ON ERROR));
SELECT * FROM json_table(jsonb '1', 'strict $.x' COLUMNS (a int PATH '$'));
SELECT * FROM json_table(jsonb '1', 'strict $.x' COLUMNS (a int PATH '$') ERROR ON ERROR);
SELECT * FROM json_table(jsonb '{}', '$.x' COLUMNS (a int PATH '$') ERROR ON ERROR);
SELECT * FROM json_table(jsonb '{}', '$' COLUMNS (a int, b int DEFAULT 5 ON EMPTY, c int ERROR ON EMPTY));
SELECT * FROM json_table(jsonb '{}', '$' COLUMNS (a int, b int DEFAULT 5 ON EMPTY));
SELECT * FROM json_table(jsonb '{"a":[1,2], "s":"q"}', '$' COLUMNS (a jsonb, a2 int[] PATH '$.a', s text FORMAT JSON,
    s2 text PATH '$.s', s3 jsonb PATH '$.s' OMIT QUOTES, w jsonb PATH '$.a[*]' WITH WRAPPER, x int PATH '$.a'));
SELECT * FROM json_table(jsonb '[1]', '$[*]' AS root COLUMNS (a int PATH '$', NESTED PATH '$' AS p1 COLUMNS (b int PATH '$')));
SELECT * FROM json_table(NULL::jsonb, '$' COLUMNS (a int PATH '$'));
SELECT * FROM json_table('[1,2]', '$[*] ? (@ > $v)' PASSING 1 AS v COLUMNS (a int PATH '$')) t;
SELECT t.i, j.* FROM (VALUES (jsonb '[1,2]', 1), ('[]', 2)) t(d, i), json_table(t.d, '$[*]' COLUMNS (v int PATH '$')) j;
SELECT t.i, j.v FROM (VALUES (jsonb '[1,2]', 1), ('[]', 2)) t(d, i) LEFT JOIN LATERAL json_table(t.d, '$[*]' COLUMNS (v int PATH '$')) j ON true ORDER BY 1, 2;
SELECT * FROM json_table(jsonb '[1,2]', '$[*]' COLUMNS (v int PATH '$')) AS t(renamed);
SELECT json_table FROM json_table(jsonb '1', '$' COLUMNS (a int PATH '$'));
SELECT * FROM json_table(jsonb '1', '$' COLUMNS (a int, a text));
SELECT * FROM json_table(jsonb '1', '$' COLUMNS (a int PATH '$', NESTED PATH '$' COLUMNS (a int PATH '$')));
SELECT * FROM json_table(jsonb '1', '$'||'.a' COLUMNS (a int PATH '$'));
SELECT * FROM json_table(jsonb '1', '$' COLUMNS (a int PATH '$' EMPTY ARRAY ON ERROR));
SELECT * FROM json_table(jsonb '1', '$' COLUMNS (a int) NULL ON ERROR);
SELECT * FROM json_table(jsonb '1', '$.a.' COLUMNS (a int));
SELECT * FROM json_table(1, '$' COLUMNS (a int));
SELECT * FROM json_table(jsonb '1', '$');
SELECT * FROM json_table(jsonb '1', '$' COLUMNS ());
SELECT * FROM json_table(jsonb '1', '$' COLUMNS (a nosuch));
SELECT * FROM json_table(jsonb '1', '$' COLUMNS (NESTED '$' COLUMNS (NESTED '$' COLUMNS (NESTED '$' COLUMNS (NESTED '$' COLUMNS (NESTED '$' COLUMNS (NESTED '$' COLUMNS (NESTED '$' COLUMNS (NESTED '$' COLUMNS (NESTED '$' COLUMNS (NESTED '$' COLUMNS (NESTED '$' COLUMNS (NESTED '$' COLUMNS (NESTED '$' COLUMNS (NESTED '$' COLUMNS (NESTED '$' COLUMNS (NESTED '$' COLUMNS (NESTED '$' COLUMNS (NESTED '$' COLUMNS (NESTED '$' COLUMNS (NESTED '$' COLUMNS (NESTED '$' COLUMNS (NESTED '$' COLUMNS (NESTED '$' COLUMNS (NESTED '$' COLUMNS (NESTED '$' COLUMNS (NESTED '$' COLUMNS (NESTED '$' COLUMNS (NESTED '$' COLUMNS (NESTED '$' COLUMNS (NESTED '$' COLUMNS (NESTED '$' COLUMNS (NESTED '$' COLUMNS (NESTED '$' COLUMNS (NESTED '$' COLUMNS (NESTED '$' COLUMNS (NESTED '$' COLUMNS (NESTED '$' COLUMNS (NESTED '$' COLUMNS (NESTED '$' COLUMNS (NESTED '$' COLUMNS (NESTED '$' COLUMNS (NESTED '$' COLUMNS (NESTED '$' COLUMNS (NESTED '$' COLUMNS (NESTED '$' COLUMNS (NESTED '$' COLUMNS (NESTED '$' COLUMNS (NESTED '$' COLUMNS (NESTED '$' COLUMNS (NESTED '$' COLUMNS (a int))))))))))))))))))))))))))))))))))))))))))))))))))));
-- Stored definitions.
CREATE TABLE jt_t (d jsonb);
INSERT INTO jt_t VALUES ('[{"a":1},{"a":2}]');
CREATE VIEW jt_v AS SELECT j.* FROM jt_t t, json_table(t.d, '$[*]' COLUMNS (id FOR ORDINALITY, a int, b int DEFAULT 9 ON EMPTY)) j;
CREATE FUNCTION jt_f(jsonb) RETURNS bigint LANGUAGE sql AS 'SELECT count(*) FROM json_table($1, ''$[*]'' COLUMNS (a int PATH ''$''))';
ALTER TABLE jt_t RENAME d TO doc;
SELECT * FROM jt_v ORDER BY id;
SELECT jt_f('[1,2,3]');
DROP VIEW jt_v;
DROP TABLE jt_t;
DROP FUNCTION jt_f(jsonb);
