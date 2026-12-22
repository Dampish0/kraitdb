# Table partitioning

    CREATE TABLE visits (day date NOT NULL, site text, hits int, PRIMARY KEY (day, site))
      PARTITION BY RANGE (day);
    CREATE TABLE visits_2026 PARTITION OF visits
      FOR VALUES FROM ('2026-01-01') TO ('2027-01-01');
    CREATE TABLE visits_rest PARTITION OF visits DEFAULT;
    INSERT INTO visits VALUES ('2026-05-01', 'home', 3), ('2030-01-01', 'home', 1);
    SELECT tableoid::regclass, * FROM visits ORDER BY day;
    EXPLAIN (COSTS OFF) SELECT * FROM visits WHERE day = '2026-05-01';

RANGE, LIST and HASH work as in PostgreSQL 17, with keys of several columns
or expressions, default partitions and partitions that are partitioned
themselves.

## Storage

A partitioned table has an ordinary storage that is always empty. Every
partition is a table of its own with its own heap, indexes, statistics and
OID. Its columns are those of the parent, in the same order, so a plan made
for the parent reads the rows of any partition. The parent's record holds the
key and each partition's record holds its parent and bound; there is no list
of partitions to keep in step.

Bounds are kept both as values and in the byte order that the B-tree uses. A
row's partition is found by a binary search over those bounds. HASH uses
PostgreSQL's hash functions for booleans, integers, text and `bytea`, so a
row goes to the partition with the same remainder. Other types hash their
encoded key, and their rows can be in another partition than in PostgreSQL.

## Reading

A scan goes over the partitions that the filter can match, each by its own
best path. Comparisons of a key column with constants and parameters, `IN`,
`IS NULL` and `AND` of these exclude partitions. An index join looks the key
up in the partitions it can be in. A query on a partition reads that
partition alone, and `ONLY` a partitioned table reads nothing.

## Writing

INSERT, COPY FROM, MERGE and `ON CONFLICT` find the partition for each row.
An UPDATE that changes the key moves the row: it is a DELETE from the old
partition and an INSERT into the new one. Unique indexes must include the
key, so each partition checks its own rows.

Row triggers of a partitioned table fire for rows of its partitions, under
the name of the partition. Statement triggers fire only for the table that
the statement names. A `BEFORE` trigger can't move a row to another
partition (0A000), as in PostgreSQL.

Foreign keys work from and to partitioned tables.

A row that a concurrent transaction moves to another partition is skipped by
an UPDATE or DELETE that waited for it. PostgreSQL raises 40001 there.

## Definition

Indexes, CHECK constraints, foreign keys and `NOT NULL` of the parent are
handed down to every partition, now and later. `ALTER TABLE` on the parent
reaches its partitions, and what a partition has from its parent can't be
changed on the partition alone. `ATTACH PARTITION` checks the rows of the
table and of the default partition. `DETACH PARTITION` leaves an ordinary
table with its indexes. Indexes of one partition can be attached with
`ALTER INDEX ... ATTACH PARTITION`.

| Catalog | Shows |
|---|---|
| `pg_partitioned_table` | strategy, key columns, default partition |
| `pg_inherits` | parent of each partition and partition index, and of each [inheriting table](inheritance.md) |
| `pg_class` | `relkind` `p` and `I`, `relispartition`, `relpartbound` |
| `pg_trigger` | row triggers on every partition, with `tgparentid` |

`pg_get_partkeydef`, `pg_get_partition_constraintdef`, `pg_partition_tree`,
`pg_partition_ancestors` and `pg_partition_root` work as in PostgreSQL.

## Differences

- `ATTACH PARTITION` refuses a table whose columns are in another order (0A000).
- `DETACH PARTITION CONCURRENTLY` and `FINALIZE` are not supported.
- A trigger that a partition has from its parent can't be enabled or disabled
  for that partition alone (0A000).
- `pg_constraint` has one row for a foreign key to a partitioned table.
  PostgreSQL adds one for each partition it refers to; errors use those names.
- A partitioned table never has parallel or partition-wise plans.
