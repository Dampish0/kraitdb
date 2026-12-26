<p align="center">
  <img src="docs/assets/rattledb-logo.png" alt="rattleDB logo: a banded snake coiled around a database" width="180">
</p>

<h1 align="center">rattleDB</h1>

<p align="center">
  A PostgreSQL-compatible database server, written from scratch in
  <a href="https://github.com/anthropics/rattle">Rattle</a> and proved memory safe.
</p>

<p align="center">
  <a href="https://github.com/Dampish0/rattledb/releases"><img src="https://img.shields.io/github/v/release/Dampish0/rattledb?include_prereleases&amp;label=release&amp;color=0fb9a6" alt="Latest release"></a>
  <a href="docs/compat.md"><img src="https://img.shields.io/badge/PostgreSQL_17_corpus-3%2C911_%2F_3%2C919-0fb9a6" alt="PostgreSQL 17 corpus: 3,911 of 3,919 statements match"></a>
  <img src="https://img.shields.io/badge/platform-Linux_x86--64-1f2937" alt="Platform: Linux x86-64">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-Apache_2.0-1f2937" alt="License: Apache 2.0"></a>
  <a href="https://madewithrattle.com/p/rattledb"><img src="https://madewithrattle.com/badge/rattledb" alt="Listed on made with rattle"></a>
</p>

<p align="center">
  <a href="#quick-start">Quick start</a> ·
  <a href="#compatibility">Compatibility</a> ·
  <a href="#features">Features</a> ·
  <a href="#architecture">Architecture</a> ·
  <a href="#roadmap">Roadmap</a> ·
  <a href="docs/README.md">Documentation</a> ·
  <a href="CHANGELOG.md">Changelog</a>
</p>

---

rattleDB speaks the PostgreSQL wire protocol and SQL dialect, so existing drivers, ORMs and tools such as `psql` connect to it unchanged. It isn't a fork or an extension. The parser, storage engine, write-ahead log, replication and TLS are all new code.

