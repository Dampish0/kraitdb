#!/bin/sh
# Start or stop the reference PostgreSQL 17 that the expected outputs are
# recorded from: C collation, UTF-8, trust auth, user and database "rattledb".
#
#   ./reference.sh start    # listens on 127.0.0.1:${RATTLEDB_REF_PORT:-54317}
#   ./reference.sh stop     # stops it; --rm removes the container
#
# Uses the local postgres:17-alpine image (it does not pull one).
set -eu
NAME=${RATTLEDB_REF_NAME:-rattledb-ref}
PORT=${RATTLEDB_REF_PORT:-54317}
IMAGE=postgres:17-alpine

case "${1:-}" in
start)
    docker image inspect "$IMAGE" >/dev/null 2>&1 || {
        echo "image $IMAGE is not present locally" >&2; exit 1; }
    docker run --rm -d --pull=never --name "$NAME" -p "127.0.0.1:$PORT:5432" \
        -e POSTGRES_HOST_AUTH_METHOD=trust -e POSTGRES_USER=rattledb -e POSTGRES_DB=rattledb \
        -e POSTGRES_INITDB_ARGS="--locale=C --encoding=UTF8" \
        "$IMAGE" >/dev/null
    # Wait for the real server on TCP (the entrypoint's temporary init server
    # only listens on a Unix socket).
    i=0
    until docker exec "$NAME" pg_isready -q -h 127.0.0.1 -U rattledb 2>/dev/null; do
        i=$((i + 1))
        [ "$i" -lt 60 ] || { echo "reference server did not start" >&2; exit 1; }
        sleep 1
    done
    echo "reference PostgreSQL ready on 127.0.0.1:$PORT (container $NAME)"
    ;;
stop)
    docker stop "$NAME" >/dev/null && echo "stopped and removed $NAME"
    ;;
*)
    echo "usage: $0 start|stop" >&2; exit 2
    ;;
esac
