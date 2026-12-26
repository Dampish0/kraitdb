# rattleDB documentation

New here? Start with the [quick start](../README.md#quick-start), then [Running a server](operations.md).

These guides describe `main`. For a release, open the same folder at its tag, for example [v0.3.0-alpha](https://github.com/Dampish0/rattledb/tree/v0.3.0-alpha/docs).

## Operate

| Guide | What it covers |
|---|---|
| [Running a server](operations.md) | Starting, stopping, memory, limits and monitoring |
| [Container image](container.md) | Docker with access rules and a data volume |
| [Authentication](auth.md) | Access rules, SCRAM passwords and reloading |
| [Roles and privileges](roles.md) | Roles, `GRANT`, default privileges and row-level security |
| [TLS in front of rattleDB](tls-proxy.md) | A reviewed TLS proxy, the recommended setup |
| [Native TLS 1.3](tls.md) | The built-in listener, still experimental |
| [Settings](settings.md) | `SET`, per-role and per-database settings, server limits |
| [Databases](databases.md) | Several databases in one cluster |
| [Backup and recovery](backup.md) | Base backups, WAL archiving, point-in-time recovery |
| [Replication and failover](replication.md) | Standbys, synchronous commit and promotion |
| [Statistics and VACUUM](statistics.md) | `ANALYZE`, `pg_stat_*` views and `pg_stat_statements` |

## Use SQL

| Guide | What it covers |
|---|---|
| [Compatibility report](compat.md) | Measured results and every known difference from PostgreSQL 17 |
| [Queries](query.md) | Joins, CTEs, window functions, grouping sets |
| [Data changes](dml.md) | Sequences, identity and generated columns, constraints, upserts |
| [Views, temporary objects and types](objects.md) | Views, session tables, enums, domains, composites |
| [Schemas and catalog](catalog.md) | Namespaces, `pg_catalog` and stored formats |
| [Indexes](indexes.md) | Hash, GIN, GiST, SP-GiST, BRIN and exclusion constraints |
| [Partitioning](partitioning.md) and [inheritance](inheritance.md) | Partitioned tables and child tables |
| [PL/pgSQL, functions and triggers](plpgsql.md) | Routines in SQL and PL/pgSQL |
| [Transactions in procedures](procedures.md) | `COMMIT` and `ROLLBACK` in procedures and `DO` |
| [Rules](rules.md) | `CREATE RULE` |
| [Locks](locks.md) | Row, table and advisory locks, deadlocks |
| [EXPLAIN](explain.md) | Plan output |
| [Extensions](extensions.md) | The extensions that come with the server |

## Types and functions

[Numbers](numeric.md) · [Dates and times](datetime.md) · [JSON](json.md) · [Arrays](array.md) · [Ranges](range.md) · [Network addresses](net.md) · [Geometric types](geometry.md) · [XML](xml.md) · [Large objects](large_objects.md) · [Full-text search](search.md) · [Pattern matching](regex.md) · [Scalar functions](builtins.md)

## Internals

| Guide | What it covers |
|---|---|
| [Design](DESIGN.md) | Goals, constraints and the architecture planned for 1.0 |
| [Concurrent transactions](mvcc.md) | Snapshots, private changes and serializable isolation |
| [Durable store](store.md) | Transactions on disk and recovery |
| [Pages, heap files and the buffer pool](storage.md) | Page layout, free space, startup |
| [Write-ahead log](wal.md) | Records, segments, checkpoints |
| [B+tree indexes](btree.md) | Keys, splits, reuse of pages |
| [Wire protocol](protocol.md) | Statements, portals, encodings, `COPY` |
| [Cryptographic primitives](crypto.md) | The algorithms behind SCRAM and TLS |
| [Functional proofs](proofs.md) | What is proved beyond memory safety |

## Milestone reports

How each finished milestone was built and checked: [M1](milestones/M1.md) · [M2](milestones/M2.md) · M3 [indexes](milestones/M3-index.md), [SQL](milestones/M3-sql.md) and [types](milestones/M3-types.md) · [M5](milestones/M5.md)
