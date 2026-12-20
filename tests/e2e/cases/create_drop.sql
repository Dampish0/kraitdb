-- CREATE TABLE / DROP TABLE, IF [NOT] EXISTS, identifier folding, the
-- supported column types and the OIDs they report.

-- setup
DROP TABLE IF EXISTS cd_basic;
-- setup
DROP TABLE IF EXISTS cd_types;
-- setup
DROP TABLE IF EXISTS cd_upper;
-- setup
DROP TABLE IF EXISTS "CD_Quoted";

CREATE TABLE cd_basic (id integer, name text);
SELECT * FROM cd_basic;

-- Creating it again is an error; IF NOT EXISTS is a NOTICE.
CREATE TABLE cd_basic (id integer);
CREATE TABLE IF NOT EXISTS cd_basic (id integer);
-- The existing definition is kept (two columns, not one).
SELECT * FROM cd_basic;

DROP TABLE cd_basic;
DROP TABLE cd_basic;
DROP TABLE IF EXISTS cd_basic;
SELECT * FROM cd_basic;

-- Every type name M1 supports, and the OID each column reports.
CREATE TABLE cd_types (
    a boolean,
    b bool,
    c bigint,
    d int8,
    e integer,
    f int,
    g int4,
    h text,
    i varchar,
    j varchar(10),
    k character varying,
    l character varying(3),
    m double precision,
    n float8
);
SELECT * FROM cd_types;
INSERT INTO cd_types VALUES (true, false, 1, 2, 3, 4, 5, 'h', 'i', 'j', 'k', 'l', 1.5, 2.5);
SELECT * FROM cd_types;
DROP TABLE cd_types;

-- Unquoted identifiers fold to lower case; quoted ones keep their case.
CREATE TABLE CD_Upper (ID Integer, MixedCase TEXT);
INSERT INTO cd_upper (id, mixedcase) VALUES (1, 'one');
SELECT ID, MIXEDCASE FROM CD_UPPER;
SELECT * FROM cd_upper;
DROP TABLE Cd_UpPeR;

CREATE TABLE "CD_Quoted" ("Id" int, "two words" text, "select" text);
INSERT INTO "CD_Quoted" VALUES (1, 'a', 'b');
SELECT "Id", "two words", "select" FROM "CD_Quoted";
SELECT * FROM cd_quoted;
SELECT Id FROM "CD_Quoted";
DROP TABLE cd_quoted;
DROP TABLE "CD_Quoted";

-- Duplicate column names.
CREATE TABLE cd_dup (a int, a text);
CREATE TABLE cd_dup (a int, A text);
SELECT * FROM cd_dup;
