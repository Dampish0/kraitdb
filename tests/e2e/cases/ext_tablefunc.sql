-- The tablefunc extension: crosstab, connectby and normal_rand.
DROP VIEW IF EXISTS tf_v1, tf_v2, tf_v3;
DROP TABLE IF EXISTS tf, tf_types, tf_cat, tf_tree, tf_key, tf_loop, tf_uses;
DROP DOMAIN IF EXISTS tf_name;
DROP EXTENSION IF EXISTS tablefunc CASCADE;
DROP ROLE IF EXISTS tf_user;
SELECT * FROM crosstab('select 1,2,3') AS t(r int, a int);
SELECT name, version, trusted, relocatable, comment FROM pg_available_extension_versions WHERE name = 'tablefunc';
CREATE EXTENSION tablefunc;
CREATE EXTENSION IF NOT EXISTS tablefunc;
SELECT proname, pg_get_function_arguments(oid), pg_get_function_result(oid), provolatile, proisstrict, proretset, prorows, prosrc FROM pg_proc WHERE proname ~ '^(crosstab|connectby|normal_rand)' ORDER BY proname, pronargs, prosrc;
SELECT oid::regprocedure::text FROM pg_proc WHERE proname LIKE 'crosstab%' ORDER BY 1;
SELECT typname, typtype, typcategory, typrelid <> 0 FROM pg_type WHERE typname LIKE '%tablefunc%' ORDER BY 1;
SELECT c.relname, c.relkind, a.attname, a.atttypid::regtype::text FROM pg_class c JOIN pg_attribute a ON a.attrelid = c.oid WHERE c.relname LIKE 'tablefunc%' AND a.attnum > 0 ORDER BY 1, a.attnum;

-- crosstab(text)
CREATE TABLE tf (rowid text, attribute text, val text);
INSERT INTO tf VALUES ('test1','att1','val1'),('test1','att2','val2'),('test1','att3','val3'),('test1','att4','val4'),('test2','att1','val5'),('test2','att2','val6'),('test2','att3','val7'),(NULL,'att1','x'),(NULL,'att2','y'),('test3','att1',NULL);
SELECT * FROM crosstab('select rowid,attribute,val from tf order by 1,2') AS t(r text, a text, b text, c text);
SELECT * FROM crosstab('select rowid,attribute,val from tf order by 1,2', 2) AS t(r text, a text);
SELECT * FROM crosstab('select rowid,attribute,val from tf') AS t(r text, a text);
SELECT * FROM crosstab2('select rowid,attribute,val from tf order by 1,2');
SELECT * FROM crosstab3('select rowid,attribute,val from tf order by 1,2');
SELECT * FROM crosstab4('select rowid,attribute,val from tf order by 1,2');
SELECT crosstab2('select rowid,attribute,val from tf order by 1,2')::text;
SELECT (crosstab2('select rowid,attribute,val from tf order by 1,2')).category_2;
SELECT pg_typeof(x)::text, x::text FROM crosstab2('select rowid,attribute,val from tf order by 1,2') x;
SELECT row('a','b','c')::tablefunc_crosstab_2::text, '(a,,b)'::tablefunc_crosstab_2::text;
SELECT * FROM crosstab('select 1; select rowid,attribute,val from tf order by 1,2') AS t(r text, a text);
SELECT * FROM crosstab('values (''a'',''b'',''c'')') AS t(r text, a text);
SELECT * FROM crosstab('') AS t(r text, a text);
SELECT * FROM crosstab(NULL) AS t(r text, a text);
SELECT * FROM crosstab('select rowid,attribute,val from tf order by 1,2') WITH ORDINALITY AS t(a, b);
SELECT * FROM crosstab('select rowid,attribute,val from tf order by 1,2');
SELECT * FROM crosstab2('select rowid,attribute,val from tf') AS t(r text);
SELECT * FROM crosstab(1) AS t(r text, a text);
SELECT crosstab('select rowid,attribute,val from tf');
SELECT * FROM crosstab('select rowid,attribute from tf') AS t(r text, a text);
SELECT * FROM crosstab2('select rowid,attribute,val,1 from tf');
SELECT * FROM crosstab('select rowid,attribute,val from tf') AS t(r text);
SELECT * FROM crosstab('select rowid,attribute,val from tf') AS t(r int, a text);
SELECT * FROM crosstab('select rowid,attribute,val from tf') AS t(r text, a int);
SELECT * FROM crosstab('select rowid,attribute,val from tf') AS t(r text, a text, b int);
SELECT * FROM crosstab('select rowid,attribute,val from tf') AS t(r varchar, a text);
SELECT * FROM crosstab('select rowid,attribute,val from tf where false') AS t(r text);
SELECT * FROM crosstab('select * from tf_nosuch') AS t(r text, a text);

