# M3 wave 1 snapshot readers

A primary can answer a SELECT while another connection has an open
write transaction. The answer contains all edits through one committed
decision. The next decision is invisible in its entirety, including
changes to indexes and definitions.

## What clients can rely on

* READ COMMITTED chooses a fresh committed image at statement execution.
  READ UNCOMMITTED has the same visibility.
* REPEATABLE READ keeps the first query cut through transaction end.
  BEGIN alone does not choose that cut. A writer still sees its own
  preceding commands. Trying to write from an old RR cut raises
  `40001` if another installer has committed, even on disjoint data.
  Retry the whole transaction. The cut keeps the definitions it was
  taken with. DDL run from a routine or trigger, which does not pass the
  top-level barrier, cannot change the columns or tables an open RR
  reader sees. A commit that changed nothing leaves the CSN alone, so it
  does not invalidate RR cuts.
* SERIALIZABLE takes the installer lease before reading and retains it.
  Transactions using that mode run in series. There is no SSI.
* In an explicit transaction, a portal materializes once and retains a guard
  while there are unread rows. Resume returns
  the remaining values from that execution, including after an RC refresh
  or publication of a new root. Sync retains explicit portals. Transaction
  end and disconnect discard them.
* One writer, including a writer paused between protocol frames, owns
  the physical transaction. DML, COPY FROM, locking statements and
  effectful routines continue to serialize. DDL takes a coarse barrier.
  Existing readers finish or give up their schema pin before joining the
  installer queue. New readers may wait behind DDL.
* The protocol uses SQL lexer tokens for BEGIN and START options because
  the AST keeps the access mode but discards the isolation clause.
  Standalone SET TRANSACTION ISOLATION LEVEL and the pg_dump RR read-only
  form use the same settings. The grammar itself is unchanged.

## Session and admission

The protocol session owns prepared statements, portals, settings, timer
and cancel state. Its batch owns a private engine, including identity,
temporary objects, notices, the procedural plan cache, transaction clock
and savepoints. A schema generation change replaces definitions and
invalidates cached plans. Parse and Describe can use committed definitions
before installer admission. Privileges are rechecked at execution. During
standby replay Parse and Describe keep the previous definitions. Only a
failed reload fences the server.

DDL marks the transaction only after its barrier holds. A barrier wait
cancelled by a timeout clears the barrier, so a retry after ROLLBACK TO
waits again.

The server gate issues checked FIFO tickets under a short mutex. Each
queued ticket has one condition variable. Only the head can claim a free
lease. A timed wait checks cancellation, statement timeout and socket EOF
outside the gate mutex. Removing a waiter passes a pending wakeup to
the new head. The session owns the lease through rollback or local
publication. A failed connection drops the batch and undoes its writes.
The installer releases the gate before synchronous replication waits.
Backup boundaries, standby replay and promotion use the same gate.

## Snapshot bridge

There is no durable format change. A quiescent startup scan gives each
live row a process-local (relation OID, generation, slot) identity.
The generation names a complete bootstrap. Row slots increase monotonically
within it. A moving update transfers its identity to the new TID, while
a delete followed by an insert at the same TID creates a distinct ID.
The old TID and old index memberships still exist in every older root
that contains them. Row IDs are meaningless across restarts or rebuilds.

The sole installer appends logical heap and index changes to a command
journal alongside the existing undo chain. A savepoint carries independent
journal and physical marks. Rollback truncates the journal. Statement
execution freezes candidate input where a callable can modify it.
For own reads the physical writer already contains preceding commands,
including writes from completed nested commands. It needs no shared
transaction status lookup.

A candidate root copies the directory and uses copy-on-write sorted
leaves of up to 128 entries. Heap leaves map TIDs to IDs and encoded rows.
Index leaves order encoded keys and TIDs using the physical tree's key
codec and prefix rules. New and bulk-built relations enter by full scan.
Drops retire the entire relation. A change batch carries the transaction
ID, decision CSN, exclusive WAL end, catalog version and ordered command
edits. Even an empty decision has a watermark. A reset requires a complete
image. This is a per-decision stream for installation, with no persistent
change feed or replay cursor.

The engine prepares these changes before commit. The installer forces
the WAL through the existing replication publication path, seals the
candidate with the exclusive end and swaps the complete root and schema
under the publication mutex. An uncertain force or failed publication
fences access until recovery. Rollback and disconnect never publish a
transaction image. Separately forced sequence reservations are visible
through shared counter cells even on abort. A newly created sequence
stays private until commit.

A reader registers and takes an Arc guard under that same mutex. All
row accesses then borrow its session-local transaction, including index
fetches, subqueries, joins, nested SQL and policy evaluation. Reader
transactions have no live store owner. The installer route is chosen
before effectful calls and reuses the physical transaction for triggers
and FK checks. The conservative classifier considers overloads, nested
routine bodies, defaults, views, domain checks and defaults, and
policies. It can serialize unrelated queries when an effectful
definition is present. Existing row-local RLS restrictions remain in
force. Krait has no user-defined operators, casts or aggregates. Each
schema generation publishes a plain-data effect summary beside the
definitions. Sessions classify outside the publication mutex and cache
results per generation and text. They check that the generation did not
change before using the result. Text that is empty, unlexable, or not
aligned with the parsed statements (a `BEGIN ATOMIC` body in a
multi-statement query) is unsafe.

