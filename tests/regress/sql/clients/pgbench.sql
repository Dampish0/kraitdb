-- Derived from the PostgreSQL regression tests (PostgreSQL License)

-- feature base tables
CREATE TABLE rg_pb_branches (bid int NOT NULL, bbalance int, filler char(10)) WITH (fillfactor=100);
CREATE TABLE rg_pb_tellers (tid int NOT NULL, tbalance int, filler char(10)) WITH (fillfactor=100);
CREATE TABLE rg_pb_accounts (aid int NOT NULL, abalance int, filler char(10)) WITH (fillfactor=100);

-- feature timestamp
CREATE TABLE rg_pb_history (tid int,bid int,aid int,delta int,mtime timestamp,filler char(22));

-- feature pgbench load
-- stdin "1\t0\t\\N\n"
COPY rg_pb_branches FROM STDIN;
ALTER TABLE rg_pb_branches ADD PRIMARY KEY (bid);
VACUUM ANALYZE rg_pb_branches;
-- stdin "1\t0\t\\N\n"
COPY rg_pb_tellers FROM STDIN;
ALTER TABLE rg_pb_tellers ADD PRIMARY KEY (tid);
VACUUM ANALYZE rg_pb_tellers;
-- stdin "1\t0\t\\N\n"
COPY rg_pb_accounts FROM STDIN;
ALTER TABLE rg_pb_accounts ADD PRIMARY KEY (aid);
VACUUM ANALYZE rg_pb_accounts;

-- feature pgbench workload
BEGIN;
UPDATE rg_pb_accounts SET abalance=abalance+5 WHERE aid=1;
SELECT abalance FROM rg_pb_accounts WHERE aid=1;
UPDATE rg_pb_tellers SET tbalance=tbalance+5 WHERE tid=1;
UPDATE rg_pb_branches SET bbalance=bbalance+5 WHERE bid=1;

-- feature timestamp
INSERT INTO rg_pb_history (tid,bid,aid,delta,mtime) VALUES (1,1,1,5,CURRENT_TIMESTAMP);
END;
DROP TABLE rg_pb_history;

-- feature base tables
DROP TABLE rg_pb_branches,rg_pb_tellers,rg_pb_accounts;
