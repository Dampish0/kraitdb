-- Statistics, counters and extensions are per database: two copies of one
-- template share relation OIDs but never each other's statistics.
-- setup
DROP DATABASE IF EXISTS e2e_sdb_a WITH (FORCE);
-- setup
DROP DATABASE IF EXISTS e2e_sdb_b WITH (FORCE);
-- setup
DROP DATABASE IF EXISTS e2e_sdb_tpl WITH (FORCE);
CREATE DATABASE e2e_sdb_tpl;
-- connect e2e_sdb_tpl
CREATE EXTENSION btree_gist;
CREATE TABLE sdb_t (id int PRIMARY KEY, v int, s text);
INSERT INTO sdb_t SELECT g, g % 4, CASE WHEN g % 10 = 0 THEN NULL ELSE 'x' END FROM generate_series(1, 200) g;
ANALYZE sdb_t;
CREATE INDEX sdb_g ON sdb_t USING gist (v);
SELECT attname, null_frac, n_distinct FROM pg_stats WHERE tablename = 'sdb_t' ORDER BY attname;
-- connect rattledb
CREATE DATABASE e2e_sdb_a TEMPLATE e2e_sdb_tpl;
CREATE DATABASE e2e_sdb_b TEMPLATE e2e_sdb_tpl;
SELECT count(*) FROM pg_stats WHERE tablename = 'sdb_t';
-- connect e2e_sdb_a
SELECT extname, extversion FROM pg_extension ORDER BY extname;
SELECT attname, null_frac, n_distinct FROM pg_stats WHERE tablename = 'sdb_t' ORDER BY attname;
SELECT reltuples FROM pg_class WHERE relname = 'sdb_t';
SELECT n_tup_ins, n_live_tup, analyze_count FROM pg_stat_user_tables WHERE relname = 'sdb_t';
UPDATE sdb_t SET v = id, s = NULL WHERE id <= 100;
ANALYZE;
SELECT attname, null_frac, n_distinct FROM pg_stats WHERE tablename = 'sdb_t' ORDER BY attname;
SELECT count(*) FROM sdb_t WHERE v = 3;
SELECT pg_stat_force_next_flush();
SELECT n_tup_upd, analyze_count FROM pg_stat_user_tables WHERE relname = 'sdb_t';
-- connect e2e_sdb_b
SELECT attname, null_frac, n_distinct FROM pg_stats WHERE tablename = 'sdb_t' ORDER BY attname;
SELECT pg_stat_force_next_flush();
SELECT n_tup_upd, analyze_count FROM pg_stat_user_tables WHERE relname = 'sdb_t';
DROP EXTENSION btree_gist;
DROP INDEX sdb_g;
DROP EXTENSION btree_gist;
SELECT extname FROM pg_extension ORDER BY extname;
SELECT count(*) FROM pg_opclass WHERE opcname = 'gist_int4_ops';
CREATE INDEX sdb_g2 ON sdb_t USING gist (v);
CREATE INDEX sdb_g2 ON sdb_t USING gist (v gist_int4_ops);
-- connect e2e_sdb_a
SELECT extname FROM pg_extension ORDER BY extname;
SELECT count(*) FROM pg_opclass WHERE opcname = 'gist_int4_ops';
SELECT count(*) FROM sdb_t WHERE v = 3;
SELECT pg_stat_force_next_flush();
SELECT n_tup_upd, analyze_count FROM pg_stat_user_tables WHERE relname = 'sdb_t';
-- connect rattledb
DROP DATABASE e2e_sdb_a;
DROP DATABASE e2e_sdb_b;
DROP DATABASE e2e_sdb_tpl;
