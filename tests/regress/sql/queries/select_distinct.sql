-- Derived from the PostgreSQL regression tests (PostgreSQL License)

-- feature base tables
CREATE TABLE rg_select_distinct (id int PRIMARY KEY, g int, n int, s text);
INSERT INTO rg_select_distinct VALUES (1,1,4,'a'),(2,1,2,'b'),(3,2,NULL,'a'),(4,2,4,NULL),(5,NULL,0,'c'),(6,1,2,'b');

-- feature DISTINCT
SELECT DISTINCT g FROM rg_select_distinct ORDER BY 1;
SELECT DISTINCT g FROM rg_select_distinct ORDER BY 1 LIMIT 2;
SELECT DISTINCT g FROM rg_select_distinct ORDER BY 1 OFFSET 1;
SELECT DISTINCT n FROM rg_select_distinct ORDER BY 1;
SELECT DISTINCT n FROM rg_select_distinct ORDER BY 1 LIMIT 2;
SELECT DISTINCT n FROM rg_select_distinct ORDER BY 1 OFFSET 1;
SELECT DISTINCT s FROM rg_select_distinct ORDER BY 1;
SELECT DISTINCT s FROM rg_select_distinct ORDER BY 1 LIMIT 2;
SELECT DISTINCT s FROM rg_select_distinct ORDER BY 1 OFFSET 1;
SELECT DISTINCT g,n FROM rg_select_distinct ORDER BY 1,2;
SELECT DISTINCT g,n FROM rg_select_distinct ORDER BY 1,2 LIMIT 2;
SELECT DISTINCT g,n FROM rg_select_distinct ORDER BY 1,2 OFFSET 1;
SELECT DISTINCT s,g FROM rg_select_distinct ORDER BY 1,2;
SELECT DISTINCT s,g FROM rg_select_distinct ORDER BY 1,2 LIMIT 2;
SELECT DISTINCT s,g FROM rg_select_distinct ORDER BY 1,2 OFFSET 1;
SELECT DISTINCT n,s,g FROM rg_select_distinct ORDER BY 1,2,3;
SELECT DISTINCT n,s,g FROM rg_select_distinct ORDER BY 1,2,3 LIMIT 2;
SELECT DISTINCT n,s,g FROM rg_select_distinct ORDER BY 1,2,3 OFFSET 1;
SELECT DISTINCT id FROM rg_select_distinct ORDER BY 1;
SELECT DISTINCT id FROM rg_select_distinct ORDER BY 1 LIMIT 2;
SELECT DISTINCT id FROM rg_select_distinct ORDER BY 1 OFFSET 1;
SELECT DISTINCT n+g FROM rg_select_distinct ORDER BY 1;
SELECT DISTINCT n+g FROM rg_select_distinct ORDER BY 1 LIMIT 2;
SELECT DISTINCT n+g FROM rg_select_distinct ORDER BY 1 OFFSET 1;
SELECT DISTINCT coalesce(g,0) FROM rg_select_distinct ORDER BY 1;
SELECT DISTINCT coalesce(g,0) FROM rg_select_distinct ORDER BY 1 LIMIT 2;
SELECT DISTINCT coalesce(g,0) FROM rg_select_distinct ORDER BY 1 OFFSET 1;
SELECT DISTINCT s IS NULL FROM rg_select_distinct ORDER BY 1;
SELECT DISTINCT s IS NULL FROM rg_select_distinct ORDER BY 1 LIMIT 2;
SELECT DISTINCT s IS NULL FROM rg_select_distinct ORDER BY 1 OFFSET 1;
SELECT DISTINCT ON (g) * FROM rg_select_distinct ORDER BY g,id;
SELECT DISTINCT ON (g) * FROM rg_select_distinct ORDER BY g,n DESC,id;
SELECT DISTINCT ON (g) * FROM rg_select_distinct ORDER BY g,s NULLS FIRST,id;
SELECT DISTINCT ON (n) * FROM rg_select_distinct ORDER BY n,id;
SELECT DISTINCT ON (n) * FROM rg_select_distinct ORDER BY n,n DESC,id;
SELECT DISTINCT ON (n) * FROM rg_select_distinct ORDER BY n,s NULLS FIRST,id;
SELECT DISTINCT ON (s) * FROM rg_select_distinct ORDER BY s,id;
SELECT DISTINCT ON (s) * FROM rg_select_distinct ORDER BY s,n DESC,id;
SELECT DISTINCT ON (s) * FROM rg_select_distinct ORDER BY s,s NULLS FIRST,id;
SELECT DISTINCT ON (g,n) * FROM rg_select_distinct ORDER BY g,n,id;
SELECT DISTINCT ON (g,n) * FROM rg_select_distinct ORDER BY g,n,n DESC,id;
SELECT DISTINCT ON (g,n) * FROM rg_select_distinct ORDER BY g,n,s NULLS FIRST,id;
SELECT DISTINCT ON (lower(s)) * FROM rg_select_distinct ORDER BY lower(s),id;
SELECT DISTINCT ON (lower(s)) * FROM rg_select_distinct ORDER BY lower(s),n DESC,id;
SELECT DISTINCT ON (lower(s)) * FROM rg_select_distinct ORDER BY lower(s),s NULLS FIRST,id;
SELECT DISTINCT n FROM rg_select_distinct ORDER BY id;
SELECT DISTINCT ON(g) * FROM rg_select_distinct ORDER BY n,id;

-- feature base tables
DROP TABLE rg_select_distinct;
