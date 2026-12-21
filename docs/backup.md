# Backup, archive recovery and session operations

Use the same rattleDB build on every node. Store archives and backups like
password files. They include data that SQL permissions would hide. Use
a dedicated local filesystem with reliable file and directory fsync.
Fence the old writer before making a restored copy writable.

## Start archiving before the backup

```sh
bin=bazel-bin/crates/rattled/rattled
mkdir -m 700 /backup/wal
"$bin" --data primary --wal-archive /backup/wal --listen 127.0.0.1:21561
```

Use an absolute path, identical on each restart. The server remembers
the path in krait.archive (KA1, newline, directory). Starting without
it or changing it fails closed (55000). Use a new backup to start a new
archive chain. Keep the archive separate from the data directory. Never
share it between writable copies of a cluster. Standbys and archive
recovery cannot run the archiver. After promotion restart as a primary
with the archive flag and take a fresh backup.

Only completed 64 MiB segments are archived. Commits wait for local
durability and configured synchronous standbys. They do not wait for
archival. A disaster can lose the current segment and any backlog.
Before retiring a source or relying on a recovery point, run a switch
and wait for the corresponding file to appear in the statistics.

```sql
SELECT pg_create_restore_point('before_cleanup');
SELECT pg_switch_wal();
SELECT * FROM pg_stat_archiver;
```

These functions require superuser (42501) and a writable node (55000).
They return exclusive end LSNs as text. Names are 1 to 63 UTF-8 bytes
(22023). A switch fills the remaining space with checksummed records.
At an exact boundary it returns immediately. Neither operation rolls
back. Use a separate statement after committing the changes to keep.

One background copier processes retained segments in order. The KA1
filename contains uppercase hex fields separated by hyphens, in order
KA1, system ID (16 digits), timeline (8), branch ID (16, zero on the
root), segment start (16). The contents are exactly one segment followed
by little-endian CRC32C of the filename bytes followed by the segment.
Temporary names end in .tmp. File sync, rename and directory sync precede
advancing the retention position. A restart compares existing files and
retries unfinished copies. A conflicting file blocks the queue. Statistics
count successful copies or revalidations and failed attempts since start.
Monitor failures and free space. A failed archive retains WAL and can
fill the primary disk. No archive_command, compression or expiration is
provided. Keep every file from the segment containing the backup end
through the last wanted target. Checksums provide no authentication.

Archives, base backups and PITR cover the whole cluster: every database
and the shared catalog. CREATE and DROP DATABASE are ordinary WAL-logged
transactions, so a restore point between two CREATEs recovers exactly
the first (see [databases](databases.md)).

## Take a base backup

For the [native backup](replication.md) use an empty destination.

```sh
"$bin" basebackup --from 127.0.0.1:21561 --data seed
```

For PostgreSQL 17 clients, use a physical replication connection.
Configure [HBA and SCRAM](auth.md) and [TLS](tls.md) on shared networks.
The same replication privilege, login policy and negotiated TLS session
apply to the backup and a separate WAL connection.

```sh
pg_basebackup -U rattledb -h 127.0.0.1 -p 21561 -D plain -Fp -X stream -P -c fast
pg_basebackup -U rattledb -h 127.0.0.1 -p 21561 -D tarcopy -Ft -X fetch -P --checkpoint=fast
```

Extract base.tar into an empty directory for tar format. For streamed
tar also extract pg_wal.tar into pg_wal. Keep backup_manifest beside
krait.control. Discard failed or interrupted transfers. Never start the
only copy of a backup. Verify a fresh copy before booting it with
`pg_verifybackup --no-parse-wal plain`. The version 1 manifest uses
per-file CRC32C and a SHA-256 manifest checksum. Version 1 avoids a
dependency on PostgreSQL's global/pg_control. Only CRC32C is supported
(0A000 for other requested checksums). The default verifier also runs
pg_waldump, which expects a PostgreSQL page header and reports an
invalid WAL segment size or page header in rattleDB record bytes. It exits
1 with WAL parsing failed. Skipping that step leaves WAL validation to
rattleDB at first start. Keep a separate copy until replay succeeds.

A primary takes an immediate checkpoint. On a standby the last replayed
checkpoint supplies the start and WAL is retained through the transfer.
The server sends only the main tablespace. Individual files must fit
the ustar size field (less than 8 GiB). With FETCH it includes
pg_wal in the base tar. STREAM uses a second connection and a temporary
slot by default. Use -C -S name for a new persistent physical slot on
the primary. Drop unused slots. Serialize streaming backups. The second
connection sends the range once the end is known. A backup client never
counts as a synchronous replica. A pending range belongs to its
BASE_BACKUP: only a START_REPLICATION for exactly its start and timeline
claims it, once, and it ends with that stream, a failed backup or either
connection closing. Every other START_REPLICATION (pg_receivewal, a
walreceiver) gets the ordinary sender. BASE_BACKUP takes the
parenthesized PostgreSQL 15+ option list with quoted values. Duplicate or
unknown options fail with 42601; INCREMENTAL, COMPRESSION other than
none and TARGET other than client fail with 0A000.

