-- LISTEN and NOTIFY in one session. tests/isolation has delivery between sessions.
LISTEN x;
NOTIFY x;
NOTIFY x, 'self';
NOTIFY x, '';
NOTIFY y, 'nobody listens';
LISTEN x;
SELECT pg_listening_channels();
-- At commit, once for each channel and payload, in the order first raised.
BEGIN;
NOTIFY x, '1';
NOTIFY x, '2';
NOTIFY x, '1';
SELECT pg_notify('x', '2'), pg_notify('x', '3');
SAVEPOINT s;
NOTIFY x, '4';
NOTIFY x, '1';
ROLLBACK TO s;
NOTIFY x, '5';
NOTIFY x, '4';
COMMIT;
-- A rollback drops them.
BEGIN;
NOTIFY x, 'lost';
ROLLBACK;
BEGIN;
NOTIFY x, 'lost';
SELECT 1 / 0;
COMMIT;
-- multi
NOTIFY x, 'a'; NOTIFY x, 'b'; SELECT 1
-- end
-- multi
LISTEN w; NOTIFY x, 'lost'; SELECT 1 / 0
-- end
SELECT pg_listening_channels();
-- LISTEN and UNLISTEN take effect at commit.
BEGIN;
NOTIFY x, 'after unlisten';
UNLISTEN x;
SELECT pg_listening_channels();
COMMIT;
BEGIN;
NOTIFY x, 'before listen';
LISTEN x;
SELECT pg_listening_channels();
COMMIT;
BEGIN;
LISTEN y;
SAVEPOINT s;
UNLISTEN *;
LISTEN z;
ROLLBACK TO s;
RELEASE s;
COMMIT;
SELECT pg_listening_channels();
BEGIN;
LISTEN lost;
ROLLBACK;
UNLISTEN x;
LISTEN x;
SELECT pg_listening_channels();
UNLISTEN never_listened;
UNLISTEN *;
SELECT count(*) FROM pg_listening_channels();
NOTIFY x, 'unheard';
-- Names are identifiers.
LISTEN Foo;
LISTEN "Bar";
LISTEN "A b";
SELECT pg_listening_channels();
NOTIFY "A b", E'two\nlines';
NOTIFY "Bar", $$dollar$$;
SELECT pg_notify('foo', 'function');
SELECT pg_notify('Foo', 'another case');
SELECT pg_notify('foo', NULL);
UNLISTEN "A b";
LISTEN x;
DO $$ BEGIN PERFORM pg_notify('x', 'do'); BEGIN PERFORM pg_notify('x', 'sub'); RAISE EXCEPTION 'no'; EXCEPTION WHEN others THEN NULL; END; END $$;
-- Errors.
NOTIFY "", 'a';
LISTEN "";
SELECT pg_notify('', 'a');
SELECT pg_notify(NULL, 'a');
SELECT pg_notify(repeat('c', 64), 'a');
SELECT pg_notify(repeat('c', 63), 'a');
SELECT pg_notify('x', repeat('p', 8000));
SELECT length(pg_notify('y', repeat('p', 7999))::text);
NOTIFY a.b;
NOTIFY a, 1;
LISTEN select;
LISTEN a, b;
UNLISTEN;
SELECT pg_notification_queue_usage();
-- Both are allowed in a read-only transaction.
BEGIN READ ONLY;
LISTEN ro;
NOTIFY ro, 'ro';
COMMIT;
DISCARD ALL;
SELECT count(*) FROM pg_listening_channels();
SELECT proname, proargtypes::text, prorettype::regtype::text, provolatile, proisstrict, proretset FROM pg_proc WHERE proname IN ('pg_notify', 'pg_listening_channels', 'pg_notification_queue_usage') ORDER BY oid;
