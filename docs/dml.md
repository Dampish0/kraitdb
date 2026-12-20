# Generated keys and data changes

Krait uses a single writer reservation for a transaction. Other clients can
prepare statements against committed definitions while they wait. A long
transaction, including one awaiting ROLLBACK TO, can block writers.

## Sequences

CREATE SEQUENCE and ALTER SEQUENCE accept AS smallint, integer or bigint,
INCREMENT, MINVALUE, MAXVALUE, START, CACHE, CYCLE and OWNED BY.
ALTER also supports RESTART. A positive CACHE reserves up to that
many values for the calling session without crossing a cycle boundary.
Disconnects and restarts can leave gaps in the sequence.
Use nextval, currval, lastval, setval and pg_get_serial_sequence.
Sequence names participate in search_path, regclass and the shared relation
namespace. Serial and identity defaults use the counter's catalog OID.
ALTER TABLE SET SCHEMA moves owned sequences. DROP SCHEMA CASCADE drops them.
pg_sequence, pg_sequences, pg_class and information_schema.sequences expose
definitions. As in PostgreSQL 17 the last view omits identity sequences.

SERIAL, BIGSERIAL and SMALLSERIAL create owned sequences and NOT NULL
columns with nextval defaults. New SMALLSERIAL columns use native int2.
Opening an old DML directory converts its small-key tuples and rebuilds the affected indexes transactionally.

IDENTITY supports ALWAYS and BY DEFAULT. OVERRIDING SYSTEM VALUE permits
explicit values for ALWAYS. OVERRIDING USER VALUE generates identity
values even for supplied inputs. ALTER COLUMN supports ADD GENERATED,
SET GENERATED, DROP IDENTITY and RESTART. TRUNCATE RESTART IDENTITY
restarts owned sequences. Explicit inserts do not advance them.

### Durability and replication

A catalog entry with tag 244, version 2 holds the permanent sequence OID
as its catalog key and encodes the counter relation OID, bounds, step,
start, cache, cycle and owner in its value. The counter is a dedicated
heap with one fixed-size (bigint, boolean) tuple at TID (0,0). The flag
distinguishes a pending start value from the last number issued.

The writer reservation covers the read, checked increment and update.
Txn::sequence_set writes ordinary xid-zero PageRedo records including
the storage layer's full images, tracks the dirty page and flushes through
the last record before returning a value. There is no new WAL kind and
no logical before-image for this edit. A savepoint rollback, transaction
abort or recovery undo leaves the counter advanced. With CACHE 1 each call
syncs. For larger caches the flushed value is the last in the reserved
range. Heap changes invalidate a session's outstanding reservation.
Session-local currval and lastval are shared with nested routines and
survive rollback. setval with false leaves currval alone.

Creation and RESTART instead initialize a fresh heap transactionally.
Aborting a restart restores the old relation. CYCLE, setval and explicit
restarts can intentionally reuse values. The physical replication stream
carries both catalog and counter page edits. A sequence-only writer can
produce WAL without a Commit record, so the synchronous wait compares the
published end with the position at batch acquisition. Promote a standby
that acknowledged the commit or has replayed through it. An asynchronous
standby behind the primary can lose both rows and counter advances.

## DML

INSERT VALUES and INSERT SELECT accept ON CONFLICT with a column list
or ON CONSTRAINT. DO NOTHING also works without a target. DO UPDATE
uses the final BEFORE INSERT tuple as excluded. A WHERE predicate can
reject a candidate. The executor tracks resulting TIDs to reject a
second change to a row in one command (21000). Partial and expression
index inference and exclusion constraints are outside this subset.

INSERT, UPDATE and DELETE support RETURNING expressions, including binary
portals and PL/pgSQL INTO. UPDATE FROM and DELETE USING materialize the
source using the SELECT join executor. Each target row uses the first
match in execution order. Make the match unique for deterministic results.
A bare star includes joined inputs. Use target_alias.* for only the target.

## Constraints

CHECK fails only on false. NOT NULL, CHECK and unique indexes see the
tuple after BEFORE ROW triggers. CHECK expressions use the catalog's
expression codec. Use scalar expressions without subqueries.
ALTER TABLE supports ADD CONSTRAINT, NOT VALID, VALIDATE CONSTRAINT,
DROP CONSTRAINT and ALTER COLUMN SET or DROP NOT NULL. NOT VALID skips
the initial scan. Validation scans existing rows.

Foreign keys require REFERENCES on the parent table or every referenced
column, plus a primary key or a matching unique index. They
support composite keys, MATCH SIMPLE and FULL, NO ACTION, RESTRICT,
CASCADE, SET NULL and SET DEFAULT. DELETE actions may name a subset
of columns for SET NULL or SET DEFAULT. Checks run at statement end.
Only NOT DEFERRABLE is supported. SET CONSTRAINTS is unavailable.
Key probes and direct referential actions see all rows even under FORCE
ROW LEVEL SECURITY. Actions run as the child owner, including queued
triggers. SQL inside a trigger gets ordinary policy checks. A trigger
function declared SECURITY DEFINER still switches to its own owner.
Actions share the routine stack budget. A parent lookup probes a unique tree. Add an index whose
leading columns are the child key to avoid scanning the child table
for every changed parent key. DROP TABLE CASCADE removes dependent keys.
Drop dependent constraints before renaming or dropping their columns.

See [catalog formats](catalog.md#persistence-and-visibility) for table
version 6 and the legacy readers. Primary and unique index names must be
free in the schema. PostgreSQL 17 allows CHECK and foreign key names to
repeat across tables. PL/pgSQL handlers can retrieve SCHEMA_NAME,
TABLE_NAME and CONSTRAINT_NAME for row constraint violations.

TRUNCATE CASCADE emits a notice for each additional table. All target
tables must pass TRUNCATE checks before the first BEFORE trigger fires.
Data-modifying
CTEs remain unsupported. They need a statement snapshot shared by the
writes and the outer SELECT, plus eager execution even for unused results.
The current SELECT CTE cache evaluates a query on demand.

## Savepoints

SAVEPOINT records a store mark and settings. The newest matching name
wins. RELEASE removes that mark and all newer marks. ROLLBACK TO undoes
newer work, restores settings, reloads catalog and index definitions and
retains the target mark. Failed blocks with a savepoint retain the writer
so ROLLBACK TO can recover them. Existing compensation records cover
heap, index, registry and catalog undo before the final commit.

## Exercising recovery and concurrency

In a disposable build tree set TEST_TMPDIR to a scratch directory,
KRAIT_PORT to a free port and KRAIT_CHECK_INDEX to 1. Run
`python3 -B tests/crash/server.py dml 30` for repeated SIGKILL and
recovery with CACHE 7. After each kill the test checks sequence values,
commits, rolled-back DDL, cascades and row constraints.

Run `python3 -B tests/crash/server.py concurrent` for eight clients using
CACHE 5 and incrementing the same five keys. It checks all 800 generated
values and child rows, deletes the parents and verifies the cascades.
It then races 400 child inserts against parent deletes with RESTRICT.
Exactly one change must succeed for each key.

The extended protocol cases are in tests/e2e/protocol.py. To benchmark
prepared upserts, create the table specified in tests/clients/upsert.sql
and run `pgbench -n -c 4 -t 200 -M prepared -f tests/clients/upsert.sql`.
The workload chooses among sixteen keys and returns both columns.
On an initially empty table, sum(n) should be 800.
