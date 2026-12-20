-- Derived from the PostgreSQL regression tests (PostgreSQL License)

-- feature base tables
CREATE TABLE rg_idx (id int PRIMARY KEY, g int, n int, s text);
INSERT INTO rg_idx VALUES (1,1,4,'a'),(2,1,2,'b'),(3,2,NULL,'a'),(4,2,4,NULL),(5,NULL,0,'c'),(6,1,2,'b');

-- feature indexes
CREATE INDEX rg_ix0 ON rg_idx (id);
REINDEX INDEX rg_ix0;
DROP INDEX IF EXISTS rg_ix0;
CREATE INDEX rg_ix1 ON rg_idx (n DESC NULLS FIRST);
REINDEX INDEX rg_ix1;
DROP INDEX IF EXISTS rg_ix1;
CREATE INDEX rg_ix2 ON rg_idx (g,n);
REINDEX INDEX rg_ix2;
DROP INDEX IF EXISTS rg_ix2;
CREATE INDEX rg_ix3 ON rg_idx (lower(s));
REINDEX INDEX rg_ix3;
DROP INDEX IF EXISTS rg_ix3;
CREATE INDEX rg_ix4 ON rg_idx (id) WHERE n>1;
REINDEX INDEX rg_ix4;
DROP INDEX IF EXISTS rg_ix4;
CREATE INDEX rg_ix5 ON rg_idx (g) INCLUDE (s);
REINDEX INDEX rg_ix5;
DROP INDEX IF EXISTS rg_ix5;
CREATE INDEX rg_ix6 ON rg_idx USING hash (s);
REINDEX INDEX rg_ix6;
DROP INDEX IF EXISTS rg_ix6;
CREATE INDEX rg_ix7 ON rg_idx (n) WITH (fillfactor=80);
REINDEX INDEX rg_ix7;
DROP INDEX IF EXISTS rg_ix7;
CREATE INDEX rg_ix8 ON rg_idx (missing);
REINDEX INDEX rg_ix8;
DROP INDEX IF EXISTS rg_ix8;
CREATE UNIQUE INDEX rg_u1 ON rg_idx(n);
CREATE UNIQUE INDEX rg_u2 ON rg_idx(id);
CREATE INDEX IF NOT EXISTS rg_u2 ON rg_idx(g);
ALTER INDEX rg_u2 RENAME TO rg_renamed;
DROP INDEX rg_renamed;

-- feature base tables
DROP TABLE rg_idx;
