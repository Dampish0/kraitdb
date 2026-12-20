-- setup
DROP TABLE IF EXISTS m_regex;

CREATE TABLE m_regex(s text);
INSERT INTO m_regex VALUES ('abc123abc'),('xy42');
UPDATE m_regex SET s=regexp_replace(s,'[0-9]','0','g');
SELECT s,regexp_match(s,'([a-z]+)([0-9]+)'),regexp_split_to_array(s,'0+'),regexp_count(s,'0'),regexp_instr(s,'0'),regexp_like(s,'a'),regexp_substr(s,'0+'),substring(s FROM '([a-z]+)') FROM m_regex ORDER BY s;
SELECT regexp_match('abcd','(abc)(e)?'),regexp_split_to_array('a,b,c d',',');
SELECT * FROM regexp_matches('a1b2','([a-z])([0-9])','g') WITH ORDINALITY AS m(v,i) ORDER BY i;
SELECT * FROM regexp_split_to_table('aa bb',' ') AS s ORDER BY s;
SELECT regexp_count('abc','a',0);
SELECT regexp_matches('a1b2','([a-z])([0-9])','g');
DROP TABLE m_regex;
