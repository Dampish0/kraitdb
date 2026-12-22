# PostgreSQL 17 compatibility

Durable rattleDB matches **3,882 of 3,919** PostgreSQL 17.11 statements in the
sequential corpus, measured on the rattleDB rename of the w16 wave. The ORM
branch added 16 named time-zone gains (SET/SHOW TimeZone, AT TIME ZONE with
IANA zones, and zone names, abbreviations and DST edges in timestamptz input).
Twelve more come from re-recording transcripts that predated the DETAIL of
23505 errors.

| Area | Matched | Total | Output differences | SQLSTATE differences | Unsupported |
|---|---:|---:|---:|---:|---:|
| Clients | 132 | 136 | 4 | 0 | 0 |
| DDL | 379 | 391 | 10 | 0 | 2 |
| Queries | 962 | 962 | 0 | 0 | 0 |
| Session | 825 | 844 | 2 | 16 | 1 |
| Types | 1,584 | 1,586 | 2 | 0 | 0 |
| Total | 3,882 | 3,919 | 18 | 16 | 3 |

## Index access methods

Hash, GIN and GiST indexes and exclusion constraints are described in
[indexes](indexes.md). `tests/e2e/cases/am_indexes.sql` records 166
statements from PostgreSQL 17.11: catalog rows, `indexdef`, EXPLAIN shapes,
results, option errors and exclusion conflicts. `tests/e2e/am_diff.py`
replays 600 random rounds (5,875 queries over 12 scenarios) against both
servers with 0 mismatches. Fourteen isolation schedules recorded from
PostgreSQL cover conflicting, deleted, moved and deferred exclusion keys.
`tests/crash/indexes.py amfuzz` compares indexed and unindexed copies, and
`amcrash` kills the server during builds and private commits.

