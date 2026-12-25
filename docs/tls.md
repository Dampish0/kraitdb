# Native TLS 1.3

**Experimental, pending independent review.** Keep native TLS disabled for
production. The [crypto review notes](crypto.md) describe the limits of
Rattle's proofs. In particular there is no generated-code timing guarantee.

## Listener

Plaintext remains the default. To enable the experimental listener, set
both files and use HBA to require encryption. For example, on a test host
with an existing SCRAM verifier for alice, use these rules.

```text
hostssl   all alice 127.0.0.1/32 scram-sha-256
hostnossl all all   all          reject
```

```sh
rattled --data data --hba hba --users users --tls-cert chain.pem --tls-key server.key
psql "host=localhost hostaddr=127.0.0.1 user=alice sslmode=verify-full sslrootcert=ca.pem channel_binding=require"
```

* Supply an ordered PEM chain, leaf first, and a matching unencrypted
  PKCS#8 private key or named-curve P-256 SEC1 key. Use a regular key file
  with mode 0600 or stricter. A root-owned key can also use 0640 to grant
  read access to the server group. Startup and reload check the opened
  file and wipe the fixed-size key buffer after use. The key limit is
  4096 bytes. A missing file, malformed chain or mismatched key fails startup.
  The operator must check chain order, issuer trust and validity before deployment.
* Replace both files, then send SIGHUP or call `pg_reload_conf()`. rattleDB loads the pair before swapping
  the shared identity. Failed reloads retain the old identity. Established
  sessions keep their original binding. The same signal loads the
  [access rules and the users file](auth.md) again.
* `--ssl on` requires both files. `--ssl off` requires neither.
  `--ssl-min-protocol-version TLSv1.3` accepts this one value.
  `--ssl-ciphers` takes a colon-separated ordered subset of the names below.
  A client listing ChaCha first gets ChaCha if enabled.
