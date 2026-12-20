-- Derived from the PostgreSQL regression tests (PostgreSQL License)

-- feature base tables
CREATE TABLE rg_views (id int PRIMARY KEY, g int, n int, s text);
INSERT INTO rg_views VALUES (1,1,4,'a'),(2,1,2,'b'),(3,2,NULL,'a'),(4,2,4,NULL),(5,NULL,0,'c'),(6,1,2,'b');

-- feature views
CREATE VIEW rg_v AS SELECT * FROM rg_views;
SELECT * FROM rg_v ORDER BY id;
UPDATE rg_v SET id=11 WHERE id=99;
CREATE OR REPLACE VIEW rg_v AS SELECT * FROM rg_views;
DROP VIEW rg_v;
CREATE VIEW rg_v AS SELECT id,n FROM rg_views WHERE g=1;
SELECT * FROM rg_v ORDER BY id;
UPDATE rg_v SET id=11 WHERE id=99;
CREATE OR REPLACE VIEW rg_v AS SELECT id,n FROM rg_views WHERE g=1;
DROP VIEW rg_v;
CREATE VIEW rg_v AS SELECT g AS id,count(*) AS n FROM rg_views GROUP BY g;
SELECT * FROM rg_v ORDER BY id;
UPDATE rg_v SET id=11 WHERE id=99;
CREATE OR REPLACE VIEW rg_v AS SELECT g AS id,count(*) AS n FROM rg_views GROUP BY g;
DROP VIEW rg_v;
CREATE VIEW rg_v AS SELECT DISTINCT n AS id FROM rg_views;
SELECT * FROM rg_v ORDER BY id;
UPDATE rg_v SET id=11 WHERE id=99;
CREATE OR REPLACE VIEW rg_v AS SELECT DISTINCT n AS id FROM rg_views;
DROP VIEW rg_v;
CREATE VIEW rg_v AS SELECT 1 AS id;
SELECT * FROM rg_v ORDER BY id;
UPDATE rg_v SET id=11 WHERE id=99;
CREATE OR REPLACE VIEW rg_v AS SELECT 1 AS id;
DROP VIEW rg_v;
CREATE MATERIALIZED VIEW rg_mv AS SELECT * FROM rg_views;
REFRESH MATERIALIZED VIEW rg_mv;
SELECT * FROM rg_mv ORDER BY id;
DROP MATERIALIZED VIEW rg_mv;

-- feature base tables
DROP TABLE rg_views;
