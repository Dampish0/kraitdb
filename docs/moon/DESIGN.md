# Krait at the hardware limit

Proposal for w12-trunk. Only [the experiments](BENCH.md) run today.
[PLAN](PLAN.md) identifies the first safe merge boundaries. No server
change or pgrust measurement is implied.

## Bet on doing less shared work

Make **a complete prefix of committed changes** the only currency shared
by a statement, a key lookup, a column scan, a checkpoint and a standby.
Most reads should cause **zero writes to shared cache lines**. Most
updates should write one private row delta, leave all unchanged indexes
alone and share one force with other decisions. Most recurring analytic
work should read sufficient statistics and the exceptions the query
actually needs. A generated inner loop can still lose to an index that
skips the loop.

The strongest results so far are 5.46× throughput opening the real WAL
to independent committers, 36.1× for worker-local versus per-point pins
at 16 workers, and 554× for a snapshot count versus scanning a hot SIMD
column. Each is a different controlled experiment. **None is a pgrust
ratio.** The scaling result against our own one-worker pinned path was
5.74× at 16 workers. pgrust could implement these ideas too.

```text
socket -> session -> bound program -> worker with pinned catalog + cut S
                                        |                |
                               immutable ranges     private edits
                               + version runs       locks + SSI
                                        ^                |
                                  install by range <- ordered decisions
                                        |                |
                                  publish prefix     WAL -> replicas
                                        |
                                   seal at cut C -> immutable checkpoint
```

### What to replace

The earlier Ribbon notebook (docs/perf on the w9-perf research branch: DESIGN, RUN
and PLAN) measured about 92 ms of admission and 8.78 ms of sync per
instrumented eight-client write. Its warm read spent 90.9 µs in index
range including the visitor. These are inclusive, old, disturbed WSL
measurements. The useful inheritance is stable IDs, guarded plans, fair
queues, complete coverage and reversible contributions. Ribbon scanned
the base and undid later changes per query. Here each *changed group*
stores its exact state once per decision. Query work can be independent
of both the base size and the number of intervening edits except for a
predecessor search.

| Trunk path inspected | Consequence |
|---|---|
| kraitd main, login, protocol, batch, copy | A 48 MiB virtual SESSION_STACK per thread, header/body reads, prepared re-description, transaction-wide Writer reservation across frames, settings handoff and global wake. COPY output starts from a materialized result. |
| sql lexer/parser, engine bind, query, access, eval, join, index, catalog | Bounded syntax tree, fresh plan, recursive Value evaluation, policy before consume, full row fetch, left-row probes or materialized join, formatting before wire. Table::update removes and inserts every pair. Calls that can write freeze their input. |
| btree scan/node, storage heap_page, heap, buffer, store txn/lib | Even pin_read takes the frame out. Node::read reconstructs and validates every key. TIDs can move. Heap edits log before-images and redo. One active chain, one state lock through commit flush. |
| wal writer/segment, store replication, repl sender/receiver/lib | Existing leader swaps pending bytes and syncs outside the WAL lock. Outer serialization prevents groups. Receive ranges must end with no active transaction. Replay discards cached relations. Sync wait polls after local release. |

### What Rattle actually permits

Checked the local rattle/docs/GUIDE.md and REFERENCE.md, library/core/src
and library/std/src at the supplied checkout. Paths below are relative
to those source directories.

* Rust-dialect thread Builder, scoped threads, Arc, Mutex, RwLock,
  Condvar and join are usable. Treat spawn, lock and join failures as
  errors. Ordinary locks can deadlock. Leveled locks require descending
  order and total operations while held, which rules out I/O there.
* core sync/atomic/plain.rt has integer atomics through 64 bits, bool,
  sizes and pointers with loads, stores and read-modify-write operations.
  The reference gives Relaxed acquire/release strength here. Express
  publication with explicit Release and Acquire, relying on mutexes for
  object ownership. Never read mutable data under just a version test.
  A scalar flag alone cannot keep an allocation alive.
* std net/tcp.rt exposes nonblocking, peek, timeouts, nodelay and descriptor
  traits. os/linux.rt declares epoll_create1, ctl_add/mod/del and wait
  with byte buffers and call preconditions. Validate packed event length,
  descriptor lifetime and dialect contracts in a small adapter first.
  This path was source-inspected only. Use one acceptor until socket
  distribution is measured. No dependence on SO_REUSEPORT.
