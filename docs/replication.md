# Physical replication and failover

M5 uses a single writable primary, physical WAL, manual promotion and
optional synchronous commit. Use matching builds. Each server needs its
own data directory. Restrict network access before starting any node.
See [backups and recovery](backup.md) for directory archiving, PITR,
pg_basebackup and monitoring. Automatic election, consensus and rewind
remain unavailable.

[Experimental TLS 1.3](tls.md) uses the same connection options for backup
and streaming. Supply each address as one quoted argument. For example,
after configuring the primary with a certificate and a `hostssl replication`
rule, use the following commands.

```sh
primary='127.0.0.1:47361 sslmode=verify-full host=db.example.org sslrootcert=/etc/rattledb/ca.pem'
"$bin" basebackup --from "$primary" --data east
"$bin" --listen 127.0.0.1:47362 --data east --standby-of "$primary"
```

A bare address remains plaintext. `require` encrypts without authenticating
the peer unless an explicit `sslrootcert` enables `verify-ca`. A missing or
unreadable configured file fails the connection. `verify-ca` checks the
chain and `verify-full` also checks the DNS or IP SAN.
`sslmode=pin sslpin=HEX` trusts one SHA-256 leaf fingerprint and rejects
an accompanying `sslrootcert`.
No failed TLS attempt retries in plaintext. Configure a standby's own
listener separately with `--tls-cert` and `--tls-key`.

A standby replays every database. It follows CREATE and DROP DATABASE
from WAL, refuses logins to dropped databases with `3D000` and accepts
read-only sessions in all of them. Physical replication connections are
not bound to a database; `replication=database` connections are.

## Start a pair

These examples assume a protected test host with trust authentication.
Use the [HBA rules](auth.md) on any shared network. Set `bin` to
`bazel-bin/crates/rattled/rattled.verdict`. Run each server in its own shell.

```sh
"$bin" --listen 0.0.0.0:47361 --data primary --sync-standbys 1 --max-slot-wal-keep 1024
psql -h 127.0.0.1 -p 47361 -U postgres -c "select pg_create_physical_replication_slot('east')"
"$bin" basebackup --from 127.0.0.1:47361 --data east
"$bin" --listen 0.0.0.0:47362 --data east --standby-of 127.0.0.1:47361 --slot east
```

The backup target must be empty or absent. Discard an interrupted copy.
A backup is a standby even before first boot. Restart with the same
`--standby-of` option. Start without it after promotion. An accidental
writable start of a standby is refused. A primary cannot be converted to
a standby by adding a flag. Take a new backup.

The receiver uses `RATTLEDB_REPL_USER` (default `postgres`),
`RATTLEDB_REPL_APPLICATION` (default `rattledb`) and `RATTLEDB_REPL_PASSWORD` for
password authentication. Use `hostssl replication` with `scram-sha-256`
and `sslmode=verify-full`. Backup and streaming prefer SCRAM-SHA-256-PLUS
over TLS and verify the server proof. They also support trust and plain
SCRAM-SHA-256. An HBA `password` challenge is refused unless the TLS
certificate passed CA or pin verification. This includes refusing plain
TCP and `require` without a root. The upstream must be trusted to supply
valid physical pages and WAL.

## Commit guarantees

Omit `--sync-standbys` for asynchronous commits. A commit can be lost
between its local acknowledgment and durable reception on the node that
takes over. A partition or stopped receiver can make this window unbounded.

`--sync-standbys N` waits for any N active senders to report a flush LSN at
least as large as the local commit record's exclusive end. The built-in
receiver conservatively reports flush after replay. Remote write and
configurable remote apply levels are unavailable. Only a transaction
with a WAL decision waits. The local writer is released first. Other
sessions can see the decision while the original client waits. With too
few replicas the wait is indefinite, including when there are none.
Use independent trusted standbys. Connections count individually. A client
with replication privileges can lie about durability.

CancelRequest or statement_timeout releases the wait with a warning and a
successful local commit tag. That transaction may be missing after failover. As with the
[extended protocol](protocol.md), provisional tags before Sync are not
commit acknowledgments. A disconnect can leave the outcome unknown.

Only promote a node known to contain all acknowledged decisions. In a
quorum setup with more than N candidates, fence writes and compare the
surviving flush positions on the same history. If the required prefix
cannot be established, lossless promotion cannot be guaranteed.

## Monitoring

```sql
SELECT pg_is_in_recovery();
SELECT pg_last_wal_receive_lsn(), pg_last_wal_replay_lsn(), pg_last_xact_replay_timestamp();
SELECT pg_current_wal_lsn();
SELECT rattledb_replication_status();
```

Recovery and promotion return boolean. LSNs are uppercase hexadecimal
`X/Y` text. The replay timestamp is decimal text in microseconds since
2000-01-01 UTC, sampled locally on replay of a range containing a commit
or abort. It is NULL before such a range. Receive and replay positions
are NULL outside recovery. Current WAL position raises 55000 in recovery.
Use `pg_stat_replication` and `pg_stat_wal_receiver` for live rows.
The legacy status function returns one
tab-separated line per sender in this order.

```text
application_name client_addr state sent_lsn write_lsn flush_lsn replay_lsn sync_state
```

State is catchup or streaming. Sync state is async or quorum. The
receiver retries failures with exponential backoff from 50 ms to 5 s.
Inspect stderr for a missing segment, invalid slot or timeline mismatch.
A standby can still answer queries when disconnected. Check freshness.

## Slots and space

