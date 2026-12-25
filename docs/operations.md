# Running a server

What an operator needs in one place: starting and stopping, sizing memory,
routine maintenance, monitoring and upgrades. The linked guides have the details.

## Start

```sh
rattled --data /var/lib/rattledb --listen 0.0.0.0:5432 \
    --hba /etc/rattledb/hba.conf --users /etc/rattledb/users.conf \
    --tls-cert /etc/rattledb/server.pem --tls-key /etc/rattledb/server.key
```

The server creates a cluster in an empty or missing directory and recovers
an existing one; after a crash there is nothing to run by hand. It runs in
the foreground and logs to stderr, so let systemd, Docker or another
supervisor start it, keep its output and restart it. When it accepts
connections it prints `rattled: listening on ADDRESS:PORT`.

| Topic | Flags | Guide |
|---|---|---|
| Who may connect | `--hba`, `--users`, `--authentication-timeout`, `--make-verifier` | [Authentication](auth.md) |
| Encryption | `--tls-cert`, `--tls-key`, `--ssl`, `--ssl-ciphers`, `--proxy-protocol-from` | [TLS](tls.md), [TLS proxy](tls-proxy.md) |
| Memory | `--buffers` | [below](#memory) |
| Archiving and recovery | `--wal-archive`, `--restore-from`, `--recovery-target` | [Backup](backup.md) |
| Standbys | `--standby-of`, `--slot`, `--replication-user`, `--sync-standbys`, `--max-slot-wal-keep` | [Replication](replication.md) |
| Two-phase commit | `--max-prepared-transactions` | [Settings](settings.md#prepared-transactions) |
| Time zones | `--timezone-dir` | [Dates and times](datetime.md) |

There is no `postgresql.conf`. Flags set what belongs to the server. For
defaults of sessions, use `ALTER DATABASE … SET` and `ALTER ROLE … SET`.

Use a local disk whose fsync is reliable, and one directory per server.

## Signals

| Signal | Effect |
|---|---|
| SIGTERM, SIGINT | Checkpoint, then exit with `rattled: clean shutdown` |
| SIGHUP | Load the TLS certificate and key, the access rules and the users file again; established sessions stay as they are |
| SIGUSR1 | Promote a standby |

`SELECT pg_reload_conf()` does the same as SIGHUP and returns whether all
files were loaded. What can't be loaded keeps its previous contents, with
the reason in the log. A new name in the users file needs a restart.

Give the supervisor time for the checkpoint
before it kills the process (`docker stop --time 60`). A kill loses no
committed transaction, but the next start has more to recover.

## Memory

| Pool | Default | Set with |
|---|---|---|
| Snapshot images: tables that readers use without waiting for writers | An eighth of the machine's memory or of the container's limit, at least 256 MB | `RATTLEDB_SNAPSHOT_BYTES`, in bytes |
| Scratch file for snapshot images that outgrow the first pool | Four times that pool, on disk | `RATTLEDB_SNAPSHOT_SCRATCH_BYTES`, in bytes |
| Changes of open transactions | A second pool of the same size | the same variable |
| Buffer pool: pages read from disk | 128 MB | `--buffers`, in pages of 8 kB |

The first two are the ones that matter. **While a database fits in the
snapshot pool and its scratch file together, readers and writers don't wait
for each other.** It is fastest when the data in use fits in the pool; the
rest is read back from the file, which is in the data directory and takes
disk space only when it is needed. A database that has outgrown both is read
through the buffer pool, its readers wait for writers, and a long REPEATABLE
READ transaction, such as `pg_dump`, holds up every writer. Give the pool more
than the size of the data in use, and the file room for the rest:

```sh
RATTLEDB_SNAPSHOT_BYTES=8589934592 RATTLEDB_SNAPSHOT_SCRATCH_BYTES=68719476736 \
  rattled --data /var/lib/rattledb --buffers 65536
```

The pools are caps, not reservations, and they don't cover everything:
sorting, hashing and results of running statements come on top. Together those
may take half of the machine, or of the container's limit; a statement that
needs more [fails with `53200`](query.md#memory) and the others go on.
`RATTLEDB_QUERY_MEMORY` sets another limit in bytes. See also
[MVCC](mvcc.md#budget-and-reclamation).

## Maintenance

- **ANALYZE** runs by itself about once a minute for
  [tables that have changed a lot](statistics.md#automatic-analyze); writers
  don't wait for it. The planner uses its statistics to choose join orders and
  indexes, so run it by hand after loading data and before relying on them.
  `--autovacuum off` stops the automatic one.
- **VACUUM** is needed less than in PostgreSQL, because writers reuse the
  space of deleted rows by themselves. It finds the free room in every page
  after large deletes, and it never makes a file smaller. Writers wait until
  it has finished.
- **VACUUM FULL** gives the space back to the operating system. It writes the
  table and its indexes anew, and the database's other transactions wait.

There is no automatic VACUUM yet.

`--max-connections` (100 by default) limits [sessions](auth.md#connection-limit),
the last three of them kept for superusers. Each open session costs memory, so
put a connection pool in front of an application that needs hundreds.

Set `statement_timeout` and `idle_in_transaction_session_timeout` for
application roles, so that a forgotten transaction doesn't hold locks:

```sql
ALTER ROLE shop_app SET idle_in_transaction_session_timeout = '1min';
```

## Monitoring

| Question | Query |
|---|---|
| Who is doing what, and who waits for a lock? | `SELECT pid, usename, state, wait_event_type, query FROM pg_stat_activity` |
| Which statements cost the most? | `CREATE EXTENSION pg_stat_statements`, then [its view](statistics.md#pg_stat_statements) |
| Which tables need ANALYZE? | `SELECT relname, n_mod_since_analyze, last_analyze, last_autoanalyze FROM pg_stat_user_tables` |
| Does archiving work? | `SELECT * FROM pg_stat_archiver` |
| Are the standbys connected and current? | `SELECT * FROM pg_stat_replication` |
| How large is a database? | `SELECT pg_size_pretty(pg_database_size('shop'))` |

`pg_cancel_backend(pid)` stops a statement and `pg_terminate_backend(pid)`
a session ([details](backup.md#observe-sessions-and-intervene)). Counters
start at zero after a restart. Watch the free disk space: a failed archive
or an unused replication slot keeps WAL until it is fixed or dropped.

## Upgrades

1. Take a [base backup](backup.md#take-a-base-backup) and keep it. **There
   is no downgrade**: once a newer server has written to a directory, an
   older one may refuse it.
2. Stop the server with SIGTERM and wait for `clean shutdown`.
3. Replace the binary and start it on the same directory. It upgrades the
   formats it needs to by itself.

Run the same build on a primary and its standbys. To move from PostgreSQL,
load a plain `pg_dump` with `psql`, after checking what your application
uses against the [compatibility list](compat.md).

## When something is wrong

| Symptom | Look at |
|---|---|
| `cannot open DIR` at start | The rest of the line. `invalid control file magic or version` means that a newer build has written the directory |
| Reads have become slow while others write | The database has outgrown the [snapshot pool and its scratch file](#memory) |
| Statements hang | `wait_event_type = 'Lock'` in `pg_stat_activity`, and sessions `idle in transaction` |
| `40001` or `40P01` errors | Expected under REPEATABLE READ, SERIALIZABLE or with deadlocks: run the transaction again |
| The disk fills with WAL | `pg_stat_archiver`, replication slots |

Report anything else in the [issue tracker](https://github.com/Dampish0/rattledb/issues),
and security problems as described in [SECURITY.md](../SECURITY.md).
