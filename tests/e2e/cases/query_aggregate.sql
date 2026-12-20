-- Fixture
CREATE TABLE qa(id int PRIMARY KEY,g int,v int,s text);
INSERT INTO qa VALUES (1,1,1,'b'),(2,1,3,'b'),(3,2,3,'a'),(4,2,NULL,NULL),(5,1,5,'d'),(6,NULL,7,'e');

-- Transition and final functions
SELECT count(DISTINCT v) FROM qa;
SELECT count(*) FROM qa;
SELECT every(v>0) FROM qa;
SELECT bool_and(v>2) FROM qa;
SELECT bool_or(v<4) FROM qa;
SELECT sum(DISTINCT v) FROM qa;
SELECT avg(DISTINCT v) FROM qa;
SELECT min(DISTINCT v) FROM qa;
SELECT array_agg(DISTINCT v) FROM qa;
SELECT array_agg(DISTINCT s ORDER BY s DESC NULLS LAST) FROM qa;
SELECT array_agg(v ORDER BY id DESC) FROM qa;
SELECT string_agg(s,',' ORDER BY id) FROM qa;
SELECT json_agg(v ORDER BY id) FROM qa;
SELECT jsonb_agg(s ORDER BY id DESC) FROM qa;
SELECT jsonb_object_agg(id,v ORDER BY id) FROM qa;
SELECT json_object_agg(id,s ORDER BY id DESC) FROM qa;
SELECT mode() WITHIN GROUP (ORDER BY v) FROM qa;
SELECT percentile_disc(0.5) WITHIN GROUP (ORDER BY s) FROM qa;
SELECT percentile_cont(0.25) WITHIN GROUP (ORDER BY v DESC) FROM qa;
SELECT rank(3) WITHIN GROUP (ORDER BY v) FROM qa;
SELECT dense_rank(4) WITHIN GROUP (ORDER BY v) FROM qa;
SELECT cume_dist(3) WITHIN GROUP (ORDER BY v) FROM qa;
SELECT percent_rank(3) WITHIN GROUP (ORDER BY v) FROM qa;

-- Transition and final functions FILTER (WHERE g=1)
SELECT count(DISTINCT v) FILTER (WHERE g=1) FROM qa;
SELECT count(*) FILTER (WHERE g=1) FROM qa;
SELECT every(v>0) FILTER (WHERE g=1) FROM qa;
SELECT bool_and(v>2) FILTER (WHERE g=1) FROM qa;
SELECT bool_or(v<4) FILTER (WHERE g=1) FROM qa;
SELECT sum(DISTINCT v) FILTER (WHERE g=1) FROM qa;
SELECT avg(DISTINCT v) FILTER (WHERE g=1) FROM qa;
SELECT min(DISTINCT v) FILTER (WHERE g=1) FROM qa;
SELECT array_agg(DISTINCT v) FILTER (WHERE g=1) FROM qa;
SELECT array_agg(DISTINCT s ORDER BY s DESC NULLS LAST) FILTER (WHERE g=1) FROM qa;
SELECT array_agg(v ORDER BY id DESC) FILTER (WHERE g=1) FROM qa;
SELECT string_agg(s,',' ORDER BY id) FILTER (WHERE g=1) FROM qa;
SELECT json_agg(v ORDER BY id) FILTER (WHERE g=1) FROM qa;
SELECT jsonb_agg(s ORDER BY id DESC) FILTER (WHERE g=1) FROM qa;
SELECT jsonb_object_agg(id,v ORDER BY id) FILTER (WHERE g=1) FROM qa;
SELECT json_object_agg(id,s ORDER BY id DESC) FILTER (WHERE g=1) FROM qa;
SELECT mode() WITHIN GROUP (ORDER BY v) FILTER (WHERE g=1) FROM qa;
SELECT percentile_disc(0.5) WITHIN GROUP (ORDER BY s) FILTER (WHERE g=1) FROM qa;
SELECT percentile_cont(0.25) WITHIN GROUP (ORDER BY v DESC) FILTER (WHERE g=1) FROM qa;
SELECT rank(3) WITHIN GROUP (ORDER BY v) FILTER (WHERE g=1) FROM qa;
SELECT dense_rank(4) WITHIN GROUP (ORDER BY v) FILTER (WHERE g=1) FROM qa;
SELECT cume_dist(3) WITHIN GROUP (ORDER BY v) FILTER (WHERE g=1) FROM qa;
SELECT percent_rank(3) WITHIN GROUP (ORDER BY v) FILTER (WHERE g=1) FROM qa;