-- the query only reads
SELECT * FROM crosstab('update tf set val = val') AS t(r text, a text);
SELECT * FROM crosstab('create table tf_new(a int)') AS t(r text, a text);
SELECT * FROM crosstab('select rowid,attribute,val from tf for update') AS t(r text, a text);
SELECT * FROM crosstab('with z as (delete from tf returning *) select * from z') AS t(r text, a text);
-- and sees what the transaction has written
BEGIN;
INSERT INTO tf VALUES ('zz','att1','new');
SELECT * FROM crosstab('select rowid,attribute,val from tf where rowid = ''zz''') AS t(r text, a text);
ROLLBACK;
SELECT * FROM crosstab('select rowid,attribute,val from tf where rowid = ''zz''') AS t(r text, a text);

-- typmods
CREATE TABLE tf_types (r varchar(3), cat text, v numeric(10,2), w varchar(3));
INSERT INTO tf_types VALUES ('a','x',1.55,'abc');
SELECT * FROM crosstab('select r,cat,v from tf_types') AS t(r varchar, a numeric);
SELECT * FROM crosstab('select r,cat,v from tf_types') AS t(r varchar(3), a numeric(10,2));
SELECT * FROM crosstab('select r,cat,v from tf_types') AS t(r varchar(5), a numeric);
SELECT * FROM crosstab('select r,cat,v from tf_types') AS t(r varchar, a numeric(10,0));
SELECT * FROM crosstab('select r,cat,w::varchar from tf_types') AS t(r varchar, a varchar(1));
SELECT * FROM crosstab('select r,cat,w from tf_types', 'select ''x''') AS t(r text, a varchar(1));
CREATE DOMAIN tf_name AS text;
SELECT * FROM crosstab('select r::text,cat,w::text from tf_types') AS t(r tf_name, a text);

-- crosstab(text, text)
CREATE TABLE tf_cat (r int, extra text, cat int, v int);
INSERT INTO tf_cat VALUES (1,'e1',10,100),(1,'e1',20,200),(1,'e1',30,300),(2,'e2',20,210),(2,'e2',99,999),(2,NULL,NULL,5),(NULL,'n',10,1),(NULL,'n',20,2),(3,'e3',10,NULL);
SELECT * FROM crosstab('select * from tf_cat order by 1,3', 'values (10),(20),(30)') AS t(r int, extra text, c10 int, c20 int, c30 int);
SELECT * FROM crosstab('select r,cat,v from tf_cat order by 1,2', 'values (10),(20)') AS t(r text, a text, b numeric);
SELECT * FROM crosstab('select r,cat,v from tf_cat', 'values (10),(20)') AS t(r int, a int);
SELECT * FROM crosstab('select r,cat,v from tf_cat', 'values (10),(20)') AS t(r int, a int, b int, c int);
SELECT * FROM crosstab('select r,cat,v from tf_cat', 'values (10),(10)') AS t(r int, a int, b int);
SELECT * FROM crosstab('select r,cat,v from tf_cat', 'values (null::int),(10)') AS t(r int, a int, b int);
SELECT * FROM crosstab('select r,cat,v from tf_cat', 'select 1,2') AS t(r int, a int);
SELECT * FROM crosstab('select r,cat,v from tf_cat', 'select 1 where false') AS t(r int, a int);
SELECT * FROM crosstab('select r,cat from tf_cat', 'values (10)') AS t(r int, a int);
SELECT * FROM crosstab('select r,cat,v from tf_cat where false', 'values (10)') AS t(r int, a int);
SELECT * FROM crosstab('select r,cat,v from tf_cat where false', 'select 1 where false') AS t(r int, a int);
SELECT * FROM crosstab('select r,cat,v from tf_cat where false', 'select null') AS t(r int, a int);
SELECT * FROM crosstab('select r,cat,v from tf_cat order by 1,2', 'values (10)') AS t(r int, a boolean);
SELECT * FROM crosstab('select r,cat,v from tf_cat', NULL) AS t(r int, a int);
SELECT * FROM crosstab('select r,cat,v from tf_cat', 'values (10)') AS t(r int);
SELECT * FROM crosstab('select r,cat,v from tf_cat', 'update tf_cat set v = v') AS t(r int, a int);

