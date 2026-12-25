# Protocol client checks

Use a disposable cluster. These scripts drop and recreate test tables.
Build rattled and start it in the Linux build tree with a fresh directory.
The example uses trust authentication on all interfaces. Use an isolated
test host so only your clients can connect.

```sh
bazel build //crates/rattled:rattled
bazel-bin/crates/rattled/rattled.verdict --listen 0.0.0.0:47351 --data ./client-data
```

Run the following in Git Bash from the repository root. Docker Desktop
must reach the listener via `host.docker.internal`. Set `RATTLEDB_PORT` to
the port passed to `--listen`. Set `RATTLEDB_REF_NAME` and `RATTLEDB_REF_PORT`
to the reference container name and its published port.

```sh
export RATTLEDB_PORT=47351 RATTLEDB_REF_NAME=rattledb-ref-proto RATTLEDB_REF_PORT=54371
(cd tests/e2e && ./reference.sh start)
python -B tests/e2e/protocol.py
sh tests/clients/run.sh rattledb
(cd tests/e2e && ./reference.sh stop)
```

Stop rattled with SIGTERM and remove its disposable data directory when done.
To refresh the recording, run `python -B tests/e2e/protocol.py --record --port "$RATTLEDB_REF_PORT"`
while the reference is running.

The runner exercises psql's `\bind` and `\copy` in both CSV directions,
then `cancel.py` checks CancelRequest with wrong and correct keys and
reuses the connection. Both targets run stock pgbench at scale one,
with four clients and 200 transactions per client in simple, extended
and prepared mode. Use the same environment with
`sh tests/clients/run.sh reference` for PostgreSQL.

`databases.py` compares createdb, dropdb, `psql -l`, `\l`, `\l+`, `\c`
and `\conninfo` with the reference, then restores `pg_dump -d` of one
database and a full `pg_dumpall` into PostgreSQL and a second rattleDB. It
needs two disposable rattleDB servers on `RATTLEDB_PORT` and
`RATTLEDB_RESTORE_PORT` and the reference container in `RATTLEDB_REF_NAME`.

`two_phase.py` runs [two-phase commit](../../docs/mvcc.md#two-phase-commit)
with prepared transactions enabled, across restarts, SIGKILL, a standby and
its promotion. It starts its own servers, on two ports from `RATTLEDB_PORT`,
from `RATTLEDB_BIN` or the tree's build.

`limits.py` (the connection limit) and `autovacuum.py` (ANALYZE beside writers
and automatic ANALYZE) start their own servers from `RATTLEDB_BIN`.