-- Transition and final functions FILTER (WHERE v IS NOT NULL)
SELECT count(DISTINCT v) FILTER (WHERE v IS NOT NULL) FROM qa;
SELECT count(*) FILTER (WHERE v IS NOT NULL) FROM qa;
SELECT every(v>0) FILTER (WHERE v IS NOT NULL) FROM qa;
SELECT bool_and(v>2) FILTER (WHERE v IS NOT NULL) FROM qa;
SELECT bool_or(v<4) FILTER (WHERE v IS NOT NULL) FROM qa;
SELECT sum(DISTINCT v) FILTER (WHERE v IS NOT NULL) FROM qa;
SELECT avg(DISTINCT v) FILTER (WHERE v IS NOT NULL) FROM qa;
SELECT min(DISTINCT v) FILTER (WHERE v IS NOT NULL) FROM qa;
SELECT array_agg(DISTINCT v) FILTER (WHERE v IS NOT NULL) FROM qa;
SELECT array_agg(DISTINCT s ORDER BY s DESC NULLS LAST) FILTER (WHERE v IS NOT NULL) FROM qa;
SELECT array_agg(v ORDER BY id DESC) FILTER (WHERE v IS NOT NULL) FROM qa;
SELECT string_agg(s,',' ORDER BY id) FILTER (WHERE v IS NOT NULL) FROM qa;
SELECT json_agg(v ORDER BY id) FILTER (WHERE v IS NOT NULL) FROM qa;
SELECT jsonb_agg(s ORDER BY id DESC) FILTER (WHERE v IS NOT NULL) FROM qa;
SELECT jsonb_object_agg(id,v ORDER BY id) FILTER (WHERE v IS NOT NULL) FROM qa;
SELECT json_object_agg(id,s ORDER BY id DESC) FILTER (WHERE v IS NOT NULL) FROM qa;
SELECT mode() WITHIN GROUP (ORDER BY v) FILTER (WHERE v IS NOT NULL) FROM qa;
SELECT percentile_disc(0.5) WITHIN GROUP (ORDER BY s) FILTER (WHERE v IS NOT NULL) FROM qa;
SELECT percentile_cont(0.25) WITHIN GROUP (ORDER BY v DESC) FILTER (WHERE v IS NOT NULL) FROM qa;
SELECT rank(3) WITHIN GROUP (ORDER BY v) FILTER (WHERE v IS NOT NULL) FROM qa;
SELECT dense_rank(4) WITHIN GROUP (ORDER BY v) FILTER (WHERE v IS NOT NULL) FROM qa;
SELECT cume_dist(3) WITHIN GROUP (ORDER BY v) FILTER (WHERE v IS NOT NULL) FROM qa;
SELECT percent_rank(3) WITHIN GROUP (ORDER BY v) FILTER (WHERE v IS NOT NULL) FROM qa;

