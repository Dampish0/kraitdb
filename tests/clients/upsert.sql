-- Initialize once with CREATE TABLE bench_upsert(k int PRIMARY KEY,n int NOT NULL).
\set key random(1, 16)
INSERT INTO bench_upsert(k,n) VALUES (:key,1)
  ON CONFLICT(k) DO UPDATE SET n=bench_upsert.n+excluded.n
  RETURNING k,n;
