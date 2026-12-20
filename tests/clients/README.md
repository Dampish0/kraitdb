# Protocol client checks

Use a disposable cluster. These scripts drop and recreate test tables.
Build kraitd and start it in the Linux build tree with a fresh directory.
The example uses trust authentication on all interfaces. Use an isolated
test host so only your clients can connect.

```sh
bazel build //crates/kraitd:kraitd
bazel-bin/crates/kraitd/kraitd.verdict --listen 0.0.0.0:47351 --data ./client-data
```

Run the following in Git Bash from the repository root. Docker Desktop
must reach the listener via `host.docker.internal`. Set `KRAIT_PORT` to
the port passed to `--listen`. Set `KRAIT_REF_NAME` and `KRAIT_REF_PORT`
to the reference container name and its published port.

```sh
export KRAIT_PORT=47351 KRAIT_REF_NAME=krait-ref-proto KRAIT_REF_PORT=54371
(cd tests/e2e && ./reference.sh start)
python -B tests/e2e/protocol.py
sh tests/clients/run.sh krait
(cd tests/e2e && ./reference.sh stop)
```

Stop kraitd with SIGTERM and remove its disposable data directory when done.
To refresh the recording, run `python -B tests/e2e/protocol.py --record --port "$KRAIT_REF_PORT"`
while the reference is running.

The runner exercises psql's `\bind` and `\copy` in both CSV directions,
then `cancel.py` checks CancelRequest with wrong and correct keys and
reuses the connection. For Krait it finishes with `compat.sh`, which
can also be run separately with the same environment. The reference
mode (`sh tests/clients/run.sh reference`) uses stock pgbench instead.

Krait lacks timestamp columns and CURRENT_TIMESTAMP. The adjusted run
uses text for history.mtime and NULL in place of CURRENT_TIMESTAMP,
with the stock COPY generator, VACUUM and primary key steps. Both
extended and prepared modes run four clients with 200 transactions each
at scale one. Report the adjusted results separately from stock pgbench.
