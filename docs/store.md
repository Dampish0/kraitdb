# M2 durable store

Depend on `//crates/store` and `//crates/types`. All fallible calls return
`Result<T, types::SqlError>`. The table gives the success type.

| Call | T |
| --- | --- |
| `Store::open(dir: &str, options: Options)` | Store |
| `store.begin()` | Txn |
| `store.checkpoint()`, `store.close()` | () |
| `tx.create_relation()` | u32 |
| `tx.drop_relation(rel)` | () |
| `tx.catalog_put(key, &[u8])`, `tx.catalog_delete(key)` | () |
| `tx.catalog_scan()` | Vec<(u32, Vec<u8>)> |
| `tx.insert(rel, &[Value])`, `tx.update(rel, tid, &[Value])` | Tid |
| `tx.delete(rel, tid)` | () |
| `tx.get(rel, tid)` | Option<Vec<Value>> |
| `tx.scan(rel)` | Vec<(Tid, Vec<Value>)> |
| `tx.rollback_to(mark)`, `tx.commit()`, `tx.abort()` | () |
| `encode_row(&[Value])`, `decode_row(&[u8])` | Vec<u8>, Vec<Value> respectively |
| `store.in_space(id)`, `store.space()` | Store handle on database `id`, u32 |
| `tx.catalog_put_shared(key, &[u8])`, `tx.catalog_oid()` | (), u32 |
| `tx.copy_space(template, target)`, `tx.drop_space(id)` | () |
| `store.space_bytes(id)` | u64 |

## Databases

A store handle is bound to one database (*space*); `Store::open` returns
`postgres` (5). `in_space` gives another handle on the same files, WAL,
buffer pool and transaction reservation. Relation ids and catalog keys
are logical within the handle's space; the store maps each relation to a
cluster-unique physical file through system heap tag 2, and keys catalog
entries by space through tag 3 (space 0 is shared). `catalog_put_shared`
writes the shared partition, and `Txn::wrote_shared` reports it so the
server can reload other databases. `copy_space` registers a fresh
physical relation per template relation, copies every page as a
redo-only full image and copies the template's catalog partition;
`drop_space` deletes them and unlinks the files after the durable
commit. `postgres` keeps the pre-databases tags 0 and 1. See
[databases](databases.md).

## Engine port

Use one store per directory. The store holds the cluster lock. Both readers
and writers take the single transaction reservation. Keep an owned
`Option<Txn>` on the engine. A second begin on the same thread would wait
for itself. At startup scan the catalog and reconstruct table definitions.
Rebuild primary key sets from `scan`. The engine still owns expression
serialization, defaults, constraints and any caches.

Start a transaction per Query message. Before each statement call the
infallible `let mark = tx.mark()`. On failure call `tx.rollback_to(mark)`
and revert any corresponding cache changes. End the batch with commit or
abort. For SQL COMMIT or ROLLBACK inside a batch, finish the old transaction
and begin another. Finish calls take `&mut self` and release the reservation
immediately on success. A stale savepoint gives 3B001.

Use the returned relation id as the table OID. Put the definition under
that key in the same transaction. Delete both on DROP. Keys are independent
of the registry. Put replaces an existing entry and deleting a missing key
succeeds. A large value takes [several rows](catalog.md). A table row may
encode to 1 GB (0x3fffffff bytes, 54000 above it); longer than 8160 bytes it
takes several tuples (see Long rows). TIDs are `(u32, u16)`. Scan materializes rows
in TID order so mutations cannot revisit moved rows. Always retain the
new TID from update. Deleted slots are immediately reusable.

Call abort after a failed append. If rollback fails or a writer is
abandoned, drop all handles and reopen for recovery. A failed durability
barrier after appending Commit gives 08007 and shuts the handle down.
The device may have persisted the decision despite the error. Recovery
determines the outcome. Never retry a failed sync to declare success.
Post-commit unlink failure leaves a file for startup cleanup.

## Formats and ordering

All integers are little endian. Rows begin with version 1 (u8) and a u32
column count. Tags 0, 1 and 2 mean NULL, false and true. Tags 3 through
7 carry i32, i64, raw f64 bits, u32 length plus UTF-8 bytes, or i128
mantissa and u32 scale. The decoder rejects unknown tags, truncation,
invalid UTF-8 and trailing bytes. Float payloads and numeric scale survive.
A table row is version 2: the writing transaction's id (u32) takes the place
of the column count.

### Long rows

A row of a user table that encodes to more than 8160 bytes is split inside its
own heap (`crates/store/src/spill.rs`). There is no second relation and no
compression. A shorter row is one tuple, as before.

* Head: 3, the row's length (u32), the first part's address (u32 block, u16
  slot), then the first bytes of the row, at least 5 so that it holds the
  `xmin`. The head's address is the row's address: indexes, `ctid` and
  snapshots see no other.
* Part: 4, the next part's address (0xffffffff, 0xffff in the last), then the
  following bytes.

The joined bytes are the row as version 2 encodes it. Parts are written last
to first, then the head, each as an ordinary logged tuple edit, so undo,
recovery, replication and database copies treat them like any row. An update
writes new parts, changes the head, then removes the old parts. A chain that
does not add up to the head's length, or that names a missing or other tuple,
gives XX001.

A build without long rows opens such a directory and reports the table as
invalid (XX001) when it reads a head or a part. Directories without long rows
are unchanged.

No free space map outlives the process. After a restart the heap learns its
pages' room again as it goes ([storage](storage.md#free-space)).

## VACUUM

