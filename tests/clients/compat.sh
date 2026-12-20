#!/bin/sh
# Isolate protocol support on an engine without timestamp or CURRENT_TIMESTAMP.
# Use the stock generator, vacuum and primary key steps after substituting text
# for history.mtime. Use NULL for just that value in the transaction script.
set -eu
# Target a disposable kraitd --data cluster, started by the caller.
ref=${KRAIT_REF_NAME:-krait-ref-proto}
port=${KRAIT_PORT:-47351}
client() {
    program=$1
    shift
    docker exec -i "$ref" "$program" -U krait -h host.docker.internal -p "$port" "$@" krait
}
client pgbench -i -I d
client psql -X -v ON_ERROR_STOP=1 <<'SQL'
CREATE TABLE pgbench_accounts(aid int, bid int, abalance int, filler char(84));
CREATE TABLE pgbench_branches(bid int, bbalance int, filler char(88));
CREATE TABLE pgbench_tellers(tid int, bid int, tbalance int, filler char(84));
CREATE TABLE pgbench_history(tid int, bid int, aid int, delta int, mtime text, filler char(22));
SQL
client pgbench -i -I gvp
for mode in extended prepared; do
    docker exec "$ref" pgbench --show-script=tpcb-like 2>&1 |
        sed 's/CURRENT_TIMESTAMP/NULL/' |
        client pgbench -M "$mode" -t 200 -c 4 -f -
done
