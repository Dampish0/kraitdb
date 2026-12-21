-- ANALYZE details: null fraction rounding, small targets, column type changes, materialized views, temp tables.
-- setup
DROP TABLE IF EXISTS sm_n;
-- setup
DROP TABLE IF EXISTS sm_ty;
-- setup
DROP TABLE IF EXISTS sm_tg;
-- setup
DROP MATERIALIZED VIEW IF EXISTS sm_mv;
-- setup
DROP TABLE IF EXISTS sm_base;
CREATE TABLE sm_n (a int);
INSERT INTO sm_n VALUES (NULL), (1), (2);
ANALYZE sm_n;
SELECT null_frac, n_distinct, most_common_vals, histogram_bounds FROM pg_stats WHERE tablename = 'sm_n';
INSERT INTO sm_n SELECT NULL FROM generate_series(1, 4);
INSERT INTO sm_n SELECT g % 3 FROM generate_series(1, 6) g;
ANALYZE sm_n;
SELECT null_frac, n_distinct, most_common_vals, most_common_freqs FROM pg_stats WHERE tablename = 'sm_n';
CREATE TABLE sm_tg (a int);
INSERT INTO sm_tg SELECT g % 20 FROM generate_series(1, 400) g;
ALTER TABLE sm_tg ALTER COLUMN a SET STATISTICS 7;
ANALYZE sm_tg;
SELECT n_distinct, array_length(most_common_vals::text::int[], 1) AS mcv, array_length(most_common_freqs, 1) AS freqs, histogram_bounds IS NULL AS no_hist FROM pg_stats WHERE tablename = 'sm_tg';
ALTER TABLE sm_tg ALTER COLUMN a SET STATISTICS -1;
ANALYZE sm_tg;
SELECT n_distinct, array_length(most_common_vals::text::int[], 1) AS mcv FROM pg_stats WHERE tablename = 'sm_tg';
CREATE TABLE sm_ty (a int, b int);
INSERT INTO sm_ty SELECT g, g % 4 FROM generate_series(1, 30) g;
ANALYZE sm_ty;
SELECT attname, n_distinct FROM pg_stats WHERE tablename = 'sm_ty' ORDER BY attname;
ALTER TABLE sm_ty ALTER COLUMN a TYPE bigint;
SELECT attname FROM pg_stats WHERE tablename = 'sm_ty' ORDER BY attname;
SELECT count(*) FROM pg_statistic WHERE starelid = 'sm_ty'::regclass;
ALTER TABLE sm_ty RENAME COLUMN b TO c;
SELECT attname, n_distinct FROM pg_stats WHERE tablename = 'sm_ty' ORDER BY attname;
ANALYZE sm_ty;
SELECT attname, n_distinct FROM pg_stats WHERE tablename = 'sm_ty' ORDER BY attname;
CREATE TABLE sm_base (a int, b text);
INSERT INTO sm_base SELECT g, 'x' || (g % 3) FROM generate_series(1, 25) g;
CREATE MATERIALIZED VIEW sm_mv AS SELECT a, b FROM sm_base;
ANALYZE sm_mv;
SELECT attname, n_distinct, most_common_vals FROM pg_stats WHERE tablename = 'sm_mv' ORDER BY attname;
SELECT relkind, reltuples FROM pg_class WHERE relname = 'sm_mv';
SELECT analyze_count FROM pg_stat_all_tables WHERE relname = 'sm_mv';
VACUUM sm_mv;
VACUUM (ANALYZE) sm_mv;
SELECT analyze_count, vacuum_count FROM pg_stat_all_tables WHERE relname = 'sm_mv';
CREATE TEMP TABLE sm_tmp (a int, b text);
INSERT INTO sm_tmp SELECT g, 'v' || (g % 4) FROM generate_series(1, 40) g;
ANALYZE sm_tmp;
SELECT attname, n_distinct FROM pg_stats WHERE tablename = 'sm_tmp' ORDER BY attname;
SELECT reltuples FROM pg_class WHERE relname = 'sm_tmp';
SELECT analyze_count FROM pg_stat_all_tables WHERE relname = 'sm_tmp';
DROP TABLE sm_tmp;
SELECT count(*) FROM pg_stats WHERE tablename = 'sm_tmp';
DROP MATERIALIZED VIEW sm_mv;
DROP TABLE sm_base;
DROP TABLE sm_ty;
DROP TABLE sm_tg;
DROP TABLE sm_n;
