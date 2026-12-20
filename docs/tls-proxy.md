# TLS in front of Krait

[Native TLS 1.3](tls.md) is experimental, pending independent review.
When terminating TLS at a proxy, keep the hop to kraitd on loopback or
an isolated network. The original HAProxy and PgBouncer measurements
below used plaintext backend connections without PROXY headers.

## Which proxy

| | HAProxy 3.4 LTS | PgBouncer 1.26.2 or later |
|---|---|---|
| Clients | PostgreSQL 17+ libpq with `sslnegotiation=direct` | Any client: classic `SSLRequest` and direct TLS |
| Authentication | End to end: SCRAM runs between the client and Krait | Terminated: PgBouncer checks the password, then logs in to Krait |
| Pooling | No | Yes (session mode tested) |
| Recommended for | New deployments with modern clients | Older clients, or when you need pooling |

**Use HAProxy when your clients run libpq 17 or later.** It forwards the
PostgreSQL protocol unchanged after the TLS handshake, so Krait still checks
every password and enforces every role, and a compromised proxy never sees a
password. **Use PgBouncer** when clients cannot use direct TLS or when you want
connection pooling. It must hold a copy of each user's SCRAM verifier.

Not recommended: Envoy's `postgres_proxy` filter is documented as experimental.
stunnel and nginx `stream` add nothing over HAProxy here.

Use PgBouncer 1.26.2 or later. Version 1.26.2 fixed ten security
vulnerabilities, and direct TLS needs 1.25 or later.

### Limits of any terminating proxy

- **No channel binding.** TLS ends at the proxy, so Krait cannot offer
  `SCRAM-SHA-256-PLUS`. A client with `channel_binding=require` fails with
  "server did not offer an authentication method that supports channel binding".
  This is expected.
- By default Krait sees the proxy address. Restrict HBA to that address
  unless the proxy supplies a trusted source address as described below.

## PROXY protocol v2

Set `--proxy-protocol-from 127.0.0.1/32,::1/128` on kraitd and add
`send-proxy-v2-ssl` to the HAProxy backend server line. Only list addresses
controlled exclusively by trusted proxies. Anyone reaching the backend from
a listed address can assert any source IP and claim TLS. Firewall the backend
and avoid shared loopback listeners on multi-user hosts.

Listed peers must send a binary PROXY STREAM header with IPv4 or IPv6
addresses before any PostgreSQL or TLS bytes. Other peers must omit it.
Krait rejects LOCAL, datagrams, malformed lengths, duplicate SSL TLVs,
CRC32C TLVs and bodies over 4096 bytes. The header deadline is five seconds.
HBA and `pg_stat_activity` use the forwarded source. The SSL client flag
in `PP2_TYPE_SSL` enables `hostssl` and `pg_stat_ssl.ssl` for the forwarded
session. Protocol and cipher stay NULL unless Krait negotiated TLS itself.
No client certificate or SCRAM channel binding is inferred. The PROXY v2
path was exercised with synthetic headers, separately from the proxy results.

## HAProxy

`haproxy.cfg`:

```haproxy
global
    log stdout format raw local0 info
    ssl-default-bind-options ssl-min-ver TLSv1.3
    ssl-default-bind-ciphersuites TLS_AES_128_GCM_SHA256:TLS_AES_256_GCM_SHA384:TLS_CHACHA20_POLY1305_SHA256
    ssl-default-bind-curves X25519MLKEM768:X25519:P-256

defaults
    mode tcp
    log global
    log-format "%ci:%cp %ft %b/%s %Tw/%Tc/%Tt %B %ts tls=%[ssl_fc_protocol] cipher=%[ssl_fc_cipher] group=%[ssl_fc_curve] alpn=%[ssl_fc_alpn]"
    timeout connect 5s
    timeout client 1h
    timeout server 1h

frontend krait_tls
    bind :6432 ssl crt /certs/haproxy.pem alpn postgresql
    tcp-request inspect-delay 5s
    tcp-request content reject unless { ssl_fc_alpn -i postgresql }
    default_backend krait

backend krait
    option tcp-check
    server krait1 127.0.0.1:5432 check inter 2s
```

- `haproxy.pem` holds the certificate chain followed by its private key.
- PostgreSQL 17 requires the `postgresql` ALPN protocol for direct TLS.
  The `tcp-request` rule closes any TLS session without it before a byte reaches
  Krait. Advertising `alpn postgresql` alone does not enforce it.
