-- Derived from the PostgreSQL regression tests (PostgreSQL License)

-- feature domains
CREATE DOMAIN rg_score AS int DEFAULT 1 CHECK (VALUE BETWEEN 0 AND 100);
CREATE DOMAIN rg_short AS varchar(5) NOT NULL CHECK (VALUE <> '');
SELECT -1::rg_score;
SELECT -1::rg_score + 1;
SELECT 0::rg_score;
SELECT 0::rg_score + 1;
SELECT 1::rg_score;
SELECT 1::rg_score + 1;
SELECT 100::rg_score;
SELECT 100::rg_score + 1;
SELECT 101::rg_score;
SELECT 101::rg_score + 1;
SELECT NULL::rg_score;
SELECT NULL::rg_score + 1;
SELECT 'x'::rg_score;
SELECT 'x'::rg_score + 1;
SELECT ''::rg_short;
SELECT 'xy'::rg_short;
SELECT 'abcdef'::rg_short;
SELECT NULL::rg_short;
CREATE TABLE rg_scores (a rg_score, b rg_short);
INSERT INTO rg_scores(b) VALUES ('abc');
INSERT INTO rg_scores VALUES (-1,'bad');
ALTER DOMAIN rg_score ADD CHECK (VALUE < 50);
SELECT * FROM rg_scores ORDER BY a,b;
DROP TABLE rg_scores;
DROP DOMAIN rg_short;
DROP DOMAIN rg_score;
