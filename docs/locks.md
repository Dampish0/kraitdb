# Transaction locks

On a snapshot-enabled primary, plain DML executes against a
[private image](mvcc.md) (see "What runs privately" below). A
transaction can hold locks while idle
between messages. COMMIT retains them until the local decision is
durable and published. Synchronous replication waits come afterward.
ROLLBACK and disconnect release them without installing private edits.

## SQL

```sql
BEGIN;
SET lock_timeout = '500ms';
SELECT id FROM jobs ORDER BY id LIMIT 1 FOR UPDATE SKIP LOCKED;
-- Process the returned job and delete it in this transaction.
COMMIT;
```

All four strengths accept OF with a list of table names or aliases,
NOWAIT or SKIP LOCKED. Use a separate clause for each strength.
The following table shows which requests must wait for another owner.

| Requested | KEY SHARE | SHARE | NO KEY UPDATE | UPDATE |
|---|---|---|---|---|
| KEY SHARE | | | | wait |
| SHARE | | | wait | wait |
| NO KEY UPDATE | | wait | wait | wait |
| UPDATE | wait | wait | wait | wait |

DELETE and updates targeting columns of eligible unique keys take
UPDATE. Other updates take NO KEY UPDATE. Foreign key probes take
KEY SHARE on a matching parent. Unique index keys are reserved in
encoded order for each changed row, including released keys. NULLs
participate only for NULLS NOT DISTINCT. Once a reservation is granted,
the check uses the latest committed owner plus the transaction's
own edits. Deferred constraints are validated before claiming the
installer so conflicting parents can still commit or roll back. A
duplicate raises `23505`. Missing parents and referenced
deletes raise `23503`.

