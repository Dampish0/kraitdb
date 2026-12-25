-- Advisory locks in one session. tests/isolation has the waiting and deadlocks.

-- Session locks are counted and survive the transaction.
SELECT pg_advisory_lock(1);
SELECT pg_advisory_lock(1);
SELECT pg_advisory_unlock(1);
SELECT pg_advisory_unlock(1);
SELECT pg_advisory_unlock(1);
BEGIN;
SELECT pg_advisory_lock(2);
ROLLBACK;
SELECT pg_advisory_unlock(2);
BEGIN;
SELECT pg_advisory_lock(2);
COMMIT;
SELECT pg_advisory_unlock(2);
-- Shared and exclusive are separate counts.
SELECT pg_advisory_lock_shared(3);
SELECT pg_advisory_unlock(3);
SELECT pg_advisory_unlock_shared(3);
SELECT pg_advisory_unlock_shared(3);
SELECT pg_try_advisory_lock(3);
SELECT pg_try_advisory_lock_shared(3);
SELECT pg_advisory_unlock_all();
SELECT pg_advisory_unlock(3);
-- Two int keys are another key space than one bigint.
SELECT pg_advisory_lock(0, 5), pg_advisory_lock(5);
SELECT pg_advisory_lock(-1, 2147483647), pg_advisory_lock_shared(1099511627777), pg_advisory_lock(-1);
SELECT locktype, classid, objid, objsubid, mode, granted, database IS NOT NULL, relation, page, transactionid FROM pg_locks WHERE locktype = 'advisory' AND pid = pg_backend_pid() ORDER BY 2, 3, 4, 5;
SELECT pg_advisory_unlock_all();
SELECT count(*) FROM pg_locks WHERE locktype = 'advisory' AND pid = pg_backend_pid();
-- Transaction locks end with the transaction and with ROLLBACK TO.
BEGIN;
SELECT pg_advisory_xact_lock(10);
SELECT pg_advisory_xact_lock_shared(11), pg_try_advisory_xact_lock(12), pg_try_advisory_xact_lock_shared(13);
SAVEPOINT s;
SELECT pg_advisory_xact_lock(14), pg_advisory_xact_lock(10), pg_advisory_xact_lock(1, 2);
SELECT pg_advisory_lock(15);
ROLLBACK TO s;
SELECT objid, objsubid, mode FROM pg_locks WHERE locktype = 'advisory' AND pid = pg_backend_pid() ORDER BY 1, 2;
SELECT pg_advisory_unlock(10);
SELECT pg_advisory_unlock_shared(11);
SELECT pg_advisory_unlock_all();
SELECT objid, objsubid, mode FROM pg_locks WHERE locktype = 'advisory' AND pid = pg_backend_pid() ORDER BY 1, 2;
COMMIT;
SELECT count(*) FROM pg_locks WHERE locktype = 'advisory' AND pid = pg_backend_pid();
-- One session's session and transaction holds don't conflict.
BEGIN;
SELECT pg_advisory_lock(20);
SELECT pg_advisory_xact_lock(20);
SELECT pg_advisory_unlock(20);
SELECT count(*) FROM pg_locks WHERE locktype = 'advisory' AND pid = pg_backend_pid();
SELECT pg_advisory_unlock(20);
SELECT pg_advisory_lock(20);
COMMIT;
SELECT count(*) FROM pg_locks WHERE locktype = 'advisory' AND pid = pg_backend_pid();
SELECT pg_advisory_unlock(20);
-- A failed statement and a failed transaction keep session locks.
SELECT pg_advisory_lock(21), 1 / (x - x) FROM generate_series(1, 1) AS g(x);
SELECT pg_advisory_xact_lock(22), 1 / (x - x) FROM generate_series(1, 1) AS g(x);
SELECT objid, mode FROM pg_locks WHERE locktype = 'advisory' AND pid = pg_backend_pid() ORDER BY 1;
SELECT pg_advisory_unlock_all();
-- A transaction that has written.
CREATE TEMP TABLE advisory_t (a int);
BEGIN;
INSERT INTO advisory_t VALUES (1);
SELECT pg_advisory_xact_lock(a), pg_try_advisory_lock(a + 1) FROM advisory_t;
ROLLBACK;
SELECT objid, mode FROM pg_locks WHERE locktype = 'advisory' AND pid = pg_backend_pid() ORDER BY 1;
-- DISCARD ALL releases them.
DISCARD ALL;
SELECT count(*) FROM pg_locks WHERE locktype = 'advisory' AND pid = pg_backend_pid();
-- In statements that are writing.
CREATE TEMP TABLE advisory_w (a int, b text);
INSERT INTO advisory_w VALUES (50, pg_advisory_xact_lock(50)::text), (51, pg_try_advisory_lock(51)::text) RETURNING a, b;
UPDATE advisory_w SET b = pg_try_advisory_lock(a + 2)::text WHERE pg_try_advisory_xact_lock(a) RETURNING a, b;
DELETE FROM advisory_w WHERE pg_advisory_unlock(a) RETURNING a;
SELECT objid FROM pg_locks WHERE locktype = 'advisory' AND pid = pg_backend_pid() ORDER BY 1;
SELECT pg_advisory_unlock_all();
DROP TABLE advisory_w;
-- In routines, and in a block that rolls back.
DO $$ BEGIN PERFORM pg_advisory_xact_lock(30); PERFORM pg_advisory_lock(31); BEGIN PERFORM pg_advisory_xact_lock(32); PERFORM pg_advisory_lock(33); RAISE EXCEPTION 'no'; EXCEPTION WHEN others THEN NULL; END; END $$;
SELECT objid FROM pg_locks WHERE locktype = 'advisory' AND pid = pg_backend_pid() ORDER BY 1;
SELECT pg_advisory_unlock_all();
-- Strict, and only these signatures.
SELECT pg_advisory_lock(NULL::bigint), pg_try_advisory_lock(1, NULL);
SELECT pg_advisory_lock(1, 2, 3);
SELECT pg_advisory_lock(1::bigint, 2::bigint);
SELECT pg_advisory_lock('a');
SELECT pg_advisory_lock('7');
SELECT pg_advisory_unlock('7');
-- Advisory locks are allowed in a read-only transaction.
BEGIN READ ONLY;
SELECT pg_try_advisory_lock(40);
SELECT pg_advisory_unlock(40);
COMMIT;
SELECT proname, proargtypes::text, prorettype::regtype::text, provolatile, proisstrict, proretset FROM pg_proc WHERE proname LIKE '%advisory%' ORDER BY oid;
-- The hashes that applications make keys with.
select n, hashtext(repeat('aé', n)), hashtextextended(repeat('xyz', n), 0), hashtextextended(repeat('xyz', n), n * -5000000001) from generate_series(0, 14) n;
select hashtext(''), hashtext(null), hashtext('order:42'), hashtextextended('order:42', 7);
select n, hashint8(n), hashint8extended(n, 3) from (values (0::int8), (1), (-1), (4294967296), (-4294967297), (9223372036854775807)) v(n);
select hashint4(0), hashint4(-1), hashint4(2147483647), hashint4extended(5, 0), hashint4extended(5, -9);
select pg_try_advisory_lock(hashtext('order:42'));
select classid, objid, objsubid from pg_locks where locktype = 'advisory' and pid = pg_backend_pid();
select pg_advisory_unlock(hashtext('order:42')), pg_try_advisory_xact_lock(hashtext('a'), hashtext('b'));
SELECT pg_blocking_pids(0), pg_blocking_pids(-1), pg_blocking_pids(pg_backend_pid()), pg_blocking_pids(NULL), pg_typeof(pg_blocking_pids(1));