* Use file workers with seek and read/write, independent file positions,
  set_len, sync_data, sync_all, rename and directory sync. File lacks
  read_at/write_at. Lower-level pread64/pwrite64 signatures exist but
  this design needs neither. os/unix.rt refuses O_DIRECT in open.
  No supported mmap, mprotect or io_uring here. No supported safe
  executable allocation and jump to query-generated bytes, so no native
  runtime JIT in scope.
* std reexports core simd. The prototype builds and runs
  `Simd<u8,32>::load_or`, equality, bitmask and population count. Integer
  lanes wrap. Widen or bound partials before using them for SQL. Do not
  infer a particular AVX2 instruction sequence from source alone.
* A proved .rs build establishes safety under the dialect, **not**
  termination, SQL equivalence, or absence of overflow/index panics.
  Proofs do not imply arbitrary emitted checks disappear. The useful
  opportunity is to validate once, then express branch-free operations
  over bounded representations. Move tiny pure kernels to contracted
  .rt only in a future language-approved wave, prove the range and lane
  laws, inspect generated code and measure. Keep checked tails. No
  raw pointers, FFI, dynamic code or unchecked client offsets required.

## Read and write ownership

### Sessions, plans and the wire

Retain protocol v3. A reactor owns socket state, small inline buffers,
deadline, cancel handle and session ID with generation. Grow buffers
fallibly from the budget. Idle sessions give large chunks back. Socket
readiness resumes a bounded frame parser. Limit bytes, work and frames
per turn. Use level-triggered epoll first, translate EINTR/EAGAIN and
partial frames explicitly, deregister before reuse and reject stale
tokens. One runnable owner per session. A blocked request parks a
continuation with its snapshot and resource charges. Initially park
blocking legacy paths on a bounded thread pool with the current stack
budget. Resume only at safe boundaries. Never suspend a borrowed frame
or a live mutex guard. Keep a separate cancel/control lane.

Read multiple available messages per syscall, execute in session order.
Preserve implicit batches, transaction status, Sync error skipping, Flush,
portal suspension, statement timers, notices, ParameterStatus and the
difference between a command tag and commit success. Encode directly
from typed vectors into bounded wire chunks with a checked length
backpatch. One user-space formatting pass, still a kernel copy. Queue
partial sends and stop producing at high water. Avoid restarting a
partially emitted query on fallback. Maintain login policy, per-attempt
deadlines, mock authentication path, role revalidation, fresh secret
and SCRAM work. Share immutable authentication configuration only.

Cache bound programs by exact statement and parameter types first.
Validate promised result types and origins, object dependencies, schema,
role and effective principal, grants, search_path, temporary namespace,
settings, policy and function generations at execution. Keep actual
parameters and current security context outside cached constants.
Invalidate transaction-local DDL and SET LOCAL on rollback. Replan on
statistics changes or high parameter skew. Admission and permission
checks precede routing. Treat EXPLAIN, errors and source positions as
outputs. A SELECT may write via functions. Preserve call input freezing,
trigger order, sequence side effects and procedural recursion limits.

### Workers and snapshots

Partition by stable logical ranges, with many more virtual ranges than
workers. Prefer locality for related keys. Route OLTP to the home worker
of its dominant range. Read immutable remote ranges locally when cheap.
Only the owner edits a range directory. Batch transferable intents in
bounded per-producer mailboxes with short mutex swaps and wake on empty
to nonempty. Use asynchronous replies, never mutual synchronous worker
calls. Steal immutable scan tasks, never a live transaction's mutation
rights. Split hot ranges at a published generation, drain old owner
messages and forward stale requests once or retry before execution.
One hot key remains serial. Reserve CPU and memory for WAL, replay and
interactive work. Backpressure at queue limits and give aging requests
priority over new scans.

The publication unit is a group with monotone, checked 64-bit commit
sequence numbers (CSN) and an exclusive WAL end. Every affected range
prepares its immutable run and acknowledges installation. Installers
send directory patches and a completion marker to workers in prefix
order. Maintain a worker-local root per generation. Untouched ranges
advance implicitly. A lagging worker that has acquired visible cut S
must drain through S or fetch the installed root under a short lock.
It cannot serve a stale cut to a new RC statement. Cache roots across
statements, borrow inside one worker, and pay shared Arc traffic on
generation change, migration or long-lived retention. Reconcile from a
complete manifest if patch queues overflow.