-- Transition and final functions FILTER (WHERE false)
SELECT count(DISTINCT v) FILTER (WHERE false) FROM qa;
SELECT count(*) FILTER (WHERE false) FROM qa;
SELECT every(v>0) FILTER (WHERE false) FROM qa;
SELECT bool_and(v>2) FILTER (WHERE false) FROM qa;
SELECT bool_or(v<4) FILTER (WHERE false) FROM qa;
SELECT sum(DISTINCT v) FILTER (WHERE false) FROM qa;
SELECT avg(DISTINCT v) FILTER (WHERE false) FROM qa;
SELECT min(DISTINCT v) FILTER (WHERE false) FROM qa;
SELECT array_agg(DISTINCT v) FILTER (WHERE false) FROM qa;
SELECT array_agg(DISTINCT s ORDER BY s DESC NULLS LAST) FILTER (WHERE false) FROM qa;
SELECT array_agg(v ORDER BY id DESC) FILTER (WHERE false) FROM qa;
SELECT string_agg(s,',' ORDER BY id) FILTER (WHERE false) FROM qa;
SELECT json_agg(v ORDER BY id) FILTER (WHERE false) FROM qa;
SELECT jsonb_agg(s ORDER BY id DESC) FILTER (WHERE false) FROM qa;
SELECT jsonb_object_agg(id,v ORDER BY id) FILTER (WHERE false) FROM qa;
SELECT json_object_agg(id,s ORDER BY id DESC) FILTER (WHERE false) FROM qa;
SELECT mode() WITHIN GROUP (ORDER BY v) FILTER (WHERE false) FROM qa;
SELECT percentile_disc(0.5) WITHIN GROUP (ORDER BY s) FILTER (WHERE false) FROM qa;
SELECT percentile_cont(0.25) WITHIN GROUP (ORDER BY v DESC) FILTER (WHERE false) FROM qa;
SELECT rank(3) WITHIN GROUP (ORDER BY v) FILTER (WHERE false) FROM qa;
SELECT dense_rank(4) WITHIN GROUP (ORDER BY v) FILTER (WHERE false) FROM qa;
SELECT cume_dist(3) WITHIN GROUP (ORDER BY v) FILTER (WHERE false) FROM qa;
SELECT percent_rank(3) WITHIN GROUP (ORDER BY v) FILTER (WHERE false) FROM qa;

-- Dispersion of int2
SELECT variance(x::int2),pg_typeof(variance(x::int2)) FROM generate_series(1,3) x;
SELECT var_pop(x::int2),pg_typeof(var_pop(x::int2)) FROM generate_series(1,3) x;
SELECT var_samp(x::int2),pg_typeof(var_samp(x::int2)) FROM generate_series(1,3) x;
SELECT stddev(x::int2),pg_typeof(stddev(x::int2)) FROM generate_series(1,3) x;
SELECT stddev_pop(x::int2),pg_typeof(stddev_pop(x::int2)) FROM generate_series(1,3) x;
SELECT stddev_samp(x::int2),pg_typeof(stddev_samp(x::int2)) FROM generate_series(1,3) x;

-- Dispersion of integer
SELECT variance(x::integer),pg_typeof(variance(x::integer)) FROM generate_series(1,3) x;
SELECT var_pop(x::integer),pg_typeof(var_pop(x::integer)) FROM generate_series(1,3) x;
SELECT var_samp(x::integer),pg_typeof(var_samp(x::integer)) FROM generate_series(1,3) x;
SELECT stddev(x::integer),pg_typeof(stddev(x::integer)) FROM generate_series(1,3) x;
SELECT stddev_pop(x::integer),pg_typeof(stddev_pop(x::integer)) FROM generate_series(1,3) x;
SELECT stddev_samp(x::integer),pg_typeof(stddev_samp(x::integer)) FROM generate_series(1,3) x;

-- Dispersion of bigint
SELECT variance(x::bigint),pg_typeof(variance(x::bigint)) FROM generate_series(1,3) x;
SELECT var_pop(x::bigint),pg_typeof(var_pop(x::bigint)) FROM generate_series(1,3) x;
SELECT var_samp(x::bigint),pg_typeof(var_samp(x::bigint)) FROM generate_series(1,3) x;
SELECT stddev(x::bigint),pg_typeof(stddev(x::bigint)) FROM generate_series(1,3) x;
SELECT stddev_pop(x::bigint),pg_typeof(stddev_pop(x::bigint)) FROM generate_series(1,3) x;
SELECT stddev_samp(x::bigint),pg_typeof(stddev_samp(x::bigint)) FROM generate_series(1,3) x;