Plain `VACUUM` calls `tx.survey_relation`, which reads every page of the heap
and notes its free room. Then `tx.sweep_index` takes the empty leaves out of
each index of the table, for later splits to use
([btree](btree.md#pages-used-again)); `INDEX_CLEANUP off` leaves that out. The
heap is not written. Each step of a sweep is redo-only, like a split, and stays
whatever becomes of the transaction.

`VACUUM FULL` calls `tx.rewrite_relation(rel, indexes)` (`vacuum.rs`). In one
transaction, under the engine's exclusion of other writers, it:

1. gives the table's OID a new, empty physical file (the drop and the create
   of a relation membership, each an ordinary system heap edit);
2. writes the rows into it in the order of their addresses, long rows split
   anew, the bytes of each row unchanged, so `xmin` stays. A page is filled in
   memory and logged once as a redo-only full image, as a database copy does;
3. for each index, reads its (key, address) pairs in order, maps each address
   to the row's new one and builds a new tree into a new file under the
   index's OID. An entry without a row stops the command with `XX002`.

No record type, page type or file format is new. Before the commit record the
old files are untouched: a rollback, or recovery after a kill, restores the old
membership and removes the new files. After it the new files hold everything
(the images are in the WAL ahead of the commit, and the directory is synced),
and the old files go, at the latest at the next start. A standby or a restored
base backup replays the same records as for any create and drop. The snapshot
image names rows by address, so the commit drops the relation and its indexes
from it and reads the new files. An older image that a reader still holds is
kept, as it names no file. The commit counts as a definition change, so
`VACUUM FULL` waits for the open transactions. Beyond that a transaction with
an older snapshot cannot write at an old address, and a cursor remembers which
files its rows came from: both give `40001`.

The new files are written before the old ones go, so the command needs room
for both, plus the WAL, and memory for one entry per row and per index entry.

System heap 1 stores a tag and u32 key followed by bytes. Tag 0 registers
a live relation with an empty value. Tag 1 holds opaque engine metadata.
Both use the same heap, redo and undo as user tables.

Logical WAL payloads have three tag values.

* 0 followed by u32 OID reserves an id, starting at 16384. Append this
  xid-zero record before creating the file. An aborted create consumes an
  id. Nothing waits for the disk here: if the record is lost, so is every
  later record of the relation. A transaction that created files syncs the
  base directory once, before it appends Commit.
* 1 followed by relation u32, block u32, slot u16 and old slot count u16
  records a vacant slot.
* 2 has the same header followed by the former tuple bytes.

The transaction links each row change to the preceding logical record or
CLR. A page move has two changes. Heap callbacks append logical undo once
per changed page before its xid-zero PageRedo operations, even for full
images. A failed append can leave any prefix. Undo restores the original
slot and releases an appended line pointer so a previous shrink can be
undone. Both a missing forward change and a repeated inverse are safe.

Runtime rollback appends a redo image then a CLR carrying the original
record start and previous end. Restart uses PageOp tag 7 for compact
inverse redo (slot, old count, length as u16 each, then bytes, with length
65535 denoting vacancy). The retained log covers the original page image.
Recovery forces groups of at most 128 inverse/CLR pairs before applying
them. Page LSN checks make repeated recovery safe. Abort ends a completed
undo chain. A partial rollback leaves the CLR chain for subsequent undo.

Dropping only hides a heap and deletes the registry row until commit.
Always force a drop commit before discarding frames and unlinking. A
rolled-back create needs no such wait, and removals never sync the
directory: a power loss can bring a file back or lose one that no
committed row registers. Startup skips redo for absent files, then checks that every live
registration has a file and removes unregistered files. OIDs never alias
those old WAL references.

## Checkpoints and restart

`Options::default()` selects 256 frames, 64 MiB WAL segments, synchronous
commit and a 16 MiB checkpoint trigger. Set `frames` to at least two for
moving updates. Keep `segment_size` fixed across opens. Set
`checkpoint_bytes` to zero for explicit checkpoints only. The byte trigger
runs at begin. With `synchronous_commit = false` a crash may lose recent
commits. Eviction, subsequent synchronous work, checkpoints and close
drive WAL flushes. There is no timer thread.

An active checkpoint retains the last quiescent writeback boundary.
The dirty table includes first changes since that boundary, even after
eviction. The active xid and last link allow undo across checkpoints.
A quiescent checkpoint flushes the pool under the writer lock and syncs
every live relation file written since its last sync before advancing the
boundary. Both set the
full-image horizon and release the writer lock for WAL publication.
Retry on concurrent append. Checkpoint flag bit 0 means the redo boundary
also covers every undo and CLR reference. After durable control publication
delete whole segments ending at or before that boundary and sync wal/.

Open always recovers, including after clean shutdown. It reports analysis,
redo, undo, CLR replay, WAL end and total open microseconds on stderr.
Finish all transactions before consuming the store with close. Close
checkpoints and marks control clean. Dropping alone does no shutdown I/O.

## SIGKILL workload

In the WSL build copy, with TEST_TMPDIR set to an existing scratch directory,
run the following commands.

```sh
bazel build //tests/crash:crashload
bash tests/crash/run.sh
bash tests/crash/run.sh 50 --tiny
```

Each run keeps one cluster across kills and leaves the last logs in the
printed scratch directory. Tiny uses two frames, 16 KiB segments and a
128 KiB trigger. PLAN precedes commit and ACK follows its return. The
driver accepts the last ACK or exactly its outstanding PLAN, carrying the
verified baseline forward even if the next writer dies before output.
The account marker holds the commit sequence. Every 256th commit rotates
history and records 2048 transfers. Verification recomputes every transfer
since rotation, both balances, the conserved sum and the full logical
checksum. Recovery timings cover open and exclude invariant checking.