Register snapshots under a per-worker slot lock **before** exposing
any reference. Under that lock load the visible prefix, pin a covering
root or register a pending cut, and update the worker's minimum. GC
samples slots under the same locks, starting with a ceiling of the
already published prefix. New pins can only choose that cut or later.
Transfer old pins by acquiring the destination registration before
releasing the source. Account for portals, exports, backups and replay.
Keep physical Arc references until tasks finish even after logical GC.
This avoids a global reference increment per read. An older reader
follows only its slot history, never a transaction status map per row.

### One relation layout

A durable row ID is (relation incarnation, allocation range, slot,
generation). Never silently reuse an ID or truncate a generation.
Distinguish logical ID from physical locator, index key and range
ownership. Keep retained memberships across moves. Use compact local
offsets and a checked escape for huge extents. A directory entry binds
history, schema, fences, layout, base cut B, coverage and checksums.

* Hot ranges start as small row blocks plus immutable commit runs.
  Per-slot newest offset, descending links and tombstones select the
  last after-image at or before S. An untouched base slot needs one
  zero-head test. A snapshot older than B takes its pinned predecessor
  generation. A private overlay answers own reads by command ID. Freeze
  candidate IDs per command to avoid updating moved rows twice.
* Index entries are (encoded key, ID, begin, exclusive end). Seek
  immutable checked pages by binary search over restart offsets, hot
  upper levels resident. Validate order, offsets, bounds and CRC on
  load. Merge sorted membership runs with the base for both directions.
  Consecutive integer primary keys with a verified mapping use widened
  subtraction and a boundary/key recheck. Holes, exceptional inserts
  or moves need a complete side directory or ordinary tree. Keep an
  unchanged pair only when exact encoded key, locator identity and
  all covered values remain valid. Recheck predicates and policy.
* Seal cold ranges at cut C into 64K–256K row extents of independently
  checksummed column blocks. Split hot tails earlier. Preserve stable
  rank or store both directions of a permutation. Dictionary, bitpack,
  run and plain encodings compete on bytes plus decode cost. Keep zone
  maps, null counts and optional filters per block. Atomically replace
  the base and reattach **all** runs after C. Do not maintain a second
  transactional table. Old readers keep the previous base. A cold point
  may require multiple block reads, so retain a small row layout for
  frequent point columns where that pays.
* For a scan at S ≥ B, suppress every base slot touched in (B,S] and
  process the last live replacement once, including inserts. Apply the
  private overlay last with the same rule. A zero-dirty block skips all
  version work. Zone rejection on the base says nothing about new rows.
  A pinned scan can use old encodings until GC frees them.
* Reclaim chains below the minimum pin only after preserving the winning
  version at that minimum, including deletions and index visibility.
  Retire obsolete files only after manifest, recovery, slot and backup
  fences permit. Bound history by bytes and traversal length. Compact
  busy chains into sorted version arrays. Spill old bases or throttle
  new writers under pressure, never discard a required snapshot.

## Concurrency contract

Read uncommitted maps to read committed (RC). RC pins each statement,
including the lifetime of a suspended cursor's execution. Repeatable
read (RR) and serializable pin the first snapshot-taking command through
transaction end. Own changes obey command visibility. Savepoint marks
cover overlay, index intents, locks, settings, catalog and pending effects.
Rollback restores those marks and releases post-mark locks according to
scope. Sequence allocation remains separately logged and nonrollbackable,
including cached value and sync dependencies. Pin catalog identity and
take schema locks across plans that depend on an object. Start with a
DDL barrier for rewrites, drops and incompatible policy changes.

Partition FIFO lock tables by stable ID, normalized unique key and
schema object. Implement key-share, share, no-key-update and update
compatibility, upgrades, FK checks, NOWAIT, SKIP LOCKED and cancellable
waits. Lock old and new keys in deterministic order where known.
Uniqueness checks include pending and committed owners independent of
the reading snapshot, honoring NULL rules. Never sleep under a table
latch. Include queue predecessors and conversions in a cross-worker
wait-for graph, revalidate cycles and abort a victim with 40P01.
Remove canceled or disconnected waiters exactly once.

