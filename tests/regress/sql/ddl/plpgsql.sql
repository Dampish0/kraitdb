-- Derived from the PostgreSQL regression tests (PostgreSQL License)

-- feature PL/pgSQL
CREATE OR REPLACE FUNCTION rg_f(x int) RETURNS int LANGUAGE plpgsql AS $$ BEGIN RETURN x+1; END $$;
SELECT rg_f(1);
SELECT rg_f(-1);
SELECT rg_f(NULL);
SELECT rg_f(0);
SELECT rg_f(2147483647);
CREATE OR REPLACE FUNCTION rg_f(x int) RETURNS int LANGUAGE plpgsql AS $$ BEGIN IF x<0 THEN RAISE EXCEPTION 'negative'; END IF; RETURN x; END $$;
SELECT rg_f(1);
SELECT rg_f(-1);
SELECT rg_f(NULL);
SELECT rg_f(0);
SELECT rg_f(2147483647);
CREATE OR REPLACE FUNCTION rg_f(x int) RETURNS int LANGUAGE plpgsql AS $$ BEGIN RETURN 100 / x; EXCEPTION WHEN division_by_zero THEN RETURN NULL; END $$;
SELECT rg_f(1);
SELECT rg_f(-1);
SELECT rg_f(NULL);
SELECT rg_f(0);
SELECT rg_f(2147483647);
CREATE OR REPLACE FUNCTION rg_f(x int) RETURNS int LANGUAGE plpgsql AS $$ BEGIN RETURN coalesce(x,42); END $$;
SELECT rg_f(1);
SELECT rg_f(-1);
SELECT rg_f(NULL);
SELECT rg_f(0);
SELECT rg_f(2147483647);
DO $$ BEGIN RAISE NOTICE 'hello'; END $$;
DROP FUNCTION rg_f(int);

-- feature SQL functions
CREATE FUNCTION rg_double(int) RETURNS int LANGUAGE sql IMMUTABLE AS $$ SELECT $1*2 $$;
SELECT rg_double(5);
DROP FUNCTION rg_double(int);
