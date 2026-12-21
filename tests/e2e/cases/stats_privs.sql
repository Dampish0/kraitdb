-- pg_statistic is superuser-only; pg_stats hides columns the role cannot read and RLS tables.
-- setup
DROP TABLE IF EXISTS sp_t;
-- setup
DROP TABLE IF EXISTS sp_rls;
-- setup
DROP ROLE IF EXISTS sp_u;
CREATE ROLE sp_u;
CREATE TABLE sp_t (a int, b text, c int);
INSERT INTO sp_t SELECT g, 'secret' || (g % 3), g % 5 FROM generate_series(1, 50) g;
ANALYZE sp_t;
CREATE TABLE sp_rls (a int, b text);
INSERT INTO sp_rls SELECT g, 'r' || g FROM generate_series(1, 20) g;
ANALYZE sp_rls;
GRANT SELECT ON sp_t, sp_rls TO sp_u;
SELECT count(*) FROM pg_statistic WHERE starelid = 'sp_t'::regclass;
SELECT count(*) FROM pg_stats WHERE tablename = 'sp_t';
SET ROLE sp_u;
SELECT count(*) FROM pg_statistic WHERE starelid = 'sp_t'::regclass;
SELECT stavalues1 FROM pg_statistic;
SELECT count(*) FROM pg_stats WHERE tablename = 'sp_t';
SELECT attname FROM pg_stats WHERE tablename = 'sp_t' ORDER BY attname;
RESET ROLE;
REVOKE SELECT ON sp_t FROM sp_u;
GRANT SELECT (a, c) ON sp_t TO sp_u;
SET ROLE sp_u;
SELECT attname FROM pg_stats WHERE tablename = 'sp_t' ORDER BY attname;
SELECT count(*) FROM pg_stats WHERE tablename = 'sp_t' AND attname = 'b';
RESET ROLE;
REVOKE SELECT (a, c) ON sp_t FROM sp_u;
SET ROLE sp_u;
SELECT count(*) FROM pg_stats WHERE tablename = 'sp_t';
RESET ROLE;
ALTER TABLE sp_rls ENABLE ROW LEVEL SECURITY;
SELECT count(*) FROM pg_stats WHERE tablename = 'sp_rls';
SET ROLE sp_u;
SELECT count(*) FROM pg_stats WHERE tablename = 'sp_rls';
RESET ROLE;
ALTER TABLE sp_rls DISABLE ROW LEVEL SECURITY;
SET ROLE sp_u;
SELECT count(*) FROM pg_stats WHERE tablename = 'sp_rls';
RESET ROLE;
DROP TABLE sp_t;
DROP TABLE sp_rls;
DROP ROLE sp_u;
