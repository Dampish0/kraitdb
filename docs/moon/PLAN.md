# From the single writer to concurrent Krait

Read [DESIGN](DESIGN.md) for invariants and [BENCH](BENCH.md) for
measurement. The only code on this branch is the isolated moon experiment.
The following gates describe future changes. Keep trunk's SQL, protocol,
authentication, proof, restart and replication coverage green at every
merge. Land replacement paths behind flags and compare on the same
snapshot before enabling. Never execute a volatile effect twice to
compare paths. Revert a read accelerator to its general implementation
before output. Durable format changes require explicit migration.

## Wave 1 — snapshot readers and transaction ownership

Start here. Aim for a long explicit transaction and simultaneous reads
of committed data with no wait for the next client packet. Keep **one
physical installer**. A reader must never see a partially mutated heap.

1. **Split state with no scheduling change.** In kraitd/batch, protocol
   and engine move settings, local objects, identity, notices, plan
   handles, deadlines, cancellation, command ID, savepoints and transaction
   context into a session. Share immutable, versioned catalog snapshots
   and a Store handle. Replace reserved/notify_all with FIFO admission,
   precise waiter removal and disconnect cleanup. Keep BEGIN semantics,
   provisional tags and Parse/Describe before admission. Test concurrent
   ParseComplete, portal suspension, COPY failure, failed BEGIN, cancel,
   timeouts, drop and role changes.
2. **Add an identity and snapshot vocabulary.** Define RowId with
   relation incarnation and generation, transaction ID, decision CSN,
   exclusive end, schema generation, command ID, SnapshotGuard and
   change batches. Make all allocators checked. For the bridge assign
   nonpersistent IDs from a quiescent full scan, track TID movement and
   invalidate the entire generation on reload or promotion. Old guards
   cannot cross that boundary. Persistent IDs arrive with the new format.
   Expose a complete ordered iterator including no-change watermarks.
   Track own edits and rollback marks independently of page undo.
3. **Shadow then enable snapshot reads.** Start with a bounded immutable
   committed row image of an entire opted-in relation and versioned
   membership, plus copy-on-write changed chunks. Build while quiescent.
   Preallocate changes before commit. Publish all affected rows, indexes
   and catalog generations after durable success under one prefix.
   Savepoints, disconnect and abort never publish. A failed install after
   force takes the node offline. Use the existing reservation for the
   full transaction on unsupported access. Never fall through from an
   older cut to the live heap. Admit only proven read-only paths with
   complete coverage, initially single-statement RC. Keep old images
   pinned across suspended execution. DDL waits for conflicting guards.
4. **Exercise transaction semantics.** Add fresh RC cut per statement,
   RR cut per transaction and command-scoped own writes. Route functions,
   policies, FK reads, scans and joins through the same view. Keep a
   conservative serialized route for unsupported isolation, chosen before
   any reads with admission compatible with all other participants.
   Establish ordered publication for separate sequence effects and clean
   catalog invalidation. Do not advertise complete SSI yet.

**Exit gate.** With a writer paused after editing A and before B,
a second connection promptly reads the old pair. After commit a new
RC statement reads the new pair, an old RR reader still sees the old
pair, and neither observes a mixed sum. Repeat with key motion, delete
and reinsertion, rollback to savepoint, callable SELECT, nested policy,
portal resume and a forced GC. Verify restart and standby use the same
committed cut. Compare pgbench read p99 under a sleeping writer, track
peak pinned bytes and prove no forgotten waiter. Keep the bridge
optional and budgeted. Retire it when the real directory is ready.

## Wave 2 — concurrent execution with ordered physical installation

* Give writers private write sets and shard FIFO row, unique-key, FK
  and schema queues. Handle four lock modes, conversions, cancellation,
  NOWAIT, SKIP LOCKED, deadlock victim selection, RC rechecks and RR
  update conflicts. Introduce a private index overlay and deferred
  constraint validation. Only the installer applies final changes to the
  old physical store, one complete chain at a time. Exclude operations
  needing an incompatible legacy fallback at admission.
* Index reads get validated immutable nodes and offset search. Suppress
  old pair deletion and reinsertion only with unchanged exact bytes,
  covered payload and physical TID on the bridge. Stage the update under
  a rollback mark first. Retain all necessary key locks and checks.
* Install SSI read footprints, gap coverage, retained committed metadata
  and pending decisions before exposing concurrent serializable writes.
  Start conservative. Check deterministic schedules against PG17 and an
  independent serialization graph for committed all-serializable traces.