The classifier is not trusted to be complete. Any write that a snapshot
reader reaches sets a sticky flag on its transaction. That statement's
outcome is void even if a plpgsql `EXCEPTION WHEN others` handler caught
the error. Results are materialized before they are sent, so the
session discards the first run and reruns the statement once under the
installer lease.

A read transaction upgrading to a writer transfers its empty savepoint
marks after admission. RC adopts the latest installed state. RR validates
the CSN before switching. A stale RR snapshot never reads the live heap.
Standbys keep serialized read transactions and replay whole WAL prefixes
under the lease. Reload invalidates the schema generation. Promotion
bootstraps a new primary image. No old reader crosses replay or promotion.

## Budget and reclamation

`KRAIT_SNAPSHOT_BYTES` defaults to 268435456. Zero selects serialized
operation. The cap charges encoded payloads, per-entry estimates and the
journal. Each leaf charges a shared meter once while any root references
it, and each root charges its unshared directory and journal. A new root
that shares most leaves with a pinned old one costs only the changed
leaves. This is still an estimate, not RSS. Candidate construction and
temporary SQL memory are separate. If coverage exceeds the budget, the
new decision disables the snapshot route. Previously pinned readers keep
their images. Any other failure to build an image also disables the
route; the server is not fenced.

A disabled route retries a complete image after a backoff of 1, 2, 4,
and up to 1024 decisions. It retries only once the last image size, or
the whole budget after a failed complete build, fits beside the roots
still pinned. A schema change, VACUUM, promotion or restart retries
immediately.

Set `KRAIT_SNAPSHOT_CHECK=1` to compare each candidate against the entire
physical heap and ordered index streams before committing. It is intended
for tests and does not evaluate SQL twice.

The last Arc release reclaims an obsolete directory and its unshared
leaves immediately. No background scan is required. VACUUM runs through
the installer and advances an empty decision, forcing retirement of the
previous root. Other read-only installer commits do not advance it. Shutdown logs peak live charges and peak RR pin charges.
Two RR sessions holding the same cut are charged separately in the latter.

## Reproduction

Use fresh disposable clusters. From the repository root run

```sh
python -B tests/isolation/run.py --record --port 54571
python -B tests/isolation/run.py --port 21534
python -B tests/isolation/admission.py 21534
```

Record only against the PostgreSQL 17 reference. The runner compares
rows, tags, SQLSTATEs, ReadyForQuery status and suspended portal frames.
Each step has a three-second timeout. The admission checks exercise the
Krait-specific serialization policy. In the WSL build copy with
TEST_TMPDIR and KRAIT_PORT set, run `python3 -B tests/crash/server.py readers`.
The replication convergence test checks 2,400 standby balance reads
against transfers and compares the final dump again after restart.

## pgbench measurements

On the same WSL host, use `python -B tests/isolation/bench.py
'~/src/kraitdb-mvcc' 21534 MODE` and add `--old` for the saved w13-tls
binary. Use `init` once per binary for a fresh scale 1 database. The
PostgreSQL 17.11 Docker client used prepared statements. Read tests
(`read` and `pause`) used `-S -n` and 1,600 transactions per cell.
Values are nearest-rank p50 and p99 in microseconds followed by TPS.

| Clients | w13 | w13 paused | Wave 1 | Wave 1 paused |
|---|---|---|---|---|
| 1 | 1305/3428, 717 | 2797/30025504, 1.65 | 1068/9125, 722 | 1073/5980, 771 |
| 4 | 1060/2680, 3366 | 9056/30000367, 6.56 | 1070/18245, 1892 | 1013/4131, 3359 |
| 16 | 3869/13851, 3327 | 16402/29919964, 25.87 | 1889/14606, 5168 | 2036/12950, 5226 |

Wave 1 ran the entire sample during `BEGIN`, an account update and
`SELECT pg_sleep(30)`. The w13 server lacks pg_sleep and even scale
discovery blocks. For the w13 paused column only, the client opened
the transaction at log creation, held the update for 30 seconds and
used 50 reads per client to include the blocked requests in p99.
These short samples show the effect of the stall. Host scheduling
and Docker transport contribute to the spread in unblocked results.

Three interleaved pairs of stock `write` runs used
`-c 4 -t 200 -M prepared`. TPS in order was 66.91/77.05, 61.00/76.32
and 60.88/74.40 (w13/wave 1). The medians were 61.00 and 76.32.

The separate `pin` run skipped startup maintenance with `-n` because
TRUNCATE waits for the RR schema pin. The reader saw the same account
sum before and after 800 transactions at 74.50 TPS. Peak RR charge was
41,992,009 bytes and total snapshot charge peaked at 210,700,711 bytes.

## Wave 2

Separate private write sets from installation. Add row, schema, FK and
unique key queues with compatible modes, conversions and deadlock
detection. Recheck RC candidates and predicates after waits. Validate
specific RR write conflicts and deferred constraints. Replace conservative
call routing with bound effect information. Keep ordered, complete
installation and synchronous acknowledgment boundaries. Track predicate
and gap reads plus retained decisions before introducing SSI. Wave 3
must persist identities and generations in a versioned format before
replacing the bridge or sending logical edits to replicas.
