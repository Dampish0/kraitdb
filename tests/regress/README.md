# SQL regression corpus

Run with Python 3.10+ and the standard library from this directory. Use a disposable database named `rattledb` with trust authentication for user `rattledb`. The cases own their `rg_` objects and drop them. Each file opens a new connection with TimeZone UTC. Start clean after an interrupted run.

```sh
python -B run.py --check --server 127.0.0.1:54351
python -B run.py --check --server 127.0.0.1:47351 --manage-rattled --jsonl rattledb.jsonl
python -B rank.py rattledb.jsonl
```

Append case stems such as `join copy` for a subset. See [the measured report](../../docs/compat.md) for the build, reference container and cleanup commands. Use `--record` only with the reference PostgreSQL 17 image. Exact version banners and defaults are part of the recording. A stale SQL transcript requires re-recording.

## Running and extending cases

The [e2e parser and renderer](../e2e/run.py) and [wire client](../e2e/pgclient.py) handle simple queries. Use one statement per block, terminated with a semicolon at the end of a line. Keep embedded function bodies on one line. Avoid e2e exceptions, setup directives and multi-query blocks. Every statement counts here.

- `-- feature NAME` labels following statements for gap analysis.
- `-- stdin "1\tvalue\n"` supplies a JSON string for the next COPY FROM STDIN. COPY TO STDOUT compares the combined UTF-8 data across frame boundaries.
- Order multirow output explicitly. Project names for catalog identifiers and cast user-defined types to text. Add stable built-in type names to TYPES when needed. Unmapped types render as `?`.
- psql cases adapt the local 17.11 client's hidden queries to filter on the fixture and resolve names. Other client files are representative SQL probes.

Each check compares columns, type names, text rows, notices, command tags, errors with positions, and transaction status. An exact transcript passes. An unmatched 0A000 or a 42601 on SQL PostgreSQL accepted is unsupported. Other SQLSTATE differences, including success on one side, count as error. Remaining differences and lost connections count as fail. Check exits 1 on any miss. JSON lines include the first lines, both SQLSTATEs, SQL and the full actual response on misses. The ranker encodes the baseline attribution. Review labels and dependent failures when the engine or fixtures change.

`--manage-rattled` runs the binary in the WSL build copy named by `RATTLEDB_BUILD_DIR` (default `~/src/rattledb-regress`). The default five-second statement deadline includes the full socket exchange. Use `--timeout` to change it. After a lost connection the runner continues on a fresh session without replaying writes. Session state and open transactions may be lost. In external-server mode the caller supervises the process. The optional `--manage-rattled` mode starts the proved binary on the requested port, restarts it after connection failures and stops it on exit. Each run uses a fresh directory under `$RATTLEDB_BUILD_DIR/test-tmp/regress-PORT-TIMESTAMP` in WSL. Use it only in an isolated environment with that port free. The server trusts incoming connections. The data directory remains for recovery or explicit cleanup.

## Files

Each SQL file has a PostgreSQL transcript beside it. Counts include expected errors.

### Clients

- [django.sql](sql/clients/django.sql) · [django.out](sql/clients/django.out) · 20 statements
- [jdbc.sql](sql/clients/jdbc.sql) · [jdbc.out](sql/clients/jdbc.out) · 18 statements
- [node_pg.sql](sql/clients/node_pg.sql) · [node_pg.out](sql/clients/node_pg.out) · 20 statements
- [pgbench.sql](sql/clients/pgbench.sql) · [pgbench.out](sql/clients/pgbench.out) · 22 statements
- [psql.sql](sql/clients/psql.sql) · [psql.out](sql/clients/psql.out) · 13 statements
- [psycopg.sql](sql/clients/psycopg.sql) · [psycopg.out](sql/clients/psycopg.out) · 20 statements
- [sqlalchemy.sql](sql/clients/sqlalchemy.sql) · [sqlalchemy.out](sql/clients/sqlalchemy.out) · 23 statements

### Ddl

- [alter_table.sql](sql/ddl/alter_table.sql) · [alter_table.out](sql/ddl/alter_table.out) · 45 statements
- [constraints.sql](sql/ddl/constraints.sql) · [constraints.out](sql/ddl/constraints.out) · 65 statements
- [create_index.sql](sql/ddl/create_index.sql) · [create_index.out](sql/ddl/create_index.out) · 35 statements
- [create_table.sql](sql/ddl/create_table.sql) · [create_table.out](sql/ddl/create_table.out) · 47 statements
- [create_view.sql](sql/ddl/create_view.sql) · [create_view.out](sql/ddl/create_view.out) · 32 statements
- [plpgsql.sql](sql/ddl/plpgsql.sql) · [plpgsql.out](sql/ddl/plpgsql.out) · 29 statements
- [prepare.sql](sql/ddl/prepare.sql) · [prepare.out](sql/ddl/prepare.out) · 45 statements
- [sequence.sql](sql/ddl/sequence.sql) · [sequence.out](sql/ddl/sequence.out) · 65 statements
- [triggers.sql](sql/ddl/triggers.sql) · [triggers.out](sql/ddl/triggers.out) · 28 statements

### Queries

