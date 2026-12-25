# Index access methods: hash, GIN, GiST, bloom, operator classes and exclusion constraints

rattleDB ships PostgreSQL 17's `btree`, `hash`, `gin` and `gist` access
methods. Only B+trees exist on disk. A hash, GIN or GiST index is one
ordinary, WAL-logged, non-unique B+tree of `(physical key, TID)` pairs.
Crate `am` maps each logical key to its physical keys and each qualifying
operator to the physical key ranges that can match it. So these indexes get
crash recovery, private writes, snapshots, replication and `RATTLEDB_CHECK_INDEX`
audits from the B+tree with no new WAL record kinds. Their behaviour
matches PostgreSQL; their page layout does not.

## AM layer

`crates/syscat/src/methods.rs` owns:

- the `Access` definition: method, opclass OIDs, exclusion operators and
  storage parameters in written order;
- opclass resolution and option validation;
- logical to physical keys (`Access::spec`, `Access::entries`);
- the `pg_am`/`pg_opclass`/`pg_opfamily`/`pg_amop`/`pg_amproc` rows.

`crates/engine/src/methods.rs` plans the probes.

`index.rs` calls through it at five points:

| Operation | btree | hash / GIN / GiST / BRIN / SP-GiST |
|---|---|---|
| build | sort logical keys | sort every physical key of every row |
| insert / delete | one membership edit | one edit per physical key |
| scan | spans from `access::Path` | `methods::Probe`: groups of spans, intersected or unioned, fetched in TID order |
| check | compare (key, TID) pairs | the same, over physical keys |
| exclusion | unique tree (all-`=` btree) | `exclusion.rs` |

A probe only discards impossible rows. The executor always rechecks the
whole WHERE clause, so an index scan returns exactly what a sequential
scan returns. The planner uses a btree path whenever one serves a term or
an ORDER BY. Otherwise it takes the access method index that serves the
most WHERE terms. A partial index must have every predicate conjunct among
the WHERE terms.

The rows of opclasses, opfamilies, operators and procedures come from a
live PostgreSQL 17 (`opclasses.rs`), with PG names and OIDs. The btree_gist
scalar classes (`gist_int4_ops`, ...) have fixed OIDs: family 15000+2k and
class 15001+2k. They exist in a database while `CREATE EXTENSION btree_gist`
(version 1.7, trusted: CREATE on the database is enough) is installed
there: the [extension](extensions.md) framework
stores it as catalog tag 247, so it survives restarts and crashes and is
copied by `CREATE DATABASE ... TEMPLATE`. Without it, `pg_opclass` and
`pg_opfamily` omit the classes and a GiST index on a scalar gives `42704`.
`DROP EXTENSION btree_gist` refuses with `2BP01` while an index or exclusion
constraint uses one of its classes; CASCADE drops those too.

## btree operator classes

A btree index takes the column type's default class unless one is written.
`text_pattern_ops`, `varchar_pattern_ops` and `bpchar_pattern_ops`, and the
non-default classes that order like the default (`varchar_ops`, `cidr_ops`),
are kept with the index: `pg_index.indclass`, `pg_get_indexdef`, `\d`,
`LIKE ... INCLUDING INDEXES`, partition attach and ALTER COLUMN TYPE see
them. A class that does not take the column's type is `42804`. Every
collation here compares bytes, so a pattern class's tree is the ordinary
tree. `=`, `<` and friends use it, as does `LIKE 'abc%'`, which becomes a
range over the prefix (`~>=~` and `~<~` in EXPLAIN for a pattern class).
`bpchar` `LIKE` keeps the value's padding, as PostgreSQL's `bpcharlike`.

## Invalid indexes

A `CREATE UNIQUE INDEX CONCURRENTLY` that finds duplicates reports `23505`
and leaves the index behind, as PostgreSQL does: `indisvalid` and
`indisready` are false and `\d` marks it INVALID. Writes keep its tree up to
date, no query or constraint uses it, and it enforces nothing. `REINDEX
INDEX` or `REINDEX TABLE` checks it again and makes it valid; `REINDEX ...
CONCURRENTLY` of a table skips it with a warning; `DROP INDEX` removes it.
The flag is in the index's trailer, so it survives a restart.

## bloom