Transport files in pg_wal have PostgreSQL-style names and 1 MiB units.
They contain rattleDB WAL, zero filled beyond the stop position. The KB1
marker krait.pgbackup requests first-start conversion under the cluster
lock. rattleDB validates record boundaries and checksums from checkpoint
through stop. A standby seed retires the marker after conversion; a
direct start promotes first and retires it afterwards, so a crash at any
point repeats the conversion or only removes the marker. krait.control
is version 2 and records the last commit time at the stop position;
krait.replication keeps its format. The native stream's trailer carries
the same commit time. Start a standard backup
directly to promote it or supply --standby-of on first start to follow
an upstream. The native seed requires --standby-of or archive recovery.
-X none does not produce a bootable seed. There is no PostgreSQL
server interoperability, -R configuration import,
incremental backup, server-side compression or tablespace mapping.

## Restore a disposable copy

```sh
cp -a seed recovery
"$bin" --data recovery --listen 127.0.0.1:21562 \
  --restore-from /backup/wal --recovery-target name=before_cleanup \
  --recovery-action pause
```

Targets refer to this backup's own timeline after its end (its
consistent point). Select one. Any target the copy has already passed
fails with "requested recovery stop point is before consistent recovery
point" (55000; PostgreSQL reports this as FATAL without a code): an
LSN before the end (or equal, with inclusive off), a time before the last
commit at the end (or equal, inclusive off), an xid decided before the end.
Private writers get their xid at their first write, so xids are not
decided in ID order: an xid below the copy's next xid may still be
decided after the end. Restore therefore replays the archive and reports
the "before consistent point" error only when such an xid is never seen
deciding; an xid that was never decided at all gets the same message.
Deviation: PostgreSQL logs a commit for every transaction that has an
xid; rattleDB logs no decision for one that only took an xid
(txid_current(), row locks) without changing rows, so such an xid is
never reached as a target and restore fails as above.
A restore point before the end is not seen and fails as missing.
Backups by earlier builds, and backups ending in legacy commits, have no
recorded end commit time; time targets on them are refused, so use lsn,
name, xid or latest, or take a new backup.

| Target | Boundary |
| --- | --- |
| latest (default) | Last safe record in completed archive files |
| lsn=0/4000000 | Exclusive rattleDB byte position, rounded down to a safe record |
| time=2026-12-20T12:05:00Z | Commit clock, UTC by default |
| name=before_cleanup | First matching restore point |
| xid=123 | Decision of the transaction with this xid (txid_current, backend_xid) |

Use --recovery-inclusive off to exclude an exact match. Default is on.
Inside a transaction the last safe position precedes the transaction.
Time recovery requires an equal or later commit to establish the cut.
It cannot cross legacy tag 2 commits. Backward clock changes can make
the first matching boundary surprising. Prefer unique names or LSNs.
A missing target fails with "recovery ended before configured recovery
target was reached" (55000). A missing interior file or bad
checksum stops recovery. A missing suffix is indistinguishable from
the end for latest. Check your archive inventory before restoring.

Recovery stages verified bytes in krait.restore, checks decisions,
and syncs a KR1 target receipt before publishing the durable receive
position. Allow scratch space for the replay interval plus the last
segment. Restart with the same options after interruption. The existing
standby recovery path discards an unpublished tail or finishes redo.
Keep the backup unchanged so another target can start from it.

Pause (default) serves read-only queries. Check pg_last_wal_replay_lsn()
then issue SELECT pg_promote() as superuser. Shutdown stops without
a listener. Restart the same request with action promote to continue.
Promote writes a numbered .history file and persists a new branch ID
before writes. On subsequent boots omit all recovery flags. Archive
lookup never follows a different branch automatically.

## Observe sessions and intervene

```sql
SELECT pid, usename, application_name, state, wait_event, query
FROM pg_stat_activity ORDER BY pid;
SELECT * FROM pg_stat_replication;
SELECT * FROM pg_stat_wal_receiver;
```

PIDs are server-local protocol identifiers. The server tracks SQL
backends and WAL senders after authentication. It also reports the
archiver and a connected receiver. Idle clients wait on ClientRead.
Query text is limited to 1023 characters. Unavailable fields such as
query IDs, lag estimates and backend_xmin are NULL. A transaction
reports its xid from its first write, row lock or txid_current() on
([MVCC](mvcc.md#transaction-ids)); readers have none. Row and table lock waits show as
wait_event_type Lock. Members with inherited
privileges on the target role, superusers and pg_read_all_stats see
query text. Other roles see <insufficient privilege>.

Use pg_cancel_backend(pid) to interrupt an executing SQL command
(57014) or pg_terminate_backend(pid, timeout_ms) to disconnect and roll
back open work (57P01). Timeout defaults to zero for immediate return.
Negative values fail with 22003. Missing PIDs or expired waits return
false. A superuser can signal any session. Other users need privileges
of the target role or pg_signal_backend and cannot signal superusers
(42501). Background workers have no client session to signal. A procedural
DDL barrier admits simple single-source monitor queries on a committed
snapshot. Complex expressions and sessions without a usable snapshot
can still wait for the installer.

## Tests

Use the proved Linux build copy, an empty TEST_TMPDIR and RATTLEDB_PORT
set to the first of three available ports. Run
`python3 -B tests/ops/run.py local` in that tree. For Docker Desktop,
use `python -B tests/ops/run.py clients` on Windows with the same
RATTLEDB_PORT and the WSL build copy in ~/src/rattledb-ops. The latter uses
the installed postgres:17-alpine image and compares ordered rows after
each restore. On Windows `python -B tests/ops/bench.py` runs four
interleaved 30-second trials on new clusters. Both variants force one
switch after 12 seconds to exercise the copier. Report the workload and
host contention with TPS.