After a wait, RC follows the latest committed version of the candidate,
rechecks the predicate, policy and assignment against that row, handles
deletion, and preserves the original statement's other reads. Preserve
distinct ON CONFLICT and locking-join behavior via dedicated rechecks.
RR/serializable conflicting updates after S get 40001. Validate deferred
constraints and trigger effects before a decision. Hold logical write
locks through local publication. No speculative command responses to
hide a hot row's flush. A transaction that owns an updated branch while
waiting for two more client requests imposes a real throughput limit.

### SSI without a missed gap

Use conservative serializable snapshot isolation first. Register
nonblocking predicate reads before accessing a key, including absence,
range gaps, old versions, joined inputs and policy/trigger reads. Escalate
to relation scope on unsupported access or memory pressure. A summary
read covers its full logical dependency, never just a summary address.
Keep stable logical intervals across splits. Safe read-only snapshots can
skip tracking only after a proven safety test. Initially track all.

At a short ordered validation point, intersect a finishing transaction's
reads with **all** overlapping writers whose decisions exceed its S,
including earlier reservations awaiting force. Intersect its old/new
write footprints with retained overlapping readers that did not see
this write. Add reader → writer anti-dependencies in both directions
as appropriate. Future finishers perform the symmetric check. Retain
serializable read/write sets until no overlapping transaction can still
finish against them. Preserve conflict flags on retained endpoints
even when an older neighbor retires. Include read-only finishers and
retain conservative reads across subtransaction aborts. Track mixed
isolation participants conservatively, promising serializability only
for all-serializable invariants.

Reject the current finisher with 40001 if its new edges create two
adjacent concurrent rw edges, including when a previously accepted
transaction is the middle vertex or the two edges form a cycle. Check
the whole candidate edge set before reserving. Never abort a durable
predecessor. Snapshot isolation rules out direct concurrent write/write
cycles and a serialization cycle requires such adjacent edges. Ignoring
commit-order refinements costs false positives. Begin with a serialized
metadata validator and bounded retained summaries, fail closed on
lost history. Later shard intersection work and order only the decisions.
Model-check dangerous triples, pivot retirement, read-only anomalies
and overlapping group members before enabling. This is a design argument,
not a mechanized SSI proof.

## Execution that skips work

Compile a bound shape to a small set of statically built Rattle functions.
For point programs fuse parameter decode, guarded lookup, visibility,
policy, recheck, typed projection and wire encoding. For scans dispatch
once per 1,024 positions. Evaluate zone/dictionary predicates first where
safe, then validity and truth masks, project late and keep selection
vectors sparse or dense by measured selectivity. Share an immutable
block decode among concurrent scans at compatible cuts, with separate
selection, errors and fairness budgets. Avoid intentional batching delay
on a lone query.

Build small concrete kernels for integer comparisons, masks, widened
reductions, dictionary tests and common combinations. A checked build-time
generator could enumerate typed templates into reviewed source, with
code-size and instruction-cache caps. Keep a vector instruction interpreter
for the long tail. A 30-cycle dispatch per 1,024 rows costs 0.029 cycles
per row. Specialization cannot save the memory transfer. Preserve
three-valued logic, overflow order, short circuit, security barriers and
ties. Non-leakproof predicates stay behind policies. Fall back before any
observable work for volatile, throwing, procedural or order-sensitive
expressions. Keep ordinary scalar evaluation as oracle.

Use radix-partitioned local hash tables and merge partial groups. For
large joins build a projected small side, send exact dictionary sets
or conservative filters to scans and recheck matches. For duplicate
keys keep all payloads and multiplicities. Respect outer NULL extension,
collation and snapshot. Spill bounded partitions with skew detection,
then sort-merge or bounded nested loops for pathological keys. Steal
independent partitions. Keep ordering and LIMIT where observable.

### Factor a join before reading facts

For a deterministic fact projection and dictionary key k keep
`H[k,S] = (count of non-NULL amounts, sum of those amounts)` at B and
after each decision changing k. Subtract OLD, add NEW, combine equal
CSNs. Preserve presence separately for COUNT(*) or GROUP BY over all-NULL
groups. At S evaluate the dimension side and policy once. For a unique
matching dimension or semijoin, sum the predecessor states of just the
selected keys. A changed dimension filter requires no fact rewrite.
For grouped output route each state to the dimension's output group.
Disjoint keys partition qualifying facts. Induction on each replaced row
proves the update rule, and count zero distinguishes NULL SUM from zero.
Correct private writes with their final signed contributions relative to
the pinned cut or bypass. The prototype implements COUNT(amount) and
SUM(amount) on 64 codes, not a SQL join executor.

