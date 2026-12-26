# PostgreSQL 17 compatibility

Durable rattleDB matches **3,911 of 3,919** PostgreSQL 17.11 statements in the
sequential corpus, measured on 2026-12-22.

| Area | Matched | Total | Output differences | SQLSTATE differences | Unsupported |
|---|---:|---:|---:|---:|---:|
| Clients | 132 | 136 | 4 | 0 | 0 |
| DDL | 388 | 391 | 3 | 0 | 0 |
| Queries | 962 | 962 | 0 | 0 | 0 |
| Session | 843 | 844 | 1 | 0 | 0 |
| Types | 1,586 | 1,586 | 0 | 0 | 0 |
| Total | 3,911 | 3,919 | 8 | 0 | 0 |

The eight: four clients ask for `version()`, which names rattleDB; which
duplicate key CREATE UNIQUE INDEX reports when there are several; the error
position, though not the message, of an unknown and of a repeated column in
PRIMARY KEY; and the last digit of `tan(4)`.
[The corpus README](../tests/regress/README.md) says how to run it.
See the [client checks](catalog.md#reproducing-client-checks) for psql and
pg_dump.

## Rules

[Rules](rules.md) behave as in PostgreSQL, except that rule DDL doesn't stop
readers, an action's own result set isn't sent, and functions in actions are
found by name in the creator's `search_path`; the page lists the rest.
`tests/e2e/cases/rules.sql` records it.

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
list, [BRIN, SP-GiST](indexes.md#brin) and geometric GiST indexes kept as
B+trees, and `bloom`'s hashed pairs in place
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

## ORM test suites

The frameworks' own test suites run twice on the same machine with the same
settings, once against PostgreSQL 17 and once against rattleDB. A gap is a
test that passes on PostgreSQL and not on rattleDB. SQLAlchemy and Django
ran on 0.2.0-alpha on 2026-12-25, Prisma and Rails on 0.3.0-alpha on
2026-12-26. SQLAlchemy ran its `dialect/postgresql`, `sql`, `orm`, `engine`
and `base` tests, Django everything, Prisma and Rails their PostgreSQL tests.

| Suite | PostgreSQL passes | rattleDB passes of those |
|---|---:|---:|
| SQLAlchemy 2.1.10 | 33,110 | 33,107 |
| Django 6.1.4 | 14,293 | 14,280 |
| Prisma 7.10.1 | 1,338 | 1,281 |
| Rails 8.1.4.1 Active Record | 10,158 | 10,148 |

Of the 57 gaps in Prisma, 55 have one cause: its `typedSql` generator cannot
read the parameters and results of an enum type (`incorrect binary data
format`). One expects updated rows in the order of insertion, without an
`ORDER BY`, and one creates a row with a `citext` column.

Of the 10 gaps in Rails, 6 need foreign tables. Two block themselves until
something ends one of their sessions: they change the schema of one database
while a transaction that did the same in a second database is still open, and
rattleDB lets [one such transaction](locks.md#what-runs-privately) run at a
time on the whole server. The run ended the idle session after two minutes;
one of the two then passed, and counts as a gap. The others write to
`pg_depend` and go on after a serialization failure inside a savepoint.

Most of the gaps in SQLAlchemy and Django need collations rattleDB doesn't
have: `en_US` and the ICU ones (2 in SQLAlchemy, 7 in Django). The others are
a type lookup on a materialized view, a foreign data wrapper, two extension
tests, the order of ties in `ORDER BY field[1]`, the line count of a UNION's
EXPLAIN and one constraint test whose result is missing from the log.

The order of ties is not a gap that can be closed: neither server promises
one, and PostgreSQL's is that of its unstable quicksort over the nine rows.

## ORM catalog queries and time zones

[Qualified names](query.md#qualified-names) (`schema.table.column`,
`rattledb.schema.table.column`, `schema.table.*`, `OPERATOR(pg_catalog.=)`
including with ANY/ALL) and [named IANA zones](datetime.md#named-zones)
match PostgreSQL 17 in three e2e files: `qualified_names` (111
statements), `timezones` (127: ten zones in both hemispheres, DST gaps and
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
| `t.f` for a built-in function `f` other than `count`, `to_json`, `to_jsonb` and `row_to_json` | accepted | 42703 |
| `RENAME ATTRIBUTE` that a view uses | the view follows | 0A000 |
| `DROP TYPE` of a type that a `CHECK` or an index names only after `RETURNING` | not always recorded: it can drop the type and then fail with `cache lookup failed` | 2BP01 |
| A SQL function returning `record` whose columns don't match the call | 42P13 or 22001 with a `during startup` context, before its statements run | the same error without the context, after they ran (and are rolled back) |
| `lo_import`, `lo_export` of server files ([large objects](large_objects.md)) | accepted for a superuser | 0A000 |
| Collations that don't compare bytes (`en_US`, ICU, nondeterministic) | accepted | 42704, or 0A000 for `CREATE COLLATION` ([settings](settings.md#collations)) |
| Conflicting implicit collations, and explicit ones across `CASE`, `UNION` or function arguments | 42P22, 42P21 | accepted |
| `gist_hstore_ops` | GiST index | 0A000 |
| `gist_ltree_ops`, `gist__ltree_ops` | GiST index | read the whole column |
| GiST, SP-GiST and hash indexes and exclusion constraints over a range type made by CREATE TYPE | built | refused: 0A000 |
| A range type's `COLLATION` other than C, and `SUBTYPE_OPCLASS` other than the subtype's default | used | 0A000 |
| `ALTER TYPE` of a multirange made by CREATE TYPE | changes it | 0A000 |
| Constructors of a range type after `SET SCHEMA` | stay in the old schema | follow the range type |
| A constructor of a range type made by CREATE TYPE in a generated column, an index expression or predicate, or a domain's default or check | accepted | 42883 |
| Dropping a `subtype_diff` function that a range type names | refused: 2BP01 | dropped; pg_range keeps no reference |
| GiST and SP-GiST over the [geometric types](geometry.md) | bounding boxes, KNN ordering | read the whole column; `<->` order is a sort |
| `UPDATE ... SET b[1] = point` that puts a box's corners out of order | keeps them as assigned | stores the upper right one first |
| `IS DISTINCT FROM`, `NULLIF` and array equality over geometric values | 42883 | accepted |
| Ordered-set and hypothetical-set `CREATE AGGREGATE`, temporary aggregates and operators | accepted | 0A000 |
| Built-in support function of an aggregate or operator outside the listed ones | accepted | 42883 |
| `CREATE OPERATOR CLASS`, `OPERATOR FAMILY` | accepted | 0A000 |
| Operator naming a commutator or negator that doesn't exist yet | shell operator | the name is kept, no row |
| `DROP OPERATOR` of one that only a table expression stored before rattleDB recorded operators uses, or a quantified `x op ANY (...)` in a CHECK, default or index | refused (2BP01) | accepted: the stored expression holds only the function or the written name |
| `DROP OPERATOR` of one that only a SQL-standard function body or an argument default uses | refused (2BP01) | accepted |
| `ALTER OPERATOR ... SET SCHEMA` of one that a view uses | the view follows | accepted: the view looks the written name up again |
| `regoperator` | reads names too | print only |
| A built-in function over a type with an implicit cast (`abs(money2)`) | takes it | 42883 |
| Errors in SQL inside a PL/pgSQL body | at CREATE | at the call |
| Columns and result types of a quoted SQL body | checked at CREATE | at the call |
| `(SELECT ... FROM (SELECT ... WHERE a = outer.b) s)` | correlates | 42P01 |
| `pg_temp.x` in CREATE TYPE, DOMAIN, FUNCTION | temporary object | refused |
| `pg_get_viewdef` of a view with SQL/JSON aggregates, `row(t.*)`, a SEARCH or CYCLE clause or a VARIADIC argument | prints the parsed query | prints the source text |
| `AT TIME ZONE`, `TRIM` and `SUBSTRING ... FROM` in a stored CHECK, default or index expression, printed back | SQL syntax | the plain function call |
| `COPY ... (ENCODING ...)` with an encoding other than UTF8, LATIN1 and SQL_ASCII | converts | 22023 |
| A system column in COPY's WHERE | accepted | 42703 |
| A server file or program in COPY | superusers | 0A000 |
| `XMLTABLE`, `XMLSERIALIZE ... INDENT`, the `table_to_xml` family, XPath's `namespace` axis and `id()` ([XML](xml.md#xpath)) | supported | 0A000, or 42883 for the family |
| `'z'::"char"` | type `"char"` | bpchar |
| Columns of type `int2vector` and `oidvector` | accepted | 42704; the catalogs' own columns print as in PostgreSQL |
| Columns of type `"char"` | one byte, type 18 | text of any length, reported as `bpchar` |
| A missing function called with its database, `db.public.f(1)` | the message names `db.public.f` | the message names `public.f` |
| `COALESCE`, `CASE`, `ARRAY[...]` or `UNION` over different string types (`varchar` and `text`, `char` and `varchar`) | the first type unless only it converts to the other | `text`; `char` loses its padding |
| An error in the text of an enum, domain, `oid` or `reg*` parameter | at Bind, with the parameter in CONTEXT | at Execute, without CONTEXT |
| `coalesce(name_column, "char_column")` | 42804 | the `name` value |
| A view or `CREATE TABLE AS` column made of `NULL::anyarray`, `anyelement`, `"any"`, `record` or `cstring` | 42P16 | a `text` column |
| `CASE ... THEN NULL ELSE name_col END` over a system catalog's column | name | text |
| pg_attribute system columns (ctid, xmin, ...) | listed | absent (the columns themselves are readable) |
| More than 500 `UNION`s in a chain, 128 queries nested in each other, or nested expressions over 5,000 operators deep in total (long chains of AND or OR don't count) | accepted while its stack allows | 54001; a VALUES list has no such limit |
| A select-list sub-query repeated through `GROUP BY`, `ORDER BY` or `WITH RECURSIVE`, nested until its copies hold more than 4,096 queries | accepted | 54001 |
| `ALTER COLUMN TYPE` of a partitioned table's column that a foreign key references | changes both | 0A000 |
| Domain NOT NULL as a pg_constraint row | `NOT NULL` row | absent |
| `select` of a constant that a domain's check refuses | the row description, then the error | the error alone |
| tzdata | as built | host files under `--timezone-dir` |
| SQL/JSON in a stored expression's text (`pg_get_constraintdef`, `pg_get_indexdef`, column defaults) | shows the types that literals and the context item are cast to, as in `JSON_VALUE('1'::text, …) = 'x'::mood` | leaves those casts out |
| SQL/JSON in a view's text (`pg_get_viewdef`) | prints JSON_TABLE, the JSON aggregates and every PASSING path | prints scalar forms only; a view over JSON_TABLE has no definition text |
| `JSON_ARRAY(query)` whose column is an array | nests each array | flattens the elements |
| The path name `AS name` in JSON_TABLE | appears in plans and view text | only checked for duplicates |
| `JSON_SERIALIZE` of a `jsonb` value | returns the value's binary form as text | returns its JSON text |
| SQL/JSON nested about 200 calls or `NESTED PATH`s deep, or `IS JSON` on a document about 100 levels deep | accepted | 54001 from the parser; `IS JSON` says false |
| `json_agg_strict`, `json_object_agg_strict`, `_unique` and `_unique_strict` | listed in `pg_proc` | work, but aren't listed |
| `PREPARE` of a statement that the role may not run | accepted; `EXECUTE` fails | 42501 already at `PREPARE` |
| `PREPARE TRANSACTION` when a deferred trigger's function changes the schema | accepted | 0A000 |
| A function called in an UPDATE changes a row that the statement has already passed | both changes apply | 27000, because every row's new values are computed before the first is written |
| A function called in a `SELECT … FOR UPDATE` changes a row that the query has already found | the row is in the result | it is left out: rows are locked after all of them are found |
| MERGE on a row that an earlier query of the same WITH deleted | 21000 | takes the row as not matched |
| BEFORE STATEMENT triggers of several writers in one WITH | fire as each writer starts | may fire in another order |
| AFTER ROW triggers of a writer in a WITH and of the query that reads its rows | fire in turns, row by row | the writer's fire first |
| `login` event triggers | run at login | `CREATE EVENT TRIGGER ... ON login` returns `0A000` |
| `CREATE LANGUAGE ... HANDLER` other than PL/pgSQL's own, and replacing PL/pgSQL without `TRUSTED`, `INLINE` or `VALIDATOR` | changes the languages | error `0A000` |
| A user operator in a policy clause without a subquery | accepted | 42883 at CREATE POLICY |
| Deferrable UNIQUE and exclusion constraints under `session_replication_role = replica` or `DISABLE TRIGGER ALL` | not checked, since internal triggers do it | enforced |
| The internal triggers of foreign keys in `pg_trigger` | listed | not listed; `ENABLE` and `DISABLE TRIGGER ALL` do switch the keys |
| `DROP TABLE a, b` in `pg_event_trigger_dropped_objects()` | lists `b` first | lists `a` first |
| `time(7)` and the like in a column definition | warns twice | warns once |
| A quoted name that starts with `#user:` or `#type:` | accepted | 42939; stored definitions use these |
| `client_encoding` other than UTF8, LATIN1 and SQL_ASCII | converts | 22023 |
| `CREATE INDEX ... USING` an index access method made with `CREATE ACCESS METHOD` | builds the index | 42704 |
| `default_table_access_method` naming such a method, as `pg_dump` writes for its tables | accepted | refused; only `heap` |
| `ALTER TABLE ... SET ACCESS METHOD` | rewrites | not supported |
| Column default of an interval type, printed back | `'...'::interval day to second` | the text as written, `::interval` |
| `oid`, `name` and `reg*` values ([how they are stored](objects.md#object-identifier-types)): arithmetic and `sum` on `oid`; a composite field of these types; a domain over them; `RAISE` of a `reg*` variable | `42883`; own type; own type and input rules; prints the name | accepted; `bigint` or `text`; `bigint` or `text`; prints the number |
| A `CHECK`, default, generated column or index expression with a prefix operator other than `+`, `-` and `NOT`, as in `CHECK (@ x < 5)` or `CHECK (~i < 0)` | accepted | the statement is refused with `XX001` |
| `CREATE CAST` from `oid`, `name` or a `reg*` type | makes the cast | warns that the source is a domain and ignores the cast |
| `CALL p(x)` in PL/pgSQL with an `oid`, `name` or `reg*` variable for an `INOUT` parameter | sets the variable | `42601`, not writable |
| `DROP EXTENSION pg_trgm` while a table definition uses `<->` on geometric or text search types | drops it | `2BP01`; with `CASCADE` it drops that constraint or index too |
| Row type of a relation as an array column (`orm_mv[]`) | accepted | 42704; the array type is only listed in `pg_type` |
| A stored `pg_catalog.f(...)` call when a user function shadows `f` | stays built in | resolved by name again |
| `char(n) ~ 'x$'` | matches against the padded value | strips the padding first (`LIKE` keeps it) |
| Type of `current_user`, `current_catalog` and the like | `name` | `text`, also from `SELECT * FROM current_user` |
| The notice of `DROP EXTENSION ... CASCADE` | every object dropped | those that use the extension itself |
| `TABLESAMPLE` | its own row choice | another; the same seed still repeats |
| Extended statistics | dependencies and MCV lists, used by the planner | `n_distinct` only, not used by the planner |
| `pg_depend` for a user operator in a view | the operator | its function |
| Counters of `pg_stat_io` | counted | 0 where PostgreSQL has a number; `stats_reset` is NULL |
| Built-in rows of `pg_operator` | 799 | 753: not those of types that rattleDB lacks |
| Built-in rows of `pg_conversion` | 128 | the two between UTF8 and LATIN1, with `conproc` 0 |
| Descriptions of built-in operators and casts' functions, as `\do+` shows | present | NULL |
| A view or `CREATE TABLE AS` column computed in a subquery or CTE and passed through, and the `pg_depend` row of a column collation | the collation of the expression | the default |
| `CREATE TABLE x AS` a query of `pg_class` | the query doesn't see `x` | it does; a materialized view's query doesn't, where PostgreSQL's does |
| `pg_rewrite.ev_action` | the query as a node tree | `<>` |
| `stxkeys` and `pg_ndistinct` numbers after `DROP COLUMN` | keep the columns' numbers | follow the columns' new places, as all `attnum`s here |
| A text, `bytea` or json value over 1,073,741,823 bytes | mostly XX000 "invalid memory alloc request size", 54000 in some functions | 54000 always |

Error fields, type names, parameter types and these catalog rows are compared
with PostgreSQL in `error_fields`, `reg_types`, `orm_catalog` and the protocol
transcripts. Known differences: `timestamp(9)` is cut to 6 without the warning,
`generic_plans` counts only statements without parameters, and EXPLAIN of a set
operation has no `Subquery Scan` nodes.

## Two-phase commit

[`PREPARE TRANSACTION`](mvcc.md#two-phase-commit), `COMMIT PREPARED` and
`ROLLBACK PREPARED` work with `max_prepared_transactions` above 0.

| Case | PostgreSQL 17 | rattleDB |
|---|---|---|
| `PREPARE TRANSACTION` after DDL | accepted | 0A000, and rolls back |
| `PREPARE TRANSACTION` after a `DO` | prepares it | `0A000` |
| A prepared transaction that ran `CALL`, `TRUNCATE` or another statement on the serialized path | blocks the rows it wrote | holds writer admission, so every other writer of the database waits |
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
they cause, and so does DDL that makes
[new objects](locks.md#new-objects), comments, grants, revokes and replaces
functions and views, as do MERGE and COPY FROM; effectful routines and other
DDL serialize writers (the
[full list](locks.md#what-runs-privately)), also those of other databases,
until their transaction ends. Two transactions that have both
written or defined something and then both need that serialized path can't
both go on: one gets `40P01`, also where PostgreSQL has no conflict, as
between two migrations that each alter or drop older tables. A REPEATABLE
READ transaction that writes after another committed a private GRANT,
COMMENT or replacement gets `40001`, where PostgreSQL goes on. Two transactions that create the
same name get `42P07` or `42710` where PostgreSQL raises `23505`. Upserts wait for
in-progress conflicting writers and raise `21000` and RR `40001` as
PostgreSQL does. [COPY FROM](locks.md#copy-from) reads all of the data
before it writes, so it reports a bad row only at the end. nextval is cluster-wide and never reissues a value
after rollback or crash. Transactions get their ID at the first write
(txid_current, backend_xid); pg_current_xact_id returns bigint, not
xid8. pg_locks and Lock wait events follow PostgreSQL's
transactionid/tuple shape. A stale RR upgrade to serialized execution
can still raise `40001` on unrelated changes. SERIALIZABLE runs
concurrently with predicate-locking [SSI](mvcc.md#serializable-snapshot-isolation),
raising `40001` on write skew, phantom write skew, read-only anomalies
and 3-transaction rw-cycles while reporting `SIReadLock` in `pg_locks`.
Such a failure inside a savepoint ends the whole transaction: after
ROLLBACK TO SAVEPOINT every statement gets `40001` again, where PostgreSQL
sometimes lets the transaction go on.

The [isolation runner](../tests/isolation/run.py) matched all 7,280
steps in 781 schedules recorded on PostgreSQL 17.11, including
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
`pg_stat_statements` with normalized text. `ANALYZE` reads beside writers, and
a background worker [analyzes changed tables](statistics.md#automatic-analyze).
There is no automatic `VACUUM`. Deviations are listed there.
`pg_stat_ssl` covers the current session. [Operations](backup.md) includes
live `pg_stat_activity` (with row and table lock waits as `Lock` wait
events), backend signals, physical sender and receiver
views, archival recovery and PostgreSQL 17 base backup transport.
WAL and data files remain rattleDB-specific. A recovery target before the
backup end fails with PostgreSQL's message as 55000 (PostgreSQL: FATAL,
no SQLSTATE); a missing target also fails as 55000.
No TLS 1.2, RSA certificates, client certificates or session tickets.

## Connections

`--max-connections` (default 100) limits sessions, the last
`superuser_reserved_connections` (3) of them kept for superusers
([limit](auth.md#connection-limit)). Differences: replication connections need
no slot and have no limit of their own (`max_wal_senders`), `reserved_connections`
is not there, and a socket that has not logged in is turned away when newer
ones need its place.

## Migration and tool statements

SELECT INTO, unlogged tables, index maintenance, CLUSTER and the
[system columns](query.md#system-columns) are in. Differences:

- Unlogged tables are fully logged and replicated. Unlogged sequences give 0A000,
  also from `ALTER SEQUENCE .. SET UNLOGGED`.
- `deduplicate_items` is recorded and changes nothing. `siglen` is checked
  and reported, and sizes nothing. `WITH (..)`
  on a UNIQUE or PRIMARY KEY constraint takes only what it took before.
- A built-in type that a user type hides, with `pg_catalog` last on the path,
  is still shown without its schema.
- CONCURRENTLY takes the ordinary locks. CLUSTER moves no rows and, with
  VERBOSE, sends no INFO. REINDEX SYSTEM does nothing, and REINDEX DATABASE
  skips tables the role does not own.
- `VACUUM` finds the free room of a table's pages and shrinks no file: empty
  pages at the end of a heap stay (PostgreSQL cuts them off). Index pages
  that became empty are used again, apart from inner pages and the first leaf
  under each ([btree](btree.md#pages-used-again)). `VACUUM FULL` rewrites the
  table and its indexes. Both hold off writers, and `VACUUM FULL` waits for every open
  transaction of the database, not just those that used the table
  ([space](statistics.md#analyze-and-vacuum)).
- [EXPLAIN](explain.md) takes every option and format, but has no costs and
  counts rows only for the whole statement.
- `xmin` is per transaction, not per subtransaction. `ctid` stays where an
  update fits in place. `cmin` and `cmax` are 0, `xmax` is 0 outside DELETE and
  ON CONFLICT DO UPDATE RETURNING, and `pg_typeof(cmin)` says `xid`.
- System columns are not available to MERGE's target, ON CONFLICT DO UPDATE's
  SET and WHERE, policies or trigger WHEN (42703).
- `count(DISTINCT xmin)` works, where PostgreSQL finds no ordering for `xid`.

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

## Memory

PostgreSQL spills to disk. rattleDB holds a statement's rows in memory and
refuses a statement over `RATTLEDB_QUERY_MEMORY` with `53200`; see
[queries](query.md#memory). `work_mem` changes nothing.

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
  Run the transaction again.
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
only the `simple`, `english` and `french` configurations are built in (other
languages raise `42704`), `0A000` for `CREATE`/`ALTER`/`DROP TEXT SEARCH
DICTIONARY`, `PARSER` and `TEMPLATE`, and built-in configurations can't be
changed. The `fts_*` and `search_*` e2e cases are recorded from PostgreSQL 17.11.

## Typed tables

`CREATE TABLE ... OF type`, `ALTER TABLE ... OF` and `NOT OF` work, and
`ALTER TYPE ... CASCADE` changes the typed tables with the type, and dropping
the type, its schema or its owner's objects with `CASCADE` drops them.
Identity and collation options on their columns raise `0A000`. The columns
keep the length and precision of the type's attributes.

## Extensions

[Extensions](extensions.md#differences-from-postgresql) lists what each
built-in extension provides and where it differs: pgcrypto has no OpenPGP, DES or Blowfish ciphers, and pg_trgm's
`gist_trgm_ops` orders no results by distance. ltree's GiST classes do not
narrow a search.
