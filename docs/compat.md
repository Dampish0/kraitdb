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
list, `0A000` for `brin` and `spgist`, and `bloom`'s hashed pairs in place
of signatures. `ON
CONFLICT DO NOTHING` does not arbitrate hash or GiST exclusion constraints:
the insert raises `23P01` (`42704` with `ON CONSTRAINT`) where PostgreSQL
skips the row.

## Table inheritance

[Inheritance](inheritance.md) (`INHERITS`, `ALTER TABLE ... [NO] INHERIT`,
`ONLY`, merged columns and constraints, the cascade of ALTER TABLE and DROP
TABLE) matches PostgreSQL 17 in two e2e files, `inheritance` (184
statements) and `inheritance_ddl` (134). Known differences: rattleDB takes
no shared locks on temporary children, so `pg_locks` lists none; the rest
are in [inheritance.md](inheritance.md#differences).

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
| `COMMENT ON` a language | accepted | 0A000 |
| `lo_import`, `lo_export` of server files ([large objects](large_objects.md)) | accepted for a superuser | 0A000 |
| Collations that don't compare bytes (`en_US`, ICU, nondeterministic) | accepted | 42704, or 0A000 for `CREATE COLLATION` ([settings](settings.md#collations)) |
| Conflicting implicit collations, and explicit ones across `CASE`, `UNION` or function arguments | 42P22, 42P21 | accepted |
| `gist_hstore_ops` | GiST index | 0A000 |
| GiST, SP-GiST and hash indexes and exclusion constraints over a range type made by CREATE TYPE | built | refused: 0A000 |
| A range type's `COLLATION` other than C, and `SUBTYPE_OPCLASS` other than the subtype's default | used | 0A000 |
| `ALTER TYPE` of a multirange made by CREATE TYPE | changes it | 0A000 |
| Constructors of a range type after `SET SCHEMA` | stay in the old schema | follow the range type |
| A constructor of a range type made by CREATE TYPE in a generated column, an index expression or predicate, or a domain's default or check | accepted | 42883 |
| Dropping a `subtype_diff` function that a range type names | refused: 2BP01 | dropped; pg_range keeps no reference |
| GiST and SP-GiST over the [geometric types](geometry.md), and exclusion constraints over them | index, KNN ordering | 0A000 |
| `UPDATE ... SET p[0] = 9`, one coordinate or corner of a geometric value | changes it | 0A000 |
| `IS DISTINCT FROM`, `GREATEST`, `NULLIF` and array equality over geometric values | 42883 | accepted |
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
| `pg_get_viewdef` of a view with SQL/JSON aggregates, `row(t.*)`, a SEARCH or CYCLE clause, a VARIADIC argument or `make_interval(days => 1)` | prints the parsed query | prints the source text |
| `AT TIME ZONE`, `TRIM` and `SUBSTRING ... FROM` in a stored CHECK, default or index expression, printed back | SQL syntax | the plain function call |
| `'z'::"char"` | type `"char"` | bpchar |
| `array_agg(name)`, `ARRAY(SELECT name ...)` | `name[]` (1003) | `text[]` (1009) |
| `CASE ... THEN NULL ELSE name_col END` | name | text |
| pg_attribute system columns (ctid, xmin, ...) | listed | absent (the columns themselves are readable) |
| LATERAL inside a parenthesized join | sees the tables left of the whole join | sees those inside the parentheses |
| A chain of more than 64 written `UNION`s | accepted | 54001; a VALUES list has no such limit |
| `ALTER COLUMN TYPE` of a partitioned table's column that a foreign key references | changes both | 0A000 |
| Domain NOT NULL as a pg_constraint row | `NOT NULL` row | absent |
| tzdata | as built | host files under `--timezone-dir` |
| SQL/JSON in a view's text (`pg_get_viewdef`) | prints JSON_TABLE, the JSON aggregates and every PASSING path | prints scalar forms only; a view over JSON_TABLE has no definition text |
| `JSON_ARRAY(query)` whose column is an array | nests each array | flattens the elements |
| The path name `AS name` in JSON_TABLE | appears in plans and view text | only checked for duplicates |
| `JSON_SERIALIZE` of a `jsonb` value | returns the value's binary form as text | returns its JSON text |
| SQL/JSON nested about 200 calls or `NESTED PATH`s deep, or `IS JSON` on a document about 100 levels deep | accepted | 54001 from the parser; `IS JSON` says false |
| `json_agg_strict`, `json_object_agg_strict`, `_unique` and `_unique_strict` | listed in `pg_proc` | work, but aren't listed |
| `login` event triggers | run at login | `CREATE EVENT TRIGGER ... ON login` returns `0A000` |
| `ENABLE REPLICA` event triggers, `session_replication_role = replica` | the setting can be changed | it can't, so these fire only while applying a subscription |
| `DROP TABLE a, b` in `pg_event_trigger_dropped_objects()` | lists `b` first | lists `a` first |
| `DROP ROLE` of a role that owns an event trigger | refused (`2BP01`) | accepted |
| `time(7)`, `timestamp(7)`, `interval(7)` | warns and uses 6 | uses 6 without the warning |
| Type modifiers of composite type fields, `(v varchar(3))` | enforced | ignored |
| `client_encoding` other than UTF8 | converts | 22023 |
| `SET c.j['k'] = ...`, a jsonb or hstore subscript inside a path or from `INSERT ... SELECT` | accepted | 0A000 |
| Column default of an interval type, printed back | `'...'::interval day to second` | the text as written, `::interval` |
| Row type of a relation as an array column (`orm_mv[]`) | accepted | 42704; the array type is only listed in `pg_type` |
| A stored `pg_catalog.f(...)` call when a user function shadows `f` | stays built in | resolved by name again |
| `char(n) ~ 'x$'` | matches against the padded value | strips the padding first (`LIKE` keeps it) |
| Type of `current_user`, `current_catalog` and the like | `name` | `text`, also from `SELECT * FROM current_user` |
| `DROP EXTENSION ... CASCADE` over dependent indexes (`bloom`, `btree_gist`) | drops them | 0A000 |
| `TABLESAMPLE` | its own row choice | another; the same seed still repeats |
| `FOR UPDATE` on a table with `TABLESAMPLE` | locks the sampled rows | error `0A000` |
| Extended statistics | dependencies and MCV lists, used by the planner | `n_distinct` only, not used by the planner |
| `pg_depend` for a user operator in a view | the operator | its function |
| `pg_attribute.attcollation` of a column of a view or of `CREATE TABLE AS`, and its `pg_depend` row | the collation of the expression | the default |
| `CREATE TABLE x AS` a query of `pg_class` | the query doesn't see `x` | it does; a materialized view's query doesn't, where PostgreSQL's does |
| `pg_rewrite.ev_action` | the query as a node tree | `<>` |
| `stxkeys` and `pg_ndistinct` numbers after `DROP COLUMN` | keep the columns' numbers | follow the columns' new places, as all `attnum`s here |

## Two-phase commit

[`PREPARE TRANSACTION`](mvcc.md#two-phase-commit), `COMMIT PREPARED` and
`ROLLBACK PREPARED` work with `max_prepared_transactions` above 0.

| Case | PostgreSQL 17 | rattleDB |
|---|---|---|
| `PREPARE TRANSACTION` after DDL | accepted | 0A000, and rolls back |
| A prepared transaction that ran `COPY FROM`, `DO`, `CALL`, `TRUNCATE` or `MERGE` | blocks the rows it wrote | holds writer admission, so every other writer of the database waits |
| Such a transaction's `xmin` after COMMIT PREPARED | `pg_prepared_xacts.transaction` | a newer ID |
| A prepared transaction that wrote rows, then DDL, VACUUM FULL or a serialized write of the database | waits only on the tables it uses | waits for any table |
| SSI conflicts of a prepared serializable transaction after a restart | still checked | forgotten; its row locks remain |
| A standby read of a table a prepared transaction truncated | waits for its lock | reads the committed rows |
| `DROP DATABASE` of one with prepared transactions and other sessions | names both in DETAIL | reports the sessions first |

## Concurrent transactions

[Private writers](mvcc.md) use the committed statement cut in READ
COMMITTED and READ UNCOMMITTED. REPEATABLE READ keeps its first query
cut. [Row locks](locks.md) support all four modes, OF, NOWAIT and
SKIP LOCKED. Plain INSERT, UPDATE and DELETE, ON CONFLICT upserts,
sequence calls and serial or identity defaults, locking SELECT and
LOCK TABLE run privately, with the triggers and referential actions
they cause; COPY, effectful routines and DDL serialize writers (the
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
- A parenthesized `(SELECT ... INTO t) UNION ...` is refused.
- [EXPLAIN](explain.md) takes every option and format, but has no costs and
  counts rows only for the whole statement.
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

- `WHERE CURRENT OF` works for [simple queries](query.md#where-current-of),
  not through views.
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