-- connectby
CREATE TABLE tf_tree (k text, p text, pos int);
INSERT INTO tf_tree VALUES ('row1',NULL,0),('row2','row1',2),('row3','row1',1),('row4','row2',1),('row5','row2',0),('row6','row4',0),('row7','row3',0),('row8','row6',0),('row9','row5',0),(NULL,'row2',9);
SELECT * FROM connectby('tf_tree','k','p','row2',0,'~') AS t(k text, p text, l int, b text);
SELECT * FROM connectby('tf_tree','k','p','row2',0) AS t(k text, p text, l int);
SELECT * FROM connectby('tf_tree','k','p','pos','row2',0,'/') AS t(k text, p text, l int, b text, s int);
SELECT * FROM connectby('tf_tree','k','p','pos','row1',2) AS t(k text, p text, l int, s int);
SELECT * FROM connectby('tf_tree','k','p','nosuch',0) AS t(k text, p text, l int);
SELECT * FROM connectby('tf_tree','k','p','row2',-1) AS t(k text, p text, l int);
SELECT * FROM connectby('tf_tree','k','p',NULL,0) AS t(k text, p text, l int);
SELECT * FROM connectby('tf_tree t','k','p','row6',0,'') AS t(k text, p text, l int, b text);
SELECT * FROM connectby('(select * from tf_tree) q','k','p','row6',0) AS t(k text, p text, l int);
SELECT connectby('tf_tree','k','p','row2',0);
SELECT * FROM connectby('tf_tree','k','p','row2',0);
SELECT * FROM connectby('tf_tree','k','p','row2') AS t(k text, p text, l int);
SELECT * FROM connectby('tf_tree','k','p','row2',0) AS t(k text, p text);
SELECT * FROM connectby('tf_tree','k','p','row2',0) AS t(k text, p text, l int, b text);
SELECT * FROM connectby('tf_tree','k','p','row2',0,'~') AS t(k text, p text, l int);
SELECT * FROM connectby('tf_tree','k','p','row2',0) AS t(k text, p int, l int);
SELECT * FROM connectby('tf_tree','k','p','row2',0) AS t(k int, p int, l int);
SELECT * FROM connectby('tf_tree','k','p','row2',0) AS t(k text, p text, l text);
SELECT * FROM connectby('tf_tree','k','p','row2',0,'~') AS t(k text, p text, l int, b int);
SELECT * FROM connectby('tf_tree','k','p','pos','row2',0) AS t(k text, p text, l int, s text);
SELECT * FROM connectby('tf_tree','k','p','pos','row2',0,'~') AS t(k text, p text, l int, b text, s text);
SELECT * FROM connectby('tf_nosuch','k','p','1',0) AS t(k int, p int, l int);
CREATE TABLE tf_key (k int, p int);
INSERT INTO tf_key VALUES (1,NULL),(2,1),(3,1),(4,2);
SELECT * FROM connectby('tf_key','k','p','01',0) AS t(k int, p int, l int);
SELECT * FROM connectby('tf_key','k','p','1',0) AS t(k bigint, p bigint, l int);
SELECT * FROM connectby('tf_key','k','p','1',0) AS t(k int, p text, l int);
SELECT * FROM connectby('tf_key','k','p','abc',0) AS t(k int, p int, l int);
CREATE TABLE tf_loop (k int, p int);
INSERT INTO tf_loop VALUES (2,1),(3,2),(1,3);
SELECT * FROM connectby('tf_loop','k','p','1',0) AS t(k int, p int, l int);
SELECT * FROM connectby('tf_loop','k','p','1',2) AS t(k int, p int, l int);
SELECT * FROM connectby('tf_loop','k','p','1',3) AS t(k int, p int, l int);
SELECT * FROM connectby('tf_loop','k','p','1',0,'~') AS t(k int, p int, l int, b text);

