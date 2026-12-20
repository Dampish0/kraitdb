# Krait

A relational database, compatible with PostgreSQL, written from scratch in [Rattle](https://github.com/anthropics/rattle), Anthropic's Rust-like language with formal verification.

> [!WARNING]
> Krait now persists tables and recovers committed transactions from WAL. It is experimental. Keep backups and avoid production data.

## Goals

- **Speaks PostgreSQL.** The wire protocol v3, PostgreSQL's SQL dialect, type OIDs, error codes and enough of `pg_catalog` that `psql`, libpq, JDBC, psycopg, asyncpg, pgx and ORMs work unmodified, for a documented subset.
- **Fast.** Thread-per-core networking with `epoll`, a vectorized executor, an optimistic-latch buffer pool and group commit. The yardstick is `pgbench`, compared against PostgreSQL on the same machine.
- **Concurrent.** MVCC with an undo log instead of `VACUUM`, 64-bit transaction IDs with no wraparound, and PostgreSQL's isolation levels, including serializable snapshot isolation.
- **Available.** Fast crash recovery, streaming replication to hot standbys, and later automatic failover.
- **Proved where it matters.** Every crate is proved memory safe. Protocol decoders and storage codecs are proved panic-free, and MVCC visibility and B+tree invariants get functional proofs.

Krait isn't affiliated with or endorsed by the PostgreSQL Global Development Group or Anthropic. It shares no code with PostgreSQL.

Read [the design](docs/DESIGN.md) for the architecture, the constraints that Rattle imposes, and the milestones.

## Status

| Milestone | Scope | State |
|---|---|---|
| M0: skeleton | Bazel module, pinned toolchain, `kraitd` accepts connections | ✅ |
| M1: talks like PostgreSQL | `psql` connects and runs basic queries on in-memory tables | ✅ |
| M2: durable | Pages, buffer pool, WAL, [crash recovery](docs/milestones/M2.md) | ✅ |
| M3: concurrent | MVCC, indexes, extended protocol, `pgbench` runs | |
| M4: fast | Reactor, vectorized execution, beats PostgreSQL on `pgbench` | |
| M5: available | [Physical replication, hot standby, synchronous commit and promotion](docs/replication.md) | [Passed](docs/milestones/M5.md) |
| M6: proven core | Functional proofs of the core | |

Clients use [simple and extended queries, prepared statements, COPY and cancellation](docs/protocol.md) ([authentication](docs/auth.md), [roles, privileges and row security](docs/roles.md), no TLS). [M2](docs/milestones/M2.md) adds durable DDL and DML, transaction blocks and recovery. A single transaction runs at a time. See [M1](docs/milestones/M1.md), [the SQL extensions](docs/milestones/M3-sql.md), [indexes](docs/milestones/M3-index.md), [numeric, temporal, JSON and regex support](docs/milestones/M3-types.md), [schemas and catalogs](docs/catalog.md), and [views, materialized views, temporary tables and named types](docs/objects.md) for the SQL subset. The type system also supports [arrays](docs/array.md), [scalar builtins](docs/builtins.md), [ranges](docs/range.md) and [network addresses](docs/net.md). The [end-to-end suite](tests/e2e) compares SQL statements and wire transcripts with PostgreSQL 17, including deliberate deviations checked by SQLSTATE. The executable is the program's *verdict*: Rattle only links it once the proofs of the whole program, including the standard library, have checked.

The [catalog](docs/catalog.md) keeps v5 table definitions and adds separate records for roles, grants and row security. Older binaries cannot read the new records. The row codec keeps tags 0-8 and adds tags 9-19 for the new types.

## Building

You need x86-64 Linux with AVX2 (WSL 2 works), git, gcc, Bazelisk installed as `bazel`, and the pinned Rattle compiler. See [TOOLCHAIN.md](TOOLCHAIN.md).

```sh
mkdir -p ~/src && cd ~/src
git clone https://github.com/Dampish0/kraitdb
cd kraitdb
tools/setup-toolchain.sh /path/to/rattle   # checks the compiler's SHA-256
bazel build //crates/...                    # compiles and proves
bazel test //crates/...
```

The first build checks the standard library's proofs, which takes several minutes. Then run the proved server:

```sh
bazel-bin/crates/kraitd/kraitd --listen 127.0.0.1:5432 --data ./krait-data
psql -h 127.0.0.1 -U postgres -c "SELECT version()"
```

Use a missing or empty data directory for a new cluster. Restart with the same path to recover. The default pool has 256 pages of 8 KiB each. Set `--buffers N` to change it. SIGINT and SIGTERM abort an open block and checkpoint before exit.

**Without `--hba`, anyone who can reach the server can claim the bootstrap superuser.** The server prints a warning in this mode. Keep the example on loopback. For password authentication, [create a SCRAM verifier and access rules](docs/auth.md), then configure SQL logins or supply a users file.

```sh
bazel-bin/crates/kraitd/kraitd --listen 127.0.0.1:5432 --data ./krait-data \
    --hba krait_hba.conf --users krait_users.conf
```

PostgreSQL 17.11 and durable Krait each matched all **5,081** recorded
statements across 71 files, including 270 [object privilege cases](tests/e2e/cases/objects_roles.sql).
The [regression comparison](docs/compat.md) matched **3,467 of 3,919**
with no lost passes against either input branch. Both servers matched
all 100 wire transcripts. See [tests/e2e](tests/e2e/README.md).

## Layout

| Path | Contents |
|---|---|
| `crates/wire` | The PostgreSQL protocol's messages |
| `crates/types` | SQL types and values: text input and output, casts, comparison, checked arithmetic |
| `crates/sql` | The lexer, the parser and the syntax tree |
| `crates/engine` | The catalog, binding and type resolution, evaluation, and statement execution |
| `crates/store`, `crates/storage`, `crates/wal` | Transactions, heaps, buffer pool, WAL and recovery |
| `crates/repl` | WAL streaming, online backup, retention, timelines and synchronous commit |
| `crates/kraitd` | The server |
| `tests/e2e` | End-to-end tests whose expected output is recorded from PostgreSQL 17 |
| `docs/DESIGN.md` | Architecture, constraints, milestones, open questions |
| `docs/milestones/` | Each milestone's plan and progress log |
| `tools/setup-toolchain.sh` | Pins and checks the Rattle toolchain |

## License

[Apache License 2.0](LICENSE).