-- Dispersion of numeric
SELECT variance(x::numeric),pg_typeof(variance(x::numeric)) FROM generate_series(1,3) x;
SELECT var_pop(x::numeric),pg_typeof(var_pop(x::numeric)) FROM generate_series(1,3) x;
SELECT var_samp(x::numeric),pg_typeof(var_samp(x::numeric)) FROM generate_series(1,3) x;
SELECT stddev(x::numeric),pg_typeof(stddev(x::numeric)) FROM generate_series(1,3) x;
SELECT stddev_pop(x::numeric),pg_typeof(stddev_pop(x::numeric)) FROM generate_series(1,3) x;
SELECT stddev_samp(x::numeric),pg_typeof(stddev_samp(x::numeric)) FROM generate_series(1,3) x;

-- Dispersion of real
SELECT variance(x::real),pg_typeof(variance(x::real)) FROM generate_series(1,3) x;
SELECT var_pop(x::real),pg_typeof(var_pop(x::real)) FROM generate_series(1,3) x;
SELECT var_samp(x::real),pg_typeof(var_samp(x::real)) FROM generate_series(1,3) x;
SELECT stddev(x::real),pg_typeof(stddev(x::real)) FROM generate_series(1,3) x;
SELECT stddev_pop(x::real),pg_typeof(stddev_pop(x::real)) FROM generate_series(1,3) x;
SELECT stddev_samp(x::real),pg_typeof(stddev_samp(x::real)) FROM generate_series(1,3) x;

-- Dispersion of float8
SELECT variance(x::float8),pg_typeof(variance(x::float8)) FROM generate_series(1,3) x;
SELECT var_pop(x::float8),pg_typeof(var_pop(x::float8)) FROM generate_series(1,3) x;
SELECT var_samp(x::float8),pg_typeof(var_samp(x::float8)) FROM generate_series(1,3) x;
SELECT stddev(x::float8),pg_typeof(stddev(x::float8)) FROM generate_series(1,3) x;
SELECT stddev_pop(x::float8),pg_typeof(stddev_pop(x::float8)) FROM generate_series(1,3) x;
SELECT stddev_samp(x::float8),pg_typeof(stddev_samp(x::float8)) FROM generate_series(1,3) x;

-- Regression of 2*x+1,x
SELECT corr(2*x+1,x) FROM generate_series(1,4) x;
SELECT covar_pop(2*x+1,x) FROM generate_series(1,4) x;
SELECT covar_samp(2*x+1,x) FROM generate_series(1,4) x;
SELECT regr_count(2*x+1,x) FROM generate_series(1,4) x;
SELECT regr_sxx(2*x+1,x) FROM generate_series(1,4) x;
SELECT regr_sxy(2*x+1,x) FROM generate_series(1,4) x;
SELECT regr_syy(2*x+1,x) FROM generate_series(1,4) x;
SELECT regr_avgx(2*x+1,x) FROM generate_series(1,4) x;
SELECT regr_avgy(2*x+1,x) FROM generate_series(1,4) x;
SELECT regr_slope(2*x+1,x) FROM generate_series(1,4) x;
SELECT regr_intercept(2*x+1,x) FROM generate_series(1,4) x;
SELECT regr_r2(2*x+1,x) FROM generate_series(1,4) x;

-- Regression of x,2
SELECT corr(x,2) FROM generate_series(1,4) x;
SELECT covar_pop(x,2) FROM generate_series(1,4) x;
SELECT covar_samp(x,2) FROM generate_series(1,4) x;
SELECT regr_count(x,2) FROM generate_series(1,4) x;
SELECT regr_sxx(x,2) FROM generate_series(1,4) x;
SELECT regr_sxy(x,2) FROM generate_series(1,4) x;
SELECT regr_syy(x,2) FROM generate_series(1,4) x;
SELECT regr_avgx(x,2) FROM generate_series(1,4) x;
SELECT regr_avgy(x,2) FROM generate_series(1,4) x;
SELECT regr_slope(x,2) FROM generate_series(1,4) x;
SELECT regr_intercept(x,2) FROM generate_series(1,4) x;
SELECT regr_r2(x,2) FROM generate_series(1,4) x;

