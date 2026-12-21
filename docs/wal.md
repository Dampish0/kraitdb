# M2 write-ahead log

## Positions and ownership

All public items are exported by `wal`. Paths are data directories (existing,
trusted, UTF-8). Run `recover(dir, &mut handler)` before `Wal::open(dir)`.
Both hold an exclusive advisory lock on the wal directory while active.
Share one writer via `Arc<Wal>`. A separate `Reader::open(dir, from)` scans
disk, so use a durability barrier before reading newly appended records.

An LSN is a byte position. `append(&Record)`, `commit(xid, prev_lsn, sync)`
and `Reader::next_record()` report the **exclusive end**. Put that value in
the page header, dirty table rec_lsn, transaction last_lsn and the following
record's prev_lsn. Zero means no predecessor. Scan starts point between
records, so passing a returned end resumes at the following record. Control
points at the **start** of a checkpoint. Zero is a valid start.

## Format

Integers are little endian. Records are contiguous and at most 4 MiB each,
including the 26-byte header. In order it contains total length u32, CRC32C
u32 (computed over the whole record with this field zero), tag u8, opaque
flags u8, xid u64 (zero for system changes), prev_lsn u64. Bodies follow.

| Tag | Body |
| --- | --- |
| 1 PageRedo | relation u32, page number u32, opaque bytes |
| 2 Commit, 3 Abort | empty |
| 4 Checkpoint | redo_lsn u64, next_xid u64, next_rel u32, two u32 counts, dirty entries (u32,u32,u64), active entries (u64,u64) |
| 5 Logical | opaque bytes |
| 6 Compensation | original record start u64, undo_next_lsn u64 |
| 7 CommitAt | v2 commit, u64 microseconds since 2000-01-01 UTC |
| 8 RestorePoint | v1 marker, 1 to 63 UTF-8 bytes, xid zero |
| 9 Padding | v1 switch filler, zero bytes to frame end, xid zero |

Tag 2 remains readable and has no timestamp. Store writers now emit tag
7. Upgrade all nodes together before writing these records. Old readers
reject the new tags with 0A000. No catalog version changes; control
moved to version 2 (below).
The [archive and backup formats](backup.md) wrap this same byte stream.

Unknown tags with valid CRCs fail startup. Reserve 10 through 255. A bad CRC,
impossible length, short read or zero header ends the valid prefix. I/O errors
propagate. A published checkpoint must be present and intact. Startup trusts
the prefix made durable by that checkpoint. The writer truncates the partial
last segment to the valid end and re-extends with zeros, deletes any later
segments and syncs before reuse.

Segments are named `wal/{start:016X}`. Default size is 64 MiB. Keep a custom
size (1 KiB to 1 GiB) fixed across Wal and Reader `with_segment_size` calls
and `recover_with_segment_size(dir, size, handler)`. New files are extended
with set_len (zero-filled, potentially sparse). M2 retains history because
active undo chains and compensation records can reach behind redo. Delete
obsolete segments once retention tracking exists. No recycling.

## Durability

The flush leader takes the pending bytes under a mutex and releases it
before I/O. A batch holding only one commit or abort decision (either commit tag,
recognised by kind) gets a 75 microsecond batching window. Other
threads can append while the leader writes. Each batch syncs each touched
segment once, syncs the directory for new names, advances flushed_lsn and
broadcasts on a condition variable. Waiters recheck their own end. Pending
bytes and the current batch are each bounded by the record cap.

On any batch write or sync error, stop serving and investigate the storage
failure. All further work on that handle fails, including earlier waiters.
Never retry fsync to declare those bytes durable. Async commits can be lost.
The server should periodically call `flush_to(end_lsn()?)` and do so before
shutdown. Drop does no I/O. Before writing any page, flush to its page LSN.

## Fuzzy checkpoints

1. Write back pages in the background under the WAL rule. Sync data files
   before excluding their pages from the dirty table. Retain the earliest
   still-needed end for a page dirtied again during writeback. Arrange for
   first changes after a checkpoint to carry full page images for torn pages.
