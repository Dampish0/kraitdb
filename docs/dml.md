# Generated keys and data changes

rattleDB stages ordinary DML privately and installs a transaction at a time.
Conflicting writers wait on [transaction locks](locks.md). Clients can
prepare statements against committed definitions while they wait.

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

A stored expression that names a sequence depends on it: the literal given
to nextval, currval or setval, or cast to regclass, is kept as the sequence's
OID. DROP SEQUENCE reports 2BP01 while column or domain defaults, table or
domain CHECKs, row policies, views, routine argument defaults, SQL-standard
routine bodies or trigger WHEN conditions use it. CASCADE removes them; a
domain whose default uses the sequence goes with the columns of that type.
DROP TABLE, ALTER TABLE DROP COLUMN and DROP IDENTITY apply the same rules
to the sequences that they drop, as do DROP SCHEMA and DROP OWNED. There is
no dependency record: the drop reads the stored expressions.

DISCARD TEMP and the end of a session remove, without a notice, what depends
on a temporary sequence, so a permanent column loses that default. If the
server stops first, loading the database removes it.

The same rules apply to the user functions and types that stored definitions
use, and to generated columns, index expressions and index predicates that
call a function.

Generated column and index expressions don't pin sequence literals yet, so
they don't depend on those and fail when the sequence is gone. When several
objects are dropped at once, the lines of the detail can be in another order
than PostgreSQL's.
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

CREATE TEMP SEQUENCE and serial or identity columns on temporary tables
use the owning connection's namespace. Each temporary counter lives in
memory and advances across rollback. RESTART allocates another local
counter so rollback can restore the previous one.

### Durability and replication

A catalog entry with tag 244, version 2 holds the permanent sequence OID
as its catalog key and encodes the counter relation OID, bounds, step,
start, cache, cycle and owner in its value. The counter is a dedicated
heap with one fixed-size (bigint, boolean) tuple at TID (0,0). The flag
distinguishes a pending start value from the last number issued.

A cluster-wide allocator in the store owns every live counter. Each
nextval runs PostgreSQL's nextval_internal under the store's state mutex:
it serves from values already logged ahead, and when fewer than CACHE
remain it writes the counter heap CACHE + 32 values ahead (SEQ_LOG_VALS),
stopping at a bound like PostgreSQL. The write is an
ordinary xid-zero PageRedo record with full images. The caller flushes
the WAL through it before the value leaves the store, so a crash resumes
past every value handed out; the gap is at most 32 plus the cache. A
clean shutdown writes each counter's exact in-memory value, so a restart
after `SIGTERM` continues without a gap, as in PostgreSQL. Private and
serialized writers, READ COMMITTED and REPEATABLE READ, all share the one
allocator; nothing is staged in a write set, so a savepoint rollback,
abort, crash or recovery undo never returns a value. pg_sequences and
`SELECT * FROM seq` show the live value and log_cnt.

A lease-less (private) commit whose session took counter values waits,
on a cluster with a synchronous standby, until the standby has the WAL
through the covering record; a standby promoted after acknowledging the
commit never reissues those values. A standby reads the counter heap
directly, so it shows the logged-ahead value with log_cnt 0 as
PostgreSQL does, and refuses nextval and setval with `25006`; read-only
transactions also raise `25006`. setval logs the requested state with
log_cnt 0 and drops the session's cached range. Session-local currval
and lastval are shared with nested routines and survive rollback.
setval with false leaves currval alone. There is no new WAL kind and no
format change.

Creation and RESTART instead initialize a fresh heap transactionally.
Aborting a restart (or a DROP) restores the old relation, and its
counter continues from the last value handed out. CYCLE, setval and explicit
restarts can intentionally reuse values. The physical replication stream
carries both catalog and counter page edits. Promote a standby that
acknowledged the commit or has replayed through it. An asynchronous
standby behind the primary can lose both rows and counter advances and
then reissue values, as in PostgreSQL.

## Stored columns and indexes

    CREATE TABLE contacts (
        id int PRIMARY KEY,
        email text,
        deleted_at timestamptz,
        folded text GENERATED ALWAYS AS (lower(email)) STORED
    );
    CREATE UNIQUE INDEX live_email ON contacts (lower(email))
        INCLUDE (id) WHERE deleted_at IS NULL;
    INSERT INTO contacts(id,email) VALUES (1,'Ada')
        ON CONFLICT (lower(email)) WHERE deleted_at IS NULL DO NOTHING;

