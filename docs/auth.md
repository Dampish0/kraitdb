# Authentication in rattled

**Without `--hba FILE`, rattled warns at startup and trusts the supplied identity of every connection.** Supplying `--users` alone leaves trust enabled. With an HBA file, the first matching rule decides access. An empty file denies every connection.

Plaintext is the default. [Native TLS 1.3](tls.md) is experimental, pending independent review. With native TLS and a SCRAM verifier the server offers `SCRAM-SHA-256-PLUS` first, using `tls-server-end-point` over the leaf DER. Use `sslmode=verify-full channel_binding=require` in libpq with a P-256 certificate signed with ECDSA/SHA-256. With an Ed25519-signed leaf, the tested libpq 17.11 failed to determine the channel-binding digest. [TLS termination](tls-proxy.md) cannot provide this binding to rattleDB. Database names refer to one cluster catalog. [SQL roles and privileges](roles.md) govern admission and SQL execution.

## Start with SCRAM

Run these commands in Bash from the repository root with a built server. Choose a new users file for the first run. The password prompt disables echo and the file receives only a verifier.

```bash
umask 077
bin=bazel-bin/crates/rattled/rattled
read -r -s -p 'Password for alice: ' password
printf '\n'
printf '%s\n' "$password" | "$bin" --make-verifier alice >> rattledb_users.conf
unset password
cat > rattledb_hba.conf <<'EOF'
# TYPE  DATABASE  USER   ADDRESS       METHOD
host    demo      alice  127.0.0.1/32  scram-sha-256
host    demo      alice  ::1/128       scram-sha-256
EOF
"$bin" --listen 127.0.0.1:5432 --data ./rattledb-data --hba rattledb_hba.conf --users rattledb_users.conf
```

Connect from a second terminal with `psql -h 127.0.0.1 -U alice -d demo -W -c 'SELECT 1'`. The example listener accepts IPv4. The second rule also permits a loopback connection if you bind an IPv6 listener.

Unreadable files, invalid records and duplicate usernames stop startup. After an edit, send SIGHUP or call `pg_reload_conf()` as a superuser: new connections then follow the new files, and established sessions stay. If either file can't be loaded, both keep their previous contents, the log says why, and `pg_reload_conf()` returns false. A user who wasn't in the users file at the start needs a restart, because the server reserves those names before it accepts connections. Record errors include a path and line number. Keep both files under administrator control and protect verifiers like passwords.

## Access rules

Use one record per line. A TCP record has five fields, `host DATABASE USER ADDRESS METHOD`. A `local DATABASE USER METHOD` record omits the address.