LOCK TABLE supports PostgreSQL's eight table modes and NOWAIT in
explicit transactions. The default is ACCESS EXCLUSIVE. Ordinary
scans request ACCESS SHARE, locking scans ROW SHARE and modifications
ROW EXCLUSIVE. Making new objects needs no barrier (see
[below](#new-objects)). Other schema changes take a coarse database-wide
one: a transaction that altered or dropped something keeps out every other
session's queries until it ends. One that only created functions or
extensions, indexed an older table, set comments or used CALL lets
READ COMMITTED and read-only queries go on, on the committed
definitions, but no writers and no other schema changes, even of
unrelated objects, where PostgreSQL lets them go on.
Serialized operations exclude private writers before claiming the
physical installer. SERIALIZABLE runs on snapshots and private write
sets with predicate-locking [SSI](mvcc.md#serializable-snapshot-isolation),
only taking the installer lease when a statement falls back to the
serialized path.

## New objects

These stay private to their transaction until COMMIT, while other sessions
read, write and make their own objects:

- CREATE TABLE, CREATE TABLE AS, CREATE VIEW, CREATE SEQUENCE, CREATE SCHEMA,
  CREATE TYPE (enum, composite, range or domain), CREATE FUNCTION, PROCEDURE
  and AGGREGATE;
- CREATE INDEX, ALTER TABLE, DROP TABLE and DROP INDEX on tables that the same
  transaction made, and all its writes to them;
- CREATE TRIGGER, POLICY and RULE, ENABLE ROW LEVEL SECURITY and ALTER ...
  OWNER on a table, function, sequence or schema that the same transaction
  made. A trigger's function may be older;
- CREATE OR REPLACE FUNCTION and VIEW, COMMENT ON and GRANT or REVOKE on any
  object, older ones too.

The last group changes what others have. They see it from their next
statement after the COMMIT, a REVOKE and a replaced function included; a
running statement ends with what it began with. A REPEATABLE READ
transaction keeps its definitions, so its next write gets `40001`.

A second change of the same object waits for the first transaction:

- COMMENT and CREATE OR REPLACE VIEW then run on its result (REPEATABLE
  READ: `40001`);
- CREATE OR REPLACE FUNCTION, GRANT and REVOKE raise `XX000` "tuple
  concurrently updated", as PostgreSQL. All grants on one object are one
  record, so this also holds for different rights or roles. Grants on
  different objects don't wait.

Two transactions that make two views refer to each other this way both commit,
as in PostgreSQL. Queries of them raise `54001`, not `42P17`.

They need the serialized path after all when they refer to an older table
with a foreign key, as a partition's parent, by INHERITS or by OWNED BY,
when the database has event triggers, in SERIALIZABLE, and for temporary or
replaced objects other than functions and views.

The serialized path is still needed for foreign keys to older tables,
triggers, policies and rules on older tables, ALTER and DROP of older
objects, ALTER ... OWNER of older objects, default privileges, grants on
databases and large objects, grants of roles, comments on roles, databases,
extensions, large objects and event triggers, and CREATE OPERATOR, CAST and
COLLATION. Two transactions that have each made objects and then get to such
a statement cannot both go on, even in different schemas: one gets `40P01`,
where PostgreSQL runs both. Run it again, or start with that statement.

A name that another open transaction is defining makes the second one wait,
in the usual ways (`lock_timeout`, deadlock detection). A function's name
counts with its argument types, so overloads don't wait for each other. If
the first commits, the statement runs again and reports the name as taken:
`42P07`, `42710` or `42723`, or with IF NOT EXISTS the notice, where
PostgreSQL raises `23505` on a catalog index. REPEATABLE READ raises `40001`.
Definitions with other names that are committed meanwhile don't matter to
either.

## What runs privately

Private execution covers plain INSERT, UPDATE and DELETE (including
RETURNING and FROM/USING sources), INSERT ... ON CONFLICT, `nextval`,
`setval` and serial or identity defaults, [MERGE](dml.md#merge), [COPY
FROM](#copy-from), SELECT with a locking clause, LOCK TABLE, and foreign key
and unique checks on those statements. The same holds when they write a
partitioned table or go through an updatable view, which locks the row of
the table below, when they fire triggers, and for the referential actions
(CASCADE, SET NULL, SET DEFAULT) they cause. Every other write runs on the
serialized path, holding exclusive writer admission through transaction end.
It also holds the installer, which all databases of the cluster share: a
serialized statement or a commit in another database waits for that
transaction. That includes TRUNCATE (except of tables that the transaction
made), DO, CALL, effectful functions in a statement of their own, row
security policies that call them and DDL other than what [New
objects](#new-objects) lists. The classifier errs toward serializing.

### COPY FROM

The server reads all of the data before it writes the first row, so a slow
client holds no row lock and no key while it sends, and other writers go
on. As in an open transaction that has written, a statement that needs the
serialized path waits for the COPY, and later writers queue behind that
statement. The rows are then one statement on the newest snapshot: its
triggers, defaults, unique checks and foreign keys work and wait as for
INSERT. A COPY that the private path can't finish, for example one larger
than the private write set may be, is applied again on the serialized
path from the server's copy of the data, so that lock is held only while
the server works. Data over 8 MiB waits in a file in the data directory,
which has no name once it is open. COPY of a table that the statement
alone would send to the serialized path (an effectful default, say) holds
writer admission while the client sends, as before.

PostgreSQL writes each row as it arrives. rattleDB therefore reports a bad
row only after the client has sent all of the data, and a row that
conflicts with one that another transaction committed during the transfer
raises `23505` at its end.

A trigger function may write to any table. In READ COMMITTED each
statement of a VOLATILE one sees the newest commits, and a STABLE one
sees what the statement around it sees. When a query calls a function
that writes while it reads rows, inside a trigger too, the whole
statement moves to the serialized path.

A referential action locks the rows that refer to the key before it
changes them. It waits for another transaction that changed one, then
leaves it alone if it no longer refers to the key. REPEATABLE READ
raises `40001` instead, also for a row that the snapshot doesn't see.

Some of these are only noticed while the statement runs. It is then
rolled back to its start, gives up the writer admission and row locks it
took, and runs again on the serialized path. A transaction that wrote
privately before keeps both, so two such transactions that each need the
serialized path cannot both go on: one gets `40P01`, without waiting for
`deadlock_timeout`.

An upsert follows PostgreSQL's speculative insertion. It reserves the
arbiter keys (waiting for an in-progress inserter), probes the latest
committed state plus its own edits, and if it finds a conflicting row
drops the reservation and takes UPDATE on that row, waiting for any
holder. If the row changed or vanished meanwhile it probes again, so
READ COMMITTED updates the newest version or inserts. REPEATABLE READ
raises `40001` ("could not serialize access due to concurrent update")
when the conflicting row is not the version its snapshot sees, for DO
NOTHING too. A row proposed twice raises `21000`.

A READ COMMITTED write set may use a quarter of `RATTLEDB_SNAPSHOT_BYTES`.
All private sets share one pool of that budget, separate from the
published image's meter, so a large writer cannot disable the reader
image. The size counts COW leaves plus an estimate for the edit
journal and replay log. A statement that would exceed the allowance is
rolled back to its start and run again on the serialized path. Earlier
private edits and savepoints carry over, so the client sees no error.
REPEATABLE READ sets are charged to the pool but not capped, because
switching paths from a stale cut would raise `40001`. A switch must
wait for other private writers to finish; if one of them waits on a
row the switching transaction holds, the deadlock detector raises
`40P01` in one of them.

## Execution

* READ COMMITTED chooses candidates on a statement cut. After a
  conflicting commit the executor follows the logical row ID, discards
  deleted candidates and checks policies and predicates again. UPDATE
  evaluates assignments against the replacement and original FROM
  source. A locking query uses the ordinary join strategy: WHERE bounds
  choose the first relation's index path and an equality to a later
  relation's indexed column probes that index. Other joined relations
  use a nested loop. The executor retains each input TID, recomputes ON
  and USING with the updated lock targets and locks only sorted
  candidates that it returns, before counting OFFSET or LIMIT. Skipped
  rows do not count toward either.
* A transaction that already holds a row lock can request a stronger
  mode. The stronger grant is added beside the weaker one and waits for
  conflicting owners, so a NO KEY UPDATE followed by DELETE or a key
  change blocks a foreign key probe, as in PostgreSQL. A weaker request
  that the held mode covers returns immediately.
* REPEATABLE READ raises `40001` for conflicting updates, including
  changes that preserve the tuple bytes. A moved tuple keeps its ID.
  Delete followed by insertion never revives a deleted ID.
* A savepoint remembers the private change count and a position in the
  lock grant history. Rolling back removes later grants, including
  upgrades, and restores the earlier modes. A switch to serialized
  execution retains coarse admission through transaction end.

## Prepared transactions

A [prepared transaction](mvcc.md#two-phase-commit) has no session. PREPARE
hands its locks to a stand-in owner, a number from 3000000000 up that no
backend process ID can equal, so ending the session leaves them. They are
waited for like any others, with `lock_timeout`, cancellation and
deadlock detection, and `pg_locks` shows them with a null `pid`. Because
row IDs are process-local, the record names a locked row by relation and
TID, and the manager follows the row on each published image. A KEY SHARE
row lock, which lets others move the row, is also kept by a unique key of
the row. Session-level advisory locks stay with the session.

## Waiting and observability

One mutex protects the queues and wait graph. Each waiting session
has one outstanding request. Incompatible predecessors block a new
request except when a conversion already blocks that predecessor.
Each queued request has a condition variable. Releasing a lock
wakes eligible waiters on that resource. Timed waits release the mutex. Cancellation and
socket checks run outside it. NOWAIT and lock_timeout raise `55P03`.
Cancellation and statement_timeout raise `57014`. transaction_timeout ends the
session with `25P04`. Zero disables
lock_timeout. Negative timeouts and a zero deadlock_timeout raise
`22023` as in PostgreSQL. The commit-time wait for the installer also
honours cancellation and disconnect. After deadlock_timeout (default one second), a waiter
walks current blocker edges under the mutex. If a cycle returns to the
waiter and exists only because of the order of a lock's line, the waiter
behind passes the one ahead, as PostgreSQL reorders its queue. Any other
cycle raises `40P01` and removes that request before waking peers.

pg_locks follows PostgreSQL's shape. Each transaction with an ID holds
`transactionid` ExclusiveLock on it. Row locks live in tuples, so
holders show no tuple row. The first waiter for a row holds the `tuple`
lock (AccessShare, RowShare, Exclusive or AccessExclusive for the four
strengths) and waits with ShareLock on a holder's `transactionid`; later
waiters wait on the `tuple` lock. A unique-key waiter waits on the
inserter's `transactionid`. `pg_blocking_pids(pid)` follows the same picture: the
first waiter for a row is blocked by its holders, a later one by the waiters
ahead of it, and a prepared transaction counts as 0. Relation grants and requests are listed
with their modes; internal schema and writer admission are omitted.
Tuple page holds the logical slot. Active `SERIALIZABLE` predicate
locks appear with `mode = 'SIReadLock'` and `granted = true`.
pg_stat_activity reports the same
waits as wait_event_type `Lock` with wait_event `transactionid`, `tuple`
or `relation`. A transaction gets its ID at its first write, row lock,
key reservation or txid_current(), as in PostgreSQL, and reports it as
backend_xid from then on. Monitoring queries on pg_stat_activity
and pg_cancel_backend/pg_terminate_backend skip the schema lock, so an
operator can stop a session that queued DDL is waiting behind.

## Limits

Locking SELECT materializes the joined candidates before locking.
Joins without an index probe are nested loops. Locks reach through outer
joins, parenthesized joins, subqueries in FROM and views, and a
conflicting commit makes the whole join run again on the new row. WITH
TIES in a locking query raises `0A000`, which PostgreSQL accepts with a
plain lock and refuses with SKIP LOCKED. A read-only transaction
cannot lock rows (`25006`). Some key assignments take a stronger
mode than needed. Serialized statements (listed above) exclude every
private writer for the rest of their transaction. A READ COMMITTED
refresh after a concurrent commit restages all earlier private edits
on the new image, so a long RC transaction that refreshes often costs
O(N²) in its edit count. Unique and foreign key checks against a
newer root reuse one overlay per root and stage only new edits. A switch
from a stale RR cut to the physical transaction can raise `40001`
on unrelated changes. The classifier remains conservative around
effectful definitions. The lock table is process-local and unsharded.

Run `tests/isolation/run.py` against a disposable cluster, followed by
`tests/isolation/admission.py` on rattleDB. The latter also drains 1,000
jobs with eight clients. `tests/isolation/serializable.py PORT` looks for
anomalies among random SERIALIZABLE transactions. The crash harness's `writers` mode kills a
server with queued updates and checks the recovered state twice.
