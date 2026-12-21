# rattleDB

A relational database, compatible with PostgreSQL, written from scratch in [Rattle](https://github.com/anthropics/rattle), Anthropic's Rust-like language with formal verification.

> [!WARNING]
> rattleDB now persists tables and recovers committed transactions from WAL. It is experimental. Keep backups and avoid production data.

## Goals

- **Speaks PostgreSQL.** The wire protocol v3, PostgreSQL's SQL dialect, type OIDs, error codes and enough of `pg_catalog` that `psql`, libpq, JDBC, psycopg, asyncpg, pgx and ORMs work unmodified, for a documented subset.
- **Built to be fast.** The M4 target is a thread-per-core reactor, vectorized execution and group commit; today sessions run one thread per connection with row-at-a-time execution. The yardstick is `pgbench` and analytic queries, compared against PostgreSQL and pgrust on the same machine.
- **Concurrent reads.** [Statement and transaction snapshots](docs/mvcc.md) share immutable data while one installer updates the physical store.
- **Available.** Fast crash recovery, streaming replication to hot standbys, and later automatic failover.
- **Proved where it matters.** Every crate is proved memory safe. Protocol decoders and storage codecs are proved panic-free, and MVCC visibility and B+tree invariants get functional proofs.

rattleDB isn't affiliated with or endorsed by the PostgreSQL Global Development Group or Anthropic. It shares no code with PostgreSQL.

Read [the design](docs/DESIGN.md) for the architecture, the constraints that Rattle imposes, and the milestones.

## Status

| Milestone | Scope | State |
|---|---|---|
| M0: skeleton | Bazel module, pinned toolchain, `rattled` accepts connections | ✅ |
| M1: talks like PostgreSQL | `psql` connects and runs basic queries on in-memory tables | ✅ |
| M2: durable | Pages, buffer pool, WAL, [crash recovery](docs/milestones/M2.md) | ✅ |
| M3: concurrent | MVCC, indexes, extended protocol, `pgbench` runs | ✅ [Private writers](docs/mvcc.md), [SSI](docs/mvcc.md#serializable-snapshot-isolation), upserts, [sequences](docs/dml.md#sequences), early transaction IDs, [row locks](docs/locks.md) and [hash, GIN and GiST](docs/indexes.md) |
| M4: fast | Reactor, vectorized execution, beats PostgreSQL on `pgbench` | |
| Operations | [WAL archiving, point-in-time recovery, pg_basebackup and activity](docs/backup.md) | Experimental |
| Databases | [Several databases per cluster: CREATE/ALTER/DROP DATABASE, templates, login routing, CONNECT privilege](docs/databases.md) | Experimental |
| Statistics | [ANALYZE, durable `pg_statistic`/`pg_stats`, `pg_stat_*` table and index counters, `pg_stat_statements`, VACUUM options](docs/statistics.md) | Experimental |
| M5: available | [Physical replication, hot standby, synchronous commit and promotion](docs/replication.md) | [Passed](docs/milestones/M5.md) |
| M6: proven core | Functional proofs of the core | |

Clients use [simple and extended queries, prepared statements, COPY and cancellation](docs/protocol.md) with [configurable authentication](docs/auth.md). Plaintext is the default. [Experimental native TLS 1.3](docs/tls.md) supports SQL and physical replication. See [TLS proxy setup](docs/tls-proxy.md) for termination and PROXY v2. [M2](docs/milestones/M2.md) adds durable DDL and DML, transaction blocks and recovery. Eligible reads proceed during an open transaction. Disjoint writers execute concurrently, including under `SERIALIZABLE` with predicate-locking SSI.

See [M1](docs/milestones/M1.md), [the SQL extensions](docs/milestones/M3-sql.md), [indexes](docs/milestones/M3-index.md), [numeric, temporal, JSON and regex support](docs/milestones/M3-types.md) and [schemas and catalogs](docs/catalog.md) for the SQL subset. The type system also supports [arrays](docs/array.md), [scalar builtins](docs/builtins.md), [ranges](docs/range.md) and [network addresses](docs/net.md).

See [data changes and constraints](docs/dml.md) for generated keys, stored generated columns, expression and partial indexes, [hash, GIN and GiST indexes](docs/indexes.md), savepoints, upserts, deferrable constraints and exclusion constraints. [Query execution](docs/query.md) covers grouping sets, ordered and window aggregates, FETCH WITH TIES, recursive and data-changing CTEs, LATERAL and lockstep set-returning functions. [PL/pgSQL](docs/plpgsql.md) supports routines and triggers.

PostgreSQL 17.11 and durable rattleDB passed all 8,953 [end-to-end statements](tests/e2e) in 103 files and 133 wire transcripts, including documented deviations checked by SQLSTATE. The [211 integration statements](tests/e2e/cases/merge_full.sql) cover privileges, writes and query-backed objects. The separate [compatibility corpus](docs/compat.md) matched 3,882 of 3,919 statements. The [isolation runner](tests/isolation/run.py) matched PostgreSQL on 195 schedules.

Rattle links the executable only after checking the proofs of the whole program, including the standard library.

See [objects](docs/objects.md) and [roles, privileges and row security](docs/roles.md) for views, named types and access control. Extended table records use tag 160 alongside the existing v6 layout. See [catalog formats](docs/catalog.md) for upgrade compatibility.

## Building

You need x86-64 Linux with AVX2 (WSL 2 works), git, gcc, Bazelisk installed as `bazel`, and the pinned Rattle compiler. See [TOOLCHAIN.md](TOOLCHAIN.md).

```sh
mkdir -p ~/src && cd ~/src
git clone https://github.com/Dampish0/rattledb
cd rattledb
tools/setup-toolchain.sh /path/to/rattle   # checks the compiler's SHA-256
bazel build //crates/...                    # compiles and proves
bazel test //crates/...
```

The first build checks the standard library's proofs, which takes several minutes. Then run the proved server:

```sh
bazel-bin/crates/rattled/rattled --listen 127.0.0.1:5432 --data ./rattledb-data
psql -h 127.0.0.1 -U postgres -c "SELECT version()"
```

Use a missing or empty data directory for a new cluster. Restart with the same path to recover. The default pool has 256 pages of 8 KiB each. Set `--buffers N` to change it. SIGINT and SIGTERM abort an open block and checkpoint before exit.

**Without `--hba`, anyone who can reach the server can claim the bootstrap superuser.** The server prints a warning in this mode. Keep the example on loopback. For password authentication, [create a SCRAM verifier and access rules](docs/auth.md), then configure SQL logins or supply a users file.

```sh
bazel-bin/crates/rattled/rattled --listen 127.0.0.1:5432 --data ./rattledb-data \
    --hba rattledb_hba.conf --users rattledb_users.conf
```

## Releases and container

Prebuilt Linux x86-64 binaries are on the [releases page](https://github.com/Dampish0/rattledb/releases) with SHA-256 checksums. The [container image](docs/container.md) `ghcr.io/dampish0/rattledb` is built `FROM scratch`, runs as non-root and starts only with mounted access rules.

## Layout

| Path | Contents |
|---|---|
| `crates/wire` | The PostgreSQL protocol's messages |
| `crates/types` | SQL types and values: text input and output, casts, comparison, checked arithmetic |
| `crates/sql` | The lexer, the parser and the syntax tree |
| `crates/engine` | The catalog, binding and type resolution, evaluation, and statement execution |
| `crates/syscat`, `crates/statistics` | PostgreSQL's fixed catalog contents and operator classes; planner statistics and activity counters |
| `crates/store`, `crates/storage`, `crates/wal` | Transactions, heaps, buffer pool, WAL and recovery |
| `crates/repl` | WAL streaming, online backup, retention, timelines and synchronous commit |
| `crates/rattled` | The server |
| `tests/e2e` | End-to-end tests whose expected output is recorded from PostgreSQL 17 |
| `docs/DESIGN.md` | Architecture, constraints, milestones, open questions |
| `docs/milestones/` | Each milestone's plan and progress log |
| `tools/setup-toolchain.sh` | Pins and checks the Rattle toolchain |

## License

[Apache License 2.0](LICENSE).
