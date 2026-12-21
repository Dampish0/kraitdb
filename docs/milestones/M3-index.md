# M3 indexes and streaming scans

## Ownership and persistence

A table definition is now version 2. Its M2 fields are unchanged. A u16 index
count follows the primary column numbers. Each entry contains, in order,

* u8 version 1 and a u16 byte count followed by the UTF-8 relation name
* u32 heap OID, u32 index OID, u8 unique flag
* u8 owner (0 standalone, 1 primary key, 2 unique constraint)
* u16 width, then a u16 zero-based column number, u8 descending flag and
  u8 NULLS FIRST flag per column.

Integers are little endian. The owning constraint shares the index name.
Types come from the table and must match the ordering signature on disk.
The 8155-byte definition limit now includes all indexes. Opening a version 1
table with a primary key builds its tree once in a transaction. Subsequent
opens read definitions and metapages only. Older engines cannot read version 2.

Indexes and tables share the public namespace, store registry, buffer pool
and transaction. CREATE sorts projected keys with TID tie-breaks and uses
bulk_build. Aborting a build removes the whole relation. DROP defers unlink
until commit. TRUNCATE deletes pairs transactionally. Dropping a column drops
dependent indexes and adjusts surviving ordinals. Rewrites refresh moved TIDs.
Row changes remove old pairs and insert new pairs immediately. A swap can
therefore violate a non-deferrable key. NULLs never conflict. Fixed-width
character keys omit trailing spaces. Dropping a PK leaves NOT NULL in place.

## Restart

* The one-slot storage envelope stays in place to preserve the existing
  validator, checksum and file format. See [B+tree](../btree.md).
* All trees mirror the pool's first-image horizon on open and checkpoint.
  PageRedo 32 through 42 replays structural and leaf changes even for losers.
  Bulk creation may log higher blocks before block zero. Pending splits
  are readable through the tree's projected view and finish on the next edit.
* Logical tags 3 and 4 mean remove or restore one exact key/TID pair. They
  include relation, TID, uniqueness, ordering signature and store-encoded
  values. Runtime undo uses delete or force and logs physical redo before
  its CLR. A crash before the CLR can safely repeat the same inverse.
* Restart's WAL callback allows one compensation redo record per CLR.
  PageRedo 43 on block zero records a deferred logical inverse. Restart
  queues these in WAL order, including ones from earlier recovery attempts.
  After heap undo and registry cleanup, the normal WAL writer applies them
  to surviving relations, logging every structural edit. Replaying a prefix
  or the full sequence is safe because each inverse sets pair membership.
  A mandatory checkpoint retires those records before another writer enters.
* Set RATTLEDB_CHECK_INDEX=1 for a startup audit. This explicitly runs check()
  and compares the complete ordered sequence of keys and TIDs to a sorted
  heap projection, including duplicates and NULLs.

## Access paths and memory

SELECT on one base table and UPDATE/DELETE targets use conjunctions of
direct column comparisons to literals, IS NULL, BETWEEN and IN. Equality
prefixes can be followed by one range column or sorted distinct IN probes.
Endpoints are in index order. All candidates pass through the original
SQL filter. With LIMIT, matching ORDER BY (also after fixed leading keys)
takes priority, including reverse traversal with reversed NULL placement.
Otherwise prefer more usable terms, then catalog order. Fall back to a
sequential scan. Inner and left joins probe a right-side leading key for
direct equality in ON, USING or NATURAL joins. Other joins use nested loops.
There are no statistics, bitmap scans, index-only scans or cost estimates.

Plain EXPLAIN and EXPLAIN (COSTS OFF) both emit text without costs.
The display covers basic scans, joins, sorts and limits. Complex expressions,
aliases, join filters and set operations have abbreviated output.

Base scans use callbacks. A heap pin is released before evaluating expressions.
The isolated index callback relies on the single-writer reservation so that
subqueries can revisit the same tree. A matching LIMIT stops the scan early.
Grouping retains state and one representative per group. Output rows, sorts,
DISTINCT, CTEs, derived tables, set operations, join inputs and join results
can materialize. Indexed joins stream the right side. INSERT stages VALUES.
UPDATE and DELETE stage qualifying TIDs and rows before writing so moves
cannot revisit targets and subqueries see the original rows. ALTER rewrites,
TRUNCATE, index builds, optional audits, transaction undo and restart inverse
queues can consume memory proportional to the data. There is no spilling.

## Checks

Run from the Linux build tree with TEST_TMPDIR set to a private scratch
directory and RATTLEDB_PORT=47321. The server harness uses two buffer frames.

```sh
python3 -B tests/crash/server.py e2e
python3 -B tests/crash/server.py restart
python3 -B tests/crash/server.py crash 100
python3 -B tests/crash/indexes.py fuzz 100
python3 -B tests/crash/indexes.py crash 100
```

## Results on 2026-12-20

* All 160 tests in 11 Bazel targets passed with proofs and --jobs=1.
* The durable server matched 988 statements in 25 files including 49 new
  PostgreSQL 17.11 references. The initial run passed 987. After correcting
  duplicate versus NULL error precedence the affected file passed 44/44.
* Restart passed. The original loop retained 100 acknowledged and 25
  unacknowledged commits. The index loop passed 100 kills, including 33
  between BeginSplit and SetRoot. All 1200 seeded query pairs matched.
* With 512 frames, load a two-int heap in batches of 5000 rows with i from
  0 through 999999 and v = 1000000 - i, then ADD PRIMARY KEY(i).
  Using psql 17 over Docker host forwarding to WSL, with output discarded,
  one warmup and 11 interleaved timing samples, median SELECT * WHERE
  i=500000 took 0.601 ms on an empty indexed table and 0.563 ms on the
  million-row table. BETWEEN 500000 AND 500999 returned 1000 rows in
  2.914 ms median. CREATE INDEX million_v ON million(v) took 477.651 ms
  once. These are warm client timings, including the network round trip.
