# M3 B+tree indexes

Depend on `//crates/btree`. The library exports the items below at its root.
Fallible calls return `Result<T, types::SqlError>`. Share one `Arc<Btree>` per
live index relation and use the same buffer pool as the heap.

## Interface

```rust
let spec = Spec {
    name: "by_customer".to_string(),
    columns: vec![Column::new(Type::Int8, false), Column::new(Type::Text, true)],
    unique: false,
};
let index = Btree::create(pool.clone(), rel, spec)?;
index.initialize(&mut append)?;
let result = index.insert(&[Value::Int8(7), Value::Text(label)], tid, &mut append)?;
let prefix = [Value::Int8(7)];
index.range(Bound::Included(&prefix), Bound::Included(&prefix),
    Direction::Forward, |encoded_key, tid| {
        // Return false for early termination.
        Ok(true)
    })?;
```

- `Column { ty, desc, nulls_first }` declares the exact type and sort order.
  `Column::new(ty, desc)` defaults nulls_first to desc. The column vector
  determines arity (1 to 32). Use already coerced values. Varchar takes Text.
- `Btree::create(Arc<BufferPool>, rel: u32, spec)` creates the file or adopts
  an already open empty file. To allow this three-argument constructor, a
  zero-length relation or untouched block zero represents an empty index.
  `initialize(&mut append)` logs the empty leaf and meta, or finishes a split.
  First insert initializes lazily. Prefer bulk_build directly for CREATE INDEX.
- `Btree::open(pool, rel, spec)` opens after redo. The metapage checks types,
  directions, null ordering and uniqueness. Renaming is safe.
- `insert(&[Value], Tid, &mut append)` returns `InsertResult::Inserted`,
  `AlreadyPresent` (same pair), or `Conflict(Vec<Tid>)` for every matching
  version in a unique index. A NULL in any column bypasses the probe.
  Hold a logical key lock across visibility checks, waits and retries.
  `force` has the same arguments and skips the probe. It preserves old versions.
- `delete(&[Value], Tid, &mut append)` returns whether the pair existed.
  Coordinate removal with MVCC and slot reuse. A page that becomes empty stays
  in the tree, for keys of its own range, until a sweep.