- [aggregates.sql](sql/queries/aggregates.sql) · [aggregates.out](sql/queries/aggregates.out) · 100 statements
- [case.sql](sql/queries/case.sql) · [case.out](sql/queries/case.out) · 63 statements
- [delete.sql](sql/queries/delete.sql) · [delete.out](sql/queries/delete.out) · 52 statements
- [insert.sql](sql/queries/insert.sql) · [insert.out](sql/queries/insert.out) · 40 statements
- [insert_conflict.sql](sql/queries/insert_conflict.sql) · [insert_conflict.out](sql/queries/insert_conflict.out) · 45 statements
- [join.sql](sql/queries/join.sql) · [join.out](sql/queries/join.out) · 59 statements
- [limit.sql](sql/queries/limit.sql) · [limit.out](sql/queries/limit.out) · 51 statements
- [returning.sql](sql/queries/returning.sql) · [returning.out](sql/queries/returning.out) · 39 statements
- [select.sql](sql/queries/select.sql) · [select.out](sql/queries/select.out) · 67 statements
- [select_distinct.sql](sql/queries/select_distinct.sql) · [select_distinct.out](sql/queries/select_distinct.out) · 50 statements
- [select_having.sql](sql/queries/select_having.sql) · [select_having.out](sql/queries/select_having.out) · 59 statements
- [select_implicit.sql](sql/queries/select_implicit.sql) · [select_implicit.out](sql/queries/select_implicit.out) · 44 statements
- [subselect.sql](sql/queries/subselect.sql) · [subselect.out](sql/queries/subselect.out) · 61 statements
- [union.sql](sql/queries/union.sql) · [union.out](sql/queries/union.out) · 75 statements
- [update.sql](sql/queries/update.sql) · [update.out](sql/queries/update.out) · 53 statements
- [window.sql](sql/queries/window.sql) · [window.out](sql/queries/window.out) · 61 statements
- [with.sql](sql/queries/with.sql) · [with.out](sql/queries/with.out) · 43 statements

### Session

- [casts.sql](sql/session/casts.sql) · [casts.out](sql/session/casts.out) · 91 statements
- [copy.sql](sql/session/copy.sql) · [copy.out](sql/session/copy.out) · 40 statements
- [information_schema.sql](sql/session/information_schema.sql) · [information_schema.out](sql/session/information_schema.out) · 20 statements
- [isolation.sql](sql/session/isolation.sql) · [isolation.out](sql/session/isolation.out) · 59 statements
- [math.sql](sql/session/math.sql) · [math.out](sql/session/math.out) · 117 statements
- [patterns.sql](sql/session/patterns.sql) · [patterns.out](sql/session/patterns.out) · 82 statements
- [pg_catalog.sql](sql/session/pg_catalog.sql) · [pg_catalog.out](sql/session/pg_catalog.out) · 29 statements
- [savepoints.sql](sql/session/savepoints.sql) · [savepoints.out](sql/session/savepoints.out) · 60 statements
- [settings.sql](sql/session/settings.sql) · [settings.out](sql/session/settings.out) · 83 statements
- [strings.sql](sql/session/strings.sql) · [strings.out](sql/session/strings.out) · 42 statements
- [text_functions.sql](sql/session/text_functions.sql) · [text_functions.out](sql/session/text_functions.out) · 125 statements
- [transactions.sql](sql/session/transactions.sql) · [transactions.out](sql/session/transactions.out) · 96 statements

### Types

- [arrays.sql](sql/types/arrays.sql) · [arrays.out](sql/types/arrays.out) · 89 statements
- [boolean.sql](sql/types/boolean.sql) · [boolean.out](sql/types/boolean.out) · 82 statements
- [bytea.sql](sql/types/bytea.sql) · [bytea.out](sql/types/bytea.out) · 64 statements
- [char.sql](sql/types/char.sql) · [char.out](sql/types/char.out) · 77 statements
- [date.sql](sql/types/date.sql) · [date.out](sql/types/date.out) · 68 statements
- [domain.sql](sql/types/domain.sql) · [domain.out](sql/types/domain.out) · 28 statements
- [enum.sql](sql/types/enum.sql) · [enum.out](sql/types/enum.out) · 36 statements
- [float4.sql](sql/types/float4.sql) · [float4.out](sql/types/float4.out) · 81 statements
- [float8.sql](sql/types/float8.sql) · [float8.out](sql/types/float8.out) · 81 statements
- [int2.sql](sql/types/int2.sql) · [int2.out](sql/types/int2.out) · 82 statements
- [int4.sql](sql/types/int4.sql) · [int4.out](sql/types/int4.out) · 82 statements
- [int8.sql](sql/types/int8.sql) · [int8.out](sql/types/int8.out) · 82 statements
- [interval.sql](sql/types/interval.sql) · [interval.out](sql/types/interval.out) · 64 statements
- [json.sql](sql/types/json.sql) · [json.out](sql/types/json.out) · 61 statements
- [jsonb.sql](sql/types/jsonb.sql) · [jsonb.out](sql/types/jsonb.out) · 81 statements
- [numeric.sql](sql/types/numeric.sql) · [numeric.out](sql/types/numeric.out) · 86 statements
- [range.sql](sql/types/range.sql) · [range.out](sql/types/range.out) · 67 statements
- [text.sql](sql/types/text.sql) · [text.out](sql/types/text.out) · 73 statements
- [time.sql](sql/types/time.sql) · [time.out](sql/types/time.out) · 59 statements
- [timestamp.sql](sql/types/timestamp.sql) · [timestamp.out](sql/types/timestamp.out) · 64 statements
- [timestamptz.sql](sql/types/timestamptz.sql) · [timestamptz.out](sql/types/timestamptz.out) · 66 statements
- [uuid.sql](sql/types/uuid.sql) · [uuid.out](sql/types/uuid.out) · 36 statements
- [varchar.sql](sql/types/varchar.sql) · [varchar.out](sql/types/varchar.out) · 77 statements
