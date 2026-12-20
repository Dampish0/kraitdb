# Protocol client checks

Use a disposable database. The initialization step drops the pgbench tables.
Start the PostgreSQL 17 reference container and kraitd before running these
commands in Git Bash from the repository root.

```sh
(cd tests/e2e && KRAIT_REF_NAME=krait-ref-proto KRAIT_REF_PORT=54371 ./reference.sh start)
sh tests/clients/run.sh reference
sh tests/clients/run.sh krait
(cd tests/e2e && KRAIT_REF_NAME=krait-ref-proto KRAIT_REF_PORT=54371 ./reference.sh stop)
```

The runner uses the container's psql and pgbench. Docker Desktop must be
able to reach kraitd through host.docker.internal on port 47351. The psql
script checks bind parameters, quotes and CSV copy in both directions.
The Python standard-library client sends Ctrl-C's CancelRequest on a separate
connection while a correlated subquery runs and checks that the original
connection can still execute a query.

To compare the protocol transcript separately, run
`python -B tests/e2e/protocol.py --port 47351`. Refresh the recording only
against the reference with `--record --port 54371`.

This checkout lacks timestamp columns and CURRENT_TIMESTAMP. Stock pgbench
therefore stops during initialization. To exercise the remaining commands
on Krait, run `sh tests/clients/compat.sh` with the reference container
still running. It creates the four tables using text for history.mtime,
runs the stock COPY generator, VACUUM and primary key steps, and feeds
pgbench its own TPC-B script with NULL in place of CURRENT_TIMESTAMP.
The port, scale and client counts are unchanged. Report the two workloads
separately from stock pgbench.