-- normal_rand
SELECT count(*), bool_and(x IS NOT NULL) FROM normal_rand(1000, 5, 3) x;
SELECT * FROM normal_rand(3, 5, 0);
SELECT normal_rand(2, 7, 0);
SELECT count(*) FROM normal_rand(0, 5, 3);
SELECT * FROM normal_rand(NULL, 5, 3);
SELECT * FROM normal_rand(-1, 5, 3);
SELECT * FROM normal_rand(2::bigint, 0, 0);
SELECT * FROM normal_rand(1, 0, 0) AS t(a float8);

-- views and dependencies
CREATE VIEW tf_v1 AS SELECT * FROM crosstab('select rowid,attribute,val from tf order by 1,2') AS t(r text, a text, b text);
CREATE VIEW tf_v2 AS SELECT * FROM crosstab2('select rowid,attribute,val from tf order by 1,2');
CREATE VIEW tf_v3 AS SELECT * FROM connectby('tf_key','k','p','1',0) AS t(k int, p int, l int), normal_rand(1,0,0);
SELECT pg_get_viewdef('tf_v1'::regclass);
SELECT pg_get_viewdef('tf_v2'::regclass);
SELECT pg_get_viewdef('tf_v3'::regclass);
SELECT * FROM tf_v1;
SELECT * FROM tf_v2;
SELECT * FROM tf_v3;
CREATE TABLE tf_uses (c tablefunc_crosstab_2);
INSERT INTO tf_uses VALUES ('(a,b,c)');
SELECT c::text, (c).category_1 FROM tf_uses;
DROP TYPE tablefunc_crosstab_2;
DROP EXTENSION tablefunc;
DROP TABLE tf_uses;
DROP EXTENSION tablefunc;
DROP EXTENSION tablefunc CASCADE;
SELECT relname FROM pg_class WHERE relname LIKE 'tf\_v%' OR relname LIKE 'tablefunc%';
SELECT * FROM normal_rand(1, 0, 0);
SELECT 'x'::tablefunc_crosstab_2;

-- privileges
CREATE ROLE tf_user;
GRANT CREATE ON SCHEMA public TO tf_user;
SET ROLE tf_user;
CREATE EXTENSION tablefunc;
RESET ROLE;
CREATE EXTENSION tablefunc;
SET ROLE tf_user;
SELECT * FROM crosstab('select rowid,attribute,val from tf') AS t(r text, a text);
SELECT * FROM connectby('tf_tree','k','p','row2',0) AS t(k text, p text, l int);
DROP EXTENSION tablefunc;
RESET ROLE;
-- The parent is the second column of the row that was read.
CREATE TABLE tf_two (k text, p text);
SELECT * FROM connectby('tf_two where false union select ''c''::text, ''elsewhere''::text --','k','p','a',1) AS t(k text, p text, l int);
SELECT * FROM connectby('tf_two where false union select ''c''::text, null::text --','k','p','a',1) AS t(k text, p text, l int);
-- The refused statement of several is the one named.
SELECT * FROM crosstab('select 1; drop table tf_two') AS t(a int, b int);
SELECT * FROM crosstab('select 1; truncate tf_two') AS t(a int, b int);
SELECT * FROM crosstab('select 1; create or replace view tf_v as select 1') AS t(a int, b int);
SELECT * FROM crosstab('select 1;  delete from tf_two') AS t(a int, b int);
DROP TABLE tf_two;
DROP EXTENSION tablefunc;
DROP TABLE tf, tf_types, tf_cat, tf_tree, tf_key, tf_loop;
DROP DOMAIN tf_name;
REVOKE CREATE ON SCHEMA public FROM tf_user;
DROP ROLE tf_user;
