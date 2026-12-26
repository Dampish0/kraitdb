# Changelog

The main changes of each release. The [release pages](https://github.com/Dampish0/rattledb/releases) have the full notes, downloads and test results.

All releases so far are alphas. A newer version opens the data directory of an older one, but not the other way around, so copy the directory before you upgrade.

## [0.3.0-alpha] - 2026-12-26

### Added

- The `xml` type, the SQL/XML functions and XPath 1.0.
- The `ltree` extension.
- Binary `COPY`, the remaining `COPY` options except files on the server, and `COPY FROM ... WHERE`.
- `LIKE ANY (...)`, `ILIKE ALL (...)`, and functions called as `database.schema.name(...)`.
- `ADD` and `DROP ATTRIBUTE` on composite types in use, and `name[]` arrays.

### Fixed

- A database could refuse to open after a restart when a definition used certain types or operators. This version also opens directories affected by that.
- Wrong results from operators written before their operand, such as `@ -5 - 3`.
- Wrong results from `to_char`, `to_date` and `to_timestamp` with templates such as `Q`, `WW` or `IYYY`.
- False `deadlock detected` errors in transactions with advisory locks.

### Known problems

- `pg_dump` can stop with `40001` while other sessions write, and `pg_dump -j` can hang then. Take dumps while nothing writes, or use `pg_basebackup`.
- A domain whose `CHECK` uses a user-defined operator raises an error after a restart.

## [0.2.0-alpha] - 2026-12-25

### Added

- Table partitioning, inheritance, unlogged tables and large objects.
- `MERGE`, cursors, two-phase commit, and `COMMIT` in procedures and `DO` blocks.
- Transition tables, constraint triggers and event triggers.
- Geometric types, `money`, bit strings and user-defined ranges.
- `CREATE RULE`, BRIN and SP-GiST indexes.
- Full-text search, the SQL/JSON functions and `JSON_TABLE`.
- Ten more extensions, among them `citext`, `hstore`, `pg_trgm` and `pgcrypto`.
- Automatic `ANALYZE`, and a memory limit per statement.

### Fixed

- A duplicate enum key could stop all writes until the server was restarted.
- Deferred foreign keys didn't check rows written by functions. Drop and add such constraints again after the upgrade to check existing rows.

## [0.1.0-alpha] - 2026-12-21

The first public release: the PostgreSQL 17 protocol, transactions with crash recovery, B-tree, hash, GIN and GiST indexes, streaming replication, point-in-time recovery, roles, row-level security and PL/pgSQL.

[0.3.0-alpha]: https://github.com/Dampish0/rattledb/releases/tag/v0.3.0-alpha
[0.2.0-alpha]: https://github.com/Dampish0/rattledb/releases/tag/v0.2.0-alpha
[0.1.0-alpha]: https://github.com/Dampish0/rattledb/releases/tag/v0.1.0-alpha