**Gate.** Two disjoint writers reach ready state concurrently. Crash
during each physical install stage, recover twice, compare indexes,
ledger, replication and promotion. Race duplicate keys including NULL,
key swaps, FK deletion, predicate changes after a wait, write skew,
phantoms, three-way SSI pivot, savepoint rollback and lock upgrades.
Assert 23505, 40001 and 40P01 where required. Keep every advertised
receive boundary free of active physical chains. This wave alone still
pays one force per installing writer.

## Wave 3 — new format, group commit and replay together

1. Write shadow immutable ranges with persistent IDs, versions, sorted
   memberships, checked directory and manifest. Translate committed
   edits to versioned redo frames and complete decision descriptors.
   Replay into a disposable shadow directory against the legacy oracle.
   Preserve catalog, sequences, allocator high water, DDL and all
   externally visible effects. Include large private spills.
2. Teach recovery, backup, sender, receiver, retention, slots and
   promotion about complete prefixes and pending fragments before
   changing the primary. Do not feed interleaved chains to the current
   store/src/replication.rs. A receiver must durably resume an acknowledged
   prefix without guessing missing state. Reject mixed versions.
3. Quiesce, checkpoint and export a validated new generation. Verify all
   rows, indexes, permissions and sequences. Sync and switch manifest
   atomically, resnapshot replicas and preserve a pre-cutover backup.
   Before new writes the old generation remains a rollback option.
   Afterward rollback requires reverse migration or restore plus verified
   replay of all later decisions. Never open new files with an old server.
4. Admit concurrent committers to the WAL leader. Keep validation order
   and WAL order identical. Pipeline independent installs by ownership.
   Advance durable and visible only across complete groups. Keep
   synchronous wait outside latches. Measure natural groups before
   adding an adaptive delay. Bound the oldest queue age and bytes.

**Gate.** Truncate at frame and group cuts, corrupt an interior record,
inject partial write, force error, full disk, segment rotation and
interrupted manifest sync. Kill primary, receiver and recovering node,
restore backup and promote only fenced eligible replicas. Check N=2,
slot cap, stale timeline, lag, canceled synchronous wait and ambiguous
outcomes. No missing required ACK or half transfer. Report real group
size, TPS, p50 and p99 with uniform and single-branch pgbench.

## Wave 4 — workers, plans and transport

Cache validated bound plans and specialize point programs. Partition
directory ownership and batch patches. Compare per-worker borrowed
roots against per-lookup pins under live generation churn. Split the
session loop at ownership boundaries. Validate the epoll adapter in
isolation, then migrate idle sockets, worker continuations and output
backpressure. Keep the blocking adapter for unsupported paths. Enforce
one memory budget with reserved commit capacity before raising limits.

**Gate.** Differential simple, prepared and pipelined protocol including
partial input, stale descriptor reuse, slow readers, Flush, Sync,
cancellation, schema changes, security definer, RLS, temporary objects
and parameter skew. Require lower private idle RSS and CPU per success,
bounded queue ages and scaling through the measured saturation point.

## Wave 5 — one layout, vectors and bulk

Seal immutable ranges at a pinned cut, merge concurrent tails and
recover on the ordinary path first. Add late materialization, checked
SIMD masks, grouped aggregation and partitioned joins. Add exact sparse
group histories only when build and retention pay. Gate by plan
eligibility and log misses. Finally attach COPY conversion, sorted
index build and bounded streaming export to these operators.

**Gate.** Compare against generic execution at every cut including
edits moving keys, missing coverage, stale dictionaries, NULL, empty
groups, overflow, duplicate joins, policy changes, skew and spills.
Require correct earliest errors on split CSV/UTF-8, atomic aborted
COPY, bounded export buffers and identical promoted results. Publish
cold and mixed-load numbers with maintenance charged.

## Wave 6 — bounded restart and failover

Add parallel verification, indexed redo and lazy readiness only after
full serial recovery is an oracle. Limit checkpoint debt by bytes.
Exercise read barriers over index gaps, cold ranges and cross-shard
constraints. Separate durable ACK from apply only after a restartable
receiver frontier is proven. Keep explicit fencing and manual promotion
until a separate election protocol supplies the same safety evidence.

**Gate.** Compare serial and parallel redo on identical fault traces.
Report time to first correct transaction, full service, lag catch-up
and tail latency after restart. Run the dedicated seven-group comparison.
Publish misses as well as wins. Stop rollout on correctness divergence,
lost durability, unbounded retained memory or displaced background cost.