A 64-bit result fits this prototype's bounded int4 domain. For larger
domains use bounded widened states and preserve SQL overflow semantics
or decline. Exclude general DISTINCT, floating reductions, unsupported
row security, arbitrary residuals and non-unique joins from this shortcut.
Never answer from statistics that are approximate, stale, unauthorized
or missing history. At most two changed group states per edited fact
per projection. Use per-extent summaries to avoid a hot global counter.
Promote only measured recurrent shapes with net savings after rebuild,
maintenance, invalidation and memory. Cap dimensions and projections,
evict like indexes. No stored SQL answers. Cold unselective ClickBench
scans with complex string predicates may favor Gravity.

### Bulk and memory

COPY input carries quoting, escape, newline and UTF-8 state across frames.
Find candidate delimiters in vectors, validate boundaries, convert into
typed batches and preserve source ordinal for earliest error and context.
Parallelize independent pure conversions, then run constraints, policy,
defaults and triggers in required order. Use private sorted runs and
bottom-up index construction for eligible bulk loads. An immutable
staged extent can become the base at commit if its bytes are durable and
recoverable by replicas. Otherwise WAL carries the bytes once in chunks.
No visible partial COPY on error, cancel or disconnect. Export directly
from scan batches into bounded CopyData, with exact text escaping, order
and backpressure, preserving the existing result/error contract.

One budget charges buffers including page-cache headroom, query arenas,
worker queues, retained roots, private deltas, WAL, lock and SSI state,
user sessions and background work. Reserve recovery and commit progress
first. Admit by bytes and CPU per tenant. Shrink optional indexes and
caches, spill, throttle, then reject before mutation with 53200 or a
size limit with 54000. Use fallible growth and preallocated commit
resources. A standard container without fallible allocation needs bounded
replacement before exposure to adversarial growth. Charge retained plans
and idle open transactions separately from clean idle connections.

## Commit, restart and replication

**Migration boundary.** Initially keep the current physical format and
single installer, with independent snapshot readers. Before overlapping
physical chains, change checkpoint active sets, undo, receive and restart
together or keep those chains serialized. The preferred final path has
private mutations and a new redo-only format. An uncommitted update never
overwrites the durable base. An undo chain for crash rollback then
disappears. SQL rollback still needs private marks.

1. Prepare private bounded per-range edits, changed memberships and
   catalog effects, spill large transactions to checksummed fragments.
   Validate rights, constraints, locks and SSI, reserve buffers and
   installation space. Assign CSN in decision order. Batch ready decisions
   without waiting for a particular transaction. Pipeline preparation,
   append, force and independent installation. Bound group bytes, age
   and count. Measure before adding any deliberate sleep.
2. Frame version, cluster history, LSN, transaction, lengths, CRC,
   predecessor generation, ID and typed changed columns. Include exact
   old/new key effects where necessary. Reconstruct OLD from the checked
   predecessor at replay. Never re-execute SQL. One decision references
   all fragments and their checksum and ranges. Order cross-range moves
   atomically. Use a single append stream first. Keep segment descriptors
   open in the I/O owner, sync all touched files and directory changes.
   A short write or ambiguous force fences the writer, wakes all waiters
   and reports 08007 where possible. Recover uncertain outcomes.
3. Track appended, locally durable, installed, visible, sent, received,
   remotely flushed and applied exclusive ends separately. Only advance
   contiguous prefixes at complete decision boundaries. A ready later
   range cannot bypass a gap. Publish with Release after local durability
   and complete installation, then release locks. Resource failure after
   decision requires recovery. Keep existing explicitly asynchronous
   settings a separate contract and benchmark track.
4. Stream complete local durable decisions initially. Use sender ACK
   notifications instead of polling. Require N eligible same-history
   flush reports through the individual commit end for synchronous
   success, outside latches. Keep [current semantics](../replication.md)
   for sequence-only effects, canceled wait warning and local visibility.
   A future receiver may report flush before apply only after durable
   data **and** restart metadata cover the full prefix. Never count
   staging. Preserve slot cap, sender/backup retention and base-backup
   manifest identity.
