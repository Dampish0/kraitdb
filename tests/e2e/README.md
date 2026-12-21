# End-to-end tests

These tests run SQL against a live server over the PostgreSQL wire protocol and compare what comes back (column names and type OIDs, rows, command tags, SQLSTATEs, error messages and positions, notices) with the expected output recorded from **real PostgreSQL 17**. That makes "matches PostgreSQL" something we measure. The tests need Python 3.8+ and use only the standard library.

| File | What it is |
|---|---|
| `pgclient.py` | A minimal protocol v3 client: startup, trust auth, and the simple query protocol. It's strict about framing and has a timeout on every read. |
| `run.py` | The runner: `--record` writes `cases/NAME.out`, and `--check` diffs against those files. |
| `cases/*.sql` | The test cases, grouped by topic and covering the SQL subset in `docs/milestones/`. |
| `cases/*.out` | The expected output, recorded from PostgreSQL 17. Don't edit these by hand. |
| `protocol.py` | Compares 117 extended protocol and COPY transcripts with PostgreSQL 17. |
| `reference.sh` | Starts and stops the reference PostgreSQL in Docker. |

## Check rattleDB

Start the durable server in WSL with a fresh test directory. The cases create and drop tables. Keep the directory separate from application data.

```sh
bazel-bin/crates/rattled/rattled --listen 127.0.0.1:47361 --data ./e2e-data
```

rattleDB runs inside WSL. A Windows-side Python reaches a WSL-side listener on `127.0.0.1` through WSL's localhost forwarding. This was tested on 2026-12-20 under the default NAT networking: it works for listeners bound to `127.0.0.1` and to `0.0.0.0`. Use `127.0.0.1` rather than `localhost`, which may resolve to `::1`.

```sh
# from rattledb/tests/e2e, with rattled listening on PORT inside WSL
python run.py --check --server 127.0.0.1:PORT                 # every case
python -B protocol.py --port PORT                           # or set RATTLEDB_PORT
python run.py --check --server 127.0.0.1:PORT where_null casts # some cases
python run.py --check --server 127.0.0.1:PORT --loose          # errors: SQLSTATE only
```

The transcript test drops and recreates proto_data on the running server. See [client checks](../clients/README.md) for the durable server setup, psql and pgbench.

On Windows, use `python` (Python 3.13 at `C:\Python313`) or `py`. The WSL distro has `python3` too. It can't see Windows paths, though, so copy this folder into WSL first if you want to run the tests from there.

`--check` prints a unified diff for each failing statement and a summary, and exits non-zero on any failure. It first checks the startup handshake: ParameterStatus must include `server_version`, `server_encoding=UTF8`, `client_encoding=UTF8`, `DateStyle`, `integer_datetimes=on` and `standard_conforming_strings=on`, and the server must send BackendKeyData and `ReadyForQuery('I')`. `-v` lists every ParameterStatus the server sent.

The runner detects the kind of server from `version()`: a string containing `rattleDB`, or a failing call, means rattleDB. To skip detection, pass `--target rattledb` or `--target postgres`.

## Record the expected output

The expected output must come from PostgreSQL 17 with the "C" collation, because M1 orders text by bytes.

```sh
./reference.sh start                                   # 127.0.0.1:54317, local postgres:17-alpine image
python run.py --record --server 127.0.0.1:54317        # writes cases/*.out
python run.py --check  --server 127.0.0.1:54317        # must pass: proves the output is deterministic
./reference.sh stop                                    # stops and removes the container
```

`--record` refuses to record from rattleDB unless you pass `--force`.

## Writing cases

- Each statement ends with `;` at the end of a line and goes out as its own Query message. A statement can span several lines.
- Lines starting with `--` outside a statement are comments.
- Each case file runs on a fresh connection.
- Use your own table prefix (`ord_`, `agg_`, ...) in each file, so that files are independent.
- Every query that returns more than one row needs an `ORDER BY` that makes the order total. Add a tie-breaker key if needed.
- Start each file by dropping its tables under `-- setup`, and end it by dropping them again.
- Keep to M1's scope.
- After editing a case, re-record it from PostgreSQL. The `.out` headers carry line numbers, but `--check` ignores them, so a comment-only edit doesn't need a re-record.

The runner understands these directives, each written as a whole line:

| Directive | Meaning |
|---|---|
| `-- multi` ... `-- end` | Sends the lines in between verbatim as **one** Query message, which can hold several statements. An empty block sends the empty string. |
| `-- setup` | Runs the next statement without recording or comparing its output; only an ERROR fails it. Use it for the `DROP TABLE IF EXISTS` that starts a file, whose NOTICE depends on what earlier runs left behind. |
| `-- expect: ERROR XXXXX` | The next statement must fail with SQLSTATE `XXXXX`, and nothing else about it is compared. Use this **only** where M1.md says rattleDB deliberately differs from PostgreSQL, such as unsupported types or nesting deeper than 200 levels. The runner doesn't send these statements to PostgreSQL: PostgreSQL would accept them, and its state would then drift away from rattleDB's. All of them live in `cases/m1_deviations.sql`. |

## Output format

Each statement in a `.out` file is one block:

```
=== #12 (line 30)
SELECT id, name FROM t ORDER BY id;
--
columns: id (int4 23) | name (text 25)
row: 1 | alice
row: 2 | NULL
tag: SELECT 2
```

Other result lines are `empty query`, `notice: NOTICE 00000 <message>` and `ERROR <SQLSTATE> <message> [position N]`. The position is the 1-based character offset that PostgreSQL sends.

A value is printed bare when that is unambiguous. Otherwise it is printed as a JSON string, for example `""`, `"NULL"`, `"a|b"`, `"multi\nline"` or `" padded "`. SQL NULL is printed as a bare `NULL`.

A statement that fails shows only its error, which is what clients show. PostgreSQL sometimes sends a RowDescription before the ErrorResponse (for `LIMIT -1`, for example). That detail isn't compared.

A multi block lists each statement's result in order. After an error, the block ends.
