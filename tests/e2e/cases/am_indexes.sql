-- Hash, GIN and GiST indexes, exclusion constraints, operator classes,
-- catalog display and EXPLAIN shapes. Index scans must return exactly
-- what a sequential scan returns; enable_seqscan = off makes PostgreSQL
-- pick the index on these small tables, as rattleDB always does.

-- setup
DROP TABLE IF EXISTS ami_h;
-- setup
DROP TABLE IF EXISTS ami_j;
-- setup
DROP TABLE IF EXISTS ami_a;
-- setup
DROP TABLE IF EXISTS ami_r;
-- setup
DROP TABLE IF EXISTS ami_book;
-- setup
DROP TABLE IF EXISTS ami_x;
-- setup
DROP TABLE IF EXISTS ami_d;
-- setup
CREATE EXTENSION IF NOT EXISTS btree_gist;

SET enable_seqscan = off;
SHOW enable_seqscan;
SHOW gin_pending_list_limit;

-- Hash
CREATE TABLE ami_h (id int PRIMARY KEY, a int, s varchar(10));
INSERT INTO ami_h SELECT g, g % 7, 'v' || (g % 5) FROM generate_series(1, 60) g;
INSERT INTO ami_h VALUES (61, NULL, NULL);
CREATE INDEX ami_h_a ON ami_h USING hash (a);
CREATE INDEX ami_h_s ON ami_h USING hash (s) WITH (fillfactor = 70);
SELECT id FROM ami_h WHERE a = 3 ORDER BY id;
SELECT id FROM ami_h WHERE s = 'v2' AND id < 20 ORDER BY id;
SELECT count(*) FROM ami_h WHERE a IS NULL;
SELECT count(*) FROM ami_h WHERE a = 99;
EXPLAIN (COSTS OFF) SELECT id FROM ami_h WHERE a = 1;
EXPLAIN (COSTS OFF) SELECT id FROM ami_h WHERE a = 1 AND id > 3;
EXPLAIN (COSTS OFF) DELETE FROM ami_h WHERE a = 1;
UPDATE ami_h SET a = 100 WHERE id = 5;
DELETE FROM ami_h WHERE a = 6;
SELECT id FROM ami_h WHERE a = 100 ORDER BY id;
SELECT count(*) FROM ami_h WHERE a = 6;
SELECT indexdef FROM pg_indexes WHERE tablename = 'ami_h' ORDER BY indexname;
CREATE INDEX ami_h_bad ON ami_h USING hash (a, s);
CREATE UNIQUE INDEX ami_h_bad ON ami_h USING hash (a);
CREATE INDEX ami_h_bad ON ami_h USING hash (a DESC);
CREATE INDEX ami_h_bad ON ami_h USING hash (a) INCLUDE (s);
CREATE INDEX ami_h_bad ON ami_h USING hash (a) WITH (fillfactor = 5);
CREATE INDEX ami_h_bad ON ami_h USING foo (a);
CREATE INDEX ami_h_bad ON ami_h USING gin (a);
CREATE INDEX ami_h_bad ON ami_h USING btree (a text_ops);
CREATE INDEX ami_h_ok ON ami_h USING btree (a int4_ops);
DROP INDEX ami_h_ok;

-- GIN on jsonb
CREATE TABLE ami_j (id int PRIMARY KEY, j jsonb);
INSERT INTO ami_j VALUES (1, '{"a": 1, "b": [1, 2]}'), (2, '{"a": 2}'), (3, '{"b": {"c": 3}}'),
  (4, '[1, "a", {"a": 1}]'), (5, '"a"'), (6, '{}'), (7, NULL), (8, '{"a": null, "d": true}');
