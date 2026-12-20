-- setup
DROP TABLE IF EXISTS m_like;

CREATE TABLE m_like(s text);
INSERT INTO m_like VALUES ('a_b'),('acb'),('ABC');
UPDATE m_like SET s=lower(s) WHERE s ILIKE 'a%';
SELECT s,s LIKE 'a!_b' ESCAPE '!',s SIMILAR TO 'a(b|c)%',s NOT SIMILAR TO '%c' FROM m_like ORDER BY s;
SELECT substring('foobar' SIMILAR '%#"oba#"%' ESCAPE '#');
SELECT 'a' LIKE 'x' ESCAPE 'ab';
DROP TABLE m_like;
