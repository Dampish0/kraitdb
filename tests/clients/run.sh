#!/bin/sh
# Use only the reference container's installed clients. The pgbench init
# command replaces the pgbench tables, so use a disposable database.
set -eu
cd "$(dirname "$0")"
case "$1" in
    reference) host=127.0.0.1; port=5432; local_port=${KRAIT_REF_PORT:-54371} ;;
    krait) host=host.docker.internal; port=${KRAIT_PORT:-47351}; local_port=$port ;;
    *) exit 2 ;;
esac
client() {
    program=$1
    shift
    docker exec -i "${KRAIT_REF_NAME:-krait-ref-proto}" "$program" -U krait -h "$host" -p "$port" "$@" krait
}
client psql -X < psql.sql
python -B cancel.py "$local_port"
# The durable server lacks timestamp columns. Use the adjusted script.
if [ "$1" = krait ]; then exec sh compat.sh; fi
client pgbench -i
client pgbench -M extended -t 200 -c 4
client pgbench -M prepared -t 200 -c 4