CREATE INDEX ami_j_ops ON ami_j USING gin (j);
CREATE INDEX ami_j_path ON ami_j USING gin (j jsonb_path_ops) WITH (fastupdate = off, gin_pending_list_limit = 128);
SELECT id FROM ami_j WHERE j @> '{"a": 1}' ORDER BY id;
SELECT id FROM ami_j WHERE j @> '{}' ORDER BY id;
SELECT id FROM ami_j WHERE j @> '[1]' ORDER BY id;
SELECT id FROM ami_j WHERE j @> '{"b": {"c": 3}}' ORDER BY id;
SELECT id FROM ami_j WHERE j ? 'a' ORDER BY id;
SELECT id FROM ami_j WHERE j ?| ARRAY['b', 'd'] ORDER BY id;
SELECT id FROM ami_j WHERE j ?& ARRAY['a', 'b'] ORDER BY id;
SELECT id FROM ami_j WHERE j ?& ARRAY[]::text[] ORDER BY id;
SELECT id FROM ami_j WHERE j @> '{"a": null}' ORDER BY id;
EXPLAIN (COSTS OFF) SELECT id FROM ami_j WHERE j ? 'a';
EXPLAIN (COSTS OFF) SELECT id FROM ami_j WHERE j ?& '{b}';
SELECT indexdef FROM pg_indexes WHERE tablename = 'ami_j' ORDER BY indexname;
CREATE INDEX ami_j_bad ON ami_j USING gin (j) WITH (fillfactor = 50);
CREATE INDEX ami_j_bad ON ami_j USING gin (j) WITH (fastupdate = maybe);
CREATE INDEX ami_j_bad ON ami_j USING gin (j) WITH (gin_pending_list_limit = 10);
CREATE INDEX ami_j_bad ON ami_j USING gin (j foo_ops);
CREATE INDEX ami_j_bad ON ami_j USING gin (j array_ops);

-- GIN on arrays
CREATE TABLE ami_a (id int PRIMARY KEY, arr int[], tags text[]);
INSERT INTO ami_a VALUES (1, '{1,2,3}', '{a,b}'), (2, '{2,3}', '{b}'), (3, '{}', '{}'), (4, NULL, NULL),
  (5, '{3,NULL}', '{c,NULL}'), (6, '{1,1,1}', '{a}');
CREATE INDEX ami_a_arr ON ami_a USING gin (arr);
CREATE INDEX ami_a_tags ON ami_a USING gin (tags);
SELECT id FROM ami_a WHERE arr && '{1}' ORDER BY id;
SELECT id FROM ami_a WHERE arr @> '{2,3}' ORDER BY id;
SELECT id FROM ami_a WHERE arr @> '{}' ORDER BY id;
SELECT id FROM ami_a WHERE arr <@ '{1,2,3}' ORDER BY id;
SELECT id FROM ami_a WHERE arr = '{2,3}' ORDER BY id;
SELECT id FROM ami_a WHERE tags && ARRAY['a', 'c'] ORDER BY id;
SELECT id FROM ami_a WHERE '{1}' && arr ORDER BY id;
EXPLAIN (COSTS OFF) SELECT id FROM ami_a WHERE arr && '{1}';
EXPLAIN (COSTS OFF) SELECT id FROM ami_a WHERE tags @> '{a,b}';
UPDATE ami_a SET arr = '{9}' WHERE id = 2;
SELECT id FROM ami_a WHERE arr && '{2,9}' ORDER BY id;

-- GiST on ranges and multiranges
CREATE TABLE ami_r (id int PRIMARY KEY, r int4range, m int4multirange, t tsrange);
INSERT INTO ami_r SELECT g, int4range(g, g + g % 5 + 1), int4multirange(int4range(g, g + 2), int4range(g + 10, g + 12)),
  tsrange('2020-01-01'::timestamp + g * interval '1 day', '2020-01-01'::timestamp + (g + 3) * interval '1 day')
  FROM generate_series(1, 40) g;
INSERT INTO ami_r VALUES (41, 'empty', '{}', 'empty'), (42, NULL, NULL, NULL), (43, '(,5)', '{(,3)}', '(,)'),
  (44, '[30,)', '{[30,)}', '["2020-02-01",)');