-- Regression of x,NULL::int
SELECT corr(x,NULL::int) FROM generate_series(1,4) x;
SELECT covar_pop(x,NULL::int) FROM generate_series(1,4) x;
SELECT covar_samp(x,NULL::int) FROM generate_series(1,4) x;
SELECT regr_count(x,NULL::int) FROM generate_series(1,4) x;
SELECT regr_sxx(x,NULL::int) FROM generate_series(1,4) x;
SELECT regr_sxy(x,NULL::int) FROM generate_series(1,4) x;
SELECT regr_syy(x,NULL::int) FROM generate_series(1,4) x;
SELECT regr_avgx(x,NULL::int) FROM generate_series(1,4) x;
SELECT regr_avgy(x,NULL::int) FROM generate_series(1,4) x;
SELECT regr_slope(x,NULL::int) FROM generate_series(1,4) x;
SELECT regr_intercept(x,NULL::int) FROM generate_series(1,4) x;
SELECT regr_r2(x,NULL::int) FROM generate_series(1,4) x;

-- ROLLUP(g,s)
SELECT g,s,grouping(g,s),count(*) FROM qa GROUP BY ROLLUP(g,s) ORDER BY 1,2,3,4;
SELECT g,s,grouping(g,s),count(DISTINCT v) FROM qa GROUP BY ROLLUP(g,s) ORDER BY 1,2,3,4;
SELECT g,s,grouping(g,s),sum(v) FROM qa GROUP BY ROLLUP(g,s) ORDER BY 1,2,3,4;
SELECT g,s,grouping(g,s),max(id) FILTER (WHERE g=1) FROM qa GROUP BY ROLLUP(g,s) ORDER BY 1,2,3,4;

-- CUBE(g,s)
SELECT g,s,grouping(g,s),count(*) FROM qa GROUP BY CUBE(g,s) ORDER BY 1,2,3,4;
SELECT g,s,grouping(g,s),count(DISTINCT v) FROM qa GROUP BY CUBE(g,s) ORDER BY 1,2,3,4;
SELECT g,s,grouping(g,s),sum(v) FROM qa GROUP BY CUBE(g,s) ORDER BY 1,2,3,4;
SELECT g,s,grouping(g,s),max(id) FILTER (WHERE g=1) FROM qa GROUP BY CUBE(g,s) ORDER BY 1,2,3,4;

-- GROUPING SETS ((g,s),(s),())
SELECT g,s,grouping(g,s),count(*) FROM qa GROUP BY GROUPING SETS ((g,s),(s),()) ORDER BY 1,2,3,4;
SELECT g,s,grouping(g,s),count(DISTINCT v) FROM qa GROUP BY GROUPING SETS ((g,s),(s),()) ORDER BY 1,2,3,4;
SELECT g,s,grouping(g,s),sum(v) FROM qa GROUP BY GROUPING SETS ((g,s),(s),()) ORDER BY 1,2,3,4;
SELECT g,s,grouping(g,s),max(id) FILTER (WHERE g=1) FROM qa GROUP BY GROUPING SETS ((g,s),(s),()) ORDER BY 1,2,3,4;

-- DISTINCT ROLLUP(g),ROLLUP(s)
SELECT g,s,grouping(g,s),count(*) FROM qa GROUP BY DISTINCT ROLLUP(g),ROLLUP(s) ORDER BY 1,2,3,4;
SELECT g,s,grouping(g,s),count(DISTINCT v) FROM qa GROUP BY DISTINCT ROLLUP(g),ROLLUP(s) ORDER BY 1,2,3,4;
SELECT g,s,grouping(g,s),sum(v) FROM qa GROUP BY DISTINCT ROLLUP(g),ROLLUP(s) ORDER BY 1,2,3,4;
SELECT g,s,grouping(g,s),max(id) FILTER (WHERE g=1) FROM qa GROUP BY DISTINCT ROLLUP(g),ROLLUP(s) ORDER BY 1,2,3,4;