`CREATE EXTENSION bloom` (superuser) adds the access method `bloom` with
the classes `int4_ops` and `text_ops` and the handler `blhandler`, at the
fixed OIDs 15520-15529. An index takes any number of such columns (`varchar`
uses `text_ops`) and serves `column = value` on any subset of them as a
bitmap scan with a recheck. It is not a signature file: the physical key is
`[int2 key column, int4 hash]`, one per non-NULL column, and the columns a
query compares are intersected. `length` (1-4096) and `col1`..`col32`
(1-4095) are checked and reported, and size nothing.

## Hash

- `CREATE INDEX ... USING hash (col)`. One key column. Multi-column
  indexes, UNIQUE, ASC/DESC, NULLS FIRST/LAST and INCLUDE raise `0A000`
  with PostgreSQL's messages.
- `fillfactor` (10–100) is accepted.
- The physical key is `[int4 code]`. The code is a 64-bit FNV-1a of the
  value's canonical B+tree encoding, folded to 32 bits, so values that are
  equal under `=` share a code. NULL is not indexed.
- Codes differ from PostgreSQL's `hashint4`/`hashtext`, which rattleDB does
  not expose.
- Equality terms (`col = const` or `const = col`) use the index.

## GIN

| Opclass | Operators | Entries |
|---|---|---|
| `jsonb_ops` (default) | `@>` `?` `?\|` `?&` | keys, string elements, scalar values with their paths' kinds |
| `jsonb_path_ops` | `@>` | hashes of each scalar's full path |
| `array_ops` (default for arrays) | `&&` `@>` `<@` `=` | distinct non-NULL elements |
| `gin_trgm_ops` ([pg_trgm](extensions.md#pg_trgm)) | `~~` `~~*` `=` `%` `<%` `<<%` | distinct trigrams |
| `tsvector_ops` (default for [`tsvector`](search.md#indexes)) | `@@` | distinct lexemes |

- The physical key is `[int2 key column, bytea entry]`, one pair per
  distinct entry. A value with no entries (an empty array or object) gets
  the `Z` marker entry.
- `@>`/`?&` intersect their entries' posting sets and `?|`/`&&` union them.
  `<@` and queries without entries (`@> '{}'`, `?& '{}'`) scan the whole
  column. The heap recheck handles nested containment, NULL elements and
  jsonb's array/scalar quirks.
- `fastupdate` is accepted and ignored: every insert goes straight into the
  tree, as if `fastupdate = off`, and there is no pending list. The
  `gin_pending_list_limit` storage parameter (64–2147483647) and GUC
  (default `4MB`) are accepted and ignored.
- A GIN index can have several key columns.

### btree_gin

`CREATE EXTENSION btree_gin` adds a default GIN class `<type>_ops` for
`bit`, `bool`, `bpchar`, `bytea`, `cidr`, `date`, `enum`, `float4`,
`float8`, `inet`, `int2`, `int4`, `int8`, `interval`, `macaddr`,
`macaddr8`, `money`, `numeric`, `text`, `time`, `timestamp`,
`timestamptz`, `timetz`, `uuid`, `varbit` and `varchar`, and `name_ops`,
`oid_ops` and `char_ops`. `oid_ops` also takes the `reg*` types. rattleDB
has no `"char"` columns, so `char_ops` is only listed.

- `=` `<` `<=` `>` `>=`, `BETWEEN` and `IN (...)` use the index. `IS NULL`
  and `<>` don't. NULLs have no entry; the other columns of the row do.
- A row has one entry per column: the value's B+tree key, so entries sort as
  the type does and a comparison reads one span of them. The key is cut to
  512 bytes, which keeps the order; the heap recheck separates longer values.
- The classes, their families and `pg_amop` rows exist only while the
  extension is installed. There are no `pg_amproc` rows and no
  `gin_extract_*` functions.

| | rattleDB | PostgreSQL 17 |
|---|---|---|
| A comparison with another integer type (`int8col = 1`, `int2col = 1`) | uses the index | no such operator in the family: not indexed |
| A value too long for an index entry | accepted | 54000 |
| `= ANY (array)`, also as a parameter | not indexed (`IN (...)` is) | indexed |

## GiST

`range_ops` and `multirange_ops` support `&&` `@>` (range or element) `<@`
`<<` `>>` `&<` `&>` `-|-` `=`. The btree_gist scalar classes support `=`
(and `<>` in exclusion constraints).

- The physical key is `[leading scalar columns..., int2 class, lower
  bound]` for the first range or multirange column. A multirange stores its
  bounding range. A NULL range is not indexed. Columns after the first
  range are only rechecked.
- Classes bucket ranges by width; class c has a step. Class 0 holds
  empty ranges. A finite integer, date or timestamp range goes in the
  class with step `2^(c-2)` just above its width; a numeric range in the
  class with step `10^(c-18)` just above (widths 1e-16 to 1e48). Ranges
  with an unbounded or infinite bound, or wider, go in class 1.
- A query becomes at most one lower-bound window per class. For example,
  `&& [a,b)` searches lower bounds in `[a - step, b)` within each class.
  Probes and exclusion checks cost O(66 log N) plus the rows of class 1,
  which every overlap probe scans whole: N unbounded ranges make each
  probe O(N) and loading them under an exclusion constraint O(N²).
- `buffering` (on/off/auto) and `fillfactor` are accepted. INCLUDE columns
  are stored in the definition only.

## BRIN

`USING brin` keeps no block ranges: it is a tree with one entry per row and
column, in GIN's layout `[int2 key column, bytea entry]`, as
[btree_gin](#btree_gin)'s. A NULL has no entry.

| Classes | Operators that narrow |
|---|---|
| `*_minmax_ops`, `*_minmax_multi_ops` | `=` `<` `<=` `>` `>=`, `BETWEEN`, `IN (...)` |
| `*_bloom_ops` | `=`, `IN (...)` |
| `range_inclusion_ops`, `inet_inclusion_ops` (the inet default), `box_inclusion_ops` | none: the operators read the whole column |

- Types: `bit`, `bpchar`, `box`, `bytea`, `date`, `float4`, `float8`, `inet`,
  `int2`, `int4`, `int8`, `interval`, `macaddr`, `macaddr8`, `numeric`, ranges,
  `text`, `time`, `timestamp`, `timestamptz`, `timetz`, `uuid`, `varbit`. The
  classes of `char`, `name`, `oid`, `tid` and `pg_lsn` are missing.
- Several key columns. No UNIQUE, ordering, INCLUDE, exclusion or CLUSTER.
- `pages_per_range` (1-131072) and `autosummarize` are checked and reported.
  `brin_summarize_new_values`, `brin_summarize_range` and
  `brin_desummarize_range` raise PostgreSQL's errors and do nothing (the
  first two return 0).
- EXPLAIN prints a bitmap scan. A btree path wins over BRIN, as does another
  access method index that serves as many terms.
- `IS NULL` does not use the index.
- "Read the whole column", here and below, is slower than a sequential scan.
  So these operators use the index only with `enable_seqscan = off`.

## SP-GiST

One key column; INCLUDE and `fillfactor`. Classes: `text_ops` (also
`varchar`), `range_ops`, `inet_ops`, `quad_point_ops`, `kd_point_ops`,
`box_ops`, `poly_ops`.

- `range_ops` uses GiST's range layout and its operators.
- `text_ops` and `inet_ops` comparisons read one span; `inet`'s containment
  operators read every value. `LIKE` and `^@` don't use the index.
- The point, box and polygon classes read every value: the operator only
  narrows in the recheck.
- Exclusion constraints take `=` (`text`), `= && -|-` (ranges), `= <> &&`
  (`inet`), `~=` (points) and `&& ~=` (boxes, polygons).

## GiST over tsvector, pg_trgm and geometry

`tsvector_ops`, `gist_trgm_ops` ([pg_trgm](extensions.md#pg_trgm)),
`tsquery_ops`, `point_ops`, `box_ops`, `circle_ops` and `poly_ops` use GIN's layout, and so
does every column of an index that has one of them. `tsvector` and trigram
columns narrow as their GIN classes do, and `tsquery` columns narrow `@>` and
`<@` by their lexemes; geometric columns read every value.
`ORDER BY col <-> x` is a sort: the right order without index support.

An exclusion constraint over geometry (`&&`, `~=`) reads every stored key for
each new row, so loading N rows costs O(N^2).

## Exclusion constraints

`EXCLUDE [USING btree|hash|gist] (element [opclass] WITH op, ...)
[INCLUDE (col, ...)] [WITH (...)] [USING INDEX TABLESPACE pg_default]
[WHERE (pred)] [DEFERRABLE [INITIALLY DEFERRED]]`, in CREATE TABLE and
ALTER TABLE. An element is a column or an expression, stored as an
expression index stores it.

- An all-`=` btree constraint without options is a unique btree, as before.
  A btree constraint with WHERE or fillfactor is also a unique btree, built
  over the predicate rows.
- Every other form uses a hash or GiST tree and `exclusion.rs`. Two rows
  conflict when every column's operator returns true. NULL never conflicts.
- Operators must be commutative members of the class's family. Otherwise
  the error is `42809` with PostgreSQL's message, for btree `WITH <` and
  `WITH <>` too. GIN raises `0A000`.
- Errors use `23P01`, with PostgreSQL's messages and DETAIL: `conflicting
  key value violates exclusion constraint`, and at build time `could not
  create exclusion constraint`.
- **Concurrency.** Private writers do not see each other's uncommitted
  rows. A writer announces each new key in a process-wide registry
  (`am::registry`, keyed by database and index) under its session and a
  token. Each transaction, savepoint and exception block gets its own
  token and holds the lock-manager key `(index, token)` exclusively until
  it ends, so rolling back a savepoint ends exactly its waits. The writer
  then waits for the token of every other announcement that conflicts,
  taking and dropping a shared lock (PostgreSQL's `XactLockTableWait`),
  so two waiters never queue behind each other. After a wait it checks
  the latest committed state plus its own edits. So a second inserter
  waits for the first, then fails if the first committed, or proceeds if
  it rolled back, as in PostgreSQL. Waits report deadlocks (`40P01`),
  lock timeouts (`55P03`) and cancels. Serialized transactions already
  exclude private writers and only check their own view. Temporary
  tables never announce.
- The registry holds only keys of transactions in progress: commit,
  rollback and disconnect drop a session's keys, and a savepoint, exception
  block or failed statement rollback drops the keys it announced. Each
  announcement scans the index's other live announcements under one
  process-wide mutex.
  Deleting or replacing a row announces its old key without waiting, so
  an inserter that conflicts with it waits for the deleter's outcome
  (PostgreSQL waits on the tuple's xmax).
- **Deferrable constraints** announce without waiting. If a conflicting
  announcement was seen, the check point (statement end, `SET CONSTRAINTS
  ... IMMEDIATE`, or commit) first waits for those transactions, as
  PostgreSQL queues a recheck only after a possible conflict. It then
  checks the whole table.

## Catalog display

`pg_indexes.indexdef`, `pg_get_indexdef`, `pg_get_constraintdef` (pretty
and plain) and psql `\d` print `USING hash|gin|gist|brin|spgist`. They print non-default
opclass names (`(j jsonb_path_ops)`), storage parameters in written order
(`WITH (fastupdate=off, gin_pending_list_limit='128')`), `EXCLUDE USING
gist (room WITH =, during WITH &&)` and `WHERE ((pred))`.

The other catalogs show:

- `pg_class.relam`: 405 hash, 2742 gin, 783 gist, 3580 brin, 4000 spgist;
- `pg_index.indclass`, plus an `indoption` of 0 per key;
- `pg_constraint.conexclop`: pg_operator OIDs such as `{96,3888}`;
- `pg_am`: heap, btree, hash, gist, gin, brin and spgist.

## EXPLAIN

GIN paths print `Bitmap Heap Scan` with `Recheck Cond` and `Filter`, then
`Bitmap Index Scan` with `Index Cond`. Hash and GiST paths print `Index
Scan using ... Index Cond`. Commuted terms print column first, for example
`'[1,5)'::int4range && r` becomes `Index Cond: (r && '[1,5)'::int4range)`
and `3 <@ r` becomes `r @> 3`. rattleDB has no costs. It prefers a btree
path with an equality (or IN) prefix or one that provides the requested
order; otherwise a hash, GIN or GiST index serving a term beats a btree
path that only bounds a range, and that beats a sequential scan. The e2e
case sets `enable_seqscan = off` so that PostgreSQL also picks the index.
`enable_seqscan`, `enable_indexscan` and `enable_bitmapscan` are accepted
and ignored.

## Options and tablespaces

A btree index takes `WITH (deduplicate_items = .., fillfactor = ..)`. Both are
checked as PostgreSQL does and shown in `reloptions`; nothing is deduplicated.

Operator class parameters are checked as PostgreSQL checks them, stored with
the index and shown by `pg_get_indexdef` and `\d`; none changes what the index
holds. GiST `tsvector_ops` and `gist_trgm_ops` take `siglen` (1-2024), BRIN's
`*_minmax_multi_ops` `values_per_range` (8-256) and its `*_bloom_ops`
`n_distinct_per_range` (-1 to 2147483647) and `false_positive_rate` (0.0001 to
0.25). Any other class gives `operator class X has no options`.

`TABLESPACE pg_default` and `USING INDEX TABLESPACE pg_default` are accepted
and not recorded. `pg_global` gives 22023 and any other name 42704.

## On-disk format

A table record with any non-btree index carries catalog tag 220 (see
[catalog.md](catalog.md)): after the optional view prefix and the optional
123 column extension, immediately before the table version byte. It
contains:

- version byte 1, then a u16 count;
- per index: the u16 position in the index list, a method byte (1 hash,
  2 gin, 3 gist, 4 bloom, 5 brin, 6 spgist), counted u32 opclass OIDs, counted
  exclusion operator texts, and counted (name, value) storage parameter texts.
  An operator class parameter is among them as `column:name`.

The index entry itself stores logical key ordinals with order flags of 0.
The loader rebuilds the physical B+tree spec from the classes and key
types before opening the tree. A general exclusion index is owned
(`Owner::Unique`, exclude flag) but has a non-unique tree.

Older servers read tag 220 as an unknown table version and refuse the data
directory with `XX001 invalid table definition in rattleDB catalog`, rather
than misreading it.

## Maintenance statements

`CREATE INDEX CONCURRENTLY`, `DROP INDEX CONCURRENTLY` and `REINDEX
... CONCURRENTLY` follow PostgreSQL's transaction rules (25001) but run as the
ordinary statement does. `REINDEX {INDEX | TABLE | SCHEMA | DATABASE}`
rebuilds the trees; `REINDEX SYSTEM` has nothing to rebuild.

`ALTER TABLE ... ADD CONSTRAINT c {PRIMARY KEY | UNIQUE} USING INDEX i` turns a
plain unique B-tree into the constraint, renaming it to `c`. `CLUSTER` and
`ALTER TABLE ... CLUSTER ON | SET WITHOUT CLUSTER` validate as PostgreSQL does
and set `pg_index.indisclustered`; heap order does not change.

## Deviations

| Behaviour | rattleDB | PostgreSQL |
|---|---|---|
| Physical layout | B+tree of derived keys | hash buckets, GIN posting trees, GiST R-tree-like pages |
| Hash codes | FNV-1a over the canonical encoding | `hashint4`, `hashtext`, ... |
| btree_gist | fixed OIDs; 18 scalar classes | OIDs assigned by CREATE EXTENSION; 26 classes |
| BRIN, SP-GiST, GiST over geometry | a B+tree entry per row; many classes read the whole column | block summaries, space partitioning, bounding boxes |
| `ORDER BY col <-> x` | a sort | KNN index scan |
| `pg_amop`, `pg_amproc` of `gist_trgm_ops` | no rows | present |
| GIN pending list | none; `fastupdate` ignored | buffered inserts |
| Planner | fixed preference: btree equality/order, then hash/GIN/GiST, then btree range | cost-based |
| bloom | a hash pair per column; `length` and `colN` size nothing | signature file |
| `CREATE UNIQUE INDEX CONCURRENTLY` with duplicates | the error follows the commit of the invalid index | the same, after waiting for other transactions |
| ON CONFLICT DO NOTHING with a hash/GiST exclusion constraint | `23P01` (`42704` for ON CONSTRAINT) | row skipped |
| ALTER COLUMN TYPE under a hash/GIN/GiST index whose class rejects the new type | `0A000` | rebuilds with the new type's default class |
| CONCURRENTLY (create, drop, reindex) | ordinary locks, which block writers | writers continue |
| CLUSTER | records the index, rows do not move, no INFO | rewrites the table |
| GiST ranges with unbounded or infinite bounds | one class, scanned whole by each probe | R-tree pages |