CREATE INDEX ami_r_r ON ami_r USING gist (r);
CREATE INDEX ami_r_m ON ami_r USING gist (m) WITH (buffering = auto, fillfactor = 80);
CREATE INDEX ami_r_t ON ami_r USING gist (t);
SELECT id FROM ami_r WHERE r && '[10,12)' ORDER BY id;
SELECT id FROM ami_r WHERE r @> 7 ORDER BY id;
SELECT id FROM ami_r WHERE r @> '[3,4)'::int4range ORDER BY id;
SELECT id FROM ami_r WHERE r <@ '[1,6)' ORDER BY id;
SELECT id FROM ami_r WHERE r << '[4,5)' ORDER BY id;
SELECT id FROM ami_r WHERE r >> '[37,38)' ORDER BY id;
SELECT id FROM ami_r WHERE r &< '[3,4)' ORDER BY id;
SELECT id FROM ami_r WHERE r &> '[39,40)' ORDER BY id;
SELECT id FROM ami_r WHERE r -|- '[20,21)' ORDER BY id;
SELECT id FROM ami_r WHERE r = '[5,6)' ORDER BY id;
SELECT id FROM ami_r WHERE r = 'empty' ORDER BY id;
SELECT id FROM ami_r WHERE r <@ '[1,3)' AND r <@ 'empty' ORDER BY id;
SELECT id FROM ami_r WHERE 7 <@ r ORDER BY id;
SELECT id FROM ami_r WHERE m && '{[11,12)}' ORDER BY id;
SELECT id FROM ami_r WHERE m @> 25 ORDER BY id;
SELECT id FROM ami_r WHERE t && tsrange('2020-01-10', '2020-01-11') ORDER BY id;
SELECT id FROM ami_r WHERE t @> '2020-02-15'::timestamp ORDER BY id;
EXPLAIN (COSTS OFF) SELECT id FROM ami_r WHERE r && '[1,5)';
EXPLAIN (COSTS OFF) SELECT id FROM ami_r WHERE '[1,5)'::int4range && r;
EXPLAIN (COSTS OFF) SELECT id FROM ami_r WHERE 3 <@ r;
EXPLAIN (COSTS OFF) SELECT id FROM ami_r WHERE r && int4range(1, 5);
SELECT indexdef FROM pg_indexes WHERE tablename = 'ami_r' ORDER BY indexname;
CREATE INDEX ami_r_bad ON ami_r USING gist (r) WITH (buffering = maybe);
CREATE INDEX ami_r_bad ON ami_r USING gist (r jsonb_ops);
CREATE INDEX ami_r_bad ON ami_r USING gist (r NULLS FIRST);

-- Exclusion constraints
CREATE TABLE ami_book (id int, room int, during tsrange, EXCLUDE USING gist (room WITH =, during WITH &&));
INSERT INTO ami_book VALUES (1, 1, '[2020-01-01, 2020-01-03)'), (2, 2, '[2020-01-01, 2020-01-03)');
INSERT INTO ami_book VALUES (3, 1, '[2020-01-02, 2020-01-05)');
INSERT INTO ami_book VALUES (3, 1, '[2020-01-03, 2020-01-05)');
INSERT INTO ami_book VALUES (4, NULL, '[2020-01-01, 2020-01-09)'), (5, NULL, '[2020-01-01, 2020-01-09)');
INSERT INTO ami_book VALUES (6, 1, NULL), (7, 1, NULL);
UPDATE ami_book SET during = '[2020-01-02, 2020-01-04)' WHERE id = 1;
UPDATE ami_book SET during = '[2020-01-01, 2020-01-02)' WHERE id = 1;
INSERT INTO ami_book VALUES (8, 3, '[2020-01-01, 2020-01-03)'), (9, 3, '[2020-01-02, 2020-01-04)');
SELECT id, room, during FROM ami_book ORDER BY id;
SELECT conname, contype, pg_get_constraintdef(oid) FROM pg_constraint WHERE conrelid = 'ami_book'::regclass ORDER BY conname;
SELECT conexclop FROM pg_constraint WHERE conname = 'ami_book_room_during_excl';
SELECT indexdef FROM pg_indexes WHERE tablename = 'ami_book';
SELECT c.relname, a.amname FROM pg_class c JOIN pg_am a ON a.oid = c.relam WHERE c.relname LIKE 'ami_%' AND c.relkind = 'i' ORDER BY c.relname;
SELECT indisunique, indisexclusion, indimmediate, indoption FROM pg_index WHERE indrelid = 'ami_book'::regclass;

CREATE TABLE ami_x (i int, r int4range);
INSERT INTO ami_x VALUES (1, '[1,5)'), (2, '[3,8)');
ALTER TABLE ami_x ADD CONSTRAINT ami_xe EXCLUDE USING gist (r WITH &&);
ALTER TABLE ami_x ADD CONSTRAINT ami_xe EXCLUDE USING gist (r WITH &&) WHERE (i > 1);
INSERT INTO ami_x VALUES (3, '[4,6)');
INSERT INTO ami_x VALUES (0, '[4,6)');
SELECT pg_get_constraintdef(oid), pg_get_constraintdef(oid, true) FROM pg_constraint WHERE conname = 'ami_xe';
ALTER TABLE ami_x ADD CONSTRAINT ami_xh EXCLUDE USING hash (i WITH =);
INSERT INTO ami_x VALUES (2, '[100,101)');
INSERT INTO ami_x VALUES (NULL, '[200,201)'), (NULL, '[300,301)');
ALTER TABLE ami_x ADD CONSTRAINT ami_xb EXCLUDE USING btree (i WITH =) WHERE (i > 1);
INSERT INTO ami_x VALUES (1, '[400,401)');
ALTER TABLE ami_x ADD CONSTRAINT ami_bad EXCLUDE USING gist (r WITH <<);
ALTER TABLE ami_x ADD CONSTRAINT ami_bad EXCLUDE USING gist (i WITH <>);
ALTER TABLE ami_x ADD CONSTRAINT ami_bad EXCLUDE USING gin (r WITH &&);
ALTER TABLE ami_x ADD CONSTRAINT ami_bad EXCLUDE USING btree (i WITH <);
ALTER TABLE ami_x ADD CONSTRAINT ami_bad EXCLUDE USING btree (i WITH <>);
ALTER TABLE ami_x ADD CONSTRAINT ami_bad EXCLUDE USING hash (i WITH <>);
ALTER TABLE ami_x ADD CONSTRAINT ami_bad EXCLUDE USING hash (r WITH &&);
ALTER TABLE ami_x ADD CONSTRAINT ami_bad EXCLUDE USING gist (i WITH <);
SELECT conname, pg_get_constraintdef(oid) FROM pg_constraint WHERE conrelid = 'ami_x'::regclass ORDER BY conname;
SELECT i, r FROM ami_x ORDER BY i, r;