Connected senders pin WAL through the last reported flush. An online
backup pins from its checkpoint. Both pins disappear on disconnect. An active archiver adds its own durable retention requirement.
A slot reserves the current published position at creation, then persists
its advancing flush position in the primary's `krait.replication`. Use a
dedicated slot per standby. Names are 1–63 lowercase ASCII letters, digits
or underscores. Create before the backup. Drop after disconnect with
`SELECT pg_drop_replication_slot('east')`. Both SQL functions return the
current published LSN as text. Slot management is outside SQL rollback.

The default slot retention is unlimited. `--max-slot-wal-keep MB` measures
bytes behind the published end in MiB. Crossing the limit invalidates and
logs the slot. The next connection fails. After removing the cause, drop
and recreate the slot and rebuild the standby. An unslotted replica whose
next segment has been pruned also needs a fresh backup. Pruning removes
whole 64 MiB segments only below both the checkpoint redo horizon and
every remaining pin. Active connections and backups can still retain WAL.
Slots are local to the primary. Recreate them after promotion.

## Promotion and fencing

1. Fence the old primary at the host, storage or network layer. Stop
   clients writing there and prevent automatic restart. rattleDB cannot
   fence an independent live writer.
2. On the chosen standby run `SELECT pg_promote()` as postgres or send
   SIGUSR1 to the running server PID. Wait for recovery to become false.
   An active read transaction can delay promotion. A partial network
   range has no durability acknowledgment and is discarded.
3. Redirect clients to the new primary. Its own `--sync-standbys` setting
   applies. Provision enough standbys before expecting commits to return.
4. Restart other replicas with the new upstream. Matching system IDs,
   identical ancestor histories and a local end at or before the next
   fork permit continuation if WAL is retained. Otherwise rebuild.
   An old primary returning on an ancestor timeline is refused by nodes
   already on a child. Rebuild the old primary before using it again.

Promotion serializes with installation, persists the next timeline, fork
LSN and a random branch identifier, and switches the store to writable.
The identifier distinguishes siblings even if both chose the same number
and position. History is embedded in the CRC-protected control companion.
Its replacement uses file sync, rename and directory sync. Never remove,
edit or transplant it. This assumes one primary per history. Cloning a
writable directory and running both copies defeats that assumption.

## Protocol and recovery design

Startup accepts `replication=true` or `database`. Use simple queries
`IDENTIFY_SYSTEM`, `TIMELINE_HISTORY n`, `CREATE_REPLICATION_SLOT name PHYSICAL`,
`DROP_REPLICATION_SLOT name`, `BASE_BACKUP` or
`START_REPLICATION [SLOT name] [PHYSICAL] X/Y [TIMELINE n]`.
History rows expose a filename and bytea text with parent, fork LSN and
branch ID per line. A prefix request streams continuously through forks.
There is no cascading replication or PostgreSQL WAL interoperability.

The primary publishes durable ends only between transactions. XLogData
uses CopyBoth and standard big-endian w headers with start, sampled end
and send time. Each chunk carries up to 64 KiB of [rattleDB WAL](wal.md).
The sampled end stays fixed for a range. Send an r status per chunk and
on requested k keepalives. The sender accepts h feedback but has no MVCC
horizon to adjust. An incomplete range lives in `krait.receive` and is
replaced on reconnect. Budget scratch space for a full catch-up range.

A complete range takes the same exclusive reservation as a SQL batch.
The receiver validates and appends records, forces WAL, then persists the
receive end before changing pages. Restart truncates any unpublished
suffix and runs normal recovery. Incremental and startup replay share
the WAL redo loop and the store Restart handler, including compensation,
allocation, heap and B+tree records. Primary restart finishes deferred
index inverses and logs their physical changes before publishing. The
standby never generates its own checkpoint or compensation WAL.

Replay discards cached frames, refreshes the system registry and reloads
definitions and tree handles before releasing readers. A streamed
checkpoint advances local control only after data sync. A reader holds
the reservation across its entire batch or explicit transaction. Thus
no reader sees a torn page or half a transfer. Long readers delay replay.
DDL, DML, COPY FROM and sequence mutations fail with 25006. BEGIN READ WRITE
fails with 0A000. SHOW transaction_read_only reports on
during recovery even if default_transaction_read_only is off. SET, SHOW
and RESET work on standbys. ParameterStatus reports in_hot_standby at
startup and updates it on the next transaction after promotion.
On a primary, SET default_transaction_read_only = on makes subsequent
transactions read-only unless explicitly started READ WRITE.

### Online backup format

A quiescent checkpoint forces the data files and sets the full-image
horizon. Open descriptors and original lengths survive concurrent DROP.
Copying runs outside the reservation. Sample the stop position under the
reservation after the last file read. First-change images repair torn
pages, page LSNs skip newer images and allocation records create new
relations. Recovery repeats WAL through the stop position.

BASE_BACKUP returns CopyOut with these CopyData bodies, in order.
Header integers are big-endian. File and WAL bytes are unchanged.

* B, checkpoint/start u64, system ID u64, UTF-8 timeline history.
* For every relation, f, OID u32, length u64, followed by that many
  bytes in raw frames of at most 64 KiB.
* e, stop u64, last commit time at stop u64 (microseconds since 2000,
  all ones if unknown; clients also accept the older 8-byte trailer), then w frames covering [start, stop), then CopyDone,
  CommandComplete and ReadyForQuery.

The client derives filenames locally, checks WAL framing, syncs data and
directories and publishes `krait.control` last. This is a rattleDB backup
format. PostgreSQL tar tools cannot restore this custom stream. A BASE_BACKUP
request with PostgreSQL 17 options uses the separate tar protocol instead.