- `X25519MLKEM768` is a hybrid post-quantum key exchange. libpq 17 built with
  OpenSSL 3.5 offers it by default, and it was negotiated in the tests below.
  Clients without it fall back to X25519 or P-256.
- HAProxy cannot answer the classic `SSLRequest` handshake. A client without
  `sslnegotiation=direct` gets "server closed the connection unexpectedly".

Connect with:

```bash
psql "host=db.example.com port=6432 user=alice dbname=alice sslmode=verify-full sslrootcert=ca.pem sslnegotiation=direct"
```

## PgBouncer

`pgbouncer.ini`:

```ini
[databases]
* = host=127.0.0.1 port=5432

[pgbouncer]
listen_addr = 0.0.0.0
listen_port = 6433
auth_type = scram-sha-256
auth_file = /etc/pgbouncer/userlist.txt
pool_mode = session
max_client_conn = 200
default_pool_size = 20
ignore_startup_parameters = extra_float_digits
client_tls_sslmode = require
client_tls_protocols = tlsv1.3
client_tls_cert_file = /etc/pgbouncer/server.pem
client_tls_key_file = /etc/pgbouncer/server.key.pem
```

Build `userlist.txt` from the same verifiers kraitd uses, so PgBouncer and Krait
agree on salt and iteration count. PgBouncer then reuses the client's SCRAM keys
to log in to Krait, and no plaintext password is stored anywhere:

```bash
while read -r user verifier; do printf '"%s" "%s"\n' "$user" "$verifier"; done \
  < krait_users.conf > userlist.txt
chmod 600 userlist.txt
```

Connect with either handshake:

```bash
psql "host=db.example.com port=6433 user=alice dbname=alice sslmode=verify-full sslrootcert=ca.pem"
psql "host=db.example.com port=6433 user=alice dbname=alice sslmode=verify-full sslrootcert=ca.pem sslnegotiation=direct"
```

Transaction pooling was not tested. Krait's session state (prepared statements,
`SET`, temporary tables) needs session mode unless the application avoids it.

## Kraitd behind the proxy

Bind kraitd to loopback when the proxy runs on the same host, and allow only the
proxy in HBA. The tests ran the proxies in Docker, so kraitd listened on all
interfaces there. This loopback layout is the production equivalent:

```text
# TYPE  DATABASE  USER  ADDRESS       METHOD
host    all       all   127.0.0.1/32  scram-sha-256
```

```bash
kraitd --listen 127.0.0.1:5432 --data ./krait-data --hba krait_hba.conf --users krait_users.conf
```

## Test results

Tested on 2026-12-20 with HAProxy 3.4.10 (OpenSSL 3.5.10), PgBouncer 1.26.2
(OpenSSL 3.5.10), and PostgreSQL 17.11 clients (OpenSSL 3.5.7). The certificate
was ECDSA P-256 from a private CA.

| Check | HAProxy | PgBouncer |
|---|---|---|
| Direct TLS, `verify-full` | TLS 1.3, `TLS_AES_128_GCM_SHA256`, ALPN `postgresql`, group `X25519MLKEM768` | TLS 1.3, `TLS_AES_256_GCM_SHA384`, ALPN `postgresql` |
| Classic `SSLRequest` | Not supported (connection closed) | Works |
| TLS 1.2 client | Refused (`protocol version` alert) | Not tested |
| TLS without ALPN | Closed before reaching Krait | Not tested |
| Wrong host name | Refused by `verify-full` | Not tested |
| Plaintext client | Not applicable (TLS-only port) | Refused: `FATAL: SSL required` |
| Wrong password | Refused by Krait: `28P01` | Not tested |
| `channel_binding=require` | Fails, as expected | Not tested |

Throughput, from `pgbench` in a container on the same machine as kraitd, under
heavy background build load. Expect ±10% noise between runs.

| Workload | Direct | HAProxy | PgBouncer |
|---|---:|---:|---:|
| Select-only, 8 persistent connections (TPS) | 4,301–4,598 | 3,234–4,530 | 4,088–4,841 |
| New connection per `SELECT 1`, 8 clients (TPS) | 18–225, median 172 | 190–192 | 167–182 |

With persistent connections, TLS through either proxy has no overhead that
stands out from the noise. With a new connection per query, both proxies stayed
within the range of direct plaintext connections, whose path through Docker's
host gateway was the noisiest. PostgreSQL 17 reached 221–237 connections per
second on the same setup without TLS.

Before kraitd set `TCP_NODELAY` on client sockets, every login waited about
40 ms for a delayed ACK. Every path then managed only about 70 connections per
second.