5. Checkpoint at installed cut C. Write only changed immutable bases,
   membership and run files, checksum, sync, then install a versioned
   manifest by rename and directory sync. Keep the prior valid generation
   and WAL it needs. Prune at the minimum of recovery, pending fragment,
   slot, sender, backup and retained-history requirements. Validate
   referenced generations before use. Bound redo **bytes** as well as age.
6. Restart from the newest independently valid manifest with complete
   retained WAL. Validate ordered decision envelopes and all referenced
   bytes, build a per-range redo directory and load catalog, allocations,
   lock-independent sequence state and index roots first. Replay disjoint
   ranges in parallel, in order per range, idempotently by generation
   and CSN. Ignore undecided fragments and incomplete terminal writes.
   Interior damage, missing required bytes or bad history fail closed.
   Early service requires verified complete routing and on-demand replay
   barriers for every touched range including uniqueness, FK, index gaps
   and cross-range effects. Otherwise wait for full replay. Report cold
   first query and full throughput separately.
7. Standbys install using the same per-range barriers and can choose
   their own encodings. Standby readers retain old roots or are explicitly
   canceled before reclamation. Promotion requires external fencing,
   certified ancestry and evidence the candidate covers every required
   ACK. ANY N alone cannot guarantee an arbitrary survivor qualifies.
   Wait or refuse when evidence is missing. Persist a new history and
   reject stale traffic. No automatic election benefit assumed.

## Cost model and falsifiable projections

Use **hypothetical** dedicated hardware at 3 GHz/core, 16 physical cores,
64 B lines, 80 ns dependent DRAM load, 50 GB/s sustained memory,
2 GB/s WAL or sequential disk, 1.25 GB/s payload link, 40 µs minimum
request/reply R and 200 µs local force F. Replace all with the calibrated
values in [BENCH](BENCH.md). Assume no overlap for causally sequential
round trips. Independent bottlenecks combine by maximum time or minimum
capacity. A floor gives an upper bound on speedup, never proof of reaching
it. Illustrative pgrust inputs below are sensitivity assumptions, **not**
published timings. Its described JIT, compressed columns, budgets and
threaded OLTP make parity a serious possibility.

| Component | Proposed cost envelope and limiting resource |
|---|---|
| Point | One acquire, local pin, 4 B head, 1–3 hot lines, dense rank or 2–4 dependent tree misses (480–960 cycles). Budget 12k total CPU cycles including protocol vs hypothetical 72k. One batched recv/send pair on a warm exchange, zero storage calls on hit. Cold misses add actual device time. |
| Scaling | One owner per key, zero shared RMW on a steady read. A 300-cycle serial validation budget alone caps writes at 10 M/s. A 100 ns shared handoff also caps a single queue at 10 M/s. One 1 KiB request+reply caps at 1.22 M/s on a shared 1.25 GB/s aggregate link. |
| Update | Example 3 stable integer edits × 24 B, one 48 B insert, 60 B framing = 180 B logical. Up to 48 B/group-history edit locally. Charge checkpoints, indexes, GC, filesystem and replica traffic separately. One append and force per group within a segment. |
| Login and memory | Target 8 KiB clean idle state, 64 KiB active small query including buffers, plus worker stacks and kernel memory. 10k idle implies 78 MiB before overhead. Trust minimum one TCP handshake plus startup reply, at least accept, read and send. SCRAM adds protocol flights and mandatory client computation. |
| COPY | 100 B/row, one 64 KiB I/O per ~655 rows each direction, 80–150 B redo/row assumed, 600 cycles/row pure import and 300 export. Four cores give 20/40 M rows/s before checks. Wire ceiling 12.5 M/s, disk 13.3 M/s at 150 B before checkpoint traffic. |
| Analytics | 1B rows × 5 B = 100 ms streaming floor when all bytes are needed. 4,096 extents × 8 states × 24 B = 0.79 MB before search paths for covered queries. One 64-bit mask per 64 rows. A 16 B/key hash build plus one random miss/probe can dominate the scan. |
| Recovery | 256 MB validated tail costs ≥128 ms on serial disk vs 2 s for 4 GB. CRC/parse at 3 cycles/B needs 256 ms on one core. Parallelize checks and cap the ordered fraction. A 100 MB replica backlog at 1 GB/s service and 0.8 GB/s arrival needs ≥0.5 s to drain. |

