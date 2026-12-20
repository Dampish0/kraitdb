-- setup
DROP TABLE IF EXISTS m_span;

CREATE TABLE m_span(i interval);
INSERT INTO m_span VALUES ('1 month'),('1 day 02:03:04.5');
UPDATE m_span SET i=i+interval '1 hour';
SELECT i,i*2,i/2,date '2024-01-31'+i,justify_interval(i) FROM m_span ORDER BY i;
SELECT make_interval(1,2,3,4,5,6,7.5),justify_hours(interval '26 hours'),justify_days(interval '35 days');
SELECT date_bin(interval '15 minutes',timestamp '2024-03-01 10:17',timestamp '2000-01-01');
SELECT interval '1 day'/0;
SET IntervalStyle = 'iso_8601';
SELECT i, i::text FROM m_span ORDER BY m_span.i;
SET IntervalStyle = 'sql_standard';
SELECT i FROM m_span ORDER BY i;
SET IntervalStyle = 'postgres_verbose';
SELECT i FROM m_span ORDER BY i;
RESET IntervalStyle;
SELECT make_interval(days => 4, hours => 2, secs => 0.5);
DROP TABLE m_span;
