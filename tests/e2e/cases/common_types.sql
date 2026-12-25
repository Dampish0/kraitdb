-- The common type of branches that mix oid, name and reg* values with others,
-- and subscript assignment into geometric values.
-- setup
DROP SCHEMA IF EXISTS w20_ct CASCADE;
CREATE SCHEMA w20_ct;
SET search_path = w20_ct;
CREATE TABLE t(o oid, n name, rc regclass, rt regtype, rp regproc, rpp regprocedure, i2 int2, i int, b bigint, tx text, v varchar, c char(3), oa oid[], na name[], u numeric, f float8);
INSERT INTO t VALUES (100,'x','pg_class','int4','now','now()',1,2,3,'x','y','z','{1}','{a}',1.5,2);
CREATE VIEW ct AS SELECT coalesce(o,1) a, greatest(o,5) b, least(i,o) c, array[o,1] d, array[1,o] e, nullif(n,'x') f,
 CASE WHEN true THEN n ELSE tx END g, CASE WHEN true THEN tx ELSE n END h, coalesce(n,v) i, coalesce(v,n) j, coalesce(n,c) k, coalesce(c,n) l,
 coalesce(o,rc) m, coalesce(rc,o) n2, coalesce(i,rc) q, coalesce(o,b) r, coalesce(b,o) s, coalesce(n,'lit') w, coalesce('5',o) x,
 nullif(o,i) y, nullif(i,o) z, nullif(n,tx) aa, nullif(tx,n) bb, nullif(rc,o) cc, nullif(o,b) dd, nullif(b,o) ee,
 array[n,tx] ff, array[tx,n] gg, array[rp,rpp] hh, coalesce(o,i2) ii, coalesce(oa,array[1]) jj, coalesce(na,array['a']) kk,
 array[n,'q'] ll, coalesce(null,o) mm, CASE WHEN true THEN null ELSE n END nn FROM t;
SELECT attname, format_type(atttypid, atttypmod) FROM pg_attribute WHERE attrelid = 'ct'::regclass AND attnum > 0 ORDER BY attnum;
SELECT * FROM ct;
SELECT coalesce(o,1), greatest(o,5), array[o,1], nullif(n,'y'), coalesce(n,tx), coalesce(tx,n) FROM t;
SELECT coalesce(null::oid,-1), greatest(rc,'pg_type'), coalesce(n,'x') FROM t;
SELECT array['pg_class'::regclass,'pg_type',1259];
SELECT pg_typeof(array[array[o],array[2]]), pg_typeof(array[oa,array[1]]), pg_typeof(coalesce(oa,'{2}')), pg_typeof(array['pg_class'::regclass,null]), pg_typeof(array[null::oid]), pg_typeof(coalesce(null,null,1::oid)) FROM t;
SELECT pg_typeof(CASE o WHEN 1 THEN rc WHEN 2 THEN 5 END), pg_typeof(greatest(n,'zz')), pg_typeof(coalesce(1,rc,o)), pg_typeof(coalesce(b,i2,rc)) FROM t;
SELECT pg_typeof(nullif(rc,rc)), pg_typeof(nullif(rp,1::oid)), pg_typeof(nullif(1,rc)), pg_typeof(nullif(oa,'{2}'::oid[])), pg_typeof(nullif(i,2)) FROM t;
SELECT coalesce(o,u) FROM t;
SELECT coalesce(u,o) FROM t;
SELECT coalesce(o,f) FROM t;
SELECT coalesce(o,tx) FROM t;
SELECT coalesce(n,i) FROM t;
SELECT coalesce(rt,n) FROM t;
SELECT coalesce(rp,rc) FROM t;
SELECT coalesce(oa,na) FROM t;
SELECT array[rc,tx] FROM t;
SELECT array[o,oa] FROM t;
SELECT greatest(rc,tx) FROM t;
SELECT CASE WHEN true THEN o ELSE tx END FROM t;
SELECT pg_typeof(x), x FROM (VALUES (1::oid),(2),('3')) v(x) ORDER BY x;
SELECT pg_typeof(x) FROM (SELECT o FROM t UNION SELECT rc FROM t) v(x);
SELECT o FROM t UNION ALL SELECT 7 ORDER BY 1;
SELECT n FROM t UNION SELECT tx FROM t;
SELECT o FROM t UNION SELECT tx FROM t;
SELECT o FROM t UNION SELECT u FROM t;
SELECT pg_get_viewdef('ct');
CREATE TABLE cta AS SELECT coalesce(o,1) a, array[o,1] d, nullif(n,'x') f, coalesce(n,'z') w FROM t;
SELECT attname, format_type(atttypid, atttypmod) FROM pg_attribute WHERE attrelid = 'cta'::regclass AND attnum > 0 ORDER BY attnum;
CREATE TABLE g(id int, p point, b box, l line, s lseg, c circle, pa path, pg polygon, pts point[]);
INSERT INTO g VALUES (1,'(1,2)','(3,4),(1,2)','{1,2,3}','[(1,2),(3,4)]','<(1,1),2>','((1,2),(3,4))','((1,2),(3,4))','{"(1,2)"}');
UPDATE g SET p[0]=9 RETURNING p, p[0], p[1];
UPDATE g SET p[1]=8 RETURNING p;
UPDATE g SET p[0]=NULL RETURNING p;
UPDATE g SET p[0]='7', p[1]=2 RETURNING p;
UPDATE g SET p[0]=p[1], p[1]=p[0] RETURNING p;
UPDATE g SET p[0]=2147483648::int8 RETURNING p;
UPDATE g SET p[0]=1.5::numeric, p[1]='NaN' RETURNING p;
UPDATE g SET p[2]=8;
UPDATE g SET p[-1]=8;
UPDATE g SET p[NULL]=1;
UPDATE g SET p[0][0]=1;
UPDATE g SET p[0:1]=1;
UPDATE g SET p[0]='abc';
UPDATE g SET p[0]='1'::text;
UPDATE g SET p='(1,1)', p[0]=1;
UPDATE g SET b[0]='(9,9)' RETURNING b;
UPDATE g SET b[1]='(0,0)' RETURNING b, b[0], b[1];
UPDATE g SET b[1]=NULL RETURNING b;
UPDATE g SET b[0]=1;
UPDATE g SET b[2]='(0,0)';
UPDATE g SET b[0][0]=5;
UPDATE g SET l[0]=9 RETURNING l;
UPDATE g SET l[2]=9 RETURNING l;
UPDATE g SET l[3]=9;
UPDATE g SET s[0]='(9,9)' RETURNING s;
UPDATE g SET s[1][0]=7;
UPDATE g SET c[0]=1;
UPDATE g SET pa[0]=1;
UPDATE g SET pg[0]=1;
UPDATE g SET id[0]=1;
UPDATE g SET pts[1]='(7,7)' RETURNING pts;
UPDATE g SET p=NULL;
UPDATE g SET p[0]=1 RETURNING p;
INSERT INTO g(id,p[0]) VALUES (2,1) RETURNING p;
INSERT INTO g(id,p[0],p[1]) VALUES (3,1,2) RETURNING p;
CREATE TYPE ct_c AS (q point, n int);
CREATE TABLE gc(v ct_c);
INSERT INTO gc VALUES (row('(1,2)',1));
UPDATE gc SET v.q[0]=5 RETURNING (v).q, (v).n;
UPDATE gc SET v.q[5]=5;
DROP SCHEMA w20_ct CASCADE;
