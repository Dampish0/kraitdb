-- setup
DROP TABLE IF EXISTS m_setting;

SET TIME ZONE 'UTC';
CREATE TABLE m_setting(d date);
INSERT INTO m_setting VALUES ('2024-05-01');
SET DateStyle TO 'ISO, MDY';
SHOW DateStyle;
SET IntervalStyle TO postgres;
SHOW IntervalStyle;
SET statement_timeout='2s';
SHOW statement_timeout;
RESET statement_timeout;
SHOW statement_timeout;
SET search_path TO public;
SHOW search_path;
SET application_name='types';
SHOW application_name;
UPDATE m_setting SET d=d+1;
SELECT d FROM m_setting ORDER BY d;
SHOW unknown_setting;
DROP TABLE m_setting;