2. Under the caller's short metadata lock capture `at = wal.end_lsn()?`,
   dirty pages, active transactions and allocation counters consistently.
   Include every append through at. Choose a redo **start boundary** at or
   before the oldest dirty record's start and all unsynced logical changes
   and inverses. With none outstanding, use at. Zero is conservative.
3. Release the lock. Serialize checkpoint attempts. Call
   `checkpoint(&wal, at, Kind::Checkpoint { ... })`. Retry from a new
   snapshot on 40001. Writers can continue during the flush. Only after it
   succeeds does the checkpoint replace krait.control via a synced temporary
   file, rename and directory fsync. Unpublished checkpoints are ignored.
4. Control stores magic, version, both start pointers, a clean flag and CRC32C.
   Missing means scan from zero. Version 2 (37 bytes) adds the commit
   time of the last commit through the checkpoint, so archive recovery can
   refuse time targets before a backup's end. The WAL writer tracks it from
   that value and the records after it. The flag is advisory. Only set it via
   `Control::write` after quiescing and syncing everything. Clear before
   accepting writes. Recovery always checks WAL regardless of the flag.

### Control file versions

All integers are little-endian. Bytes 0-3 magic 0x4b524149, 4-7 version,
8-15 checkpoint LSN, 16-23 redo LSN, 24 clean flag. Version 1 ends with
CRC32C over bytes 0-24 (29 bytes). Version 2 adds bytes 25-32, the last
commit time in microseconds since 2000-01-01 UTC (all ones: unknown, for
example after legacy tag 2 commits), then CRC32C over bytes 0-32 (37 bytes).

Version 3 has the version 2 layout and marks the multi-database format
([databases](databases.md)): system heap rows may carry tags 2 and 3 and
the catalog may hold tags 200 and 201. No WAL record changed; database
membership travels in ordinary system heap page records.

Upgrade: this build reads all three versions, treats a version 1 commit
time as unknown and rewrites control as version 3 at every start, before
accepting writes. The first start of a version 1 or 2 directory moves its
single database to database `rattledb` (OID 16384, as the old build
reported) by rewriting its system heap rows in one WAL-logged
transaction, and creates template1, template0 and postgres beside it
([databases](databases.md#format-version-upgrade-and-downgrade)). Downgrade is not supported and fails closed: version 2
builds reject version 3 ("invalid control file magic or version"), and
version 1 builds reject a 37-byte control file ("wrong control file
length"), instead of opening a directory whose catalog, archive, backup or
WAL state they cannot honour. Restore an earlier build only from a backup
taken by that build.

## Recovery

Analysis seeds the transaction and dirty tables from control's checkpoint,
then scans to the valid end. Redo repeats history, including losers. It
scans from redo_lsn for logical actions and CLRs and delivers page changes
starting at the minimum rec_lsn. Check the page LSN and skip changes already
applied. Make logical changes repeatable. Account for opaque catalog ID
allocations separately from the report's checkpoint and visible ID bounds.

Only if losers remain, index their record boundaries for backwards lookup,
scanning from zero if active chains could cross the checkpoint. Follow each
prev_lsn strictly backwards within its xid. M2 assumes independent loser
chains (single writer). The handler decides which records have row inverses.
A normal Abort means rollback has already been logged by the caller.

Before applying an inverse, append and flush a redo-only compensation log
record (CLR) referencing the original and its predecessor. On restart redo
replays the inverse even for aborted transactions. Undo skips the compensated
step by following undo_next_lsn. The default `compensate` calls
`undo(original_end, &original)`. Override it for page updates to check and
install the CLR end as the new page LSN. A crash between CLR and callback
is safe with this check or an idempotent logical inverse. Finish each chain
with Abort and flush all aborts before returning. Callback errors stop
recovery. Keep the cluster offline until recovery succeeds.
