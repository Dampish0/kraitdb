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
Date, time, interval and `bytea` constants print in the session's `DateStyle`,
`IntervalStyle`, `TimeZone` and `bytea_output`, in views, defaults, checks and
index expressions alike; what is stored doesn't depend on them.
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
A field's type modifier applies when a value is converted to the type: a written
cast cuts a string that is too long, an assignment or text input refuses it.
Composite indexes are incomplete.

`ALTER TYPE` and `ALTER DOMAIN` rename and move types (`RENAME TO`,
`SET SCHEMA`). `ALTER TYPE ... ADD | DROP | ALTER | RENAME ATTRIBUTE` changes
a composite type. While a table column holds its values, `ADD` and `DROP` rewrite
those tables, `RENAME` changes nothing stored and is refused (0A000) if a view
uses the name, and `ALTER ATTRIBUTE ... TYPE` is refused (0A000), as in
PostgreSQL. Type definitions refer to other types by OID.

Dropping a type, domain or table follows the
[dependency rules](dml.md#sequences) of sequences and functions: routines,
domains, columns and composite fields that use it are reported, and CASCADE
removes them. So are the column defaults, CHECK constraints and indexes whose
expressions cast to the type ([stored form](catalog.md)), extended statistics
with such an expression, and partitioned tables whose key casts to it; CASCADE
removes just those. An enum can be replaced in one transaction: drop the default, create the
new type, `ALTER COLUMN ... TYPE ... USING col::text::new`, drop the old type,
rename the new one and set the default again.

Reading or writing an enum, composite, range or multirange as text is stable,
not immutable, so an index expression or predicate and a partition key that do
it are refused (42P17).

## Object identifier types

`regtype` input, `to_regtype` and `to_regtypemod` read a type as SQL writes
it: `character varying(10)`, `decimal[]`, `timestamp(3) with time zone`. A
value cast to `oid`, `int4` or `int8` gives its number.

`oid`, `name`, `regclass`, `regtype`, `regproc`, `regprocedure`, `regrole`,
`regnamespace`, `regcollation`, `oid[]` and `name[]` (and the other arrays of these) work as
types of columns, function arguments and results, PL/pgSQL variables and
casts:

    CREATE TABLE lob(id oid PRIMARY KEY, label name, owner regrole);
    INSERT INTO lob VALUES (16400, 'first', current_user);

They are built-in domains: an `oid` or `reg*` value is stored as a `bigint`
and a `name` as `text`, while the column carries the type's own OID, which the
wire, the catalogs and `pg_dump` show. Input follows PostgreSQL: `oid` text
has 32 bits and a negative number wraps (22003 outside), a `name` is cut to
63 bytes, and a `reg*` value is a name or a number (42P01, 42704, 42883).

`CASE`, `COALESCE`, `GREATEST`, `LEAST`, `NULLIF`, `ARRAY[...]` and set
operations that mix these with other types find their type as PostgreSQL's
`select_common_type` does: `coalesce(o, 1)` is `oid`, `array[o, 1]` is
`oid[]`, and mixed with a number that does not convert it is 42846 or 42804.
A scalar subquery and `ARRAY(SELECT ...)` report the type of their column.
`oid` orders unsigned.

Because the value is a `bigint` or `text`, some things differ from PostgreSQL:

- arithmetic and `sum` on an `oid` work (PostgreSQL: 42883);
- a field of a composite type, `(row).field`, is reported as `bigint` or
  `text`;
- a domain over one of these types has the input rules and the wire type of
  `bigint` or `text`;
- `RAISE` prints a `reg*` variable as its number.

## Comments

`COMMENT ON` works for tables, views, materialized views, indexes,
sequences, columns, constraints, triggers, policies, schemas, databases,
roles, types, domains, functions, procedures, aggregates, operators, casts
and extensions. `obj_description`, `col_description`, `shobj_description`,
`pg_description` and `pg_shdescription` show them, psql's `\d+` lists them
and pg_dump writes them. A comment goes with its object. Languages and
collations refuse with 0A000. [Large objects](large_objects.md) keep theirs
with the object.

## User aggregates

    CREATE AGGREGATE total(integer) (SFUNC = int4pl, STYPE = integer, INITCOND = '0');
    SELECT total(n), total(DISTINCT n) FILTER (WHERE n > 0) FROM readings;

An aggregate works with GROUP BY, DISTINCT, FILTER, ORDER BY and as a
window function, and may be polymorphic or variadic. Support functions are
user functions or one of a list of built-in ones. Moving-window and
combine functions are accepted and not used: a window recomputes its frame.
Ordered-set and hypothetical-set aggregates are refused.

## User operators

    CREATE OPERATOR === (LEFTARG = integer, RIGHTARG = integer, FUNCTION = int4eq);
    SELECT 1 === 1, 1 OPERATOR(public.===) 2, 3 === ANY (ARRAY[1, 3]);

Prefix and binary operators of any PostgreSQL operator name, with
`OPERATOR(schema.op)` and `ANY`/`ALL`. Resolution takes a built-in operator
of the same operand types first. COMMUTATOR, NEGATOR, HASHES and MERGES
show in `pg_operator`; no plan uses them, nor RESTRICT and JOIN. In a CHECK,
default or index predicate the stored expression keeps what the operator
ran, so dropping the operator leaves it working, where PostgreSQL refuses
or cascades to the object. A view looks the written operator up again, so
dropping or moving one breaks the view. Operator classes and families are
refused.

## User casts

    CREATE TYPE pt AS (x integer, y integer);
    CREATE FUNCTION pt_x(pt) RETURNS integer LANGUAGE sql AS 'SELECT ($1).x';
    CREATE CAST (pt AS integer) WITH FUNCTION pt_x(pt) AS ASSIGNMENT;
    SELECT ROW(1,2)::pt::integer;

WITH FUNCTION, WITHOUT FUNCTION and WITH INOUT, explicit, AS ASSIGNMENT or
AS IMPLICIT, where one of the two types is a user type.

## Access methods

A superuser can give heap another name with `CREATE ACCESS METHOD name TYPE
TABLE HANDLER heap_tableam_handler` and use it in `CREATE TABLE ... USING`,
`CREATE TABLE AS` and `CREATE MATERIALIZED VIEW`. Such a table is an ordinary
heap table; only `pg_class.relam` shows the name. `TYPE INDEX` with a built-in
handler is recorded in `pg_am` too. `DROP ACCESS METHOD` refuses with `2BP01`
while tables use the method; `CASCADE` drops them.

Differences from PostgreSQL: an index method made this way can't build an
index, `ALTER TABLE ... SET ACCESS METHOD` is missing,
`default_table_access_method` accepts only `heap` (so a dump of such tables
reports an error on restore and makes them heap tables), and `pg_depend` has
no row for a table's access method.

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
