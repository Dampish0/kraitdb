#!/bin/sh
# Use only the reference container's installed clients. The pgbench init
# command replaces the pgbench tables, so use a disposable database.
set -eu
cd "$(dirname "$0")"
case "$1" in
    reference) host=127.0.0.1; port=5432; local_port=${RATTLEDB_REF_PORT:-54371} ;;
    rattledb) host=host.docker.internal; port=${RATTLEDB_PORT:-47351}; local_port=$port ;;
    *) exit 2 ;;
esac
client() {
    program=$1
    shift
    docker exec -i "${RATTLEDB_REF_NAME:-rattledb-ref-proto}" "$program" -U rattledb -h "$host" -p "$port" "$@" rattledb
}
client psql -X < psql.sql
python -B cancel.py "$local_port"
python -B timeouts.py "$local_port"
python -B notify.py "$local_port"
client pgbench -i -s 1
for mode in simple extended prepared; do
    client pgbench -M "$mode" -c 4 -t 200
done
