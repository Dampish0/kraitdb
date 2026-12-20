-- setup
DROP TABLE IF EXISTS m_re;

CREATE TABLE m_re(s text);
INSERT INTO m_re VALUES ('ABC'),('abc'),('123');
UPDATE m_re SET s=lower(s) WHERE s ~ '^[A-Z]';
SELECT s,s ~ 'a',s ~* 'A',s !~ '[0-9]',s !~* 'B' FROM m_re ORDER BY s;
SELECT 'x' ~ '[';
DROP TABLE m_re;