Known differences: the physical layouts, hash codes, btree_gist OIDs
(fixed, and fewer classes than PostgreSQL's 26), the absent GIN pending
list, `0A000` for `brin`, `spgist` and non-default btree opclasses such as
`text_pattern_ops`. `ON
CONFLICT DO NOTHING` does not arbitrate hash or GiST exclusion constraints:
the insert raises `23P01` (`42704` with `ON CONSTRAINT`) where PostgreSQL
skips the row.

## ORM catalog queries and time zones

[Qualified names](query.md#qualified-names) (`schema.table.column`,
`rattledb.schema.table.column`, `schema.table.*`, `OPERATOR(pg_catalog.=)`
including with ANY/ALL) and [named IANA zones](datetime.md#named-zones)
match PostgreSQL 17 in three e2e files: `qualified_names` (111
statements), `timezones` (103: ten zones in both hemispheres, DST gaps and
overlaps in 2024 and 2038-2100, abbreviations, AT TIME ZONE both ways,
`pg_timezone_names`/`pg_timezone_abbrevs`) and `orm_reflection` (63:
the SQLAlchemy 2.x PostgreSQL dialect's has_table, has_sequence,
has_schema, schema/table/view/sequence names, view definition, columns,
enums, domains, primary key, unique, foreign key, check, index and
comment reflection, and Django's table list, table description,
sequences, relations and constraints introspection). A pg_dump 17 dump
of a timestamptz table taken under Australia/Sydney restores identically
into rattleDB and PostgreSQL under America/Chicago.

Known differences, kept out of those files:

| Case | PostgreSQL 17 | rattleDB |
|---|---|---|
| Whole row of a table in an error message (`upper(t)`, `max(t)`, `t + 1`) | names the row type | says `record` |
| `pg_typeof` of a `record` variable, or of a domain variable | the row type, the domain | `record`, the base type |
| `t.f` for `f(t)` | accepted | 42703 |
| `ADD` or `DROP ATTRIBUTE` of a composite type that a column holds | changes the type | 0A000 |
| `RENAME ATTRIBUTE` that a view uses | the view follows | 0A000 |
| `RETURNS SETOF record` with a column definition list | accepted | refused |
| Named notation for a built-in function (`make_interval(secs => 5)`) | accepted | 42883 |
| `COMMENT ON` a language or large object | accepted | 0A000 |
| Collations that don't compare bytes (`en_US`, ICU, nondeterministic) | accepted | 42704, or 0A000 for `CREATE COLLATION` ([settings](settings.md#collations)) |
| Conflicting implicit collations, and explicit ones across `CASE`, `UNION` or function arguments | 42P22, 42P21 | accepted |
| `gist_hstore_ops` | GiST index | 0A000 |
| Ordered-set and hypothetical-set `CREATE AGGREGATE`, temporary aggregates and operators | accepted | 0A000 |
| Built-in support function of an aggregate or operator outside the listed ones | accepted | 42883 |
| `CREATE OPERATOR CLASS`, `OPERATOR FAMILY` | accepted | 0A000 |
| Operator naming a commutator or negator that doesn't exist yet | shell operator | the name is kept, no row |
| `DROP OPERATOR` of one that a CHECK, default or index uses | refused (2BP01) | accepted: the stored expression holds the function |
| `DROP OPERATOR`, `ALTER OPERATOR ... SET SCHEMA` of one that a view uses | refused; the view follows | accepted: the view looks the written name up again |
| `regoperator`, `regprocedure` | read names too | print only; `'f(int)'::regprocedure` is 22P02 |
| A built-in function over a type with an implicit cast (`abs(money2)`) | takes it | 42883 |
| Errors in SQL inside a PL/pgSQL body | at CREATE | at the call |
| Columns and result types of a quoted SQL body | checked at CREATE | at the call |
| `(SELECT ... FROM (SELECT ... WHERE a = outer.b) s)` | correlates | 42P01 |
| `pg_temp.x` in CREATE TYPE, DOMAIN, FUNCTION | temporary object | refused |
| `pg_get_viewdef` of a join or subquery | prints the parsed query | prints the source text; renamed inputs get a column list |
| `'z'::"char"` | type `"char"` | bpchar |
| `array_agg(name)`, `ARRAY(SELECT name ...)` | `name[]` (1003) | `text[]` (1009) |
| `CASE ... THEN NULL ELSE name_col END` | name | text |
| pg_attribute system columns (ctid, xmin, ...) | listed | absent (the columns themselves are readable) |
| Deparsed implicit casts (`score > 0::numeric`, `qty::integer` for a domain) | shown | omitted |
| Nested CHECK deparse `CHECK (a <> 7 AND a < 100)` | minimal parentheses | fully parenthesized |
| Domain NOT NULL as a pg_constraint row | `NOT NULL` row | absent |
| tzdata | as built | host files under `--timezone-dir` |
| SQL/JSON in a view's text (`pg_get_viewdef`) | prints JSON_TABLE, the JSON aggregates and every PASSING path | prints scalar forms only; a view over JSON_TABLE has no definition text |
| `JSON_ARRAY(query)` whose column is an array | nests each array | flattens the elements |
| The path name `AS name` in JSON_TABLE | appears in plans and view text | only checked for duplicates |
| `JSON_SERIALIZE` of a `jsonb` value | returns the value's binary form as text | returns its JSON text |
| SQL/JSON nested about 200 calls or `NESTED PATH`s deep, or `IS JSON` on a document about 100 levels deep | accepted | 54001 from the parser; `IS JSON` says false |
| `json_agg_strict`, `json_object_agg_strict`, `_unique` and `_unique_strict` | listed in `pg_proc` | work, but aren't listed |

## Concurrent transactions

[Private writers](mvcc.md) use the committed statement cut in READ
COMMITTED and READ UNCOMMITTED. REPEATABLE READ keeps its first query
cut. [Row locks](locks.md) support all four modes, OF, NOWAIT and
SKIP LOCKED. Plain INSERT, UPDATE and DELETE, ON CONFLICT upserts,
sequence calls and serial or identity defaults, locking SELECT and
LOCK TABLE run privately; triggers, referential actions, COPY,
effectful routines and DDL serialize writers (the
[full list](locks.md#what-runs-privately)). Upserts wait for
in-progress conflicting writers and raise `21000` and RR `40001` as
PostgreSQL does. [MERGE](dml.md#merge) serializes writers; its
snapshot follows the wait, which changes the outcome only for keys
committed meanwhile. nextval is cluster-wide and never reissues a value
after rollback or crash. Transactions get their ID at the first write
(txid_current, backend_xid); pg_current_xact_id returns bigint, not
xid8. pg_locks and Lock wait events follow PostgreSQL's
transactionid/tuple shape. A stale RR upgrade to serialized execution
can still raise `40001` on unrelated changes. SERIALIZABLE runs
concurrently with predicate-locking [SSI](mvcc.md#serializable-snapshot-isolation),
raising `40001` on write skew, phantom write skew, read-only anomalies
and 3-transaction rw-cycles while reporting `SIReadLock` in `pg_locks`.

The [isolation runner](../tests/isolation/run.py) matched all 2,552
steps in 254 schedules recorded on PostgreSQL 17.11, including
sequences, MERGE against concurrent writers, upserts in both orders under RC and RR, 13 SERIALIZABLE/SSI
schedules, transaction IDs and wait events. The admission test also
drained 1,000 jobs exactly once across eight workers. The
[serializability checker](../tests/isolation/serializable.py) found no
dependency cycle among random concurrent SERIALIZABLE transactions.

## Databases

[Several databases per cluster](databases.md) follow PostgreSQL 17:
the 117-statement `databases` e2e case (CREATE/ALTER/DROP DATABASE,
templates, CONNECT, settings, `\c` failures, cross-database names) and
the createdb, dropdb, `psql -l`, `\l`, `\l+`, `\c`, `\conninfo`,
`pg_dump -d` and `pg_dumpall` round trips match. Deviations:

| Behaviour | rattleDB | PostgreSQL |
|---|---|---|
| Encodings other than UTF8, ICU, `OID` option | `0A000` (ICU and `OID` before the duplicate-name check) | accepted |
| Unknown locale names with a template other than template0 | `22023` from the template check | `42809` (no such locale) |
| `pg_database_size` | bytes of the database's own files | includes FSM, VM and directory overhead |
| `pg_stat_database` counters | 0 (only `numbackends` is live) | counted |
| `db.schema.name` inside routine bodies and views | `0A000` even for the current database | resolves the current database |
| A login racing DROP DATABASE | admitted, then `3D000` at its first statement | refused at login (`3D000`) |

## Transport

[Native TLS 1.3](tls.md) is experimental and disabled by default.
rattleDB supports SSLRequest, PostgreSQL 17 direct TLS with ALPN `postgresql`,
SCRAM-PLUS and encrypted cancellation. GSS encryption is declined.
[Statistics](statistics.md): `ANALYZE` and `VACUUM` with PostgreSQL 17 options,
durable `pg_statistic` and `pg_stats` that match PostgreSQL exactly for tables
that fit the sample, `pg_stat_user_tables/indexes` counters, and
`pg_stat_statements` with normalized text. Deviations are listed there.
`pg_stat_ssl` covers the current session. [Operations](backup.md) includes
live `pg_stat_activity` (with row and table lock waits as `Lock` wait
events), backend signals, physical sender and receiver
views, archival recovery and PostgreSQL 17 base backup transport.
WAL and data files remain rattleDB-specific. A recovery target before the
backup end fails with PostgreSQL's message as 55000 (PostgreSQL: FATAL,
no SQLSTATE); a missing target also fails as 55000.
No TLS 1.2, RSA certificates, client certificates or session tickets.

## SQL and DDL

On its own, this work matched 3,819 statements, retaining all 3,751
prior matches. Of the 68 gains, 21 are in constraints, 20 in ALTER
TABLE, 18 in CREATE INDEX and two in CREATE TABLE. Four more come from
queries and three from Unicode escape strings.

The largest remaining groups include session settings (20) and
`timestamptz` (10). DDL gaps include
unlogged tables and prepared statement
diagnostics. Thirteen differences involve SQLSTATE 23505. rattleDB retains
key DETAIL even where the older transcript omitted it.

The five sql14 files add 655 PostgreSQL-recorded statements covering
[stored columns, indexes and constraints](dml.md), schema changes,
temporary sequences and [query execution](query.md). See the
[client checks](catalog.md#reproducing-client-checks) for the physical
size difference in psql and the pg_dump restore fixtures.

## Migration and tool statements

SELECT INTO, unlogged tables, index maintenance, CLUSTER and the
[system columns](query.md#system-columns) are in. Differences:

- Unlogged tables are fully logged and replicated. Unlogged sequences give 0A000.
- CONCURRENTLY takes the ordinary locks. CLUSTER moves no rows and, with
  VERBOSE, sends no INFO. REINDEX SYSTEM does nothing, and REINDEX DATABASE
  skips tables the role does not own.
- A parenthesized `(SELECT ... INTO t) UNION ...` and EXPLAIN SELECT INTO are
  refused.
- `xmin` is per transaction, not per subtransaction. `ctid` stays where an
  update fits in place. `cmin` and `cmax` are 0, `xmax` is 0 outside DELETE and
  ON CONFLICT DO UPDATE RETURNING, and `pg_typeof(cmin)` says `xid`.
- System columns are not available to MERGE's target, ON CONFLICT DO UPDATE's
  SET and WHERE, policies or trigger WHEN (42703).
- `count(DISTINCT xmin)` works, where PostgreSQL finds no ordering for `xid`.

## Combined trunk

Durable rattleDB matched **3,751 of 3,919** PostgreSQL 17.11 regression statements.
Comparing by file and statement number retained all 3,654 passes from
w11-trunk and all 3,467 from w11-objroles. The remaining 168 statements
include 54 output differences, 64 SQLSTATE differences and 50 unsupported
statements. The [integration recording](../tests/e2e/cases/merge_full.sql)
adds 211 statements to the end-to-end suite, separate from this corpus.

## Query execution on the DML trunk

Durable rattleDB matched **3,654 of 3,919** PostgreSQL 17.11 regression statements
(93.24%). Comparing each file and statement number retained all 3,552 matches
from w10-trunk and all 3,252 from w8-query. The result is their exact union,
with 102 gains over the DML parent and 402 over the query parent.

| Area | Matched | Total | Output differences | SQLSTATE differences | Unsupported |
|---|---:|---:|---:|---:|---:|
| Clients | 132 | 136 | 4 | 0 | 0 |
| DDL | 277 | 391 | 31 | 37 | 46 |
| Queries | 956 | 962 | 2 | 0 | 4 |
| Session | 784 | 844 | 16 | 24 | 20 |
| Types | 1,505 | 1,586 | 3 | 69 | 9 |
| Total | 3,654 | 3,919 | 56 | 130 | 79 |

Both PostgreSQL and durable rattleDB passed **5,008 statements in 72 files**
and **102 protocol transcripts**. The [135 new statements](../tests/e2e/cases/merge_query_dml.sql)
exercise window and aggregate inputs, recursive SEARCH and CYCLE, volatile
sequence calls, lateral joins, lockstep routines and built-in SRFs, upserts,
RETURNING, triggers, savepoints and PL/pgSQL. That recording predates [data-changing CTEs](query.md#ctes-and-from).

The proved build passed 240 tests in 22 targets. With the standard prepared
pgbench workload at scale one, four clients completed 200 transactions each
without failures. The 800 history rows summed to the same balance as the
accounts, tellers and branches. The [psql comparison](catalog.md#reproducing-client-checks)
matched 16 of 17 commands. Only the physical size in `\dt+` differed.

## DML on the schema and type trunk

The durable server matched **3,552 of 3,919** PostgreSQL 17 statements.
Comparing file and statement number retained all 3,372 passes on w9-trunk
and all 2,833 on w8-dml. Their union has 3,550 statements. The two further
matches are ALTER COLUMN SET DEFAULT and DROP DEFAULT in ddl/alter_table.sql
(statements 17 and 19). The other 367 statements comprise 78 output
differences, 136 SQLSTATE differences and 153 unsupported cases.

Both servers passed 4,164 end-to-end statements and 98 protocol transcripts.
The 213 additional statements exercise schema changes, typed upserts,
foreign keys, trigger ordering, exception diagnostics and sequence state.

## Generated keys, constraints and DML

The proved [DML build](dml.md) matched **2,833 of 3,919** statements
against the PostgreSQL 17 transcripts. The same run on its base
(`fcee942`) matched 2,655. All prior matches were retained.
The 178 gains cover sequences and identity (65), ON CONFLICT (42),
savepoints (42), foreign keys (13), CHECK (12), ALTER TABLE (2) and
joined writes (2). RETURNING already matched all 39 statements at the
base revision. New cases cover joined and upsert projections.

| File | Matches | Remaining differences |
|---|---:|---|
| ddl/sequence | 65/65 | |
| queries/insert_conflict | 45/45 | |
| queries/returning | 39/39 | |
| session/savepoints | 58/60 | Both 23505 errors include key DETAIL omitted by the older recording |
| queries/update | 51/53 | One 23505 DETAIL and tuple assignment |
| queries/delete | 52/52 | |
| ddl/constraints | 39/65 | UNIQUE diagnostics, NULLS NOT DISTINCT and EXCLUDE |

PostgreSQL 17.11 and durable rattleDB both passed all 2,500 statements and
90 protocol transcripts. These include cached sequences, joined RETURNING
projections and DETAIL checks for foreign keys, CHECK and NOT NULL.
See [DML limits and recovery](dml.md) for the single-writer model, cached
sequences and immediate constraints.
## Object ownership and SQL roles

The merged durable server matched **3,467 of 3,919** PostgreSQL 17.11
regression statements. Matching the JSONL records by file and statement
number and checking SQL text found no missing or changed statements.

| Input branch | Previous matches | Gains | Lost passes |
|---|---:|---:|---:|
| w10-objects | 3,467 | 0 | 0 |
| w10-roles | 3,372 | 95 | 0 |

The remaining 452 comprise 76 result differences, 156 SQLSTATE
differences and 220 unsupported statements. The regression runner
therefore exits nonzero. PostgreSQL and durable rattleDB each passed
**5,081 of 5,081** e2e statements in 71 files. The 270 statements in
[objects_roles.sql](../tests/e2e/cases/objects_roles.sql) include 39
permission denials (42501), seven constraint violations and two CHECK
OPTION violations. The [security notes](roles.md#privileges-through-views)
describe which identity each operation uses. Both servers matched all
100 protocol transcripts and passed all seven login checks. Schema-only
and full pg_dump restores passed on both targets, including the PUBLIC
USAGE revocation. The roles-only dump contained both fixture roles.

PostgreSQL matched all 30 psql commands. rattleDB matched 29, including
the ACL displays. The existing `\dt+` size difference remains for
goods and shipments. See [catalog checks](catalog.md#reproducing-client-checks).

## Views, named types and temporary relations

The objects worktree matched **3,467 of 3,919** statements against
PostgreSQL 17.11. Comparing file and statement number with w9-trunk found
95 gains and zero losses. Enum tests gained 36, view tests 29, domain tests
28 and table creation 2. Of the 452 remaining cases, 76 have differing
results, 156 have differing SQLSTATEs and 220 use unsupported features.
The [objects notes](objects.md) describe scope, limitations and benchmarks.

The six new end-to-end files add 632 statements. All 3,962 statements and
93 protocol transcripts matched on a fresh PostgreSQL and durable rattleDB.

## Drop dependencies

Dropping a sequence, function, type or schema restricts or cascades to the
definitions that use it. The `sequence_dependencies`, `object_dependencies`
and `stored_functions` cases record that; [sequences](dml.md#sequences) and
[routines](plpgsql.md#functions-in-stored-expressions) list what still
differs. The DROP SCHEMA notice omits views and foreign keys outside the
schema, and dropping several schemas gives one notice for each.

## Cursors

SQL cursors and PL/pgSQL cursors are in; see [queries](query.md#cursors) and
[routines](plpgsql.md#cursors). Differences from PostgreSQL:

- `WHERE CURRENT OF` gives 0A000: a cursor keeps no row identity.
- Results are materialized at DECLARE: errors and locks come then, and the
  memory is held until the cursor closes.
- Backward fetches without SCROLL are decided by the query's shape.
- `FETCH`, `MOVE` and `CLOSE` reach SQL cursors, not protocol portals, and
  `pg_cursors` does not list portals.
- `refcursor` is `text`.

The `cursors` case, the cursor transcripts and four isolation schedules cover
them.

## DISCARD

`DISCARD ALL | PLANS | SEQUENCES | TEMP` follows PostgreSQL 17, including
tags and errors; see [session reset](protocol.md#session-reset).
The `session_discard` case and six protocol transcripts cover it.

## Advisory locks and notifications

Both are in; see [advisory locks](mvcc.md#advisory-locks) and
[notifications](protocol.md#notifications). Differences from PostgreSQL:

- A session's notification queue holds 16 MB and overflowing it ends that
  session. PostgreSQL has one shared queue and fails the NOTIFY instead.
  `pg_notification_queue_usage()` is always 0.
- A client that takes no bytes for 30 s while being sent notifications is
  disconnected.
- A statement that holds the schema lock or the writer reservation while
  waiting for an advisory lock can end in 40P01 where PostgreSQL would wait.
- `pg_locks.virtualtransaction` is null.
- There is no `void` type: the functions that return it send its OID, but
  `pg_typeof` says `text`.
- At most 100,000 advisory locks per session in each scope.

The `advisory_locks` and `notify` cases, isolation schedules under
`advisory/`, `deadlock/` and `notify/` and protocol transcripts cover them.

## Roles and privileges

See [roles](roles.md) for SQL grants, role authentication, ownership, row
policies and remaining differences. These additions use tags 140 through 144
independently of the table definition format. The PostgreSQL 17 recordings
in `roles`, `role_matrix` and `role_security` exercise 690 statements. The managed durable regression run matched 3,372
of 3,919 statements. Comparing by file and statement number found no
changed passes relative to w9-trunk.

## Full-text search

[Full-text search](search.md#limits-and-differences) lists the differences:
only the `simple` and `english` configurations (other languages raise
`42704`), `0A000` for `CREATE`/`ALTER`/`DROP TEXT SEARCH` and for GiST
classes, no `ts_headline` over `json`/`jsonb`, no `json_to_tsvector` and no
two-argument `ts_rewrite`. The `fts_*` e2e cases are recorded from PostgreSQL 17.11.

## Extensions

[Extensions](extensions.md#differences-from-postgresql) lists what each
built-in extension provides and where it differs: objects live in `public`
only, `DROP EXTENSION ... CASCADE` over dependent objects is `0A000`,
pgcrypto has no OpenPGP, DES or Blowfish ciphers, and pg_trgm has no GiST
class.

## Schema and routine integration

On the managed durable server, 3,372 of 3,919 statements match PostgreSQL
17.11. Matching on file and statement number gives the exact union of
w8-trunk (3,207) and w7-catalog (2,742). Neither branch lost a passing
statement. The remaining 547 comprise 77 result differences, 222 SQLSTATE
differences and 248 unsupported cases.

| Group | Matched | Statements |
|---|---:|---:|
| Clients | 132 | 136 |
| DDL | 183 | 391 |
| Queries | 820 | 962 |
| Session | 732 | 844 |
| Types | 1,505 | 1,586 |

## Query work on w8-query

rattleDB matched **3,252/3,919** statements (82.98%) on port 47425. The unchanged
parent at `449f834` matched 3,125. Comparing file, statement number and SQL
found **127 gains and zero lost passes**. Of 421 PostgreSQL error cases, 348
matched. The remaining 667 differences include 53 wrong outputs, 372 SQLSTATE
mismatches and 242 unsupported statements.

| Area | Parent | w8-query | Total |
|---|---:|---:|---:|
| Clients | 52 | 52 | 136 |
| DDL and objects | 137 | 137 | 391 |
| Queries and DML | 759 | 876 | 962 |
| Session and functions | 672 | 682 | 844 |
| Types | 1,505 | 1,505 | 1,586 |

All 61 window, 100 aggregate, 59 select_having and 63 CASE statements pass.
The remaining WITH case uses DELETE RETURNING. Two labels in rank.py
(hexadecimal literals and START TRANSACTION tag) cover duplicate-key DETAIL
differences in INSERT statements. The literals and tags themselves pass.

The [query fixtures](query.md#checks) add 709 statements and four protocol
transcripts. PostgreSQL 17.11 and durable rattleDB each passed 2,638/2,638
statements and 85/85 transcripts. Earlier sections below report historical runs.

## SQL types integration on w7-types

rattleDB matched **3,125 of 3,919 statements (79.74%)**, up 552 from the 2,573 measured
on `079a660`. Comparing file and statement number found **zero lost passes**.
The runner completed all 68 files. It matched 334 of 421 PostgreSQL error cases.

| Area | Before | Now | Total | Wrong output | SQLSTATE mismatch | Unsupported |
|---|---:|---:|---:|---:|---:|---:|
| Clients | 52 | 52 | 136 | 4 | 70 | 10 |
| DDL and objects | 137 | 137 | 391 | 34 | 128 | 92 |
| Queries and DML | 755 | 759 | 962 | 39 | 6 | 158 |
| Session and functions | 597 | 672 | 844 | 19 | 105 | 48 |
| Types | 1,032 | 1,505 | 1,586 | 3 | 69 | 9 |
| **Total** | **2,573** | **3,125** | **3,919** | **99** | **378** | **317** |

| Changed files in the corpus | Before | Now |
|---|---:|---:|
| arrays | 0/89 | 89/89 |
| int2 | 0/82 | 82/82 |
| float4 | 0/81 | 81/81 |
| range | 0/67 | 67/67 |
| bytea | 0/64 | 64/64 |
| uuid | 0/36 | 35/36 |
| math | 80/117 | 116/117 |
| text_functions | 86/125 | 125/125 |
| char, text and varchar | 200/227 | 227/227 |
| int4 and int8 | 138/164 | 164/164 |
| aggregates and float8 | 161/181 | 167/181 |

The UUID duplicate has the right 23505 and message. rattleDB includes the key DETAIL
seen on a fresh PostgreSQL 17.11, which the older corpus transcript omits.
The other remaining mismatch in these new scalar functions is `tan(4::float8)`.
Rattle produced 1.1578212823495775 and Alpine PostgreSQL produced 1.1578212823495777.
The independent e2e suite compares 1,929 statements and 81 protocol transcripts,
including text COPY and binary binds. See [array storage](array.md#row-and-catalog-compatibility)
for the catalog upgrade and new row tags.

The leading remaining groups from `rank.py` are sequences and identity (65),
session settings (62), window functions (58), savepoints (44), ON CONFLICT (42)
and RETURNING (36). The ranker attributes dependent errors to a first blocker.

Reproduce with a proved server in the wire build copy from the repository root in Git Bash.

```sh
RATTLEDB_BUILD_DIR='~/src/rattledb-wire' python -B tests/regress/run.py --check --server 127.0.0.1:47385 --manage-rattled --jsonl after.jsonl
python -B tests/regress/rank.py after.jsonl
```

## Schema and catalog worktree

On the same 3,919 statements, the catalog worktree matched **2,742**
(69.97%) against PostgreSQL 17.11. The unmodified base
`68d2748` matched 2,573. Comparing each file and statement number found
no losses among the earlier matches. Both measurements used the managed
durable server from tests/regress/run.py.

| Group | Base | Catalog | Statements |
|---|---:|---:|---:|
| Clients | 52 | 132 | 136 |
| DDL | 137 | 137 | 391 |
| Queries | 755 | 780 | 962 |
| Session | 597 | 661 | 844 |
| Types | 1,032 | 1,032 | 1,586 |
| All | 2,573 | 2,742 | 3,919 |

The pg_catalog and information_schema files matched 29/29 and 20/20.
All 26 statements mentioning pg_class matched, up from zero. The session
identity feature rose from 0/23 to 22/23. All four remaining client
differences are version strings that intentionally identify rattleDB. The catalog layout,
remaining limitations and raw client comparison are in
[the catalog notes](catalog.md).

## Historical baseline and gap ranking

The following measurements and examples describe the original survey.
They predate subsequent SQL, type, index and catalog work.

**rattleDB matched 1,922 of 3,919 statements (49.04%)** at `5d7f4fda8769eb48d267615855d0dc987e24000b`.
PostgreSQL 17.11 matched all 3,919 on replay. All 68 files completed on both servers without a timeout or disconnect.

| Area | Matched / total | Rate | Wrong output | SQLSTATE mismatch | Unsupported |
|---|---:|---:|---:|---:|---:|
| Clients | 33 / 136 | 24.26% | 5 | 66 | 32 |
| DDL and objects | 115 / 391 | 29.41% | 26 | 139 | 111 |
| Queries and DML | 751 / 962 | 78.07% | 36 | 14 | 161 |
| Transactions, settings, functions and catalogs | 484 / 844 | 57.35% | 14 | 196 | 150 |
| Types | 539 / 1,586 | 33.98% | 0 | 197 | 850 |
| **Total** | **1,922 / 3,919** | **49.04%** | **81** | **612** | **1,304** |

This is a statement-weighted sample. Type matrices exercise many inputs per feature. Setup, cleanup and expected errors count.
Of 421 PostgreSQL error cases, 188 matched exactly. An accepted statement can still differ in its column name, command tag or transaction status.
COPY matched 40/40, casts 91/91, set operations 75/75 and DISTINCT 50/50. Isolation probes use one session and cannot establish concurrent behavior.

## Gaps ranked by affected statements

Each of the 1,997 misses counts once. [rank.py](../tests/regress/rank.py) combines feature labels across files and separates earlier blockers.
For example, 78 temporal expressions stop at the FROM in EXTRACT. Those count separately from missing types.
Settings include 113 rejected SET/SHOW/RESET statements, three current_setting calls and eleven dependent results in aborted transactions.
Dependent failures stay with their fixture, including 30 missing-table errors after serial or identity DDL.
Counts measure exposure in this corpus. Fixing one feature may expose another.

S means a local change, M involves several SQL or catalog components, L requires a new subsystem or substantial execution or storage work.
The consumer column identifies likely affected uses. A diagnostic or banner mismatch may be harmless to a real client.
Examples link to the exact SQL. Errors omit severity and position unless relevant. For successful responses the table shows the differing output.

| Misses | Gap | Work | Consumer or use | Example | rattleDB result |
|---:|---|:---:|---|---|---|
| 127 | SET, SHOW, RESET and current_setting | L | JDBC, psycopg | [`SHOW transaction_isolation;`](../tests/regress/sql/clients/jdbc.sql#L10) | `0A000 SHOW is not supported yet` |
| 91 | Arrays and ANY/ALL | L | psql, Django ArrayField | [`SELECT '{}'::int[] AS value;`](../tests/regress/sql/types/arrays.sql#L4) | `0A000 arrays is not supported yet` |
| 82 | smallint | M | JDBC smallint | [`SELECT '0'::int2 AS value;`](../tests/regress/sql/types/int2.sql#L4) | `0A000 type int2 is not supported yet` |
| 81 | real | M | JDBC real | [`SELECT '0'::float4 AS value;`](../tests/regress/sql/types/float4.sql#L4) | `0A000 type float4 is not supported yet` |
| 81 | JSONB | L | Django JSONField | [`SELECT '{}'::jsonb AS value;`](../tests/regress/sql/types/jsonb.sql#L4) | `0A000 type jsonb is not supported yet` |
| 78 | EXTRACT syntax | M | Django date filters | [`SELECT extract(hour FROM time '00:00');`](../tests/regress/sql/types/time.sql#L15) | `42601 syntax error at or near "FROM"` |
| 67 | Ranges and multiranges | L | Django range fields | [`SELECT '[1,5]'::int4range AS value;`](../tests/regress/sql/types/range.sql#L4) | `42704 type "int4range" does not exist` |
| 65 | Sequences, SERIAL and identity | L | Django, SQLAlchemy | [`CREATE TABLE rg_auto (id serial PRIMARY KEY, v text);`](../tests/regress/sql/ddl/sequence.sql#L19) | `0A000 type serial is not supported yet` |
| 64 | bytea and conversions | M | psycopg bytes | [`SELECT '\x'::bytea;`](../tests/regress/sql/types/bytea.sql#L4) | `0A000 type bytea is not supported yet` |
| 62 | Math overloads, including trig and logs | M | SQLAlchemy analytics | [`SELECT cbrt(-1.5);`](../tests/regress/sql/session/math.sql#L39) | `42883 function cbrt(numeric) does not exist` |
| 61 | JSON | L | node-postgres | [`SELECT '{}'::json AS value;`](../tests/regress/sql/types/json.sql#L4) | `0A000 type json is not supported yet` |
| 58 | Window functions | L | Django Window | [`SELECT id,rank() OVER (ORDER BY id) FROM rg_window ORDER BY id;`](../tests/regress/sql/queries/window.sql#L12) | `0A000 window functions and aggregate options is not supported yet` |
| 50 | Timestamp and CURRENT_TIMESTAMP | L | pgbench | [`SELECT timestamp '2000-01-01'::text;`](../tests/regress/sql/types/timestamp.sql#L40) | `0A000 type timestamp is not supported yet` |
| 47 | Date | M | Django DateField | [`SELECT date '2000-02-29'+1;`](../tests/regress/sql/types/date.sql#L33) | `0A000 type date is not supported yet` |
| 46 | Interval | M | psycopg timedelta | [`SELECT '0'::interval AS value;`](../tests/regress/sql/types/interval.sql#L13) | `0A000 type interval is not supported yet` |
| 45 | Timestamp with time zone | L | Django DateTimeField | [`SELECT 'infinity'::timestamptz AS value;`](../tests/regress/sql/types/timestamptz.sql#L14) | `0A000 type timestamptz is not supported yet` |
| 44 | Savepoints | L | Django nested atomic | [`SAVEPOINT a;`](../tests/regress/sql/session/savepoints.sql#L10) | `0A000 SAVEPOINT is not supported yet` |
| 44 | Numeric types and typmods | L | SQLAlchemy Numeric | [`SELECT NULL::numeric(5,2);`](../tests/regress/sql/types/numeric.sql#L25) | `0A000 type numeric is not supported yet` |
| 44 | Time | M | JDBC time | [`SELECT time '00:00'::text;`](../tests/regress/sql/types/time.sql#L26) | `0A000 type time is not supported yet` |
| 42 | ON CONFLICT | M | SQLAlchemy upserts | [`INSERT INTO rg_insert_conflict(id) VALUES (1) ON CONFLICT DO NOTHING;`](../tests/regress/sql/queries/insert_conflict.sql#L8) | `0A000 ON CONFLICT is not supported yet` |
| 39 | octet_length, bit_length and char_length | S | JDBC text expressions | [`SELECT octet_length(''::char(3));`](../tests/regress/sql/types/char.sql#L6) | `42883 function octet_length(character) does not exist` |
| 36 | DML RETURNING | M | Django inserts | [`INSERT INTO rg_returning VALUES (10,2,NULL,'y') RETURNING *;`](../tests/regress/sql/queries/returning.sql#L8) | `0A000 RETURNING is not supported yet` |
| 36 | Enum DDL and values | M | SQLAlchemy Enum | [`CREATE TYPE rg_mood AS ENUM ('sad','ok','happy');`](../tests/regress/sql/types/enum.sql#L4) | `0A000 CREATE TYPE is not supported yet` |
| 36 | UUID | M | Django UUIDField | [`CREATE TABLE rg_uuid (k uuid PRIMARY KEY);`](../tests/regress/sql/types/uuid.sql#L35) | `0A000 type uuid is not supported yet` |
| 34 | Regex operators and SIMILAR TO | L | Django regex filters | [`SELECT 'abc12' ~ '^A';`](../tests/regress/sql/session/patterns.sql#L55) | `42883 operator does not exist: unknown ~ unknown` |
| 32 | Secondary index DDL and REINDEX | L | Django migrations | [`CREATE INDEX rg_ix0 ON rg_idx (id);`](../tests/regress/sql/ddl/create_index.sql#L8) | `0A000 CREATE INDEX is not supported yet` |
| 29 | Views and materialized views | L | SQLAlchemy reflection | [`CREATE VIEW rg_v AS SELECT * FROM rg_views;`](../tests/regress/sql/ddl/create_view.sql#L8) | `0A000 CREATE VIEW is not supported yet` |
| 28 | Domain constraints | M | psycopg domain fields | [`CREATE DOMAIN rg_score AS int DEFAULT 1 CHECK (VALUE BETWEEN 0 AND 100);`](../tests/regress/sql/types/domain.sql#L4) | `0A000 CREATE DOMAIN is not supported yet` |
| 26 | Column changes, rename and compound ALTER | M | Django migrations | [`ALTER TABLE rg_alt ALTER n TYPE bigint;`](../tests/regress/sql/ddl/alter_table.sql#L24) | `0A000 ALTER TABLE is not supported yet` |
| 26 | PL/pgSQL functions and DO | L | Django RunSQL | [`CREATE OR REPLACE FUNCTION rg_f(x int) RETURNS int LANGUAGE plpgsql AS $$ BEGIN RETURN x+1; END $$;`](../tests/regress/sql/ddl/plpgsql.sql#L4) | `0A000 CREATE OR REPLACE is not supported yet` |
| 26 | Integer bitwise operations | S | SQLAlchemy expressions | [`SELECT ~1::int4;`](../tests/regress/sql/types/int4.sql#L55) | `42883 operator does not exist: ~ integer` |
| 24 | UNIQUE constraints | M | Django unique fields | [`CREATE TABLE rg_child (id int PRIMARY KEY, v int UNIQUE);`](../tests/regress/sql/ddl/constraints.sql#L38) | `0A000 UNIQUE on a column is not supported yet` |
| 24 | CASE result labels | S | JDBC column labels | [`SELECT CASE WHEN n=2 THEN n ELSE g END FROM rg_case ORDER BY id;`](../tests/regress/sql/queries/case.sql#L9) | `case (int4) vs g (int4)` |
| 23 | Formatting, quoting and character conversion | M | psql scripts | [`SELECT chr(65);`](../tests/regress/sql/session/text_functions.sql#L124) | `42883 function chr(integer) does not exist` |
| 21 | Schema, user and backend identity | S | JDBC, SQLAlchemy | [`SELECT current_schema();`](../tests/regress/sql/clients/jdbc.sql#L15) | `42883 function current_schema() does not exist` |
| 18 | pg_class | M | psql, Django | [`SELECT relname FROM pg_catalog.pg_class WHERE relname IN ('rg_cat','rg_cat_pkey') ORDER BY relname;`](../tests/regress/sql/session/pg_catalog.sql#L7) | `42P01 relation "pg_catalog.pg_class" does not exist` |
| 18 | information_schema views | L | JDBC tools | [`SELECT column_name FROM information_schema.columns WHERE table_schema='public' AND table_name='rg_info' ORDER BY ordinal_position;`](../tests/regress/sql/session/information_schema.sql#L7) | `42P01 relation "information_schema.columns" does not exist` |
| 17 | pg_type | M | JDBC, psycopg | [`SELECT typname FROM pg_catalog.pg_type WHERE oid=23;`](../tests/regress/sql/clients/jdbc.sql#L24) | `42P01 relation "pg_catalog.pg_type" does not exist` |
| 17 | Triggers and trigger functions | L | Django RunSQL | [`CREATE TRIGGER rg_before BEFORE INSERT ON rg_tr FOR EACH ROW EXECUTE FUNCTION rg_bump();`](../tests/regress/sql/ddl/triggers.sql#L8) | `0A000 CREATE TRIGGER is not supported yet` |
| 15 | AT TIME ZONE | M | Django timezone conversion | [`SELECT timestamp '2000-01-01' AT TIME ZONE 'UTC';`](../tests/regress/sql/types/timestamp.sql#L42) | `0A000 AT TIME ZONE is not supported yet` |
| 13 | pg_attribute | M | psql, SQLAlchemy | [`SELECT attname FROM pg_catalog.pg_attribute WHERE attrelid='rg_cat'::regclass AND attnum>0 AND NOT attisdropped ORDER BY attnum;`](../tests/regress/sql/session/pg_catalog.sql#L14) | `42P01 relation "pg_catalog.pg_attribute" does not exist` |
| 13 | REFERENCES and cascades | L | Django migrations | [`CREATE TABLE rg_child (id int PRIMARY KEY, v int REFERENCES rg_parent(id) ON DELETE CASCADE);`](../tests/regress/sql/ddl/constraints.sql#L22) | `0A000 REFERENCES on a column is not supported yet` |
| 12 | CHECK constraints | M | SQLAlchemy constraints | [`CREATE TABLE rg_child (id int PRIMARY KEY, v int CHECK (v>0));`](../tests/regress/sql/ddl/constraints.sql#L8) | `0A000 CHECK on a column is not supported yet` |
| 12 | EXCLUDE constraints | L | Django ExclusionConstraint | [`CREATE TABLE rg_child (id int PRIMARY KEY, v int, EXCLUDE USING btree (v WITH =));`](../tests/regress/sql/ddl/constraints.sql#L66) | `0A000 EXCLUDE constraints is not supported yet` |
| 12 | Ordered aggregates and FILTER | M | Django aggregates | [`SELECT json_agg(s ORDER BY id) FROM rg_aggregates;`](../tests/regress/sql/queries/aggregates.sql#L89) | `0A000 ORDER BY in function calls is not supported yet` |
| 12 | Row locks | L | Django select_for_update | [`SELECT * FROM rg_iso WHERE id=1 FOR SHARE;`](../tests/regress/sql/session/isolation.sql#L56) | `0A000 row locking clauses is not supported yet` |
| 10 | format_type, privileges and recovery state | M | Django, SQLAlchemy | [`SELECT format_type(23,NULL);`](../tests/regress/sql/clients/django.sql#L29) | `42883 function format_type(integer, unknown) does not exist` |
| 10 | Statistical, bitwise and every aggregates | M | SQLAlchemy statistics | [`SELECT bit_or(n) FROM rg_aggregates;`](../tests/regress/sql/queries/aggregates.sql#L93) | `42883 function bit_or(integer) does not exist` |
| 8 | regclass and to_regclass | M | Django introspection | [`SELECT to_regclass('public.rg_django')::text;`](../tests/regress/sql/clients/django.sql#L26) | `42883 function to_regclass(unknown) does not exist` |
| 8 | CASE error type order | S | psql diagnostics | [`SELECT CASE WHEN n=2 THEN n ELSE s END FROM rg_case ORDER BY id;`](../tests/regress/sql/queries/case.sql#L14) | `42804 CASE types integer and text cannot be matched (PG lists text first)` |
| 7 | START TRANSACTION tag | S | JDBC command tags | [`START TRANSACTION;`](../tests/regress/sql/session/transactions.sql#L25) | `BEGIN vs START TRANSACTION` |
| 5 | pg_constraint | M | Django migrations | [`SELECT conname,contype FROM pg_constraint WHERE conrelid='rg_cat'::regclass ORDER BY 1;`](../tests/regress/sql/session/pg_catalog.sql#L26) | `42P01 relation "pg_constraint" does not exist` |
| 5 | EXECUTE arity error omits statement name | S | psql diagnostics | [`EXECUTE rg_stmt(1,2);`](../tests/regress/sql/ddl/prepare.sql#L10) | `42601 wrong number of parameters for prepared statement` |
| 4 | Server identity text | S | Version probes | [`SELECT version();`](../tests/regress/sql/clients/jdbc.sql#L5) | `PostgreSQL 17.0 (rattleDB 0.0.0) â€¦ vs 17.11` |
| 4 | TEMP and UNLOGGED tables | L | psql staging | [`CREATE TEMP TABLE rg_var (i int);`](../tests/regress/sql/ddl/create_table.sql#L43) | `0A000 temporary and unlogged tables is not supported yet` |
| 4 | INSERT SELECT | M | Django data migrations | [`INSERT INTO rg_ins SELECT 60,3,'ok';`](../tests/regress/sql/queries/insert.sql#L41) | `0A000 INSERT ... SELECT is not supported yet` |
| 4 | Trailing escape evaluation | S | Django filters | [`SELECT 'x' LIKE 'x\';`](../tests/regress/sql/session/patterns.sql#L12) | `22025 LIKE pattern must not end with escape character` |
| 4 | OVERLAY grammar | S | SQLAlchemy expressions | [`SELECT overlay('' placing 'X' from 2 for 1);`](../tests/regress/sql/session/text_functions.sql#L106) | `42601 syntax error at or near "placing"` |
| 3 | SQL functions | L | psql scripts | [`CREATE FUNCTION rg_double(int) RETURNS int LANGUAGE sql IMMUTABLE AS $$ SELECT $1*2 $$;`](../tests/regress/sql/ddl/plpgsql.sql#L32) | `0A000 CREATE FUNCTION is not supported yet` |
| 3 | Unquoted hex literals | S | psql imports | [`INSERT INTO rg_ins(id,n) VALUES (11,0xff);`](../tests/regress/sql/queries/insert.sql#L25) | `42601 trailing junk after numeric literal at or near "0xff"` |
| 3 | ROLLUP, CUBE and GROUPING SETS | M | SQLAlchemy analytics | [`SELECT g,s,count(*) FROM rg_select_having GROUP BY CUBE(g,s) ORDER BY g,s,3;`](../tests/regress/sql/queries/select_having.sql#L64) | `42883 function cube(integer, text) does not exist` |
| 3 | pg_namespace | M | JDBC metadata | [`SELECT nspname FROM pg_namespace WHERE nspname IN ('public','pg_catalog','information_schema') ORDER BY 1;`](../tests/regress/sql/session/pg_catalog.sql#L21) | `42P01 relation "pg_namespace" does not exist` |
| 3 | Unicode string escapes | S | psql imports | [`SELECT U&'d\0061t';`](../tests/regress/sql/session/strings.sql#L43) | `0A000 Unicode escapes with U& are not supported yet` |
| 3 | NUL error position | S | psql diagnostics | [`SELECT E'\000';`](../tests/regress/sql/session/strings.sql#L46) | `22021 invalid byte sequence for encoding "UTF8": 0x00 [position 8] vs no position` |
| 2 | Functions in FROM | M | psql, SQLAlchemy | [`SELECT x FROM unnest(ARRAY[3,1,NULL]) AS x ORDER BY x;`](../tests/regress/sql/types/arrays.sql#L92) | `0A000 functions in FROM is not supported yet` |
| 2 | Primary key error position | S | psql diagnostics | [`CREATE TABLE rg_ct12 (x int, PRIMARY KEY(y));`](../tests/regress/sql/ddl/create_table.sql#L28) | `42703 column "y" named in key does not exist [position 42] vs 30` |
| 2 | CREATE TABLE AS | M | psql staging | [`CREATE TABLE rg_var AS SELECT 1 AS a;`](../tests/regress/sql/ddl/create_table.sql#L47) | `0A000 CREATE TABLE AS is not supported yet` |
| 2 | Table partitioning | L | Django RunSQL | [`CREATE TABLE rg_var (i int) PARTITION BY RANGE (i);`](../tests/regress/sql/ddl/create_table.sql#L49) | `0A000 CREATE TABLE options is not supported yet` |
| 2 | Stored generated columns | M | Django GeneratedField | [`CREATE TABLE rg_var (a int,b int GENERATED ALWAYS AS (a*2) STORED);`](../tests/regress/sql/ddl/create_table.sql#L51) | `0A000 GENERATED on a column is not supported yet` |
| 2 | UPDATE FROM and DELETE USING | M | SQLAlchemy bulk DML | [`UPDATE rg_update a SET n=b.g FROM rg_update b WHERE a.id=b.id;`](../tests/regress/sql/queries/update.sql#L58) | `0A000 UPDATE ... FROM is not supported yet` |
| 2 | FULL JOIN accepts predicates PG rejects | S | SQLAlchemy joins | [`SELECT a.id,b.id FROM rg_join a FULL OUTER JOIN rg_join b ON a.id<b.id ORDER BY a.id,b.id;`](../tests/regress/sql/queries/join.sql#L51) | `SELECT 17 vs PG error 0A000` |
| 2 | LATERAL | M | SQLAlchemy queries | [`SELECT a.id,b.n FROM rg_subselect a CROSS JOIN LATERAL (SELECT a.n+1 AS n) b ORDER BY a.id;`](../tests/regress/sql/queries/subselect.sql#L66) | `0A000 LATERAL is not supported yet` |
| 2 | Signed NaN and hexadecimal float input | S | JDBC numeric input | [`SELECT '-NaN'::float8 AS value;`](../tests/regress/sql/types/float8.sql#L19) | `22P02 invalid input syntax for type double precision: "-NaN"` |
| 2 | Bounded decimal arithmetic | L | Django DecimalField | [`SELECT 1e-20 * (1e-15);`](../tests/regress/sql/types/numeric.sql#L87) | `0A000 numeric values with more than 38 digits are not supported yet` |
| 1 | Qualified OPERATOR syntax | S | psql describe | [`SELECT c.oid::regclass::text, â€¦ WHERE c.relname OPERATOR(pg_catalog.~) '^(rg_psql)$' â€¦`](../tests/regress/sql/clients/psql.sql#L36) | `42601 syntax error at or near "OPERATOR"` |
| 1 | FETCH WITH TIES | M | SQLAlchemy pagination | [`SELECT id FROM rg_limit ORDER BY id FETCH FIRST 3 ROWS WITH TIES;`](../tests/regress/sql/queries/limit.sql#L57) | `0A000 FETCH ... WITH TIES is not supported yet` |
| 1 | Tuple assignment | M | SQLAlchemy updates | [`UPDATE rg_update SET (g,n)=(n,g);`](../tests/regress/sql/queries/update.sql#L59) | `0A000 multiple-column assignment is not supported yet` |
| 1 | Recursive CTEs | L | SQLAlchemy hierarchies | [`WITH RECURSIVE a(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM a WHERE i<5) SELECT * FROM a ORDER BY i;`](../tests/regress/sql/queries/with.sql#L48) | `0A000 WITH RECURSIVE is not supported yet` |
| 1 | Data-changing CTEs | L | SQLAlchemy bulk DML | [`WITH changed AS (DELETE FROM rg_with WHERE id=2 RETURNING *) SELECT * FROM changed ORDER BY id;`](../tests/regress/sql/queries/with.sql#L49) | `0A000 non-SELECT subqueries is not supported yet` |
| 1 | pg_tables | S | psql scripts | [`SELECT tablename,tableowner FROM pg_tables WHERE tablename='rg_cat' ORDER BY 1;`](../tests/regress/sql/session/pg_catalog.sql#L24) | `42P01 relation "pg_tables" does not exist` |
| 1 | pg_indexes | M | psql scripts | [`SELECT indexname,indexdef FROM pg_indexes WHERE tablename='rg_cat' ORDER BY 1;`](../tests/regress/sql/session/pg_catalog.sql#L25) | `42P01 relation "pg_indexes" does not exist` |

## What blocks common clients

These are ordered simple-query probes on trust connections. Only psql's query text came from a live client trace (`psql -E` on PostgreSQL 17).
The others model common sequences. Driver versions, options and protocols can change the order or omit probes. Actual driver connections, migrations and pgbench runs remain unverified.

- **[psql](../tests/regress/sql/clients/psql.sql)** creates and drops the fixture. The first listing for both `\d` and `\dt` selects schema and relation names from `pg_catalog.pg_class` joined to `pg_namespace` and `pg_am` (#2â€“3, `42P01`). The `\d+ rg_psql` lookup (#4) hits `42601` at `OPERATOR(pg_catalog.~)`. Later metadata queries also need arrays and pg_attribute.
- **[JDBC](../tests/regress/sql/clients/jdbc.sql)** gets a row from `SELECT 1` and a parseable PostgreSQL 17 banner. `SELECT version()` (#2) differs in patch, product and compiler text. The first rejected SQL is `SET extra_float_digits = 3` (#3, `0A000`). SHOW transaction_isolation, current_schema() and pg_type lookups also fail.
- **[psycopg](../tests/regress/sql/clients/psycopg.sql)** passes SELECT 1, BEGIN and COMMIT. After the same banner difference, `SET client_encoding TO 'UTF8'` (#5, `0A000`) fails if requested. Basic trust startup did not require that SET in our harness.
- **[node-postgres](../tests/regress/sql/clients/node_pg.sql)** passes SELECT 1 and the BEGIN/SELECT/ROLLBACK sequence. The first error after the banner is `SET application_name TO 'node-postgres'` (#3, `0A000`). Supplying application_name during startup worked in the harness.
- **[SQLAlchemy reflection](../tests/regress/sql/clients/sqlalchemy.sql)** creates the table and receives a different banner from `SELECT pg_catalog.version()`. `SELECT current_schema()` (#3) gives `42883`. The table listing (#6) then lacks pg_class. Column, constraint and index reflection also need pg_attribute, pg_constraint, regclass and formatting functions.
- **[Django migrations](../tests/regress/sql/clients/django.sql)** can create, read and drop the simple fixture. The first table discovery query (#2) selects relname, kind and obj_description from pg_class joined to pg_namespace (`42P01`). Generated keys, foreign keys and savepoints would also block typical migrations.
- **[pgbench](../tests/regress/sql/clients/pgbench.sql)** creates three reduced tables. `CREATE TABLE rg_pb_history (tid int,bid int,aid int,delta int,mtime timestamp,filler char(22))` (#4) fails with `0A000`. COPY, primary keys, VACUUM ANALYZE, balance updates and lookup pass. The history INSERT hits unsupported CURRENT_TIMESTAMP and END reports ROLLBACK.

For client access, prioritize session settings and identity, followed by pg_class, pg_namespace, pg_attribute, pg_type and the related lookup functions. The smallest measured pgbench path needs timestamp storage and CURRENT_TIMESTAMP before a committed transaction can be checked.

## Reproduce

Run in Git Bash from the parent of the regress worktree with the assigned scripts, WSL build copy and cached postgres:17-alpine image (17.11, C locale).
Start with both ports free. The runner creates a new data directory for each run. The checkout needs the corpus alongside the measured engine.

```sh
git -C rattledb rev-parse HEAD
sh scripts/sync.sh && wsl -d Ubuntu-24.04 -- bash -s -- regress build //crates/rattled < scripts/bt.sh
cd rattledb/tests
export RATTLEDB_REF_NAME=rattledb-ref-regress RATTLEDB_REF_PORT=54351
(cd e2e && ./reference.sh start)
cd regress
# Only to regenerate the checked-in transcripts on a clean PostgreSQL 17.11
python -B run.py --record --server 127.0.0.1:54351
python -B run.py --check --server 127.0.0.1:54351
(cd ../e2e && ./reference.sh stop)
python -B run.py --check --server 127.0.0.1:47351 --manage-rattled --jsonl rattledb.jsonl
# The preceding check exits 1 on mismatches.
python -B rank.py rattledb.jsonl
```

[Runner details](../tests/regress/README.md) cover deadlines, comparison and server management.