CREATE TABLE ami_d (id int, r int4range, EXCLUDE USING gist (r WITH &&) DEFERRABLE INITIALLY DEFERRED);
BEGIN;
INSERT INTO ami_d VALUES (1, '[1,5)'), (2, '[3,8)');
UPDATE ami_d SET r = '[5,8)' WHERE id = 2;
COMMIT;
BEGIN;
INSERT INTO ami_d VALUES (3, '[6,7)');
COMMIT;
BEGIN;
SET CONSTRAINTS ALL IMMEDIATE;
INSERT INTO ami_d VALUES (4, '[0,2)');
ROLLBACK;
SELECT id, r FROM ami_d ORDER BY id;
SELECT pg_get_constraintdef(oid) FROM pg_constraint WHERE conrelid = 'ami_d'::regclass;

-- Exception blocks and temporary tables
DO $$ BEGIN BEGIN INSERT INTO ami_d VALUES (5, '[100,110)'); INSERT INTO ami_x VALUES (2, '[900,901)'); EXCEPTION WHEN exclusion_violation THEN RAISE NOTICE 'caught %', SQLSTATE; END; INSERT INTO ami_d VALUES (6, '[105,106)'); END $$;
DO $$ BEGIN BEGIN INSERT INTO ami_x VALUES (6, '[500,510)'); RAISE EXCEPTION 'undo'; EXCEPTION WHEN raise_exception THEN NULL; END; INSERT INTO ami_x VALUES (7, '[505,506)'); END $$;
SELECT id, r FROM ami_d ORDER BY id;
CREATE TEMP TABLE ami_tmp (r numrange, EXCLUDE USING gist (r WITH &&));
INSERT INTO ami_tmp VALUES ('[0.5,0.75)'), ('[0.75,1)'), ('(,0)');
INSERT INTO ami_tmp VALUES ('[0.7,0.8)');
INSERT INTO ami_tmp VALUES ('[-5,-4)');
SELECT r FROM ami_tmp WHERE r && '[0.6,0.9)' ORDER BY r;
DROP TABLE ami_tmp;

-- Catalog rows of the shipped classes
SELECT oid, amname, amhandler, amtype FROM pg_am WHERE amname IN ('heap', 'btree', 'hash', 'gin', 'gist') ORDER BY oid;
SELECT opcname, opcmethod, opcintype, opcdefault FROM pg_opclass WHERE oid IN (10020, 10037, 10064, 10078, 10082, 10090, 10091) ORDER BY oid;
SELECT opfname FROM pg_opfamily WHERE oid IN (SELECT opcfamily FROM pg_opclass WHERE oid IN (10090, 10091, 10078)) ORDER BY opfname;
SELECT amopstrategy, amopopr FROM pg_amop WHERE amopfamily = (SELECT opcfamily FROM pg_opclass WHERE oid = 10090) ORDER BY amopstrategy;
SELECT c.relname, i.indclass, i.indoption FROM pg_index i JOIN pg_class c ON c.oid = i.indexrelid WHERE c.relname LIKE 'ami_%' AND c.relname <> 'ami_book_room_during_excl' ORDER BY c.relname;

DROP TABLE ami_h;
DROP TABLE ami_j;
DROP TABLE ami_a;
DROP TABLE ami_r;
DROP TABLE ami_book;
DROP TABLE ami_x;
DROP TABLE ami_d;
DROP EXTENSION IF EXISTS ami_missing;
DROP EXTENSION ami_missing;
DROP EXTENSION btree_gist;
