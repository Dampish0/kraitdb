# rattleDB design

Status: the design for version 1.0, begun 2026-12-19 and reviewed 2026-12-26. Paragraphs marked **As built** say where today's server differs. The [feature guides](README.md) describe what it does now.  
Toolchain: Rattle at upstream commit `3237c1496bb7566637d2bacf51c67d8c984d4e56`, compiler SHA-256 `f33002fbf311d44a0c1d4df229dbcbed5bdb06e401a992fb12f615fdc35747e0`

## 1. What rattleDB is

rattleDB is a relational database, compatible with PostgreSQL, written from scratch in [Rattle](https://github.com/anthropics/rattle). Applications should be able to point an existing PostgreSQL driver, ORM or `psql` at rattleDB and keep working, within a documented subset of SQL.

rattleDB is not a fork, a port or a wrapper of PostgreSQL. It shares no code with it. Compatibility is defined at the edges: the wire protocol, the SQL dialect, the type system and the system catalogs that drivers query.

### Goals

1. **Compatible where users can see it.** The frontend/backend protocol v3, PostgreSQL's SQL syntax and semantics for the supported subset, PostgreSQL's type OIDs and error codes (SQLSTATE), and enough of `pg_catalog` and `information_schema` for common drivers to connect and introspect.
2. **Speed.** Beat PostgreSQL on throughput and tail latency for OLTP on the same hardware. `pgbench` is the headline benchmark because it runs unmodified against anything that speaks the protocol.
3. **Concurrency.** Scale with cores: no global locks on the hot path, no process per connection, and thousands of idle connections without a pooler.
4. **Availability.** Fast crash recovery, streaming replication to hot standbys, and later automatic failover.
5. **Correctness you can check.** Use Rattle's proofs where bugs cost the most: crash recovery, MVCC visibility, page and log formats, index invariants.

### Non-goals (for now)

- PostgreSQL's on-disk format or its C extension API. Extensions written in C, such as PostGIS, can't be loaded; rattleDB brings [its own versions](extensions.md) of common ones.
- Platforms other than x86-64 Linux, since Rattle supports only that.
- Distributed transactions or sharding across nodes. rattleDB is a single primary with replicas.
- Being a drop-in for every PostgreSQL feature. The supported subset is measured in [compat.md](compat.md) and tracked by tests.

## 2. Constraints from Rattle

These shape the design more than any preference does. Each is from upstream's docs or source at the pinned commit.

| Constraint | Consequence for rattleDB |
|---|---|
| x86-64 Linux only, AVX2 required | The only target. Development on Windows/macOS happens in WSL or a container. |
| No `mmap` system call | The buffer pool manages memory explicitly with `pread`/`pwrite`. That is the right design for a database anyway. |
| No `io_uring` | Asynchronous network I/O uses `epoll` (whose signatures exist). Disk I/O goes through a pool of I/O threads using `pread64`/`pwrite64`/`fdatasync`. Revisit if upstream adds `io_uring`. |
| `open` refuses `O_DIRECT` | The first version uses the OS page cache plus `fdatasync`. Whether a raw `openat` can bypass this is an open question (§15). |
| A panic aborts the whole process (no unwinding) | One bad query must not kill every session. Hot paths aim for proven panic-freedom, allocation in query execution uses `try_` methods so out-of-memory becomes an SQL error, and recursion is bounded (§9). |
| Cannot start a process | No `fork`-per-connection like PostgreSQL. rattleDB is one process with threads. |
| Stack overflow kills the process | The parser, planner and expression evaluator use explicit stacks or depth limits instead of unbounded recursion. |
| No package ecosystem, no procedural macros, no build scripts | rattleDB writes its own SQL parser, hashing, crypto for authentication, and test harness. Every dependency is either Rattle's std or code in this repo. |
| Calling C voids the proofs (`proved = False`) | No OpenSSL, no libpq. TLS is deferred (§7.4). |
| Holding a leveled `Mutex` forbids system calls | Never hold a page latch across I/O. This is standard practice, and Rattle enforces it. |
| Proofs about `main` only. No liveness or timing proofs | Verification covers safety and functional properties, not "never stalls". |
| Bazel only, ~45 min to rebuild the compiler | rattleDB is a Bazel module that depends on upstream's rules. The compiler is pinned and never rebuilt by us. |
| Generic types can abort at run time if too large or too deeply nested (default limit 128) | Keep generic nesting shallow in executor and storage types. Add a CI check. |

## 3. Architecture overview

```
           clients (psql, JDBC, libpq, asyncpg, pgx, ...)
                         │  PostgreSQL protocol v3 over TCP
┌────────────────────────▼─────────────────────────────────────┐
│ rattled (one process)                                         │
│                                                              │
│  net reactor (epoll, one per core) ── session state machines │
│                         │                                    │
│  SQL front end:  lexer → parser → binder (catalog) → planner │
│                         │                                    │
│  executor: vectorized operators, batches of rows             │
│                         │                                    │
│  transactions: MVCC snapshots, row locks, SSI                │
│                         │                                    │
│  access methods: heap tables, B+tree indexes                 │
│                         │                                    │
│  buffer pool: page table, eviction, optimistic latches       │
│        │                                   │                 │
│  WAL writer (group commit)          I/O threads (pread/pwrite)│
└────────┼───────────────────────────────────┼─────────────────┘
         │                                   │
      wal/ segments                    data files
         │
   WAL sender ──► replicas (hot standby)
```

### Threads

- **Reactor threads**, one per core (configurable): each owns an `epoll` instance and runs sessions as state machines. A session is pinned to one reactor while it is idle, so the idle cost is a few KB and a registration.
- **Worker threads**, one per core: run query execution. A reactor hands a session to a worker when a statement arrives, and the worker gives it back when the statement completes or blocks on a lock or I/O.
- **I/O threads**: a small pool that performs blocking `pread`/`pwrite`/`fdatasync` for the buffer pool.
- **WAL writer**: one thread that batches commit records and calls `fdatasync` (group commit).
- **Background**: checkpointer, garbage collector for old row versions, and WAL sender(s) for replication.

**As built today**: one acceptor thread and one blocking session thread per connection, WAL sender threads for standbys, and per-commit `fdatasync`. The reactor, worker pool, I/O threads and group commit above are the M4 target; the plan is in `docs/moon/PLAN.md` on the `w13-moon` research branch. Execution is row-at-a-time, not vectorized, until then.

## 4. Storage

### 4.1 Files

```
$RATTLEDB_DATA/
  rattledb.conf
  catalog/          system tables, stored as ordinary tables
  base/<db>/<rel>   one file per table or index, extended in 1 MiB chunks with fallocate
  wal/              write-ahead log segments, 64 MiB each
  krait.pid
```

**As built**: the server takes its settings from [flags, environment variables and SQL](settings.md) instead of `rattledb.conf`. [Storage](storage.md), [the log](wal.md) and [the catalog](catalog.md) list the real files and formats.

### 4.2 Pages

- Fixed 8 KiB pages (PostgreSQL's size, which keeps `pg_relation_size` and planner intuitions familiar).
- Every page has a header with the LSN of its last change, a checksum (CRC32C), a page type and a free-space pointer.
- Encoding and decoding of every page type is a pure function. Proving that decode(encode(p)) = p is an early verification target (§11).

### 4.3 Buffer pool

- A fixed-size pool of page frames allocated at startup.
- The page table maps (file, page number) to a frame through a concurrent hash table, partitioned to avoid a global lock.
- Eviction uses CLOCK (second chance) first, with room for something smarter later.
- **Latches use optimistic versioned locks** (LeanStore-style): readers read without locking, then validate a version counter, and writers take an exclusive latch. This avoids cache-line ping-pong on hot inner B-tree pages.
- A dirty page can be written only after the WAL is durable up to that page's LSN (the WAL rule).
- I/O is never performed while holding a latch: the frame is marked "in I/O", the latch released, and waiters park on the frame.

### 4.4 Tables

Tables are heaps of slotted pages, as in PostgreSQL, addressed by a tuple ID (page, slot). Row versions are handled by the MVCC scheme in §5, which differs from PostgreSQL's.

### 4.5 Indexes

- B+trees with variable-length keys, prefix truncation in inner nodes, and leaf sibling links for range scans.
- Concurrency through optimistic lock coupling on top of the latches in §4.3.
- Unique and non-unique indexes, multi-column keys, `ASC`/`DESC`, and `NULLS FIRST`/`LAST`.
- Partial, expression and covering indexes.

**As built**: all of the above but the optimistic latches, and hash, GIN, GiST, SP-GiST and BRIN [index methods](indexes.md) as well.

## 5. Transactions and MVCC

### 5.1 Isolation targets and current implementation

**As built**: every statement or transaction reads one committed snapshot of
the catalog and the rows, so readers don't wait for writers. Writers change
private copies under [row and table locks](locks.md), and one installer at a
time makes a commit visible. [Concurrent transactions](mvcc.md) describes it
in detail. The rest of this section is the longer-term design.

The isolation targets are as follows.

| Isolation level | rattleDB implementation |
|---|---|
| `READ UNCOMMITTED` | Treated as `READ COMMITTED`, as PostgreSQL does |
| `READ COMMITTED` (default) | New snapshot per statement |
| `REPEATABLE READ` | One snapshot per transaction (snapshot isolation) |
| `SERIALIZABLE` | Predicate-locking SSI (`crates/store/src/ssi.rs`) tracks read/write dependencies and aborts with SQLSTATE `40001` on dangerous structures. |

Savepoints, row locks (`SELECT ... FOR UPDATE/SHARE`) and deadlock detection
with SQLSTATE `40P01` work as in PostgreSQL.

### 5.2 Implementation (how it differs from PostgreSQL)

> **Superseded.** The undo-chain design below was the day-one plan. The plan of record is now one ordered history of committed decisions with snapshot images (`docs/moon/PLAN.md` on the `w13-moon` branch); [today's implementation](mvcc.md) is its first step. This section is kept for its goals: no `VACUUM` pauses, 64-bit IDs, one pure visibility function.

PostgreSQL keeps every row version in the heap and relies on `VACUUM` to remove dead ones, which causes bloat and unpredictable latency. The original plan was:

- **Updates in place, with an undo chain.** The heap holds the newest version of each row. Before overwriting, the old version is copied into an **undo log**, and the row header points to it. Readers with older snapshots follow the chain.
- **Each row header holds** the creating transaction ID, a pointer into undo, and lock bits.
- **Commit timestamps.** Transaction IDs are 64-bit (no wraparound freezing). A commit table maps a transaction to its commit sequence number, and a snapshot is a single sequence number plus the set of in-progress transactions.
- **Garbage collection** removes undo records older than the oldest active snapshot. Undo lives in its own files, so cleanup never rewrites table pages and there is no `VACUUM`.
- **Visibility** is one pure function, `visible(row_version, snapshot) -> bool`. It is the second verification target: proving it matches the isolation levels' definitions (§11).

`VACUUM` and `ANALYZE` are accepted as commands for compatibility: `VACUUM` triggers garbage collection and `ANALYZE` collects planner statistics.

## 6. Write-ahead log and recovery

- **ARIES-style logging**: redo is physiological (per page, logical within the page), and undo is logical (per row).
- Every log record has an LSN, a length, a type, a CRC32C, and a back-pointer to the previous record of its transaction.
- **Group commit**: commits enqueue their commit record and wait. The WAL writer batches whatever is queued, writes it and calls `fdatasync` once, then wakes every waiter. `synchronous_commit = off` is supported with PostgreSQL's meaning.
- **Fuzzy checkpoints** record the dirty page table and active transactions without stopping writes.
- **Recovery** runs analysis, then redo from the checkpoint, then undo of uncommitted transactions. Redo is parallelized by page.
- **Torn writes**: every page has a checksum. The first change to a page after a checkpoint logs a full page image, as PostgreSQL's `full_page_writes` does.
- **Recovery time is a goal in itself**: a crash should cost seconds, not minutes, because a panic takes the whole server down (§2).

**As built**: each commit still calls `fdatasync` on its own. Group commit is the first part of M4. [The log](wal.md) has the record formats and the recovery steps.

## 7. Front end

### 7.1 Wire protocol

Protocol v3, as specified in PostgreSQL's documentation:

- Startup, parameter status, `BackendKeyData`, `ReadyForQuery` with transaction status.
- **Simple query** (`Query`): multiple statements per message.
- **Extended query** (`Parse`/`Bind`/`Describe`/`Execute`/`Sync`/`Close`), with named and unnamed prepared statements and portals. Most drivers depend on this.
- Text and binary formats for the supported types.
- `CancelRequest` on a separate connection, matched by process ID and secret key.
- `COPY FROM STDIN` / `COPY TO STDOUT` (text, CSV and binary) for bulk loading. `pgbench -i` needs it.
- Errors and notices carry SQLSTATE, severity, message, detail, hint and position, with PostgreSQL's codes.
- Every message decoder is total: a malformed message closes that connection with an error and never panics. Tests check this today; proving it is a tier 2 goal (§11).

### 7.2 Authentication

**As built**: [access rules](auth.md) in the format of `pg_hba.conf`, with `trust`, `password`, `md5` and `SCRAM-SHA-256`. The original order of work was:

- `trust` and `password` (cleartext) first, configured through a `rattledb_hba.conf` like PostgreSQL's `pg_hba.conf`.
- `SCRAM-SHA-256` next, since it is the default in modern PostgreSQL clients. SHA-256, HMAC and PBKDF2 are implemented in rattleDB and checked against the RFC test vectors. Later they can be proved against a specification.

### 7.3 SQL

- **Parser**: hand-written, recursive descent with precedence climbing for expressions and an explicit depth limit. It produces an AST that mirrors PostgreSQL's grammar for the supported subset. Error positions are reported in the PostgreSQL format.
- **Binder**: resolves names against the catalog with PostgreSQL's `search_path` rules and does type inference and implicit casts following PostgreSQL's operator and function resolution rules.
- **Planner**:
  1. Rule-based first: predicate pushdown, index selection on sargable predicates, join ordering by heuristics.
  2. Cost-based later: statistics from `ANALYZE` (histograms, most-common values, n-distinct), and dynamic programming for join order up to N tables, greedy beyond.
- `EXPLAIN` and `EXPLAIN ANALYZE` output looks like PostgreSQL's text format so that existing habits and tools transfer.

### 7.4 TLS

There is no TLS library to call without voiding proofs. All three steps below are done; the [native implementation](tls.md) stays experimental until it has had an independent review.

1. Reply `N` to `SSLRequest` (TLS not available). Clients with `sslmode=prefer`, the libpq default, continue in plaintext.
2. Document running a TLS-terminating proxy (stunnel, HAProxy) in front of rattleDB.
3. Later, a native TLS 1.3 implementation in Rattle. This is a large project in its own right and a natural verification target.

## 8. Execution

**As built**: operators work one row at a time and expressions are evaluated as trees. The vectorized design below is part of M4.

- **Vectorized, batch-at-a-time operators**: each `next()` returns a batch of up to 1,024 rows in columnar vectors with a selection mask. This costs little to design in now and is expensive to retrofit later, and it is where Rattle's `Simd<T, N>` pays off (filters, hashing, aggregation).
- **Operators**: sequential and index scans, filter, projection, nested-loop / hash / merge join, hash and sorted aggregation, sort (external when it exceeds `work_mem`), limit, set operations, window functions (later).
- **Expressions** are compiled into a flat program of vector operations, not interpreted node by node.
- **Memory**: each query gets an arena with a byte budget (`work_mem`). Exceeding it spills or fails with SQLSTATE `53200`, and never aborts the process.

## 9. Failure isolation

Since a panic or stack overflow kills every session (§2):

1. **Proved absence of panics** (planned) in the protocol decoder, the executor's inner loops, the buffer pool and the WAL. Rattle's `#[total]` and contracts can make this a compile-time property. Tests cover it until then.
2. **Bounded recursion**: depth limits in the parser, binder, planner and expression compiler, checked against a conservative estimate of the thread's stack.
3. **Fallible allocation** (`try_` methods) everywhere a query can allocate in proportion to its input.
4. **Fast restart**: a supervisor (systemd, or the container runtime) restarts `rattled`. Recovery time is a tracked metric. Replicas take over if the primary keeps failing (§10).

## 10. Availability and replication

**As built**: everything below but automatic failover. See [replication](replication.md) and [backup](backup.md).

- **Physical streaming replication**: replicas connect with the replication protocol, receive WAL as it is written, and replay it continuously. Replicas serve read-only queries (hot standby).
- **Synchronous replication** as an option: a commit waits until N replicas have flushed its WAL (`synchronous_standby_names`).
- **Failover**:
  1. Manual promotion first (`SELECT pg_promote()` / a `rattled promote` command).
  2. Automatic failover later, via a small consensus group (Raft) among the nodes that elects the primary and fences the old one. Rattle can't yet prove things about distributed systems, so this part relies on testing (including Jepsen-style fault injection).
- **Backups**: base backup plus WAL archive for point-in-time recovery.

## 11. Verification strategy

Rattle lets each crate choose how much to prove. rattleDB plans in tiers. **As built today, every crate is at tier 1**; tiers 2 and 3 are goals:

| Tier | Meaning | Where |
|---|---|---|
| 0, unproved | `rattle build --unproved`. No guarantees, fastest iteration | Prototypes and spikes only. Never in a release. |
| 1, memory safe | Proved free of undefined behavior. The Rust dialect often gets this without hand-written proofs | Every crate in a release |
| 2, panic-free | Tier 1, plus proved not to panic on any input | Protocol decoders, page and record codecs, executor kernels, buffer pool |
| 3, functionally correct | Contracts against a specification | See targets below |

Tier 3 targets, roughly in order of value per unit of effort:

1. **Codecs**: page layout, WAL records and wire messages round-trip: decode(encode(x)) = x, and decode rejects every invalid input.
2. **MVCC visibility** matches a formal definition of each isolation level's snapshot.
3. **B+tree invariants**: keys stay sorted, fill bounds hold and sibling links stay consistent after every insert, delete, split and merge.
4. **Latch ordering**: Rattle's `Mutex<T, Leveled>` proves the absence of latch deadlocks. Inner-page latches get levels by tree depth, so top-down coupling satisfies the order.
5. **Crash recovery**: after any crash at any point, recovery yields exactly the committed transactions. This needs a model of disk writes and `fdatasync` that Rattle's logic does not have yet. It is a research-grade goal, listed so the code is structured to allow it (pure redo/undo functions over page images).

Tests still matter as much as proofs: proofs cover what we specify, and tests catch specifications that are wrong.

## 12. Testing

- **Recorded SQL**: statements whose results were recorded on a real PostgreSQL 17 are replayed against rattleDB ([end-to-end cases](../tests/e2e) and the [compatibility corpus](../tests/regress)).
- **ORM test suites**: SQLAlchemy, Django, Prisma and Rails, each run against PostgreSQL and rattleDB ([results](compat.md#orm-test-suites)).
- **Concurrency**: [schedules](../tests/isolation) of several sessions, recorded the same way.
- **Client tools**: `psql`, `pg_dump`, `pgbench` and `pg_basebackup` run [unmodified](../tests/clients). A wider driver matrix is planned.
- **Crash testing**: a loop that runs a workload, kills `rattled` with `SIGKILL` at random points, restarts, and checks invariants (no lost commits, no visible uncommitted data, indexes match tables).
- **Fuzzing**: random changes and queries compare indexed tables with unindexed copies, also across crashes. Random protocol messages and SQL text are planned.
- **Benchmarks**: `pgbench` (TPC-B-like), sysbench OLTP, and a TPC-C-like workload, always compared against PostgreSQL (and pgrust) on the same machine. The harness is planned in `docs/moon/BENCH.md` on the `w13-moon` branch; no results directory exists yet.

## 13. Repository layout

As built (the original plan named `catalog/`, `plan/`, `exec/`, `txn/` and `runtime/` crates; that logic lives in `engine` and `rattled` today):

```
rattledb/
  MODULE.bazel  TOOLCHAIN.md  LICENSE
  docs/                   this file, one doc per feature, compat.md, milestones/
  crates/
    rattled/              the server binary: sockets, sessions, admission, protocol loop, login, COPY
    rdb/                  command-line client
    engine/               binder, planner, executor, catalog cache, snapshots, roles, triggers
    sql/  plpgsql/        parser; procedural language
    types/ builtins/      values, SQLSTATEs, casts; scalar functions
    numeric/ datetime/ json/ array/ range/ net/ regex/   type families
    store/                durable transactions, recovery, snapshot images
    storage/ btree/ wal/ crc32c/   pages and heap; indexes; log; checksums
    repl/                 streaming replication and promotion
    wire/ auth/ tls/ crypto/       protocol v3; HBA and SCRAM; TLS 1.3; primitives
  tests/
    e2e/ regress/ isolation/ clients/ crash/ replication/ tls/ crypto/ soak/
  tools/                  toolchain setup
```

## 14. Milestones

| Milestone | Scope | Done when |
|---|---|---|
| **M0: skeleton** | Bazel module, pinned toolchain, `rattled` accepts a TCP connection | The proved build links an empty server |
| **M1: talks like PostgreSQL** | Startup, `trust` auth, simple query, `CREATE TABLE`/`INSERT`/`SELECT` with `WHERE` over in-memory tables, basic types (`int4`, `int8`, `text`, `bool`, `float8`), `pg_catalog` stubs | `psql` connects and runs basic queries |
| **M2: durable** | Pages, buffer pool, heap, WAL, recovery, single writer | Survives the kill-and-recover loop |
| **M3: concurrent** | MVCC, isolation levels, row locks, B+tree indexes, extended query protocol, joins, aggregates, `ORDER BY`, `COPY` | `pgbench -i` and `pgbench` run unmodified |
| **M4: fast** | Epoll reactor, vectorized executor, group commit, cost-based planner, SCRAM | Beats PostgreSQL on `pgbench` on the same machine, published with method |
| **M5: available** | Streaming replication, hot standby, promotion, base backup | Replica takes over with no lost synchronously committed transactions |
| **M6: proven core** | Tier 3 targets 1–4 | Proofs checked on every change (there is no CI: the proved build is the gate) |

## 15. Open questions

1. **Bypassing the page cache**: can a raw `openat` with `O_DIRECT` be declared, given that std's `open` refuses the flag? If not, rattleDB relies on the page cache plus `fdatasync`, and double buffering costs memory.
2. **Socket options**: settled. `TCP_NODELAY` is set on every session; nothing depends on `SO_REUSEPORT` yet.
3. **Proof cost at scale**: how long proving takes for crates of rattleDB's size, and where AnTT's step limit forces splitting functions or crates.
4. **Generic code speed**: Rattle may compile a generic function once and pass sizes at run time. Measure whether hot generic code in the executor gets specialized at `-O3`, and use concrete types where it doesn't.
5. **Upstream status**: Rattle is a research preview that is not maintained. rattleDB pins one commit. Moving to a newer one is a deliberate project with a full proof re-check.
6. **CI capacity**: settled for now. There is no CI; every change is checked with the proved build and the integration suites before it is committed. Revisit before 1.0.
7. **License**: settled. Apache-2.0, matching Rattle.
