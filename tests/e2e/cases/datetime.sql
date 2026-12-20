-- setup
DROP TABLE IF EXISTS m_date;

SET TIME ZONE 'UTC';
CREATE TABLE m_date(d date,t time,s timestamp,z timestamptz);
INSERT INTO m_date VALUES ('2024-02-29','12:34:56.123','2024-02-29 12:00','2024-02-29 12:00+02'),('2023-01-31','00:01','2023-01-31','2023-01-31 00:00+00');
UPDATE m_date SET s=d+t;
SELECT d,t,s,z,d+2,d-DATE '2000-01-01',s::date,z::timestamp FROM m_date ORDER BY m_date.s;
SELECT extract(year FROM d), date_part('hour',t),date_trunc('month',s),age(s,timestamp '2023-01-01'),to_char(s,'YYYY-MM-DD') FROM m_date ORDER BY d;
SELECT make_date(2001,2,3),make_time(1,2,3.5),make_timestamp(2000,1,1,0,0,1),make_timestamptz(2000,1,1,0,0,1,'UTC');
SELECT to_timestamp(0),to_date('20000101','YYYYMMDD'),to_timestamp('2000-01-01','YYYY-MM-DD'),isfinite('infinity'::date);
SELECT CURRENT_TIME::time=LOCALTIME, time with time zone '03:30:00+02';
SELECT now()=transaction_timestamp(),CURRENT_TIMESTAMP=now(),CURRENT_DATE=now()::date,LOCALTIMESTAMP=now()::timestamp,statement_timestamp()<=clock_timestamp();
BEGIN;
INSERT INTO m_date(z) VALUES (now());
SELECT z=now() FROM m_date WHERE d IS NULL;
ROLLBACK;
SELECT date '2024-02-30';
DROP TABLE m_date;