- `sweep(from, append)` frees the empty leaves below one inner page and says
  where to go on ([Pages used again](#pages-used-again)). Only VACUUM calls it.
- `rebuild(pairs, append)` is `bulk_build` from encoded keys, as `range` gives
  them, with new TIDs. It accepts equal keys: they were checked at insertion.
- `lookup(&[Value])` returns all matching `Vec<Tid>` in TID order.
  `Tid` is storage's (u32, u16). Apply visibility in the caller.
- `range(lower, upper, direction, visit)` takes `Bound::Unbounded`,
  `Included(&[Value])` or `Excluded(&[Value])` in index order. Inclusion or
  exclusion covers the entire prefix group. Direction is Forward or Backward.
  The callback takes `(&[u8], Tid)` and returns `Result<bool, SqlError>`.
  Keys are logical bytes as returned by `encode(&[Column], &[Value])`.
- `bulk_build(&[(Vec<Value>, Tid)], Option<u8>, &mut append)` requires an
  empty tree and strictly increasing (encoded key, TID) pairs. Unique builds
  reject duplicate non-NULL keys with 23505. Supply visible rows. Leaves
  target 10 to 100 percent (None selects 90), allowing one oversize-for-target
  item. Inner levels target 70 percent. Only subtree edges survive each level.
  The final metapage publishes the build. DDL owns cleanup on failure.
- `check()` validates the reachable tree including virtual split completion,
  key order, inherited bounds, depth, distinct block visits and leaf links.

## WAL and recovery

`Append` is a mutable callback `(rel: u32, block: u32, &BtreeOp)` returning
the strictly increasing nonzero WAL end LSN. Wrap `op.encode(&mut payload)`
in a PageRedo. Never reenter the pool or index from append or WalFlush.
Each edit stages a private page, appends, stamps its LSN and publishes
under its pin. The pool enforces WAL-before-data on write-out.

Storage's image predicate is crate-private. At startup and each checkpoint,
call **both** `pool.set_redo_lsn(at)` and `index.set_redo_lsn(at)?` under the
engine writer lock. The first delta on a page at or below that horizon
becomes a FullImage. For an existing index set the horizon before edits.
Keep the usual dirty-page, flush and sync discipline in storage.md.

PageRedo payloads start with one tag byte. Heap uses 1 through 6. Btree
uses 32 through 42 and 44 through 47 decimal (43 is the store's). All fields below are little endian.

| Tag | BtreeOp | Body |
| --- | --- | --- |
| 32 | InitMeta | image |
| 33 | InitLeaf | image |
| 34 | InitInner | image |
| 35 | Insert | slot u16, child u32 (0 for leaf), length u16, key |
| 36 | Delete | slot u16 |
| 37 | SplitRight | image |
| 38 | BeginSplit | metapage image including plan |
| 39 | SplitLeft | retained count u16, right block u32 |
| 40 | SetLeft | left block u32 |
| 41 | SetRoot | root u32, height u8, clears pending |
| 42 | FullImage | image |
| 44 | BeginUnlink | metapage image including plan |
| 45 | SetRight | right block u32 |
| 46 | FreePage | next free block u32 |
| 47 | SetFree | first free block u32 |

Extend the file through the target. Decode exactly one payload with
`BtreeOp::decode(&bytes)`, then `btree::apply(&mut page, &op, end_lsn)`
in log order. Equal or older LSNs are skipped. `op.is_image()` recognizes
all 8192-byte image bodies, usable with a blank destination for torn pages.
LSN and CRC are superseded by redo and write-out respectively.

Redo structural records even for losers. Never reverse a split or undo
a slot number physically. Arrange logical pair undo or MVCC cleanup in
the engine, including when a full image replaces a delta. A failed append
must not publish the failing edit. Prior successful structural edits stand.

## Incomplete splits

Splits redistribute existing entries before logging any user insertion.
A top-down pass first gives each parent enough room for a maximum separator.

1. Write the new right half and, for root splits, a new root. A crash here
   leaves the old tree intact. Unreachable allocations are not reclaimed.
2. Publish BeginSplit on block zero. It records the new root and height,
   left, right, old next neighbor, parent, keep count, slot and separator.
3. Trim the left half, setting its right link for leaves. Fix the old
   neighbor's left link if present. Insert the parent pivot unless the new
   root already contains it. Each target has exactly one edit in this plan.
4. SetRoot clears the plan. Only then can another split or user edit start.

After any WAL prefix, a pending plan's LSN separates missing steps from
completed ones. Readers project missing edits on private copies. The next
mutation or initialize logs and installs just the missing steps and clears
the plan. A second crash follows exactly the same rule.

## Pages used again

`sweep` takes empty leaves out of the tree and puts them on a list that splits
take their new pages from. So an index whose rows come at one end and go at
the other, as in a queue, keeps its size if VACUUM runs now and then. The file
itself gets no smaller: only `VACUUM FULL` and `REINDEX` build a new one.

A leaf goes in one plan, which is logged and finished like a split's:

1. BeginUnlink on block zero names the leaf, both neighbors, the parent and
   its slot, and the page that was first on the free list.
2. SetRight on the left neighbor, SetLeft on the right one, Delete of the
   parent's pivot (the left neighbor takes over the key range), and FreePage
   on the leaf. Each target has exactly one edit.
3. SetFree on block zero makes the leaf the first free page and clears the plan.

A split first logs SetFree with the second page of the list, then writes the
page. A crash between the two loses that one page until the index is rebuilt.

- Each step holds the structure latch exclusively, for the leaves of one inner
  page (at most a few hundred). Others can work on the index between steps.
- The first child of an inner page stays, as its range has no left neighbor
  under the same parent, and so do inner pages. After a queue has moved on,
  one inner page and one leaf stay per few hundred freed leaves.
- `check()` also follows the free list: every page on it is marked free, is
  there once and is not in the tree.

**Format.** A free page is a node of level 255 whose left link is the next free
page. The metapage has an extra byte 16 and the first free block, before the
byte that tells the kind of plan, only while there is a free page or an unlink
in progress. Other metapages are as before, so older directories need no
upgrade. An older server refuses to open a directory with that byte in any index
(`XX001`) and changes nothing in it. `REINDEX` of the vacuumed tables before
going back removes it.

## Layout and latches

Storage currently admits only free and heap pages. Use one opaque slot in
a heap envelope, with storage header flags 2 for nodes and 3 for metadata.
This keeps CRC, LSN, layout validation and eviction compatible. Native page
types 2 and 3 would require extending storage's validator and a format change.
The metapage stores the root, height, ordering signature and optional plan.
Nodes store level (leaf 0), left/right links, first child, count and
length-prefixed keys with right children on inner pages. Block 0 is also
the absent-link sentinel. Traversal is iterative with at most 32 levels.

Each logical column is prefix-free. A separate marker orders NULLs.
Descending inverts payload bytes. C text escapes NUL as 00 FF and ends
in 00 00. Numeric compares sign, decimal point position and padded digits.
All indexes suffix the key with a big-endian TID for version ordering
(its round trip is proved: [proofs.md](proofs.md)).
A leaf split keeps the shortest prefix of the right minimum exceeding the
left maximum. Inner splits promote that boundary unchanged. SQLSTATE 54000
reports encoded size including the six-byte TID, maximum 2700 bytes.

Take the structure latch before any pin. Shared users descend top down,
pinning a child before releasing its parent. A safe leaf can be edited
independently. On overflow release all pins and the shared latch, then
restart exclusively. Unique probes, structural edits, builds and checks
also take exclusive access. Split work needs just one pin at a time.
Scans release a leaf before visiting rows or following either link.

Hash, GIN and GiST indexes are ordinary non-unique trees of derived keys
built through the same interface; this crate knows nothing about them.
See [indexes](indexes.md).
Do not reenter this index from visit. Concurrent ordinary leaf edits can
be seen between pages. The caller supplies isolation. No latch upgrade,
sibling pin pair, reverse parent acquisition or recursive pin is needed.
