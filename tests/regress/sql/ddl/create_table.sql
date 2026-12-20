-- Derived from the PostgreSQL regression tests (PostgreSQL License)

-- feature base tables
CREATE TABLE rg_ct0 (id int);
DROP TABLE IF EXISTS rg_ct0;
CREATE TABLE rg_ct1 (id int PRIMARY KEY);
DROP TABLE IF EXISTS rg_ct1;
CREATE TABLE rg_ct2 (a int,b text, PRIMARY KEY(a,b));
DROP TABLE IF EXISTS rg_ct2;
CREATE TABLE rg_ct3 (x int NOT NULL DEFAULT 3);
DROP TABLE IF EXISTS rg_ct3;
CREATE TABLE rg_ct4 ("a b" int, "A" text);
DROP TABLE IF EXISTS rg_ct4;
CREATE TABLE rg_ct5 (s character varying(2));
DROP TABLE IF EXISTS rg_ct5;
CREATE TABLE rg_ct6 (a int,a int);
DROP TABLE IF EXISTS rg_ct6;
CREATE TABLE rg_ct7 (a int PRIMARY KEY,b int PRIMARY KEY);
DROP TABLE IF EXISTS rg_ct7;
CREATE TABLE rg_ct8 (a int DEFAULT 1/0);
DROP TABLE IF EXISTS rg_ct8;
CREATE TABLE rg_ct9 (a int DEFAULT NULL);
DROP TABLE IF EXISTS rg_ct9;
CREATE TABLE rg_ct10 (x int DEFAULT 1, y int DEFAULT 2);
DROP TABLE IF EXISTS rg_ct10;
CREATE TABLE rg_ct11 (x int DEFAULT x);
DROP TABLE IF EXISTS rg_ct11;
CREATE TABLE rg_ct12 (x int, PRIMARY KEY(y));
DROP TABLE IF EXISTS rg_ct12;
CREATE TABLE rg_ct13 (x int, PRIMARY KEY(x,x));
DROP TABLE IF EXISTS rg_ct13;
CREATE TABLE rg_ct14 ();
DROP TABLE IF EXISTS rg_ct14;
CREATE TABLE rg_ct (a int);
CREATE TABLE rg_ct (b text);
CREATE TABLE IF NOT EXISTS rg_ct (c boolean);
DROP TABLE rg_ct;
DROP TABLE rg_ct;

-- feature table variants
CREATE TABLE rg_var (k int) WITH (fillfactor=75);
DROP TABLE IF EXISTS rg_var;
CREATE TEMP TABLE rg_var (i int);
DROP TABLE IF EXISTS rg_var;
CREATE UNLOGGED TABLE rg_var (i int);
DROP TABLE IF EXISTS rg_var;
CREATE TABLE rg_var AS SELECT 1 AS a;
DROP TABLE IF EXISTS rg_var;
CREATE TABLE rg_var (i int) PARTITION BY RANGE (i);
DROP TABLE IF EXISTS rg_var;
CREATE TABLE rg_var (a int,b int GENERATED ALWAYS AS (a*2) STORED);
DROP TABLE IF EXISTS rg_var;
