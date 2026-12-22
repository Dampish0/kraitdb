# Views, session relations and named types

The [catalog format](catalog.md#persistence-and-visibility) describes recovery
and the additional record tags. All persistent objects use the same store
transaction as the statement that defines them. The examples below use a fresh database.

## Ordinary views

    CREATE TABLE readings(id integer PRIMARY KEY, n integer);
    CREATE VIEW positive AS SELECT id,n FROM readings WHERE n > 0
      WITH CASCADED CHECK OPTION;
    INSERT INTO positive VALUES (1,5);
    EXPLAIN (COSTS OFF) SELECT * FROM positive WHERE id=1;
    SELECT pg_get_viewdef('positive'::regclass);

A FROM reference is resolved to the original relation OID when
creating the view. Planning rebinds the query and pushes simple comparisons
on projected columns into eligible inputs. The outer query rechecks its
predicate. A view chain has an independent limit of 16 expansions.

INSERT, UPDATE, DELETE and MERGE on a view over one relation go to that
relation. Columns that are expressions, subqueries included, can be read
and returned but not written (0A000). The base tuple locator is preserved. Each layer checks visibility against its own input. LOCAL
checks the current filter and any underlying explicit checks. CASCADED
also checks the underlying filters. A matching row-level INSTEAD OF
trigger takes precedence over automatic rewriting. Returning NULL skips
that row. DROP checks transitive dependencies on recorded FROM entries.

`*` and `t.*` are stored as the columns they stand for, so a column added
later doesn't join in. When an input column is renamed, the view keeps its
old names for that relation and finds the columns by position: the view's
output and its other expressions don't change, and a new column may take the
old name. CHECK constraints, foreign keys, triggers (`UPDATE OF`, `WHEN`) and
row policies follow a rename too.

`pg_get_viewdef` prints simple projections and predicates as PostgreSQL does.
Other shapes print the original SELECT, with renamed inputs written as
`table AS alias(old, names)`. Column dependencies use conservative
identifier matching. Rebinding checks the original input and routine OIDs.
See [privileges through views](roles.md#privileges-through-views).
A view that shows system columns such as `ctid` can't be written.
Security barriers and rewrite rules are unsupported.

## Materialized views

    CREATE MATERIALIZED VIEW saved AS SELECT id,n FROM readings WITH NO DATA;
    REFRESH MATERIALIZED VIEW saved;
    CREATE UNIQUE INDEX saved_id ON saved(id);
    REFRESH MATERIALIZED VIEW CONCURRENTLY saved;

A heap and ordinary indexes store the snapshot. An unpopulated view
rejects reads until a refresh with data. CONCURRENTLY requires a populated
view and a unique index. Refresh replaces rows and maintains indexes
under the single writer reservation. Readers wait during the refresh.

## CREATE TABLE AS

    CREATE TABLE positive_copy AS SELECT * FROM positive;
    CREATE TABLE empty_copy (key, reading) AS SELECT id,n FROM positive WITH NO DATA;

The query binds before the target name enters the catalog. Permanent
and temporary copies use the same result column and population logic
as materialized views. A copy has no stored query to refresh.

## Temporary tables

    CREATE TEMP TABLE stage AS SELECT * FROM readings;
    BEGIN;
    CREATE TEMP TABLE work(id int PRIMARY KEY) ON COMMIT DELETE ROWS;
    INSERT INTO work SELECT id FROM stage;
    COMMIT;
    SELECT count(*) FROM work;

Each connection owns a private namespace, heaps, ordered indexes and
temporary views. The session lends these to the writer for each batch.
Transaction marks include the memory undo depth. Committing runs the
specified action, PRESERVE ROWS by default. Local objects consume memory
until dropped or disconnected. They create no files and the standby
receives no changes. The numeric namespace suffix uses the backend PID.
Local index range scans filter ordered keys in memory. Temporary routines,
types and triggers and implicit conversion of a permanent view to TEMP
are unsupported.

## Named types

    CREATE TYPE mood AS ENUM ('cold','warm','hot');
    ALTER TYPE mood ADD VALUE 'cool' BEFORE 'warm';
    CREATE DOMAIN score AS integer DEFAULT 1 CHECK (VALUE BETWEEN 0 AND 100);
    CREATE TYPE pair AS (i integer, v text);
    CREATE TABLE samples(s score, m mood, p pair);
    INSERT INTO samples(m,p) VALUES ('cool',ROW(1,'first'));
    SELECT s,m::text,(p).v FROM samples;

Enums compare by declaration rank. Inserting a label in the middle or
renaming a label can rewrite existing rows. The type history must fit a
catalog tuple. The engine allows new labels within the creating transaction.
Domains use the base wire representation. Column assignment, casts, COPY
and procedural scalar assignments check the domain. Domain expressions
use the built-in scalar expression binder with a single VALUE slot.
Validation of an added constraint scans existing table rows.

Composite fields, domain bases and arrays can be other user types:
enums, domains (including a domain over a domain, whose constraints all
apply) and composite types, nested to 32 levels. Flat records use PostgreSQL
text quoting and length-framed binary fields. A stored composite value with a
field of a user type has its own row encoding (tag 36); older rows read as
before. Field access and expansion work on named results, including
functions, and on table row types ([whole rows](query.md#qualified-names)).
Attribute typmods and composite indexes are incomplete.

`ALTER TYPE` and `ALTER DOMAIN` rename and move types (`RENAME TO`,
`SET SCHEMA`). `ALTER TYPE ... ADD | DROP | ALTER | RENAME ATTRIBUTE` changes
a composite type; all but RENAME are refused (0A000) while a table column
holds its values. Type definitions refer to other types by OID.

Dropping a type, domain or table follows the
[dependency rules](dml.md#sequences) of sequences and functions: routines,
domains, columns and composite fields that use it are reported, and CASCADE
removes them.

## Reproduction

The six original object recordings contain 632 statements.
The objects_roles.sql recording adds 270 statements.
The protocol suite checks text and binary enum binds, binary record fields,
a NULL attribute and domain COPY rollback. In the proved build tree set
TEST_TMPDIR and RATTLEDB_PORT to a disposable directory and listener, then run

    python3 -B tests/crash/server.py objects
    python3 -B tests/crash/objects.py

The second script times identical inserts in 10,000-row batches, checks WAL
position, then builds an index over a million rows and times 100 warm point
lookups through a view.

## Measurements on the shared WSL build host

The durable two-buffer server inserted 100,000 rows into an ordinary
heap in 2.156 s and an in-memory temporary heap in 0.126 s (17.05x
using unrounded timings). Temporary inserts left the WAL position
unchanged. Both tables initially had no indexes. Timings include commits.

The median of 100 warm simple-protocol reads through indexed_view was
0.365 ms over a million rows. The view projects id and v from million.
The server returned the following plan for an equality on id.

    Index Scan using million_key on million
      Index Cond: (id = 765432)

The prepared pgbench run completed 800 transactions across four clients
at 54.59 TPS. All three balance totals matched the sum of history deltas.
Shared-host timings are indicative and will vary with build load.

## Integration

View envelopes and named column extensions precede the v6 table record.
Savepoints include the temporary undo depth. Grouping, window and
set-returning projections block filter pushdown. The view dependency
walk includes subqueries in window specifications and ROWS FROM.

[The combined recording](../tests/e2e/cases/merge_full.sql) covers
conflict targets mapped through reordered view columns, policies on
joined writes, sequence grants, definer calls and query-backed copies.