-- ALL GROUPING SETS ((g),(g),(s),())
SELECT g,s,grouping(g,s),count(*) FROM qa GROUP BY ALL GROUPING SETS ((g),(g),(s),()) ORDER BY 1,2,3,4;
SELECT g,s,grouping(g,s),count(DISTINCT v) FROM qa GROUP BY ALL GROUPING SETS ((g),(g),(s),()) ORDER BY 1,2,3,4;
SELECT g,s,grouping(g,s),sum(v) FROM qa GROUP BY ALL GROUPING SETS ((g),(g),(s),()) ORDER BY 1,2,3,4;
SELECT g,s,grouping(g,s),max(id) FILTER (WHERE g=1) FROM qa GROUP BY ALL GROUPING SETS ((g),(g),(s),()) ORDER BY 1,2,3,4;

-- GROUPING SETS ((1,2),())
SELECT g,s,grouping(g,s),count(*) FROM qa GROUP BY GROUPING SETS ((1,2),()) ORDER BY 1,2,3,4;
SELECT g,s,grouping(g,s),count(DISTINCT v) FROM qa GROUP BY GROUPING SETS ((1,2),()) ORDER BY 1,2,3,4;
SELECT g,s,grouping(g,s),sum(v) FROM qa GROUP BY GROUPING SETS ((1,2),()) ORDER BY 1,2,3,4;
SELECT g,s,grouping(g,s),max(id) FILTER (WHERE g=1) FROM qa GROUP BY GROUPING SETS ((1,2),()) ORDER BY 1,2,3,4;

-- ROLLUP((g,s))
SELECT g,s,grouping(g,s),count(*) FROM qa GROUP BY ROLLUP((g,s)) ORDER BY 1,2,3,4;
SELECT g,s,grouping(g,s),count(DISTINCT v) FROM qa GROUP BY ROLLUP((g,s)) ORDER BY 1,2,3,4;
SELECT g,s,grouping(g,s),sum(v) FROM qa GROUP BY ROLLUP((g,s)) ORDER BY 1,2,3,4;
SELECT g,s,grouping(g,s),max(id) FILTER (WHERE g=1) FROM qa GROUP BY ROLLUP((g,s)) ORDER BY 1,2,3,4;

-- g,ROLLUP(s)
SELECT g,s,grouping(g,s),count(*) FROM qa GROUP BY g,ROLLUP(s) ORDER BY 1,2,3,4;
SELECT g,s,grouping(g,s),count(DISTINCT v) FROM qa GROUP BY g,ROLLUP(s) ORDER BY 1,2,3,4;
SELECT g,s,grouping(g,s),sum(v) FROM qa GROUP BY g,ROLLUP(s) ORDER BY 1,2,3,4;
SELECT g,s,grouping(g,s),max(id) FILTER (WHERE g=1) FROM qa GROUP BY g,ROLLUP(s) ORDER BY 1,2,3,4;

-- Grouping and aggregate errors
SELECT v+1 AS k,count(*) FROM qa GROUP BY k ORDER BY 1;
SELECT g,count(*) FROM qa GROUP BY 1 ORDER BY g;
SELECT count(*) FROM qa WHERE false GROUP BY ();
SELECT g,grouping(g),count(*) FROM qa WHERE false GROUP BY ROLLUP(g);
SELECT grouping(s) FROM qa GROUP BY g;
SELECT array_agg(DISTINCT s ORDER BY id) FROM qa;
SELECT percentile_cont(1.1) WITHIN GROUP (ORDER BY v) FROM qa;
SELECT percentile_disc(NULL) WITHIN GROUP (ORDER BY v) FROM qa;
SELECT count(*) FILTER (WHERE false AND id/0=1) FROM qa;
SELECT sum(id/0) FILTER (WHERE false) FROM qa;

-- Cleanup
DROP TABLE qa;