* `SHOW ssl` reports listener configuration. `SHOW ssl_ciphers` and
  `SHOW ssl_min_protocol_version` report policy. `SELECT ssl_is_used()`
  and `pg_stat_ssl` report the current connection. Like `pg_stat_activity`,
  the view covers only this session. [PROXY v2](tls-proxy.md#proxy-protocol-v2)
  can supply TLS status and the original source address.
* SSLRequest returns S with an identity and N otherwise. GSSENCRequest gets N.
  Direct TLS requires ALPN `postgresql`. Encrypted cancel connections use
  the same negotiation. TLS alone leaves plaintext startup available, so
  use [hostssl rules](auth.md) for all protected roles and replication.

Use a P-256 leaf signed with ECDSA/SHA-256 for libpq channel binding.
The tested libpq 17.11 reported `could not find digest for NID UNDEF`
with an Ed25519-signed leaf. Ed25519 worked with rattleDB's client and
with libpq using `channel_binding=disable`.

## rattleDB clients

```sh
rdb 127.0.0.1:5432 --host db.example.org --sslmode verify-full --sslrootcert ca.pem -U reader -d demo -c 'select ssl_is_used()'
rattled basebackup --from '127.0.0.1:5432 host=db.example.org sslmode=verify-full sslrootcert=ca.pem' --data standby
```

The simple-query CLI prints tab-separated values and reads `PGPASSWORD`
for password authentication. Both clients support trust, SCRAM-SHA-256
and SCRAM-SHA-256-PLUS. They prefer PLUS when TLS and the server support
it. They refuse cleartext password challenges on plaintext and unverified
TLS connections. Prefer `verify-full` or `pin` to identify a specific server.
[Replication](replication.md) accepts the same connection string for
`--from` and `--standby-of`. Use a numeric TCP target with an optional
`host` override for the DNS identity. Options are space-separated, with
no escaping inside values. Bare addresses default to `disable`. A TLS
refusal or verification failure never retries in plaintext.

| sslmode | Server authentication |
|---|---|
| require | Encryption only if sslrootcert is omitted. With sslrootcert apply verify-ca. |
| verify-ca | Verify the ordered chain against the configured sslrootcert PEM. |
| verify-full | Also match the DNS or IP subjectAltName. No common-name fallback. |
| pin | Require the 64-hex-digit SHA-256 leaf DER fingerprint via sslpin. Reject sslrootcert. No expiry or name checks. |

The CLI uses `--sslpin` and `--sslrootcert`. Both peers support Ed25519
and ECDSA P-256 with SHA-256, with X25519 then P-256 for key exchange.
An explicitly supplied missing or unreadable CA file fails the connection.
Parse each root once, skipping unsupported certificates such as RSA in a
mixed bundle. The PEM framing must be valid and at least one supported v3
CA must remain. Verification checks issuer
names by exact DER, signatures, validity, basicConstraints, path length,
keyUsage and serverAuth EKU when present. DNS wildcards match only a full
leftmost label. Chains are limited to 16 entries. No path discovery,
revocation checking, policy processing, name constraints or IDNA conversion.
Unsupported critical extensions fail closed. No client certificates, RSA,
hybrid group, session resumption, early data, renegotiation or TLS 1.2.

## Records and checks

The server batches SQL and COPY output, sealing up to 16 KiB per record
directly in the wire buffer. The receive buffer is authenticated and decrypted
in place before Read copies bytes into the protocol decoder. Replication and
other Write callers stage immutable input in a reusable record buffer.
Each direction has an independent sequence number. KeyUpdate refreshes
secrets before the 2^24 record ceiling. Authentication failures use
bad_record_mac. The AEAD checks the tag before releasing any plaintext.
ClientHello, including its four-byte header, is limited to 64 KiB. Only a
client receiving Certificate allows up to 1,100,000 bytes. A compatibility
ChangeCipherSpec cannot interrupt a fragmented handshake message.

In the WSL build copy with TEST_TMPDIR set to a private scratch directory
and RATTLEDB_PORT set to a free assigned listener, run `bash tests/tls/keys.sh`
then `python3 tests/tls/run.py`. The test keys stay under TEST_TMPDIR.
For e2e, protocol and cancel set RATTLEDB_TEST_TLS_CA to the generated P256/ca.pem.
For replication converge use RATTLEDB_REPL_TEST_CA instead. The TLS crate tests
include the [RFC 8448 section 3](https://www.rfc-editor.org/rfc/rfc8448#section-3)
transcript, treating RSA as opaque, and 100,000 random or mutated inputs.

## Measurements

The optimized crypto probe on WSL gave the following seal rates over
16 KiB buffers. This is the default server preference order.

| Cipher | MiB/s |
|---|---:|
| TLS_CHACHA20_POLY1305_SHA256 | 1148 |
| TLS_AES_128_GCM_SHA256 | 342 |
| TLS_AES_256_GCM_SHA384 | 284 |

### SQL throughput

Measured 2026-12-20 with the PostgreSQL 17.11 Alpine tools inside the
reference container, going through host.docker.internal for all runs.
Both servers used the same P-256 chain. rattleDB negotiated ChaCha20 and
PostgreSQL negotiated AES-256-GCM. The database was initialized by
`pgbench -i -s 1`. COPY is the median of three psql timings on one
connection for `COPY pgbench_accounts TO STDOUT` (9,488,895 bytes,
output redirected to /dev/null). The select-only run used
`pgbench -n -S -c 4 -j 2 -T 10`, simple queries, excluding setup.

| Target | COPY ms | MiB/s | Transactions | TPS | Mean ms | Setup ms |
|---|---:|---:|---:|---:|---:|---:|
| rattleDB plaintext | 711.894 | 12.71 | 55,124 | 5,515 | 0.725 | 6.044 |
| rattleDB TLS | 742.010 | 12.20 | 58,983 | 6,007 | 0.666 | 181.675 |
| PostgreSQL TLS | 514.753 | 17.58 | 34,098 | 3,415 | 1.171 | 17.446 |

Zero failed transactions. rattleDB TLS COPY throughput was 4.1% below
plaintext and 30.6% below PostgreSQL TLS. Select throughput was 8.9%
above plaintext and 75.9% above PostgreSQL TLS. These are short, noisy
runs on a shared host. An earlier run before in-place SQL batching
gave 11.34 / 17.66 / 14.25 MiB/s and 5,256 / 5,166 / 4,703 TPS in
the same order. The sign of the select difference changed. This does
not establish a TLS speedup.

### Interoperability and remaining coverage

* libpq 17.11 passed require, verify-full, direct negotiation and
  channel_binding=require with P-256. Full pg_dump and schema-only
  pg_dump passed. A filtered dump with `-t` encountered a separate SQL
  syntax error at `OPERATOR(pg_catalog.=) ANY`.
* WSL OpenSSL 3.0.13 s_client passed all six group and cipher pairs,
  a P-384-first retry and a requested KeyUpdate followed by startup.
  The cached Alpine image lacked the openssl command.
* Both transports passed 7,170 statements in 84 e2e files, 117 protocol
  transcripts and cancellation. Physical backup and convergence passed
  with verify-full. No baseline regression passes were lost.
* Live tests include malformed startup, missing direct ALPN, TLS 1.2,
  unsupported groups and ciphers, truncated and oversized records,
  tampering, invalid message order, name and trust failures, pinning,
  expiry, reload and PROXY status. Bad Finished is a unit test.
  The tests do not exhaust handshake states, RFC traces or X.509 profiles.
  The record limit is checked in unit tests without a live 2^24-record run.
