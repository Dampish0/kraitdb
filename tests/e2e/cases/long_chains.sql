-- Chains of thousands of ORs and ANDs, as ORMs write them.
CREATE TABLE chain(id int primary key, v int);
INSERT INTO chain SELECT n, n * n FROM generate_series(1, 3000) n;
DO $$ DECLARE q text; r bigint; BEGIN SELECT 'select count(*) from chain where ' || string_agg(format('id = %s and v = %s', n, n * n), ' or ' ORDER BY n) INTO q FROM generate_series(1, 3000) n; EXECUTE q INTO r; RAISE NOTICE 'or: %', r; END $$;
DO $$ DECLARE q text; r bigint; BEGIN SELECT 'select count(*) from chain where ' || string_agg(format('id <> %s', n), ' and ' ORDER BY n) INTO q FROM generate_series(1, 2990) n; EXECUTE q INTO r; RAISE NOTICE 'and: %', r; END $$;
DO $$ DECLARE q text; r bool; BEGIN SELECT 'select ' || string_agg(CASE WHEN n = 700 THEN 'true' WHEN n = 701 THEN '1/0 = 1' ELSE 'false' END, ' or ' ORDER BY n) INTO q FROM generate_series(1, 1500) n; EXECUTE q INTO r; RAISE NOTICE 'first true wins: %', r; END $$;
SELECT true OR false AND false OR NULL, false OR NULL AND true;
-- A serial column settles conflicting inherited defaults with its own sequence.
CREATE TABLE vehicles(id bigserial primary key, name varchar);
CREATE TABLE modes(id bigserial primary key, kind varchar);
CREATE TABLE trains(id bigserial primary key) INHERITS (vehicles, modes);
INSERT INTO trains(name, kind) VALUES ('a', 'b'), ('c', 'd');
SELECT * FROM trains ORDER BY id;
SELECT pg_get_expr(adbin, adrelid) FROM pg_attrdef WHERE adrelid = 'trains'::regclass;
CREATE TABLE planes() INHERITS (vehicles, modes);
CREATE TABLE planes(id bigint) INHERITS (vehicles, modes);
DROP TABLE trains, vehicles, modes, chain;