### Interpreting 10×

For throughput take Krait/pgrust. For time, CPU, space and lag take
pgrust/Krait. Each row is an independent scenario, not an aggregate
forecast. No pgrust binaries or comparable measurements were available.
Slack is relative to the stated floor, not necessarily a device limit on
a different system.

| Metric | Example pgrust → Krait and projected gain | Floor or reason to stop extrapolating |
|---|---|---|
| Prepared select | 24 → 4 µs CPU, 6× CPU-bound TPS. At one client 64 → 44 µs, 1.45× TPS. If p99 overheads are 45 → 8 µs with fixed R, 85 → 48 µs, 1.77×. | 40 µs, Krait mean 1.10× floor. A 10× one-client win needs pgrust ≥440 µs. |
| TPC-B-like | Seven sequential exchanges, 90 → 30 µs service plus F. 570 → 510 µs, 1.12× one-client. At independent saturation groups 8 → 32 imply 40k → 160k/s, 4× force capacity. | 480 µs single-client, 1.06× floor. Need enough outstanding transactions. A single locked branch held for 2R+F caps both around 3,571/s or less. |
| TPC-C-like | Example 12 exchanges plus F and 300 → 100 µs service, 980 → 780 µs, 1.26×. CPU-bound 3×. For both write mixes at equal offered load assume p99 queue 1,000 → 200 µs with fixed service, giving 1,570 → 710 µs (2.21×) and 1,980 → 980 µs (2.02×). | 680 µs TPC-C-like, 1.15× floor. Actual contention, force tails and retry rates can erase all gains. These queue assumptions are especially uncertain. |
| Scaling | Suppose parallel fractions .95 → .99. At 16 cores speedup over self is 9.14 → 13.91 (1.52× better scaling). At 64 cores 15.42 → 39.26 (2.55×). | min(cores/service, clients/latency, link, serial capacity, lock capacity, group/F). At 64 clients, 16 cores and 1 KiB select traffic above, 0.667 → 1.22 M/s ceiling, 1.83×. |
| Efficiency | Assume private idle 80 → 8 KiB (10×), active 256 → 64 KiB (4×), CPU 3–6× above, logical WAL 720 → 180 B (4×), total device 1,500 → 600 B (2.5×). | Must retain socket and live SQL state and log enough to reconstruct decisions. No universal byte minimum. A threaded rival could already be near 8 KiB. Measure RSS slopes and device drain. |
| Setup | Trust 2R + 40 → 2R + 10 µs, 1.33×. With four R and 600 µs common auth cost, 800 → 770 µs, 1.04×. | 80 or 760 µs under those assumptions. Proposed 1.125× or 1.013× floor. No credit for weakening authentication. |
| COPY in/out | Assume input 4 → 10 M rows/s (2.5×), output 8 → 12 M/s (1.5×). | 80 ns/row link floor, projected 100/83 ns, 1.25/1.04× floor. Heavy indexes or escaping add CPU and writes. |
| Analytics | Full scan 120 → 130 ms (0.92×), generic group/join 240 → 180 ms (1.33×), covered aggregate 120 → 4 ms including routing and merge (30×). | 100 ms full scan, 1.3× floor. Covered metadata has a different byte floor (~16 µs ideal stream before searches). Even 30× on 90% of runtime with parity elsewhere yields only 7.69× overall. |
| Availability | 4 GB → 256 MB redo plus 100 ms fixed startup gives 2.10 → 0.228 s (9.21×) if disk-limited. Fixed 2 s detection/fence/reconnect + 0.50 → 0.05 s catch-up gives 1.22× failover. At 1 GB/s service, queue 100 → 20 MB gives 100 → 20 ms queue delay (5×). | Match checkpoint write budgets. Same tail size gives parity at disk saturation. Failover ≥2 s here. Fresh synchronous replication adds at least peer transport and force after local durability in the initial design. Lag is unbounded if arrival ≥ service. |

The most credible route to 10× is changing how much data the engine
must visit or how often cores contend. For a fully utilized link, a
single forced transaction or an already compressed unskippable scan,
the defensible target is measured proximity to the calibrated bound.
Report a missed target whenever neither criterion is met.
