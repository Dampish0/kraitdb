# Container image

`ghcr.io/dampish0/rattledb` holds the statically linked `rattled` server and `rdb` client, the IANA time zone files and nothing else. It is built `FROM scratch` with [packaging/Dockerfile](../packaging/Dockerfile), runs as UID 65532 and keeps its data in the `/var/lib/rattledb` volume.

**The image starts only with access rules.** The default command reads `/etc/rattledb/hba.conf` and `/etc/rattledb/users.conf`, and an unreadable file stops startup. Mount both files read-only. The server never falls back to trusting every connection.

## Run

Give the bootstrap superuser `rattledb` a password and allow it with SCRAM, in Bash. The prompt disables echo and the users file receives only the verifier.

```bash
mkdir -p rattledb-conf && cd rattledb-conf
umask 077
read -r -s -p 'Password for rattledb: ' password; printf '\n'
printf '%s\n' "$password" | docker run --rm -i ghcr.io/dampish0/rattledb:0.3.0-alpha --make-verifier rattledb > users.conf
unset password
cat > hba.conf <<'RULES'
# TYPE  DATABASE  USER      ADDRESS  METHOD
host    all       rattledb  all      scram-sha-256
host    all       postgres  all      scram-sha-256
RULES
chmod 644 users.conf hba.conf
cd ..
docker run -d --name rattledb -p 127.0.0.1:5432:5432 \
    -v "$PWD/rattledb-conf:/etc/rattledb:ro" -v rattledb-data:/var/lib/rattledb \
    ghcr.io/dampish0/rattledb:0.3.0-alpha
```

The files must be readable by UID 65532; `users.conf` contains verifiers, not passwords. `postgres` is an alias of `rattledb` and needs the same rule. Connect with `psql -h 127.0.0.1 -U rattledb -d rattledb`, then create ordinary roles in SQL; see [authentication](auth.md) and [roles](roles.md).

Publish the port beyond loopback only with TLS or a [TLS proxy](tls-proxy.md). Stop with `docker stop`, which sends SIGTERM; the server checkpoints before exit.

## Build

Stage a context directory holding `LICENSE`, `NOTICE`, `rattled`, `rdb`, `zoneinfo/` (a copy of `/usr/share/zoneinfo`), `passwd` and `group` files with the `rattledb` user (65532) and an empty `data/` directory. Then run `docker build -f packaging/Dockerfile -t rattledb CONTEXT`.
