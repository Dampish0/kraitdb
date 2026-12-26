# Concurrent transactions (MVCC)

A primary can answer a SELECT while another connection has an open
write transaction. The answer contains all edits through one committed
decision. The next decision is invisible in its entirety, including
changes to indexes and definitions.

## What clients can rely on

* READ COMMITTED chooses a fresh committed image at statement execution.
  READ UNCOMMITTED has the same visibility.
* REPEATABLE READ keeps the first query cut through transaction end.
  BEGIN alone does not choose that cut. A writer still sees its own
  preceding commands. Updating or locking a version replaced since
  the cut raises `40001`, even if the new row has identical values.
  Changes to unrelated rows do not invalidate private writes.
  Upgrades to the serialized path still validate the whole cut.
  The cut retains its original definitions. DDL run from a routine or
  trigger, which does not pass the
  top-level barrier, cannot change the columns or tables an open RR
  reader sees. A commit that changed nothing leaves the CSN alone, so it
  does not invalidate RR cuts.
* SERIALIZABLE runs on snapshots and private write sets with
  [Serializable Snapshot Isolation](#serializable-snapshot-isolation)
  (Cahill/Ports/Fekete predicate locking): disjoint transactions execute
  concurrently, and dangerous rw-antidependency structures raise `40001`
  ("could not serialize access due to read/write dependencies among
  transactions"). When snapshots are disabled or a statement falls back to
  the serialized path (most DDL, effectful routines), the
  transaction takes the installer lease and still checks concurrent
  SERIALIZABLE readers at commit.
* In an explicit transaction, a portal materializes once and retains a guard
  while there are unread rows. Resume returns
  the remaining values from that execution, including after an RC refresh
  or publication of a new root. Sync retains explicit portals. Transaction
  end and disconnect discard them.
* Plain INSERT, UPDATE and DELETE, upserts, sequence calls and serial
  defaults, locking SELECT and LOCK TABLE use private write sets.
  Disjoint writers can execute statements and remain open together.
  So do the triggers and referential actions of those statements.
  So does DDL that makes [new objects](locks.md#new-objects). COPY, MERGE,
  effectful routines called by a query and other DDL take the installer
  for the rest of the transaction.
  See
  [locking](locks.md#what-runs-privately) for the exact list,
  the write-set allowance, waits and SQL support.
* The protocol uses SQL lexer tokens for BEGIN and START options because
  the AST keeps the access mode but discards the isolation clause.
  Standalone SET TRANSACTION ISOLATION LEVEL and the pg_dump RR read-only
  form use the same settings. The grammar itself is unchanged.

## Advisory locks

`pg_advisory_lock`, `pg_try_advisory_lock` and `pg_advisory_unlock`, their
`_shared` and `_xact` forms and `pg_advisory_unlock_all` take one bigint or
two int keys and follow PostgreSQL 17. Session locks are counted, survive
COMMIT and ROLLBACK and last until unlocked, `DISCARD ALL` or the end of the
session. Transaction locks end with the transaction or with ROLLBACK TO. One
session's holds never conflict with each other.

They are kept in the same lock manager as row and table locks, so
`lock_timeout`, `statement_timeout`, cancel and deadlock detection (40P01)
cover them, also across kinds. `pg_locks` shows them as `advisory` with
`classid`, `objid` and `objsubid` (1 for a bigint key, 2 for two ints). A
session may hold 100,000 in each scope; more gives 53200.

Waiting holds no engine lock and not the single-writer reservation, so other
sessions go on writing and unlocking. A `SELECT` of nothing but these
functions on constants, parameters or their `hashtext` also skips the schema lock, so that the
holder's DDL doesn't wait for the waiter. Some waiters do hold more than in
PostgreSQL, because of how they run:

- a waiter in any other statement holds the schema lock in access mode, so
  DDL by the holder gets 40P01 or makes a waiter get it;
- a waiter in `DO` or `CALL`, or in a transaction that has run DDL, holds the
  writer reservation, so a holder that then writes and can't proceed beside
  it ends in 40P01.

## Session and admission

The protocol session owns prepared statements, portals, settings, timer
and cancel state. Its batch owns a private engine, including identity,
temporary objects, notices, the procedural plan cache, transaction clock
and savepoints. A schema generation change replaces definitions and
invalidates cached plans. A transaction with new objects of its own keeps
them among the newer ones. Parse and Describe can use committed definitions
before installer admission. Privileges are rechecked at execution. During
standby replay Parse and Describe keep the previous definitions. Only a
failed reload fences the server.

Logical schema and writer locks cover admission to private and
serialized execution. A DDL request waits before taking physical
ownership, allowing earlier writers to commit. An engine that must
switch execution paths replays its private changes under exclusive
writer admission. The switch translates savepoint marks as it goes.

The server gate issues checked FIFO tickets under a short mutex. Each
queued ticket has one condition variable. Only the head can claim a free
lease. A timed wait checks cancellation, statement timeout and socket EOF
outside the gate mutex. Removing a waiter passes a pending wakeup to
the new head. The session owns the lease through rollback or local
publication. A failed connection drops the batch and undoes its writes.
The installer releases the gate before synchronous replication waits.
Backup boundaries, standby replay and promotion use the same gate.

## Two-phase commit

`PREPARE TRANSACTION 'gid'` does everything COMMIT does up to the
install: deferred constraints and triggers fire, a private write set is
validated, and a serializable transaction passes its SSI checks. It then
writes one durable record (see [the catalog](catalog.md)) in a small
store transaction of its own: the gid, owner, database, time,
transaction ID, the logical log of the write set and the locks held. The
session is outside the transaction afterwards. `COMMIT PREPARED` replays
the log into a store transaction, deletes the record in that same
transaction and publishes it as an ordinary commit, so a crash, a standby
or a restored backup sees either the record or its effects.
`ROLLBACK PREPARED` deletes the record. The locks are released after
either. Both need the owner or a superuser, connected to the database of
the record. A standby shows records and cannot finish them.

Nothing of a prepared transaction is in the heap, so no other transaction
sees it, and the rows its log names by TID stay where they are because it
holds their row locks. The records are read and their locks taken before
the server accepts connections, and again when a standby is promoted.

A transaction on the private path keeps its log as it is. One that went
to the serialized path (`TRUNCATE`, `DO`, a very large write) has its
physical changes undone at PREPARE and keeps the same logical log, built
from its command journal. It holds exclusive writer admission until it
is finished, so every other writer of the database waits. It also gets a
new transaction ID at COMMIT PREPARED: the rows' `xmin` differs from
`pg_prepared_xacts.transaction`. A transaction that changed definitions
cannot be prepared (`0A000`).

Serializable predicate locks are kept in memory. After a restart a
prepared serializable transaction keeps its row and table locks, but new
serializable transactions no longer check conflicts against its reads.

## Snapshot bridge

There is no durable format change. A quiescent startup scan gives each
live row a process-local (relation OID, generation, slot) identity.
The generation names a complete bootstrap. Row slots increase monotonically
within it. A moving update transfers its identity to the new TID, while
a delete followed by an insert at the same TID creates a distinct ID.
The old TID and old index memberships still exist in every older root
that contains them. Row IDs are meaningless across restarts or rebuilds.

The physical installer appends logical heap and index changes to a command
journal alongside the existing undo chain. A savepoint carries independent
journal and physical marks. Rollback truncates the journal. Statement
execution freezes candidate input where a callable can modify it.
Each private writer lazily forks the committed heap and index directory.
Its COW pages hold the transaction's own changes. Inserts take local
TIDs with a slot outside the physical page range. Updates keep their
local TID. An RC refresh applies the transaction's ordered edits to
the new root. A rollback to a savepoint truncates the edits and
reconstructs the surviving overlay. Commit translates every temporary
TID and subsequent move as it applies the row values and index keys
to a single store transaction. SQL expressions do not run again.
Uncommitted private changes have no WAL or recovery state.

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
transaction image. Sequence counters live outside images in the
store's cluster-wide allocator ([sequences](dml.md#durability-and-replication)),
so values taken by aborted transactions are never reissued. A newly
created sequence stays private until commit.

## Transaction IDs

A transaction gets its ID at its first write: its first private edit,
row lock or unique-key reservation, or txid_current() and
pg_current_xact_id(). The store's single ID counter issues it, and the
write set installs under that same ID at commit, so WAL, checkpoints,
replication and `xid=` recovery targets see the ID the client saw.
backend_xid reports it from then on. The `_if_assigned` forms never
assign. Readers and transactions that never wrote have none. IDs are
issued in first-write order but decided in commit order; installation
stays serial, so the WAL still holds one transaction's records at a
time and PITR stops exactly at the target's decision
([backup](backup.md)). An ID that wrote nothing durable can be issued
again after a crash, as in PostgreSQL. A transaction falling back to
serialized execution keeps its ID. Deviations: an ID that only locked
rows or was only read back logs no decision, so it is no `xid=` target
([backup](backup.md)); pg_current_xact_id
returns bigint, not xid8; a standby raises `XX000` "cannot assign
TransactionIds during recovery"; backend_xmin
is not available. See [system columns](query.md#system-columns) for xmin.

A reader registers and takes an Arc guard under that same mutex. All
row accesses then borrow its session-local transaction, including index
fetches, subqueries, joins, nested SQL and policy evaluation. Reader
transactions have no live store owner. The installer route handles
effectful calls. Foreign key checks can run against committed
and private rows. The conservative classifier considers overloads, nested
routine bodies, defaults, views, domain checks and defaults, and
policies. It can serialize unrelated queries when an effectful
definition is present. Existing row-local RLS restrictions remain in
force. A user aggregate counts as its support functions do. A user operator
or cast runs its function without naming it, so one with an effectful
function makes every statement count as effectful. Each
schema generation publishes a plain-data effect summary beside the
definitions. Sessions classify outside the publication mutex and cache
results per generation and text. They check that the generation did not
change before using the result. Text that is empty, unlexable, or not
aligned with the parsed statements (a `BEGIN ATOMIC` body in a
multi-statement query) is unsafe. A word such as `comment` or `call`,
which acts only where a statement begins, counts in routine bodies but
not in a query, where it is a name.

The classifier is not trusted to be complete. Any write that a snapshot
reader reaches sets a sticky flag on its transaction. That statement's
outcome is void even if a plpgsql `EXCEPTION WHEN others` handler caught
the error. Results are materialized before they are sent, so the
session discards the first run and reruns the statement once under the
installer lease.

RC adopts the latest installed state at the next statement. RR validates
the CSN before switching to serialized execution. A stale RR snapshot
never reads the live heap.
Standbys keep serialized read transactions and replay whole WAL prefixes
under the lease. Reload invalidates the schema generation. Promotion
bootstraps a new primary image. No old reader crosses replay or promotion.

## Budget and reclamation

`RATTLEDB_SNAPSHOT_BYTES` defaults to an eighth of the machine's memory,
or of the container's limit if that is lower, and to 256 MB at least. Zero
selects serialized operation.

A database that outgrows the budget keeps its snapshots. Leaves that nobody
has read lately go to a scratch file in the data directory and are read back
when they are needed, so its reads are slower but still wait for nobody. The
file is bounded by `RATTLEDB_SNAPSHOT_SCRATCH_BYTES`, by default four times
the budget; zero turns it off. It has no name while it is open: it ends with
the process, is in no backup, and nothing in it is needed after a crash. Each
leaf in it has a CRC-32C. One that can't be read back fails the statement with
`58030` or `XX001`, and the next commit builds the image from the store again.
Published leaves never change, so each is written at most once. Changes
of open transactions always stay in memory.

A database that doesn't fit the budget and the file together reads through
the buffer pool (`--buffers`, in pages of 8 kB, 128 MB by default). Its
readers wait for writers, and an open REPEATABLE READ transaction holds up
every writer until it ends.

The cap charges encoded payloads, per-entry estimates and the
installation journal. Private SQL values, replay logs and lock tables
are outside this estimate. Private write sets have their own pool and
per-transaction allowance (see [locking](locks.md#what-runs-privately));
exceeding it moves the transaction to the serialized path rather than
failing. Each leaf charges a shared meter once while any root references
it, and each root charges its unshared directory and journal. A new root
that shares most leaves with a pinned old one costs only the changed
leaves. This is still an estimate, not RSS. Candidate construction and
temporary SQL memory are separate. If coverage exceeds the budget and the
scratch file, the new decision disables the snapshot route. Previously pinned readers keep
their images. Any other failure to build an image also disables the
route; the server is not fenced.

If publication loses image coverage, a private writer's next statement
reruns on the serialized path. At commit, the writer installs its edits
physically; deferred checks then run against the physical heap under
exclusive writer admission. Only REPEATABLE READ raises `40001`, when
its cut is stale.
A disabled route retries a complete image after a backoff of 1, 2, 4,
and up to 1024 decisions. Without a scratch file it retries only once the
last image size, or the whole budget after a failed complete build, fits
beside the roots still pinned. A schema change, VACUUM, promotion or restart retries
immediately.

Set `RATTLEDB_SNAPSHOT_CHECK=1` to compare each candidate against the entire
physical heap and ordered index streams before committing, apart from
sequences, which are never read from an image. It is intended for tests and
does not evaluate SQL twice.

The last Arc release reclaims an obsolete directory and its unshared
leaves immediately. No background scan is required. VACUUM runs through
the installer and advances an empty decision, forcing retirement of the
previous root. Other read-only installer commits do not advance it. Shutdown logs peak live charges and peak RR pin charges.
Two RR sessions holding the same cut are charged separately in the latter.

## Reproduction

On fresh disposable clusters: `python -B tests/isolation/run.py --record
--port 54591` (PostgreSQL 17 reference only), then `run.py --port 21554`
and `admission.py 21554` against rattleDB. The runner compares rows, tags,
SQLSTATEs, ReadyForQuery status and suspended portal frames, with a
three-second step timeout. In the WSL build copy with TEST_TMPDIR and
RATTLEDB_PORT set, `tests/crash/server.py readers`, `writers`, `bulk` and
`serial` cover crashes; replication convergence checks 2,400 standby
balance reads alongside two writers.

## pgbench measurements

Scale 1 TPC-B, `-c N -j 4 -T 30 -M prepared -r`, PostgreSQL 17.11's
pgbench in the reference container, a fresh cluster per binary, w15
and wave 3 alternating at each client count on a shared host. Account,
teller and branch balance sums agreed after every run (pgbench truncates
history before each run, so history covers only the last one).

| Clients | w15 TPS | Wave 3 TPS | Wave 3 END ms | Teller + branch ms |
|---|---|---|---|---|
| 1 | 136.4 | 134.2 | 3.84 | 1.16 |
| 4 | 180.7 | 187.6 | 4.34 | 13.30 |
| 16 | 166.1 | 179.8 | 4.51 | 80.53 |

Other statements took 0.6 to 1.2 ms. `END` is the WAL fsync (about
4 ms here) inside the installer lease. With more clients, teller and
branch UPDATEs wait for the previous writer's row lock, held until its
flush returns, as in PostgreSQL; with one branch row that bounds
throughput near 1 / 5.4 ms. Group commit cannot lift that bound (it
would help workloads without a hot row), needs the flush moved out of
the lease with image publication ordered behind it, and is not built.

## Serializable snapshot isolation

`crates/store/src/ssi.rs` implements PostgreSQL's SSI per database
(`locks::Manager.ssi`). Only `SERIALIZABLE` transactions register, and
they read the same CSN snapshot as `REPEATABLE READ`.

* **Predicate locks (`SIReadLock`).** Heap scans and non-btree index
  probes lock the whole relation. Point lookups lock a logical
  `(relation, generation, slot)` tuple, btree scans a range of encoded
  keys. More than 64 tuples of a relation, or 64 ranges of an index,
  become one lock on all of it. `pg_locks` shows them as `SIReadLock`.
* **Conflicts.** `reader --rw--> writer` is recorded between concurrent
  transactions when a write hits a predicate lock and when a read covers
  what another transaction has written. More than 256 written tuples or
  keys count as the whole relation or index. A committed transaction
  stays tracked until no unfinished one overlaps it.
* **What fails.** `T1 --rw--> T2 --rw--> T3` raises `40001` only if T3
  committed first of the three and, when T1 is read-only, before T1's
  snapshot. The transaction that finds the structure fails, unless
  it is a reader and the pivot T2 can still abort; then T2 fails at its
  next step. A commit also dooms the active pivots that it would leave
  unsafe. DETAIL and HINT are PostgreSQL's.
* **Commit order.** `stage_commit` makes the last check before the WAL,
  under the installer lease. The transaction counts as unfinished until
  `finalize_commit`, which runs under the same lock that publishes the
  new CSN: a transaction that begins then either sees the commit or
  finds it tracked.
* **After an error** the transaction fails at every later step, so
  `ROLLBACK TO SAVEPOINT` cannot go on without protection. A transaction
  that is no longer tracked fails too.
* **Differences.** Row locks are per tuple, not per heap page, so
  disjoint rows never conflict. A database tracks at most 10,000
  transactions; beyond that the one with the oldest snapshot fails with
  `40001`, where PostgreSQL summarizes old commits. When the statement
  journal overflows or snapshots are off, a commit counts as writing
  everything. `SERIALIZABLE READ ONLY DEFERRABLE` does not wait for a
  safe snapshot.

`tests/isolation/serializable.py PORT` runs random concurrent
transactions and fails if their history has a dependency cycle. Under
`REPEATABLE READ`, which allows write skew, it must find some.

## pgbench scaling on `w17-ssi`

PostgreSQL 17.11 `pgbench` (`-n -c N -j min(N,4) -T 10 -M prepared`),
default 256 MiB snapshot budget, 0 failed transactions and exact balance
sums across all four tables at both scales:

| Scale | Workload | c=1 TPS | c=4 TPS | c=16 TPS |
|---|---|---|---|---|
| 1 | select-only (`-S`) | 1,990.2 | 7,075.2 | 18,198.7 |
| 1 | TPC-B | 129.7 | 246.4 | 237.5 |
| 10 | select-only (`-S`) | 1,672.1 | 5,857.8 | 5,887.8 |
| 10 | TPC-B | 109.8 | 131.5 | 128.6 |

## Remaining work

Wave 3 must persist identities and generations in a versioned format
before replacing the bridge or sending logical edits to replicas.
Write scaling beyond a single commit `fdatasync` per installer lease
awaits group commit (M4).
