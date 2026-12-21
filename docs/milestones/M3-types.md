# M3 SQL types

rattleDB uses the [numeric](../numeric.md), [datetime](../datetime.md),
[JSON](../json.md) and [pattern](../regex.md) libraries for SQL. The
library notes describe their algorithms, limits and PostgreSQL fixtures.
This milestone supersedes their original dependency and registration notes.

## Integration

- `//crates/types/sqlbase` owns `SqlError`, SQLSTATE constants and float
  formatting. The numeric, datetime and JSON libraries depend on this
  lower layer. `types` re-exports its API and owns the SQL values.
- `Value::Number` holds a `numeric::Numeric`. Only the old store test
  constructs a `Decimal` input. Its compatibility constructor immediately
  converts the fields to a Numeric. There is no fixed-width arithmetic.
- The binder chooses signatures before coercing unknown literals and
  inferring parameter OIDs. Scalar dispatch, aggregate state and table
  functions use the same SQL values. SQL NULL stays distinct from JSON null.
- `Value::Number(n)`, `Value::Temporal(t)` and `Value::Jsonb(j)` expose
  `n.key()`, `t.key()` and `j.key()`. Index integration owns ordering
  across columns, NULL placement and descending keys.
- Numeric aggregates use exact accumulator state for sum(bigint),
  sum(numeric), integer and numeric averages, variance and standard deviation.
- Each statement gets a 32-entry regex cache. Pattern matching polls
  cancellation. LIKE and ILIKE use the library's direct matcher.
- FROM supports table functions with aliases, column lists and WITH
  ORDINALITY. A function can refer to an earlier comma input or the
  left side of a CROSS JOIN. A single set-returning target can also use
  this path. Multiple target-list SRFs and record conversion are outside
  the subset. Series materialize at most one million rows per call.
- Arrays are one-dimensional text arrays with lower bound one. ARRAY
  constructors, text literals, NULL elements, binary I/O and unnest work.
  General array operators and subscripting remain outside the subset.

## Persistent formats

Catalog definition version 2 extends version 1 with additional type OIDs
and numeric typmods. Readers accept both. A numeric modifier is
`4 + (precision << 16) + (scale & 2047)`. The sign bit of scale is bit
10. The row check enforces precision and scale after assignment for
INSERT, UPDATE and COPY. Explicit casts also coerce at expression level.

Row version 1 retains tags 0 through 8. Tag 7 decodes the original
little-endian i128 and u32 scale. New fields start with a tag and a
little-endian u32 payload length. JSONB uses its validated tree codec.
Other fields use the PostgreSQL binary payload, without a protocol length.

| Tag | Type | OID | typlen |
|---:|---|---:|---:|
| 9 | numeric | 1700 | -1 |
| 10 | date | 1082 | 4 |
| 11 | time | 1083 | 8 |
| 12 | timestamp | 1114 | 8 |
| 13 | timestamptz | 1184 | 8 |
| 14 | interval | 1186 | 16 |
| 15 | json | 114 | -1 |
| 16 | jsonb | 3802 | -1 |
| 17 | jsonpath | 4072 | -1 |
| 18 | text[] | 1009 | -1 |
| 19 | timetz | 1266 | 12 |

Extended portals keep typed results for binary encoding, including
when a session has changed its interval or timezone display settings.
The existing heap tuple size limit still applies.

## Session behavior

The connection supplies settings when it acquires the shared engine.
Rollback restores the settings from the start of the batch. ParameterStatus
reports changes to the startup settings. The transaction clock starts at
batch creation. Statement and wall clocks are separate. A timeout sets
the existing cancellation flag at a polling point. Timeouts cannot wake
a thread blocked on socket I/O or waiting for the writer.

- Time zones are UTC, GMT and fixed offsets, with PostgreSQL's POSIX sign
  convention for named settings. There is no regional time zone database.
- DateStyle accepts common alternatives and always uses ISO, MDY.
  IntervalStyle supports postgres, postgres_verbose, sql_standard and
  iso_8601 output. Interval input follows the datetime library's grammar.
- Temporal precision modifiers are accepted silently and ignored.
  OVERLAPS and the full interval qualifier grammar are deferred.
- Only UTF8 client encoding is available. The engine accepts search_path,
  standard_conforming_strings and extra_float_digits as compatibility
  settings. It retains a single public namespace, standard string syntax
  and shortest float output.
- Numeric and temporal templates follow the library subsets. JSON paths
  retain the JSON crate's limited like_regex implementation.

## Validation

The SQL recordings come from PostgreSQL 17.11, C locale, UTF8.
`m1_deviations.out` now records successful numeric and temporal DDL
and casts. The new DROP statements let the file reuse its table name.
The original 36 protocol exchanges remain in `protocol.out`. Twelve
more cover typed parameters, binary results, typmods, COPY and settings.
The crash test checks a table with a wide numeric, timestamptz and JSONB
after every restart and rolls back a delete from it.

The live run matched 1,091 statements in 36 files and 48 transcripts.
The psql, CancelRequest, statement timeout and connection reuse checks
passed. Restart with SIGTERM and SIGINT and 50 SIGKILL iterations passed
with two buffer frames. Recovery preserved all 50 acknowledged commits
and 14 more whose acknowledgements were lost in the race.

Stock pgbench 17.11 initialized scale one with `-i -s 1`. Each
`-M MODE -c 4 -t 200` run completed 800 transactions without failures.
TPS excludes initial connection time.

| Mode | Durable rattleDB | PostgreSQL 17.11 |
|---|---:|---:|
| simple | 1.753469 | 269.256103 |
| extended | 6.086547 | 337.190512 |
| prepared | 7.360334 | 319.645705 |

Both runs used the reference container's stock client on the same host.
It reached rattleDB over Docker Desktop forwarding and PostgreSQL over
loopback. Proof jobs competed for memory and CPU. Docker stalled under
swap pressure and lost the simple-mode summary, so that mode was
repeated with output retained in the container. Treat these numbers
as compatibility measurements on a busy machine.