The catalog binds generation expressions against the complete column list.
They may use ordinary columns and immutable scalar expressions from the
stored-expression subset. A generated input, a subquery or a volatile
counter is rejected. DEFAULT requests generation. Direct values fail with
428C9. COPY of a table skips generated slots in both directions. Use COPY
of a SELECT to export them. BEFORE ROW triggers run before generation, so
constraints, excluded and RETURNING see the recomputed values.

A partial index contains only rows whose predicate evaluates to true.
Updates remove the old entry and reconsider the new row. The same key
projection drives initial builds, uniqueness checks and startup audits.
INCLUDE columns appear in the definition and dependency checks. Scans
still fetch the heap tuple and the tree stores only key bytes and TIDs.
The engine accepts fillfactor as metadata and uses its normal page layout.
ALTER TABLE supports compound actions, ADD COLUMN IF NOT EXISTS, DROP
COLUMN IF EXISTS, ALTER COLUMN TYPE with USING, and RENAME CONSTRAINT.
A type change evaluates USING against each old tuple and rebuilds indexes.
REINDEX and type changes allocate replacement tree OIDs.

### Assigning to a part of a column

`UPDATE t SET c.x = 1`, `SET c.lines[2].price = 5` and
`INSERT INTO t(id, c.x, a[1])` change a field of a composite column, an
element of an array, or any path of both (`crates/engine/src/places.rs`).
Several targets of one column apply in order, and the parts that no target
names keep their value, or are NULL in a new row. INSERT takes such targets
with VALUES, a query and in MERGE. DEFAULT can't fill a part (`0A000`).

### Copying a table's definition

`CREATE TABLE t (LIKE source [INCLUDING | EXCLUDING ...], ...)` lives in
`crates/engine/src/like.rs`. The columns take the place of the LIKE clause,
with their types and NOT NULL. `COMMENTS`, `COMPRESSION`, `CONSTRAINTS`,
`DEFAULTS`, `GENERATED`, `IDENTITY`, `INDEXES`, `STORAGE` and `ALL` copy the
rest; `STATISTICS` has nothing to copy yet. A copied default keeps using the
source's sequence, a copied identity gets its own. The source can be a table,
a view or a composite type.

### Storage parameters

`WITH (...)`, `ALTER ... SET (...)` and `RESET (...)`, `SET STORAGE`,
`SET COMPRESSION`, `REPLICA IDENTITY`, `n_distinct` and `CHECK ... NO INHERIT`
are checked, kept and shown in the system tables and by pg_dump
(`crates/engine/src/parameters.rs`). The storage engine has one page layout
and no separate TOAST tables (a [long row](store.md) stays in its table's
heap, uncompressed), so they change nothing about how rows are stored;
`toast.` parameters are checked and then dropped. Of the view options,
`security_invoker` and `check_option` take effect; `security_barrier` is only
recorded. Parameters of GIN and GiST indexes can't be changed later.

`ALTER TABLE`, `ALTER VIEW`, `ALTER MATERIALIZED VIEW` and `ALTER INDEX` accept
`IF EXISTS`.

## DML

INSERT VALUES and INSERT SELECT accept ON CONFLICT with a column list
or ON CONSTRAINT. DO NOTHING also works without a target. DO UPDATE
uses the final BEFORE INSERT tuple as excluded. A WHERE predicate can
reject a candidate. The executor tracks resulting TIDs to reject a
second change to a row in one command (21000). Inference compares bound
expressions and requires the index predicate's
conjuncts in the inference WHERE. An omitted target considers partial
indexes only when the proposed tuple qualifies.

Subqueries in RETURNING, ON CONFLICT DO UPDATE, MERGE actions and policy
checks read the tables as they were when the statement began: the engine
hides the statement's own writes from them. Functions follow their
volatility, except that a STABLE function called in RETURNING sees the
statement's rows, where PostgreSQL's doesn't.

INSERT, UPDATE and DELETE support RETURNING expressions, including binary
portals and PL/pgSQL INTO. UPDATE FROM and DELETE USING materialize the
source using the SELECT join executor. Each target row uses the first
match in execution order. Make the match unique for deterministic results.
A bare star includes joined inputs. Use target_alias.* for only the target.

## Persistence

`CREATE UNLOGGED TABLE` and `ALTER TABLE ... SET LOGGED | UNLOGGED` record the
persistence and show it in `pg_class.relpersistence`, with PostgreSQL's foreign
key rules between the two kinds. The data stays fully logged, so it survives a
crash and reaches standbys, unlike in PostgreSQL. Unlogged sequences give 0A000.

## MERGE

