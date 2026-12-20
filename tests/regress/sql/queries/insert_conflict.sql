-- Derived from the PostgreSQL regression tests (PostgreSQL License)

-- feature base tables
CREATE TABLE rg_insert_conflict (id int PRIMARY KEY, g int, n int, s text);
INSERT INTO rg_insert_conflict VALUES (1,1,4,'a'),(2,1,2,'b'),(3,2,NULL,'a'),(4,2,4,NULL),(5,NULL,0,'c'),(6,1,2,'b');

-- feature ON CONFLICT
INSERT INTO rg_insert_conflict(id) VALUES (1) ON CONFLICT  DO NOTHING;
INSERT INTO rg_insert_conflict VALUES (1,1,2,'x') ON CONFLICT  DO UPDATE SET n=excluded.n;
INSERT INTO rg_insert_conflict VALUES (1,1,2,'x') ON CONFLICT  DO UPDATE SET n=7 WHERE FALSE;
INSERT INTO rg_insert_conflict VALUES (1,1,2,'x') ON CONFLICT  DO UPDATE SET g=rg_insert_conflict.g+1;
INSERT INTO rg_insert_conflict VALUES (1,1,2,'x') ON CONFLICT  DO UPDATE SET s=excluded.s WHERE excluded.g=1;
INSERT INTO rg_insert_conflict(id) VALUES (9) ON CONFLICT  DO NOTHING;
INSERT INTO rg_insert_conflict VALUES (9,1,2,'x') ON CONFLICT  DO UPDATE SET n=excluded.n;
INSERT INTO rg_insert_conflict VALUES (9,1,2,'x') ON CONFLICT  DO UPDATE SET n=7 WHERE FALSE;
INSERT INTO rg_insert_conflict VALUES (9,1,2,'x') ON CONFLICT  DO UPDATE SET g=rg_insert_conflict.g+1;
INSERT INTO rg_insert_conflict VALUES (9,1,2,'x') ON CONFLICT  DO UPDATE SET s=excluded.s WHERE excluded.g=1;
INSERT INTO rg_insert_conflict(id) VALUES (1) ON CONFLICT (id) DO NOTHING;
INSERT INTO rg_insert_conflict VALUES (1,1,2,'x') ON CONFLICT (id) DO UPDATE SET n=excluded.n;
INSERT INTO rg_insert_conflict VALUES (1,1,2,'x') ON CONFLICT (id) DO UPDATE SET n=7 WHERE FALSE;
INSERT INTO rg_insert_conflict VALUES (1,1,2,'x') ON CONFLICT (id) DO UPDATE SET g=rg_insert_conflict.g+1;
INSERT INTO rg_insert_conflict VALUES (1,1,2,'x') ON CONFLICT (id) DO UPDATE SET s=excluded.s WHERE excluded.g=1;
INSERT INTO rg_insert_conflict(id) VALUES (9) ON CONFLICT (id) DO NOTHING;
INSERT INTO rg_insert_conflict VALUES (9,1,2,'x') ON CONFLICT (id) DO UPDATE SET n=excluded.n;
INSERT INTO rg_insert_conflict VALUES (9,1,2,'x') ON CONFLICT (id) DO UPDATE SET n=7 WHERE FALSE;
INSERT INTO rg_insert_conflict VALUES (9,1,2,'x') ON CONFLICT (id) DO UPDATE SET g=rg_insert_conflict.g+1;
INSERT INTO rg_insert_conflict VALUES (9,1,2,'x') ON CONFLICT (id) DO UPDATE SET s=excluded.s WHERE excluded.g=1;
INSERT INTO rg_insert_conflict(id) VALUES (1) ON CONFLICT ON CONSTRAINT rg_insert_conflict_pkey DO NOTHING;
INSERT INTO rg_insert_conflict VALUES (1,1,2,'x') ON CONFLICT ON CONSTRAINT rg_insert_conflict_pkey DO UPDATE SET n=excluded.n;
INSERT INTO rg_insert_conflict VALUES (1,1,2,'x') ON CONFLICT ON CONSTRAINT rg_insert_conflict_pkey DO UPDATE SET n=7 WHERE FALSE;
INSERT INTO rg_insert_conflict VALUES (1,1,2,'x') ON CONFLICT ON CONSTRAINT rg_insert_conflict_pkey DO UPDATE SET g=rg_insert_conflict.g+1;
INSERT INTO rg_insert_conflict VALUES (1,1,2,'x') ON CONFLICT ON CONSTRAINT rg_insert_conflict_pkey DO UPDATE SET s=excluded.s WHERE excluded.g=1;
INSERT INTO rg_insert_conflict(id) VALUES (9) ON CONFLICT ON CONSTRAINT rg_insert_conflict_pkey DO NOTHING;
INSERT INTO rg_insert_conflict VALUES (9,1,2,'x') ON CONFLICT ON CONSTRAINT rg_insert_conflict_pkey DO UPDATE SET n=excluded.n;
INSERT INTO rg_insert_conflict VALUES (9,1,2,'x') ON CONFLICT ON CONSTRAINT rg_insert_conflict_pkey DO UPDATE SET n=7 WHERE FALSE;
INSERT INTO rg_insert_conflict VALUES (9,1,2,'x') ON CONFLICT ON CONSTRAINT rg_insert_conflict_pkey DO UPDATE SET g=rg_insert_conflict.g+1;
INSERT INTO rg_insert_conflict VALUES (9,1,2,'x') ON CONFLICT ON CONSTRAINT rg_insert_conflict_pkey DO UPDATE SET s=excluded.s WHERE excluded.g=1;
INSERT INTO rg_insert_conflict(id) VALUES (1) ON CONFLICT (g) DO NOTHING;
INSERT INTO rg_insert_conflict VALUES (1,1,2,'x') ON CONFLICT (g) DO UPDATE SET n=excluded.n;
INSERT INTO rg_insert_conflict VALUES (1,1,2,'x') ON CONFLICT (g) DO UPDATE SET n=7 WHERE FALSE;
INSERT INTO rg_insert_conflict VALUES (1,1,2,'x') ON CONFLICT (g) DO UPDATE SET g=rg_insert_conflict.g+1;
INSERT INTO rg_insert_conflict VALUES (1,1,2,'x') ON CONFLICT (g) DO UPDATE SET s=excluded.s WHERE excluded.g=1;
INSERT INTO rg_insert_conflict(id) VALUES (9) ON CONFLICT (g) DO NOTHING;
INSERT INTO rg_insert_conflict VALUES (9,1,2,'x') ON CONFLICT (g) DO UPDATE SET n=excluded.n;
INSERT INTO rg_insert_conflict VALUES (9,1,2,'x') ON CONFLICT (g) DO UPDATE SET n=7 WHERE FALSE;
INSERT INTO rg_insert_conflict VALUES (9,1,2,'x') ON CONFLICT (g) DO UPDATE SET g=rg_insert_conflict.g+1;
INSERT INTO rg_insert_conflict VALUES (9,1,2,'x') ON CONFLICT (g) DO UPDATE SET s=excluded.s WHERE excluded.g=1;
INSERT INTO rg_insert_conflict(id) VALUES (1),(1) ON CONFLICT (id) DO UPDATE SET n=0;
SELECT * FROM rg_insert_conflict ORDER BY id;

-- feature base tables
DROP TABLE rg_insert_conflict;