- **Proved memory safe.** The build links the server only after the whole program, standard library included, is proved free of undefined behavior. [What the proofs cover](#what-the-proofs-cover)
- **Measured against PostgreSQL.** Tests replay results recorded from a real PostgreSQL 17 server, and the test suites of Django, Rails, Prisma and SQLAlchemy run on both. [Results](#compatibility)
- **A complete server.** Transactions up to `SERIALIZABLE`, crash recovery, streaming replication, point-in-time recovery, roles and row-level security. [Features](#features)
- **One static binary.** It has no dependencies, not even libc.

> [!WARNING]
> **rattleDB is alpha software.** Use it for evaluation and testing, and don't store data you can't afford to lose. On-disk formats may still change between releases, and native TLS has not had an independent security review.

## Quick start

Download the server and the client from the [latest release](https://github.com/Dampish0/rattledb/releases). Both are static binaries for x86-64 Linux and also run in WSL 2.

```sh
base=https://github.com/Dampish0/rattledb/releases/download/v0.3.0-alpha
curl -fLO "$base/rattled" -fLO "$base/rdb" -fLO "$base/SHA256SUMS"
sha256sum -c SHA256SUMS
chmod +x rattled rdb

./rattled --listen 127.0.0.1:5432 --data ./rattledb-data
```

Then connect from another terminal, with `psql` or the bundled client:

```sh
psql -h 127.0.0.1 -U postgres
./rdb 127.0.0.1:5432 -c "SELECT version()"
```

The server creates a new cluster in an empty or missing data directory and recovers an existing one. Stop it with Ctrl+C, and it writes a checkpoint before it exits.

On Windows, set `PGCLIENTENCODING=UTF8` before you start `psql`. This version speaks only [UTF8, LATIN1 and SQL_ASCII](docs/protocol.md#client-encoding).

<details>
<summary><b>See a session</b>: JSON, a GIN index, window functions and EXPLAIN from <code>psql</code></summary>

```
postgres=# CREATE TABLE orders (
             id       bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
             customer text NOT NULL,
             item     jsonb NOT NULL);
CREATE TABLE
postgres=# CREATE INDEX ON orders USING gin (item);
CREATE INDEX
postgres=# INSERT INTO orders (customer, item)
           SELECT 'customer ' || n % 100, jsonb_build_object('sku', n % 5000, 'qty', n % 7 + 1)
           FROM generate_series(1, 100000) n;
INSERT 0 100000
postgres=# SELECT customer, count(*) AS orders, sum((item->>'qty')::int) AS units,
                  rank() OVER (ORDER BY sum((item->>'qty')::int) DESC, customer)
           FROM orders GROUP BY customer ORDER BY rank LIMIT 3;
  customer   | orders | units | rank
-------------+--------+-------+------
 customer 0  |   1000 |  4003 |    1
 customer 16 |   1000 |  4003 |    2
 customer 2  |   1000 |  4003 |    3
(3 rows)

postgres=# ANALYZE orders;
ANALYZE
postgres=# EXPLAIN (COSTS OFF) SELECT * FROM orders WHERE item @> '{"sku": 42}';
                     QUERY PLAN
----------------------------------------------------
 Bitmap Heap Scan on orders
   Recheck Cond: (item @> '{"sku": 42}'::jsonb)
   ->  Bitmap Index Scan on orders_item_idx
         Index Cond: (item @> '{"sku": 42}'::jsonb)
(4 rows)
```

</details>

> [!IMPORTANT]
> Without `--hba`, the server trusts every connection, and anyone who can reach it is a superuser. Keep it on loopback until you have set up [passwords and access rules](docs/auth.md).

To run it in Docker, follow the [container guide](docs/container.md). The image is built `FROM scratch`, runs as a non-root user and starts only with access rules in place.

## Compatibility

PostgreSQL 17.11 is the reference. A suite's total counts what PostgreSQL itself passes on the same machine.

| Application test suite | Tests that also pass on rattleDB | Share |
|---|---:|---:|
| [SQLAlchemy 2.1.10](docs/compat.md#orm-test-suites): PostgreSQL dialect, SQL, ORM and engine | 33,107 of 33,110 | 99.99% |
| [Django 6.1.4](docs/compat.md#orm-test-suites): full suite | 14,280 of 14,293 | 99.91% |
| [Rails 8.1.4.1 Active Record](docs/compat.md#orm-test-suites): PostgreSQL tests | 10,148 of 10,158 | 99.90% |
| [Prisma 7.10.1](docs/compat.md#orm-test-suites): PostgreSQL tests | 1,281 of 1,338 | 95.74% |

SQLAlchemy and Django ran on 0.2.0-alpha, Rails and Prisma on 0.3.0-alpha.

| rattleDB's own suite, recorded from PostgreSQL | Result on `main` |
|---|---:|
| [Compatibility corpus](docs/compat.md) | 3,911 of 3,919 statements match |
| [End-to-end SQL](tests/e2e), documented deviations included | 23,829 of 23,829 statements |
| [Concurrent schedules](tests/isolation) | 781 of 781 |
| Wire protocol transcripts | 524 of 524 |

The corpus is the project's own selection, not PostgreSQL's full regression suite. Crash, replication, backup and index-fuzzing suites run alongside these before each merge. The [compatibility report](docs/compat.md) lists the known differences.

**Known problem in 0.3.0-alpha:** `pg_dump` can stop with a serialization error (`40001`) while other sessions write. Take dumps while nothing writes, or use `pg_basebackup`.

## Features

| Area | What works today |
|---|---|
| **SQL** | Joins, recursive and data-changing CTEs, window functions, grouping sets, `LATERAL`, upserts, `SELECT INTO`, [system columns](docs/query.md#system-columns), [EXPLAIN](docs/explain.md) and [more](docs/query.md) |
| **Schema** | [Constraints, generated and identity columns](docs/dml.md), [views and named types](docs/objects.md), [rules](docs/rules.md), [partitioned tables](docs/partitioning.md), [table inheritance](docs/inheritance.md), [several databases per cluster](docs/databases.md) |
| **Types** | [Numeric, temporal, JSON](docs/milestones/M3-types.md), [arrays](docs/array.md), [ranges](docs/range.md) including your own, [geometric types](docs/geometry.md), `money`, [`xml`](docs/xml.md), [network addresses](docs/net.md), [`oid`, `name` and `reg*`](docs/objects.md#object-identifier-types), [large objects](docs/large_objects.md) |
| **Indexes** | [B-tree, hash, GIN, GiST, SP-GiST and BRIN](docs/indexes.md), with partial, expression and exclusion support |
| **Procedures** | [PL/pgSQL](docs/plpgsql.md) functions, procedures and triggers, deferrable constraint triggers included; [COMMIT and ROLLBACK](docs/procedures.md) in procedures and `DO` |
| **Transactions** | [MVCC with true `SERIALIZABLE`](docs/mvcc.md), [row locks](docs/locks.md), savepoints and deadlock detection |
| **Durability** | [Write-ahead log](docs/wal.md) with crash recovery, [archiving and point-in-time recovery](docs/backup.md) |
| **Replication** | [Streaming replication, hot standby, synchronous commit and promotion](docs/replication.md) |
| **Security** | [SCRAM-SHA-256 and access rules](docs/auth.md), [roles, privileges and row-level security](docs/roles.md), [experimental TLS 1.3](docs/tls.md) |
| **Full-text search** | [`tsvector` and `tsquery`, the `simple`, `english` and `french` configurations, ranking, headlines and GIN](docs/search.md) |
| **Extensions** | [`CREATE EXTENSION` for `citext`, `hstore`, `ltree`, `pg_trgm`, `pgcrypto`, `uuid-ossp`, `tablefunc`, `unaccent`, `fuzzystrmatch`, `bloom`, `btree_gin`, `btree_gist` and `pg_stat_statements`](docs/extensions.md) |
| **Observability** | [`ANALYZE`, automatic too, `pg_stats`, `pg_stat_activity` and `pg_stat_statements`](docs/statistics.md) |

This table describes `main`. The [release notes](https://github.com/Dampish0/rattledb/releases) list what each release contains.

## Architecture

```mermaid
flowchart TB
    C["Clients<br/>psql, drivers, pg_dump"] -->|PostgreSQL protocol v3| S
    subgraph R["rattled"]
        S["Sessions<br/>authentication, TLS, protocol"] --> P["Parser"]
        P --> E["Engine<br/>catalog, planner, executor"]
        E --> T["Transactions<br/>MVCC snapshots, row locks, SSI"]
        T --> A["Heap tables and indexes"]
        T --> W["Write-ahead log"]
        A --> B["Buffer pool"]
    end
    B --> D[("Data files")]
    W --> L[("WAL segments")]
    L -->|streaming replication| H["Hot standbys"]
```

Today each connection has its own thread and queries run one row at a time. The performance milestone replaces both. The [design document](docs/DESIGN.md) covers the architecture, the constraints that Rattle imposes and the open questions.

### What the proofs cover

Rattle is Anthropic's Rust-like language with formal verification. Every rattleDB release is proved free of undefined behavior, such as out-of-bounds access, use-after-free and data races.

For two small pieces the build also proves what they compute: the CRC32C checksum matches its textbook definition for every input, and the row address at the end of a B-tree key decodes to what was encoded. [Functional proofs](docs/proofs.md) states each claim and what it leaves out.

The checksum's contract, from [`castagnoli.rt`](crates/crc32c/src/castagnoli.rt), says that the table-driven code returns what the [bit-at-a-time definition](crates/crc32c/specs/Lib.antt) returns. `#[total]` adds that it always ends and never panics:

```rust
#[total]
pub fn extend(crc: u32, data: &[u8]) -> u32
    ensures { result ≡ specs.extend crc data.now }
```

The proofs don't yet show that queries return correct results or that recovery never loses a commit. Tests against PostgreSQL and repeated crash runs check those today, and proofs of the larger parts are a [later milestone](#roadmap).

## Roadmap

| Milestone | Scope | Status |
|---|---|---|
| **M0** Skeleton | Pinned toolchain and a proved server that accepts connections | ✅ Done |
| **M1** Talks like PostgreSQL | `psql` connects and runs queries | ✅ Done |
| **M2** Durable | Pages, buffer pool, WAL and [crash recovery](docs/milestones/M2.md) | ✅ Done |
| **M3** Concurrent | MVCC, indexes, extended protocol, `pgbench` runs unmodified | ✅ Done |
| **M5** Available | Replication, hot standby and [promotion](docs/milestones/M5.md) | ✅ Done |
| **Stabilization** | ORM test suites, remaining compatibility gaps, long soak runs | 🚧 In progress |
| **M4** Fast | Group commit, epoll reactor, vectorized execution, cost-based planner | Next |
| **M6** Proven core | Functional proofs of page formats, visibility and B+tree invariants | Planned |

M5 was finished ahead of M4: correctness and stability come before performance work. No tuning has been done yet, so there are no benchmark results to publish.

## Building from source

You need x86-64 Linux with AVX2 (WSL 2 works), git, gcc, [Bazelisk](https://bazel.build/install/bazelisk) installed as `bazel`, and the pinned Rattle compiler. [TOOLCHAIN.md](TOOLCHAIN.md) explains how to get the compiler.

```sh
mkdir -p ~/src && cd ~/src
git clone https://github.com/Dampish0/rattledb
cd rattledb
tools/setup-toolchain.sh /path/to/rattle   # checks the compiler's SHA-256
bazel build //crates/...                   # compiles and proves
bazel test //crates/...
```

The first build also proves the standard library, which takes several minutes. The server is then at `bazel-bin/crates/rattled/rattled`.

<details>
<summary><b>Repository layout</b></summary>

| Path | Contents |
|---|---|
| `crates/rattled`, `crates/rdb` | The server and the command-line client |
| `crates/wire`, `crates/auth`, `crates/tls`, `crates/crypto` | Wire protocol, access rules, SCRAM, TLS 1.3 and its primitives |
| `crates/sql`, `crates/plpgsql` | Parsers for SQL and PL/pgSQL |
| `crates/engine` | Catalog, name and type resolution, planning and execution |
| `crates/syscat`, `crates/statistics` | System catalog contents, planner statistics and activity counters |
| `crates/types`, `crates/builtins` and the type crates | Values, casts and functions, with one crate per type family |
| `crates/store`, `crates/storage`, `crates/wal` | Transactions, heap pages, buffer pool, log and recovery |
| `crates/btree`, `crates/am` | B-tree and the other index methods |
| `crates/repl` | Streaming replication, base backup and promotion |
| `tests/` | End-to-end, isolation, crash, replication, TLS and client suites |
| `docs/` | Design, feature guides and milestone reports |

</details>

## Documentation

The [documentation index](docs/README.md) lists every guide. Good places to start:

| If you want to | Read |
|---|---|
| Run a server | [Running a server](docs/operations.md) · [Authentication](docs/auth.md) · [Container](docs/container.md) · [Settings](docs/settings.md) |
| Keep data safe | [Backup and recovery](docs/backup.md) · [Replication](docs/replication.md) |
| Port an application | [Compatibility report](docs/compat.md) · [Queries](docs/query.md) · [Extensions](docs/extensions.md) |
| Understand the code | [Design](docs/DESIGN.md) · [Transactions](docs/mvcc.md) · [Storage](docs/storage.md) · [Functional proofs](docs/proofs.md) |

## Contributing

Found SQL, a driver or a tool that behaves differently than with PostgreSQL 17? [Report it](https://github.com/Dampish0/rattledb/issues/new?template=compatibility.yml), and it becomes a test. [CONTRIBUTING.md](CONTRIBUTING.md) covers bug reports, code changes and the rules they follow, and [SECURITY.md](SECURITY.md) covers vulnerabilities.

## License

rattleDB is licensed under the [Apache License 2.0](LICENSE), copyright 2026 Dampish0. You may use, change and sell it.

If you distribute rattleDB or something built from its code, you must credit it: pass on the license and the credits in [NOTICE](NOTICE), and mark the files you changed. Section 4 of the license has the exact terms.

It isn't affiliated with or endorsed by the PostgreSQL Global Development Group or Anthropic.
