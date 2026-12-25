# Statistics, VACUUM and pg_stat_statements

rattleDB keeps planner statistics (`pg_statistic`, `pg_stats`), access counters
(`pg_stat_*_tables`, `pg_stat_*_indexes`) and a statement table
(`pg_stat_statements`). The code is in `crates/statistics` and
`crates/engine/src/{maintain,statements}.rs`. Expected outputs are recorded from
PostgreSQL 17.11 in `tests/e2e/cases/{statistics,stat_counters,
pg_stat_statements,vacuum_perms}.sql`.

## ANALYZE and VACUUM

`ANALYZE [VERBOSE] [table [(col, ...)], ...]`, `ANALYZE (VERBOSE, SKIP_LOCKED
b, BUFFER_USAGE_LIMIT n)` and `VACUUM [FULL] [FREEZE] [VERBOSE] [ANALYZE]
[(option, ...)] [table, ...]` parse like PostgreSQL 17. VACUUM runs inside no
transaction block (`25001`); unknown options give `42601`. A table is
analyzed by its owner, a member of `pg_maintain`, or a role granted MAINTAIN;
others get PostgreSQL 17's `permission denied to analyze "t", skipping it`
(or `vacuum`) warning (`01000`). Views and other non-tables are skipped with
`skipping "v" --- cannot analyze non-tables or special system tables`.
`ALTER TABLE ... SET STATISTICS` above 10000 warns `22023` and uses 10000.

Statistics per column match PostgreSQL's algorithms (`analyze.rs`):

- `stanullfrac`, `stawidth`, `stadistinct` (negative fractions as PostgreSQL),
  most common values with frequencies, histogram bounds without the common
  values, and physical-order correlation;
- array columns: most common elements (`MCELEM`, lossy counting) and the
  distinct-element-count histogram (`DECHIST`);
