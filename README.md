# Krait

A relational database, compatible with PostgreSQL, written from scratch in [Rattle](https://github.com/anthropics/rattle), Anthropic's Rust-like language with formal verification.

> [!WARNING]
> Krait is at milestone M0: it accepts PostgreSQL connections and can't run a query yet. Don't store data in it.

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
| M1: talks like PostgreSQL | `psql` connects and runs basic queries on in-memory tables | next |
| M2: durable | Pages, buffer pool, WAL, crash recovery | |
| M3: concurrent | MVCC, indexes, extended protocol, `pgbench` runs | |
| M4: fast | Reactor, vectorized execution, beats PostgreSQL on `pgbench` | |
| M5: available | Replication, hot standby, promotion | |
| M6: proven core | Functional proofs of the core | |

What M0 does today: `kraitd` listens for PostgreSQL clients, declines TLS (`N` to `SSLRequest`), and answers a startup with a proper `FATAL` error (SQLSTATE `0A000`). A malformed or oversized startup packet closes that connection and nothing else. The executable is the program's *verdict*: Rattle only links it once the proofs of the whole program, including the standard library, have checked.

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
psql -h 127.0.0.1 -U postgres
# expected: psql: error: ... FATAL:  krait 0.0.0 accepts connections but can't run queries yet
```

## Layout

| Path | Contents |
|---|---|
| `crates/wire` | The PostgreSQL protocol's messages |
| `crates/kraitd` | The server |
| `docs/DESIGN.md` | Architecture, constraints, milestones, open questions |
| `tools/setup-toolchain.sh` | Pins and checks the Rattle toolchain |

## License

[Apache License 2.0](LICENSE).
