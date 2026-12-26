# Pages, heap files and the buffer pool

Depend on `//crates/storage`. Fallible operations return `Result<T, types::SqlError>`.
The table below gives the success type. Blocks and slots start at zero.
Share one pool per directory and one `Arc<Heap>` per live relation.

## Startup and files

| Call | Success |
| --- | --- |
| `DataFiles::open(root: &str)` | DataFiles |
| `files.create(rel)`, `files.open_relation(rel)`, `files.drop_relation(rel)` | () |
| `files.extend(rel)`, `files.num_pages(rel)` | u32 |
| `files.read_page(rel, n)` | Box<Page> |
| `files.write_page(rel, n, &page)`, `files.sync(rel)` | () |
| `BufferPool::new(Arc<DataFiles>, frames: usize, Arc<dyn WalFlush>)` | BufferPool |
| `pool.pin_read(rel, n)`, `pool.pin_write(rel, n)` | ReadGuard, WriteGuard |
| `guard.page()`, `write_guard.page_mut()` | &Page, &mut Page |
| `pool.flush_all()`, `pool.sync_files(&chosen)`, `pool.discard_relation(rel)` | () |

`rel` and `n` are u32. Opening creates missing directories and takes the
nonblocking exclusive lock on `krait.pid` until the last DataFiles owner drops.
Create opens a new `base/<rel>` without overwriting an existing file.
Extend reserves one block and returns its number. The file grows in 1 MiB
steps. Open recovers the logical end by skipping trailing all-zero blocks.
An unwritten reservation can disappear on restart. A written zero page has
a checksum, so it remains distinguishable from unused allocation.

Use `pool.files()` for file management. Use direct page I/O only with the
cache offline. Under exclusive DDL access, retire the heap, call
`pool.discard_relation(rel)` to forget even dirty frames, then unlink via
`files.drop_relation(rel)`. The engine owns transactional DDL and file
creation/deletion durability.

## Heap and logging

`Heap::new(Arc<BufferPool>, rel)` is infallible. Open or create the file first.
`Tid` is `(u32, u16)`. Rows are opaque bytes, including any engine tuple header.

| Heap call | Success |
| --- | --- |
| `insert(&[u8], &mut append)` | (Tid, Vec<LoggedOp>) |
| `get(Tid)` | Option<Vec<u8>> |
| `update(Tid, &[u8], &mut append)` | (Tid, Vec<LoggedOp>) |
| `delete(Tid, &mut append)` | Vec<LoggedOp> |
| `scan(visit)` | () |

`visit: FnMut(Tid, &[u8]) -> Result<(), SqlError>` runs in TID order with no pin.
The engine supplies statement isolation. Heap writers serialize on the
relation's free-space hints ([free space](#free-space)). A growing row keeps its slot if packing
suffices. Otherwise update needs two frames and returns a replacement TID.
Deleted slots are immediately reusable. Missing updates/deletes give 02000.

Pass a closure matching `Append` to each mutation.

```rust
let (tid, records) = heap.insert(bytes, &mut |rel, block, op| {
    let mut payload = Vec::new();
    op.encode(&mut payload);
    // Engine adapter supplies the transaction and WAL envelope.
    append_record(rel, block, &payload)
})?;
```

1. The heap pins the affected pages and stages edits in private copies.
2. It calls `FnMut(u32, u32, &PageOp) -> Result<u64, SqlError>` once per
   WAL record in order. Return the nonzero, strictly increasing **end LSN**.
   Do not reenter the heap or pool in WAL callbacks.
3. Only after every append succeeds does it publish stamped pages and unpin.
   Each returned `LoggedOp { rel, page_no, op, lsn }` is a receipt.
   Never append these again. An error leaves the original tuples intact.
   A failed second append can leave a WAL prefix. The engine must abort
   the transaction and exclude or undo that prefix on recovery.
4. Implement `WalFlush: Send + Sync` with
   `flush_to(&self, lsn: u64) -> Result<(), SqlError>`. Eviction and checkpoint
   call it before each dirty write. Commit durability is the engine's job.

## Free space

Each `Heap` keeps the room of its pages in memory, as a tree of maxima: an
insert takes the last page used, else the last page of the file, else the
lowest page with enough room. Edits keep it current. Nothing is stored, so
after a restart it is learned again: an insert that finds no room reads up to
64 pages that were not looked at yet before it extends the file, and
`heap.survey(check)` reads them all. A page whose room came back by a rollback
is found by the next survey or restart.

## Checkpoints and recovery

Set `pool.set_redo_lsn(checkpoint_lsn)` at startup and at checkpoint start
under the engine writer lock. The initial horizon is zero. When the old
page LSN is at or below it, the heap logs one FullImage of the finished
page in place of its deltas. This includes first use of a zero block.
The image's own LSN and checksum are superseded by redo and write-out.

`pool.dirty_pages() -> Vec<((u32, u32), u64)>` reports the latest published
LSN of each dirty frame. Track the earliest required redo position separately.
`flush_all()` visits each frame once. Call it with no pins held, then
`pool.sync_files(chosen)`. It syncs every relation that was written since its last
sync, including pages evicted earlier, eight files at a time. A relation
opened at startup counts as written, since a killed server may have left
writes in the system's cache.
Concurrent edits can redirty a visited page. Dropping the pool does no I/O.

For offline redo, extend through the target block as needed. Decode exactly
one payload with `PageOp::decode(&[u8])`. Apply records in LSN order with
`storage::apply(&mut Page, &PageOp, lsn)`. It skips equal or older LSNs.
A checksum or layout failure on read gives XX001. For a torn page, start
from zeros and a covering FullImage, ignoring the damaged page's LSN.
Without a covering image, report corruption. Write the repaired page
through DataFiles. Raw write guards require the same WAL discipline.

## Layout and concurrency

`Page = [u8; 8192]`. See `page.rs` for header offsets. CRC32C covers all
bytes with the CRC field zero. Cache edits invalidate the stored CRC.
Each eight-byte heap pointer holds a little-endian u16 offset, length,
state (0 unused, 1 live, 2 dead) and reserved word. Tuples grow downward.
Compaction preserves live slots and packs in slot order.
PageOp tags 1 through 6 denote Init, Insert, Delete, Update, Compact and
FullImage. Init carries a type byte. Row edits carry a little-endian u16
slot and, except for Delete, a u16 length and bytes. Images are 8192 bytes.

rattleDB's 24-byte header and first pointer leave 8160 bytes. PostgreSQL 17
without TOAST has the same maximum for an entire tuple on 8 KiB pages.
Its [layout](https://www.postgresql.org/docs/17/storage-page-layout.html)
and [MaxHeapTupleSize](https://github.com/postgres/postgres/blob/REL_17_STABLE/src/include/access/htup_details.h#L655-L666)
give 8192 minus the 8-byte-aligned sum of 24 and 4. We match its
[54000 error](https://github.com/postgres/postgres/blob/REL_17_STABLE/src/backend/access/heap/hio.c#L491-L506)
`row is too big: size N, maximum size 8160`, rounding N up to eight bytes.
This is the limit of one tuple. A table row may be longer: the store splits it
into [several tuples](store.md). Only the system heap's rows meet the limit.

Both guard types pin exclusively. A mutable borrow marks a frame dirty.
A guard owns the frame's box until drop. CLOCK skips empty frame slots
whose boxes are checked out. A miss with no victim gives 53000. During
replacement, both page names point to the reserved frame so contenders
wait on a condition variable while I/O runs outside the table mutex.
Release pins before repinning the same page or calling flush_all.
