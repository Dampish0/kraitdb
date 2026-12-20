# Krait

A relational database, compatible with PostgreSQL, written from scratch in [Rattle](https://github.com/anthropics/rattle), Anthropic's Rust-like language with formal verification.

> [!WARNING]
> Krait is at milestone M1: it runs basic SQL on tables that live in memory and vanish when the server stops. Don't store data in it.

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
| M2: durable | Pages, buffer pool, WAL, crash recovery | next |
| M3: concurrent | MVCC, indexes, extended protocol, `pgbench` runs | |
| M4: fast | Reactor, vectorized execution, beats PostgreSQL on `pgbench` | |
| M5: available | Replication, hot standby, promotion | |
| M6: proven core | Functional proofs of the core | |

What M1 does today: `psql` and other clients connect to `kraitd` ([configurable authentication](docs/auth.md), no TLS) and use the simple query protocol. `CREATE TABLE` and `DROP TABLE`, `INSERT`, `UPDATE`, `DELETE`, and `SELECT` with `WHERE`, `ORDER BY`, `LIMIT`/`OFFSET` and aggregates work on `boolean`, `integer`, `bigint`, `double precision`, `text` and `varchar(n)` columns, with `NOT NULL` and `PRIMARY KEY`. Results, column types, command tags, error codes, messages and positions match PostgreSQL 17 on the 680 statements in [`tests/e2e`](tests/e2e), which were recorded from a real PostgreSQL. [M1's plan](docs/milestones/M1.md) lists the subset and the deliberate differences. The executable is the program's *verdict*: Rattle only links it once the proofs of the whole program, including the standard library, have checked.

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
bazel-bin/crates/kraitd/kraitd.verdict --listen 127.0.0.1:5432
psql -h 127.0.0.1 -U postgres -c "SELECT version()"
```

**Without `--hba`, anyone who can reach the server can log in as any user.** The server prints a warning in this mode. Keep the example on loopback. For password authentication, [create a SCRAM verifier and access rules](docs/auth.md), then start the server with both files.

```sh
bazel-bin/crates/kraitd/kraitd.verdict --listen 127.0.0.1:5432 \
    --hba krait_hba.conf --users krait_users.conf
```

The end-to-end tests compare a running `kraitd` with PostgreSQL 17. See [tests/e2e](tests/e2e/README.md).

## Layout

| Path | Contents |
|---|---|
| `crates/wire` | The PostgreSQL protocol's messages |
| `crates/types` | SQL types and values: text input and output, casts, comparison, checked arithmetic |
| `crates/sql` | The lexer, the parser and the syntax tree |
| `crates/engine` | The catalog, binding and type resolution, evaluation, and execution on in-memory tables |
| `crates/kraitd` | The server |
| `tests/e2e` | End-to-end tests whose expected output is recorded from PostgreSQL 17 |
| `docs/DESIGN.md` | Architecture, constraints, milestones, open questions |
| `docs/milestones/` | Each milestone's plan and progress log |
| `tools/setup-toolchain.sh` | Pins and checks the Rattle toolchain |

## License

[Apache License 2.0](LICENSE).