- the sample is `300 x statistics_target` rows. rattleDB reads the whole table,
  so tables up to that size reproduce PostgreSQL exactly. Larger tables use a
  seeded reservoir sample, so values are close but not identical to any
  PostgreSQL run (PostgreSQL's sample is random too).
- `default_statistics_target` and `ALTER TABLE ... ALTER COLUMN ... SET
  STATISTICS n` (`-1` restores the default, above 10000 warns and clamps).
- An empty table writes no `pg_statistic` rows. `pg_class.reltuples` is
  `-1` until the first ANALYZE or VACUUM; `relpages` is estimated from row
  width (8 KB pages), not measured.

`pg_statistic` is a real catalog relation: reading it as a non-superuser gives
`42501 permission denied for table pg_statistic`, as in PostgreSQL (its
`stavalues` hold column data). `pg_stats` is the PostgreSQL 17 view and
filters like it: a row shows only when the reader can `SELECT` the table or the
column (`has_column_privilege`) and row security is not active for the reader
(`row_security_active`). `DROP TABLE`, `DROP COLUMN` and `ALTER ... TYPE`
remove the affected rows. Renaming a column keeps them. Statistics of a
materialized view are kept like a table's, and `ANALYZE` without a table
list covers materialized views and the session's own temporary tables.

Temporary tables: their statistics and counters live in the session
(`Temporary`), not in the shared catalog, because every session numbers its
temporary relations down from the same OIDs. They are not transactional (a
rolled-back `ANALYZE` of a temporary table keeps them), invisible to other
sessions, and dropped with the table, `ON COMMIT DROP` or session end.
`tests/clients/cancel.py` runs two sessions against each other.

Cancellation: `ANALYZE` and `VACUUM` check `statement_timeout` and a cancel
request every 256 rows (`57014`). Deviations from PostgreSQL: (1) the pass
reads every row (memory stays bounded by the 300 x target reservoir) instead of
sampling blocks, because `store` has no block-sampling API; (2) a database-wide
run is one transaction with the writer lock held throughout, not one
transaction per table, so a cancel in the middle discards the tables already
done; (3) `ANALYZE` does not skip tables with a lock conflict. Point (2) holds
only for `VACUUM` and for an `ANALYZE` that runs inside a transaction block.

### ANALYZE beside writers

An `ANALYZE` that is a transaction of its own reads each table from a
snapshot, while others go on writing, and takes the writer's place only to
store what it measured: one transaction per table, as in PostgreSQL. A cancel
or an error in the middle keeps the tables already done. A table that was
dropped or changed its columns meanwhile is left alone.

It still reads and stores in one transaction, holding off writers, in a
transaction block or a pipeline with earlier statements, on a standby, under
`default_transaction_read_only` and for temporary tables. A change of
definitions (`ALTER TABLE`, `DROP TABLE`) waits for the read to end. A
database that has outgrown the [snapshot image](mvcc.md#budget-and-reclamation)
has no snapshots to read from, so its tables are read in the writer's place.
`VACUUM`, also `VACUUM ANALYZE`, holds off writers as before.

### Automatic ANALYZE

`--autovacuum on|off` (default on) starts one background worker. Every
`autovacuum_naptime` (one minute) it goes through the databases that have been
used since the start and analyzes each table whose
`n_mod_since_analyze` is above

    autovacuum_analyze_threshold + autovacuum_analyze_scale_factor * reltuples

(50 and 0.1). The storage parameters `autovacuum_enabled`,
`autovacuum_analyze_threshold` and `autovacuum_analyze_scale_factor` of a
table come first. It counts in `autoanalyze_count` and `last_autoanalyze`.

The worker runs as the bootstrap superuser with an empty `search_path`, and
functions in expressions run [as the table's owner](roles.md#elevated-routines). It takes one
table at a time, never on a standby. It waits 100 ms at most for a lock and
skips the table until the next turn, and it gives up a table when a statement
waits for a lock it holds. In a database without a snapshot image that means a
busy one may not get a table analyzed until it is quieter. An error is written
once to stderr.

Differences from PostgreSQL:

- There is no automatic `VACUUM`: `VACUUM` here holds off writers, so it is run
  by hand. `autovacuum_count` and `last_autovacuum` stay 0 and NULL.
- The counters are in memory, so changes made before a restart are not counted
  after it.
- The server-wide threshold, scale factor and naptime can't be changed, and
  there is no `ALTER SYSTEM`.
- System catalogs and partitioned tables are not analyzed. Partitions are.

VACUUM sets `last_vacuum`, `vacuum_count`, `n_dead_tup` (to 0) and
`n_ins_since_vacuum`, and with `ANALYZE` also the analyze fields. `VERBOSE`
prints PostgreSQL's `INFO: vacuuming "rattledb.public.t"` and `INFO: analyzing
"public.t"` lines; the detailed statistics lines are not produced. Freezing and
the index cleanup options are accepted and do nothing: the heap keeps no dead
row versions.

Space (details in [store](store.md#vacuum)):

- `VACUUM` looks at every page of the table, so later inserts and updates use
  all the free room. Files do not shrink: empty pages at the end of a heap are
  not cut off, unlike PostgreSQL, because no WAL record says so.
- `VACUUM FULL` writes the table and every index of it into new files, packed,
  and removes the old files when it commits. Table and index OIDs stay; `ctid`
  changes; `xmin` and what open snapshots see do not.
- `VACUUM` also frees B-tree pages that became empty, and later keys use them
  ([B+tree](btree.md)). Only `VACUUM FULL` and `REINDEX` make the files smaller.

Differences from PostgreSQL: plain `VACUUM` waits for open writers and holds
them off (PostgreSQL's `SHARE UPDATE EXCLUSIVE` does not); `VACUUM FULL` waits
for every open transaction, like other changes of definitions, where
PostgreSQL waits for those that have used the table. The tables of one `VACUUM
FULL` command are one transaction, so a cancel leaves all of them as they
were; `pg_relation_filenode` does not change.

## On-disk format

Statistics live in the catalog, so they follow the write-ahead log, crash
recovery and replication with no extra machinery. All records are
little-endian, start with `[tag, version]` and are at most 7,600 bytes (a heap
tuple holds 8,160). A reader rejects any other version with `XX001`.

| Tag | Record |
|---|---|
| 240 | one column's `pg_statistic` row: relid u32, column name, inherited flag, nullfrac f32, width i32, distinct f32, then five slots (kind i16, operator oid, collation oid, numbers, values) |
| 245 | one relation: reltuples f32, relpages u32, last analyze, analyze count, last vacuum, vacuum count |
| 246 | one column's statistics target: relid, column name, target i32 |
| 247 | one installed extension: name, version |

Values are stored with the engine's row encoding (`store::encode_row`);
enum and composite values are stored as text. Too-large rows lose trailing
most-common values and histogram bounds until they fit (the deviation is
visible as shorter arrays). A record whose relation no longer exists is
ignored on load.

Old binaries: a data directory holding tags 240 to 247 is refused at startup
by the previous trunk (`XX001 invalid table definition in rattleDB catalog`). It
is not misread. Verified by starting the w15-trunk binary on a directory
written after `ANALYZE` and `CREATE EXTENSION`. Directories without these
records are written exactly as before (unverified on the old binary).

## Counters

`pg_stat_all_tables`, `pg_stat_user_tables`, `pg_stat_sys_tables`,
`pg_stat_all_indexes`, `pg_stat_user_indexes`, `pg_stat_sys_indexes` and the
`pg_statio_*` views have PostgreSQL 17's columns. `pg_stat_reset()`,
`pg_stat_reset_single_table_counters(oid)`, `pg_stat_force_next_flush()` (a
no-op) and `pg_stat_get_*` (numscans, tuples_*, live/dead tuples, mod since
analyze, vacuum/analyze counts and times) are supported.

Counters are in memory and start at zero after a restart; PostgreSQL also
discards them after a crash. Each database has its own counters, like its
own `pg_statistic` rows: a copy made with `CREATE DATABASE ... TEMPLATE`
starts at zero (and carries the template's `pg_statistic` and `reltuples`),
`pg_stat_reset()` clears the current database only, and `DROP DATABASE`
discards them (`stats_databases.sql`). Temporary tables count in the session. A session collects its counts and publishes them
when its transaction ends, as PostgreSQL does: `n_tup_ins/upd/del` and scans
count even for rolled-back work, `n_live_tup` and `n_dead_tup` follow the
outcome, and `n_mod_since_analyze` counts committed changes only.
`n_live_tup` is set by ANALYZE and VACUUM, so a table that predates a
restart shows 0 until then.

Measured against PostgreSQL 17.11 (`stat_counters.sql`, 55 statements):
scans (CREATE TABLE with a primary key and CREATE INDEX each count a
sequential scan), tuples returned and fetched, inserts, updates, deletes,
live and dead tuples, HOT updates, vacuum and analyze counts and their
timestamps. A range scan without an ordering need counts the way
PostgreSQL's bitmap scan does (heap fetches on the table, none on the index).

Deviations:

- `n_tup_hot_upd` is approximated: an update is HOT when no index key
  changed and the new version stays on the same page.
- `pg_statio_*` views are all zeros; there is no shared buffer accounting.
- System catalogs are not in `pg_stat_all_tables`/`pg_stat_sys_tables`.
- Savepoint rollbacks do not adjust live/dead counts.
- `autovacuum_count` and `last_autovacuum` stay 0/NULL: there is no automatic
  `VACUUM`.
- `pg_stat_reset()` also clears analyze/vacuum counts and times; PostgreSQL
  clears them too but keeps `pg_class` figures, as rattleDB does.
- `pg_stat_database` belongs to the multi-database work and is not here.

## pg_stat_statements

`pg_stat_statements` (1.11, superuser) is installed with `CREATE EXTENSION`
(see [extensions](extensions.md)). `shared_preload_libraries` is accepted and
ignored: collection starts when the extension exists.

The view `pg_stat_statements` and `pg_stat_statements_info` have the
PostgreSQL 17.11 (version 1.11) columns, and `pg_stat_statements_reset([userid,
dbid, queryid, minmax_only])` returns the reset time. Settings:
`pg_stat_statements.max` (default 5000; the 5% least-called entries are
dropped when full and `dealloc` counts them), `.track` (`none|top|all`),
`.track_utility` and `.save` (accepted).

Normalization works on the token stream (`statements.rs`) and matches the
text PostgreSQL 17 records in 83 recorded statements (`pg_stat_statements.sql`):
constants, including `NULL`, `TRUE`, `FALSE` and a sign in front of a number,
become `$n` numbered after the highest `$n` already in the text; `GROUP BY`
and `ORDER BY` ordinals and type modifiers stay; comments stay; a trailing `;`
is dropped. DML, queries, `EXPLAIN`, `CREATE TABLE AS` and `CREATE MATERIALIZED
VIEW` are normalized; other utility statements (`SET`, `CREATE INDEX`,
`CREATE VIEW`, `COPY`, `VACUUM`, ...) are recorded verbatim; `DEALLOCATE name`
becomes `DEALLOCATE $1`. `PREPARE` is not counted, each `EXECUTE` counts
against the prepared statement's text. A statement that fails is not
recorded. Simple and extended protocol feed the same table.

Deviations:

- `queryid` is a stable hash of the lowercased token stream with constants
  removed, so spacing and comments do not matter. It is not PostgreSQL's id.
- Timing is wall-clock execution time. Planning time, block counts, WAL and
  JIT columns are zero; `plans` is 0 (`track_planning` is off in PostgreSQL
  too).
- The table is not saved at shutdown. It is cluster-wide with the session's
  database in `dbid`, as in PostgreSQL, but a database collects only while
  the extension is installed in it (PostgreSQL collects everywhere once the
  library is preloaded).
- Rows of other roles show `<insufficient privilege>` and a NULL `queryid`
  unless the reader is a superuser. `pg_read_all_stats` is not consulted.
- Statements inside functions are not tracked (`track = all` equals `top`).
- `.track` and `.track_utility` can be set by superusers only (`42501
  permission denied to set parameter`); `.save` and `.max` cannot be set at
  runtime (`55P02`). Query text is cut at 16 KB and the table holds at most
  32 MB of text; past that the 5% least-called entries are evicted (`dealloc`).

## Extension record, version 2 (design, not implemented)

Tag 247 version 1 is `[247, 1, name, version]`. It is enough for
`pg_stat_statements` alone, which has fixed views. citext and hstore need
types, operators and functions, so the next record (`[247, 2, ...]`) adds:
`schema_oid` (the `CREATE EXTENSION ... SCHEMA`), `owner_oid`, `relocatable`,
and a member list of `(kind u8, oid u32)` for every object the extension
script created. `DROP EXTENSION` then removes the members in reverse order and
reports dependents with `2BP01`/`CASCADE` through the existing dependency
walk (`views.rs::dependents`). `load` decodes version 1 as an empty member
list with `public` and the bootstrap superuser, so version-1 directories stay
readable; version 2 is written only for extensions that have members.

## pg_stat_io

`pg_stat_io` has PostgreSQL 17's rows and columns. The storage layer keeps no
I/O counters, so every count and time that PostgreSQL would have is 0, and
`stats_reset` is NULL.
