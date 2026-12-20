-- Derived from the PostgreSQL regression tests (PostgreSQL License)

-- feature base tables
CREATE TABLE rg_select_having (id int PRIMARY KEY, g int, n int, s text);
INSERT INTO rg_select_having VALUES (1,1,4,'a'),(2,1,2,'b'),(3,2,NULL,'a'),(4,2,4,NULL),(5,NULL,0,'c'),(6,1,2,'b');

-- feature grouping and HAVING
SELECT g, count(*) FROM rg_select_having GROUP BY g HAVING count(*)>1 ORDER BY g;
SELECT g, count(*) FROM rg_select_having GROUP BY g HAVING sum(n)>3 ORDER BY g;
SELECT g, count(*) FROM rg_select_having GROUP BY g HAVING avg(n)>=2 ORDER BY g;
SELECT g, count(*) FROM rg_select_having GROUP BY g HAVING min(id)=1 ORDER BY g;
SELECT g, count(*) FROM rg_select_having GROUP BY g HAVING max(s) IS NOT NULL ORDER BY g;
SELECT g, count(*) FROM rg_select_having GROUP BY g HAVING count(DISTINCT g)=1 ORDER BY g;
SELECT g, count(*) FROM rg_select_having GROUP BY g HAVING bool_or(n=4) ORDER BY g;
SELECT g, count(*) FROM rg_select_having GROUP BY g HAVING FALSE ORDER BY g;
SELECT s, count(*) FROM rg_select_having GROUP BY s HAVING count(*)>1 ORDER BY s;
SELECT s, count(*) FROM rg_select_having GROUP BY s HAVING sum(n)>3 ORDER BY s;
SELECT s, count(*) FROM rg_select_having GROUP BY s HAVING avg(n)>=2 ORDER BY s;
SELECT s, count(*) FROM rg_select_having GROUP BY s HAVING min(id)=1 ORDER BY s;
SELECT s, count(*) FROM rg_select_having GROUP BY s HAVING max(s) IS NOT NULL ORDER BY s;
SELECT s, count(*) FROM rg_select_having GROUP BY s HAVING count(DISTINCT g)=1 ORDER BY s;
SELECT s, count(*) FROM rg_select_having GROUP BY s HAVING bool_or(n=4) ORDER BY s;
SELECT s, count(*) FROM rg_select_having GROUP BY s HAVING FALSE ORDER BY s;
SELECT n, count(*) FROM rg_select_having GROUP BY n HAVING count(*)>1 ORDER BY n;
SELECT n, count(*) FROM rg_select_having GROUP BY n HAVING sum(n)>3 ORDER BY n;
SELECT n, count(*) FROM rg_select_having GROUP BY n HAVING avg(n)>=2 ORDER BY n;
SELECT n, count(*) FROM rg_select_having GROUP BY n HAVING min(id)=1 ORDER BY n;
SELECT n, count(*) FROM rg_select_having GROUP BY n HAVING max(s) IS NOT NULL ORDER BY n;
SELECT n, count(*) FROM rg_select_having GROUP BY n HAVING count(DISTINCT g)=1 ORDER BY n;
SELECT n, count(*) FROM rg_select_having GROUP BY n HAVING bool_or(n=4) ORDER BY n;
SELECT n, count(*) FROM rg_select_having GROUP BY n HAVING FALSE ORDER BY n;
SELECT g,s, count(*) FROM rg_select_having GROUP BY g,s HAVING count(*)>1 ORDER BY g,s;
SELECT g,s, count(*) FROM rg_select_having GROUP BY g,s HAVING sum(n)>3 ORDER BY g,s;
SELECT g,s, count(*) FROM rg_select_having GROUP BY g,s HAVING avg(n)>=2 ORDER BY g,s;
SELECT g,s, count(*) FROM rg_select_having GROUP BY g,s HAVING min(id)=1 ORDER BY g,s;
SELECT g,s, count(*) FROM rg_select_having GROUP BY g,s HAVING max(s) IS NOT NULL ORDER BY g,s;
SELECT g,s, count(*) FROM rg_select_having GROUP BY g,s HAVING count(DISTINCT g)=1 ORDER BY g,s;
SELECT g,s, count(*) FROM rg_select_having GROUP BY g,s HAVING bool_or(n=4) ORDER BY g,s;
SELECT g,s, count(*) FROM rg_select_having GROUP BY g,s HAVING FALSE ORDER BY g,s;
SELECT n%2, count(*) FROM rg_select_having GROUP BY n%2 HAVING count(*)>1 ORDER BY n%2;
SELECT n%2, count(*) FROM rg_select_having GROUP BY n%2 HAVING sum(n)>3 ORDER BY n%2;
SELECT n%2, count(*) FROM rg_select_having GROUP BY n%2 HAVING avg(n)>=2 ORDER BY n%2;
SELECT n%2, count(*) FROM rg_select_having GROUP BY n%2 HAVING min(id)=1 ORDER BY n%2;
SELECT n%2, count(*) FROM rg_select_having GROUP BY n%2 HAVING max(s) IS NOT NULL ORDER BY n%2;
SELECT n%2, count(*) FROM rg_select_having GROUP BY n%2 HAVING count(DISTINCT g)=1 ORDER BY n%2;
SELECT n%2, count(*) FROM rg_select_having GROUP BY n%2 HAVING bool_or(n=4) ORDER BY n%2;
SELECT n%2, count(*) FROM rg_select_having GROUP BY n%2 HAVING FALSE ORDER BY n%2;
SELECT id, count(*) FROM rg_select_having GROUP BY id HAVING count(*)>1 ORDER BY id;
SELECT id, count(*) FROM rg_select_having GROUP BY id HAVING sum(n)>3 ORDER BY id;
SELECT id, count(*) FROM rg_select_having GROUP BY id HAVING avg(n)>=2 ORDER BY id;
SELECT id, count(*) FROM rg_select_having GROUP BY id HAVING min(id)=1 ORDER BY id;
SELECT id, count(*) FROM rg_select_having GROUP BY id HAVING max(s) IS NOT NULL ORDER BY id;
SELECT id, count(*) FROM rg_select_having GROUP BY id HAVING count(DISTINCT g)=1 ORDER BY id;
SELECT id, count(*) FROM rg_select_having GROUP BY id HAVING bool_or(n=4) ORDER BY id;
SELECT id, count(*) FROM rg_select_having GROUP BY id HAVING FALSE ORDER BY id;
SELECT count(*) FROM rg_select_having HAVING sum(n)>0;
SELECT 1 FROM rg_select_having HAVING FALSE;
SELECT g FROM rg_select_having HAVING count(*)>1;
SELECT s FROM rg_select_having GROUP BY id ORDER BY id;
SELECT g FROM rg_select_having GROUP BY g HAVING n>0 ORDER BY g;

-- feature grouping sets
SELECT g,s,count(*) FROM rg_select_having GROUP BY ROLLUP(g,s) ORDER BY g,s,3;
SELECT g,s,count(*) FROM rg_select_having GROUP BY CUBE(g,s) ORDER BY g,s,3;
SELECT g,s,count(*) FROM rg_select_having GROUP BY GROUPING SETS ((g),(s),()) ORDER BY g,s,3;

-- feature base tables
DROP TABLE rg_select_having;