- `host` matches either transport. `hostssl` requires TLS and `hostnossl` requires plaintext. `local` never matches. Client certificates and `clientcert` are unsupported.
- Database and user fields accept literal case-sensitive names, `all` and comma lists. Database also accepts `sameuser`, meaning the requested database equals the startup username. An omitted or empty database defaults to that username.
- Address accepts `all` or an IPv4 or IPv6 CIDR, including the prefix length. Families match separately. rattleDB uses the TCP peer unless [trusted PROXY v2](tls-proxy.md#proxy-protocol-v2) supplies the address and TLS status.
- Use double quotes around individual names with spaces, commas or `#`. Double a quote inside a quoted name. Quoted keywords such as `"all"` match literally. Outside quotes, `#` starts a comment. A final backslash joins the following physical line before comment processing.
- Use unquoted type, address and method fields. The supported subset omits include files, regular expressions, DNS names, separate netmasks and method options. An unquoted user selector like `+operators` matches the named role and its direct and indirect members, regardless of INHERIT. Other plain names are literal.

| Method | Effect |
|---|---|
| `trust` | Skip password verification. The login still needs a catalog role, a users-file record or the configured replication identity. |
| `reject` | Deny with `FATAL 28000`. No matching rule also gives `28000` with a separate diagnostic. |
| `scram-sha-256` | Require a SCRAM verifier. Preferred method. |
| `md5` | Challenge an MD5 verifier with a random four-byte salt. Automatically use SCRAM for a SCRAM verifier. |
| `password` | Send a cleartext password request and check against either verifier type. Anyone observing the connection can read the password. |

Failed authentication never falls through to another rule. Wrong passwords, unknown users and incompatible verifiers give `FATAL 28P01` for a completed exchange. Absent or unusable SCRAM credentials get a mock exchange with a per-user salt stable until restart. Missing users under `md5` also negotiate SCRAM. Mixed verifier types and nondefault iteration counts can therefore be visible during negotiation. Use consistent SCRAM settings for all users.

`pg_hba_file_rules` shows the file given to `--hba` as it is now, which after
an edit isn't necessarily what the server has loaded. Only superusers read it
(42501). A line that doesn't parse has its number and `error`, in rattleDB's
words, and NULL elsewhere. Without `--hba` the server trusts every connection
and the view has no rows. A file that can't be read is 58P01. The rules hold
no secrets, and broken lines aren't echoed.

## Client authentication

The CLI uses `PGPASSWORD`. Base backup and WAL streaming use
`RATTLEDB_REPL_PASSWORD`. Both prefer SCRAM-SHA-256-PLUS over native TLS,
binding the proof to the SHA-256 digest of the server leaf certificate.
They support SCRAM-SHA-256 without binding and verify the server signature
before accepting AuthenticationOk. The client accepts 4,096 to 1,000,000
iterations and uses the original password bytes.

The clients answer an HBA `password` challenge only after a successful
CA or fingerprint check. Use `sslmode=verify-full` or `sslmode=pin`.
`verify-ca` and `require` with an explicit `sslrootcert` also permit this
exchange but omit the hostname check. A bare `require` connection cannot
send a cleartext password. See [TLS options](tls.md#rattledb-clients).

## Replication

Superusers and LOGIN roles with REPLICATION may start replication.
The optional --replication-user NAME reserves a legacy sender identity.
It supplies no password and cannot elevate an existing SQL role by name.
The historical name postgres aliases bootstrap role rattledb. For an alias
connection, both names must match the same allowed HBA method. Otherwise
the server rejects the alias, including when a fallback rule allows trust.
The rattledb file verifier takes precedence for both spellings.
Only effective superusers can promote and administer slots through SQL.
Replication connections can manage physical slots with replication commands.

Both `replication=true` and `replication=database` require an explicit
unquoted `replication` database selector in HBA. Ordinary `all` and
`sameuser` rules never grant this access. A quoted `"replication"` matches
only an ordinary database name. Without HBA, anyone can claim postgres,
read all files via backup, or acknowledge synchronous commits.

```text
hostssl replication standby 127.0.0.1/32 scram-sha-256
host all         rattledb,postgres 127.0.0.1/32 scram-sha-256
```

See [replication](replication.md) for client credentials and transport limits.

## Users and limits

The optional UTF-8 users file bootstraps credentials before SQL configuration. Each nonblank, noncomment line contains a username and one verifier separated by whitespace. A leading `#` starts a whole-line comment. Usernames cannot start with `#` or contain whitespace or control characters. To rotate a password, replace the existing line. A file verifier overrides the SQL verifier for the same name. Catalog LOGIN, connection limit, password expiry and CONNECT still apply. The primary reserves each new file name with a durable role OID. If a role created with SQL already has that name, or the name given to `--replication-user`, the server refuses to start; rename or drop that role first, so that a role someone else created (and still administers) never inherits the configured login. This identity starts with PUBLIC rights and no SQL login. The file enables login while configured. Remove the file entry and review the remaining role and grants when retiring the login. See [roles](roles.md) for upgrades and replication. Without a file entry, password methods use the committed SQL verifier. Expiry affects password methods, including SCRAM. The trust method does not check expiry.

- `--make-verifier USER` reads one line from stdin, removes LF or CRLF and prints the complete record. Use 1–999 password bytes without NUL. The generator uses a fresh 16-byte salt and 4096 PBKDF2-HMAC-SHA-256 iterations. Random challenges and salts require `/dev/urandom`. Failure to obtain randomness fails closed.
- The SCRAM field is PostgreSQL's `SCRAM-SHA-256$<iterations>:<salt>$<StoredKey>:<ServerKey>`. You can copy a PostgreSQL `pg_authid.rolpassword` into the second field. Use standard padded base64, a nonempty salt of at most 1024 encoded characters and two 32-byte keys. rattleDB accepts 1–1,000,000 iterations to bound work for cleartext verification.
- Printable ASCII is unchanged by SASLprep. rattleDB also uses raw bytes for ASCII controls and non-ASCII passwords. It performs no Unicode mapping, normalization or prohibition checks. A client or imported verifier that applies SASLprep may therefore disagree for non-ASCII input.
- The legacy MD5 field is `md5` followed by lowercase hexadecimal MD5 of the password bytes followed by the username bytes. A renamed user needs a new MD5 verifier.
- `--authentication-timeout SECONDS` sets one budget for startup and login, from 1 to 600 seconds, default 60. A stalled connection is closed. Each frontend password or SASL response body is capped at 1000 bytes. Invalid authentication framing and malformed SCRAM messages give `08P01`.

## Connection limit

`--max-connections N` sets how many sessions there can be at once, 100 by
default, and it must be more than 3. The last 3 are kept for superusers
(`superuser_reserved_connections`, which is fixed). Past the limit a login
fails after authentication with FATAL `53300`, `sorry, too many clients
already`, and in the reserved slots a role that is no superuser gets `remaining
connection slots are reserved for roles with the SUPERUSER attribute`. A
slot is free again as soon as the session has ended, however it ended.
Cancel requests and replication connections need no slot.

Sockets that have not logged in are counted apart, so they can't use up the
slots of sessions: at most 2 x N wait at once, each on a small stack. When one
more arrives, the one that has waited longest is told `53300` and closed, so
a flood of silent sockets does not keep a real client out.
`--authentication-timeout` closes the rest.

## Settings at login

A client can send settings in the startup packet, either by name
(`application_name`, `TimeZone`) or in `options`, which libpq fills from
`PGOPTIONS`: `-c name=value` or `--name=value`, with a backslash before a
space inside a value. As in PostgreSQL, `options` is applied first, then the
named parameters, both over the settings of the role and database, and
`RESET` returns to them. The other server switches (`-S`, `-d`) are refused
with `42601`.

A setting that `SET` would reject ends the login with a FATAL error, so a
client never runs without a setting it asked for. See
[Settings](settings.md) for the values rattleDB accepts.