`MERGE INTO target USING source ON condition` takes MATCHED, NOT MATCHED
[BY TARGET] and NOT MATCHED BY SOURCE clauses with UPDATE, DELETE, INSERT
or DO NOTHING, and RETURNING with `merge_action()`. It works in WITH, as a
data-changing CTE, in PL/pgSQL, in prepared statements and in EXPLAIN.
Each action kind is an ordinary INSERT, UPDATE or DELETE queue, so
constraints, triggers, row security, privileges and auto-updatable or
INSTEAD OF views behave as for those statements. All rows are decided,
and existing target rows locked, before any is written.

The source drives a nested loop. An ON equality between the first key
column of a plain index and a source column probes that index, unless a
NOT MATCHED BY SOURCE clause needs every target row. There are no other
join strategies, so EXPLAIN shows nested loops where PostgreSQL may hash.

MERGE runs beside other writers, in a
[private write set](locks.md#what-runs-privately). A target row that a
clause will change is locked and waited for as for UPDATE and DELETE. In
READ COMMITTED a row that changed meanwhile is joined and the WHEN
conditions are tested again on its newest version; one that left the join
or was deleted leaves its source row NOT MATCHED, and the target row NOT
MATCHED BY SOURCE. REPEATABLE READ raises `40001`. An inserted key that
another transaction holds is waited for and raises `23505`.

Differences from PostgreSQL:

- Row security on a view's base table filters rows silently; it does not
  raise the USING-expression error.
- System columns cannot be used in WHEN conditions, and ON must be
  boolean.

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
PRIMARY KEY, UNIQUE, btree exclusion and foreign keys support DEFERRABLE
and SET CONSTRAINTS. INITIALLY DEFERRED allows a transaction to repair a
violation before COMMIT or SET CONSTRAINTS IMMEDIATE. A name there may have a
schema; without one, the first schema on the search path that has it decides. Rows that functions,
procedures and triggers write are checked in the same way. Savepoints and
exception blocks preserve the modes and pending checks. Deferrable unique and exclusion checks
scan the affected table under the writer reservation. Deferred foreign
keys recheck only keys touched by writes or parent removals. RESTRICT and cascading actions run immediately.
UNIQUE NULLS NOT DISTINCT compares NULLs as equal. EXCLUDE supports
btree, hash and GiST (ranges, multiranges and btree_gist scalars); see
[indexes](indexes.md) for concurrency and deferrable checks.
Key probes and direct referential actions see all rows even under FORCE
ROW LEVEL SECURITY. Actions run as the child owner, including queued
triggers. SQL inside a trigger gets ordinary policy checks. A trigger
function declared SECURITY DEFINER still switches to its own owner.
Actions share the routine stack budget. A parent lookup probes a unique tree. Add an index whose
leading columns are the child key to avoid scanning the child table
for every changed parent key. DROP TABLE CASCADE removes dependent keys.
Drop dependent constraints before renaming or dropping their columns.

See [catalog formats](catalog.md#persistence-and-visibility) for table
version 6, extended tag 160 and the legacy readers. Primary and unique index names must be
free in the schema. PostgreSQL 17 allows CHECK and foreign key names to
repeat across tables. PL/pgSQL handlers can retrieve SCHEMA_NAME,
TABLE_NAME and CONSTRAINT_NAME for row constraint violations.

TRUNCATE CASCADE emits a notice for each additional table. All target
tables must pass TRUNCATE checks before the first BEFORE trigger fires.
See [query execution](query.md#ctes-and-from) for data-modifying CTEs.

## Rows written twice

One statement changes a row at most once. `commands.rs` keeps a journal of the
rows written while a statement runs, by the statement itself, by functions it
calls and by triggers, so that a second write of a row can be told apart:

- Another query of the same WITH, or the same UPDATE or DELETE through a join,
  wrote it: the later write skips the row. ON CONFLICT DO UPDATE and MERGE
  fail with 21000.
- A function in WHERE, SET or RETURNING, or a BEFORE trigger, wrote it: 27000,
  and the statement is rolled back. A change of the row in an AFTER trigger
  avoids this.
- A row that another query of the WITH inserted isn't visible and is left
  alone.

A change that an exception block undid doesn't count. `pg_trigger_depth()`
tells a trigger whether another one caused it.

## Savepoints

SAVEPOINT records a store mark, settings and constraint state. The newest matching name
wins. RELEASE removes that mark and all newer marks. ROLLBACK TO undoes
newer work, restores settings, reloads catalog and index definitions and
retains the target mark. Failed blocks with a savepoint retain the outer transaction
so ROLLBACK TO can recover them. Existing compensation records cover
heap, index, registry and catalog undo before the final commit.

## Exercising recovery and concurrency

In a disposable build tree set TEST_TMPDIR to a scratch directory,
RATTLEDB_PORT to a free port and RATTLEDB_CHECK_INDEX to 1. Run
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
