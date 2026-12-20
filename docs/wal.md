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

Unknown tags with valid CRCs fail startup. Reserve 7 through 255. A bad CRC,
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
before I/O. A lone header gets a 75 microsecond batching window. Other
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
   Missing means scan from zero. The flag is advisory. Only set it via
   `Control::write` after quiescing and syncing everything. Clear before
   accepting writes. Recovery always checks WAL regardless of the flag.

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
