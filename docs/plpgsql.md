# SQL routines, PL/pgSQL and triggers

## Defining routines

Use CREATE [OR REPLACE] FUNCTION or PROCEDURE with an optional schema qualifier. SQL bodies
accept a quoted statement list, RETURN expression or BEGIN ATOMIC ... END.
SQL functions use the last statement's result. PL/pgSQL bodies use a
quoted block. DO accepts an anonymous PL/pgSQL block.

```sql
CREATE FUNCTION add_one(x integer) RETURNS integer
  LANGUAGE sql IMMUTABLE STRICT RETURN x + 1;

CREATE FUNCTION stamp() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  NEW.updated_at := now();
  RETURN NEW;
END $$;
CREATE TRIGGER stamp BEFORE INSERT OR UPDATE ON items
  FOR EACH ROW EXECUTE FUNCTION stamp();
```

Arguments accept IN, OUT, INOUT, VARIADIC and trailing defaults. A call passes
them by position, by name (`f(a => 1, b := 2)`) or positions first and then
names. Routine bodies can use argument names or $1, $2 and so on.
CALL takes placeholders for OUT arguments and returns a row of OUT and
INOUT values. Use FROM for SETOF and TABLE results, including column
aliases. Scalar and void functions can be called in expressions, and one with
several OUT parameters gives a row there (`(f(x)).*`, `(f(x)).b`).

Arrays are ordinary arguments and results in both languages, including
SETOF and TABLE. A declaration such as `VARIADIC xs int[]` accepts
individual integer arguments or an explicit `VARIADIC ARRAY[1,2]`.
Expanded calls build a one-based array. An explicit array keeps its rank
and lower bounds. The signature used by DROP includes the array type.

Overloads use input types. The binder ranks compatible candidates by exact
matches, preferred types and the string category for unknown literals.
Ties report 42725. Names reach a VARIADIC parameter only with `VARIADIC`.
A stored expression can't skip a parameter by naming a later one (0A000).
Use explicit casts to disambiguate. DROP FUNCTION, PROCEDURE and ROUTINE
take a comma-separated list, look up every entry before dropping any, and
restrict or cascade to triggers and [stored expressions](#functions-in-stored-expressions).
DROP AGGREGATE is not supported.
The IF EXISTS notice names types by their SQL names (`integer`), where
PostgreSQL prints `pg_catalog.int4`. Replacement preserves the routine OID
and requires a compatible result.

### Options

`SET name {=|TO} value`, `SET name ... DEFAULT`, `SET TIME ZONE` and `FROM
CURRENT` are checked at CREATE (22023, 42704) and apply for the length of each
call. A value set by the clause, by `set_config` or by `SET LOCAL` ends with
the call. A plain `SET` of the same name inside the body outlives it, as in
PostgreSQL. `pg_proc.proconfig` and `pg_get_functiondef` show the clauses.
With `check_function_bodies = off`, CREATE doesn't parse the body and each
call reports its errors.

`ALTER FUNCTION | PROCEDURE | ROUTINE` renames, moves to a schema, changes the
owner, and takes `SET`, `RESET [ALL]`, volatility, strictness, `SECURITY`,
`LEAKPROOF`, `COST`, `ROWS` and `PARALLEL`, several at once. It rewrites the
stored statement and keeps the OID, grants and dependents. Stored expressions
call by OID, so they follow. `DEPENDS ON EXTENSION` isn't supported.

### Polymorphic types

`anyelement`, `anyarray`, `anynonarray`, `anyenum`, `anyrange`,
`anymultirange` and the `anycompatible` family work as parameters, results, OUT
and TABLE columns of SQL and PL/pgSQL routines. Each call binds concrete types,
and plans are kept per type. A SQL-standard body can't have them (42P13). A
call with only NULLs and untyped literals for the `any` family reports 42804.

## User types in signatures

Arguments, OUT and TABLE columns and results can be enum, domain, composite
or table row types, and arrays of them, schema-qualified or found by
search_path. A parameter of a domain also takes its base type, and an exact
match wins. A whole row (`f(t)`, `f(t.*)`) matches the table's row type; a
`ROW(...)` converts field by field. Domain arguments and results are
checked. A function with one composite result expands into columns in FROM.
`table.column%TYPE` takes the column's type as it is at CREATE, with a NOTICE,
and doesn't follow a later change of the column.

The stored definition holds each user type by OID (a `#type:` word), so
renaming a type or a table, or moving it to another schema, keeps routines
working. A body that names the type in text still needs the current name.
DROP TYPE, DOMAIN, TABLE and SCHEMA report, or with CASCADE remove, the
routines that use the type.

## Functions in stored expressions

Column defaults, CHECK constraints, generated columns, index expressions and
predicates, domains and row policies can call user functions and use user
operators. A table expression stores a user operator with its function and
its own OID, so that `DROP OPERATOR` and `DROP FUNCTION` see what uses it.
Views, policies, rules, domains and trigger conditions are bound again to tell.
Both refuse with 2BP01, and `CASCADE` drops the dependents. A server from
before this can't read an expression that uses a user operator. The overload is
resolved when the definition is written and stored by OID, so a later
search_path, overload or rename of a schema doesn't change it, while CREATE
OR REPLACE does take effect. Generated columns and indexes require IMMUTABLE
functions.

PostgreSQL inlines simple SQL functions before it checks that; here the
declared volatility decides. Exclusion constraints can't call user functions
(0A000).

## Functions that return record

A function declared `RETURNS [SETOF] record` without OUT parameters is called
in `FROM` with a column definition list, `f() AS t(a int, b text)`, or with one
list for each function inside `ROWS FROM(...)`. In an expression its value is
an anonymous record.

* A SQL function's separate result columns convert to the listed types as in an
  assignment (42P13 if they can't). A single composite value is the row and must
  have exactly the listed types (42804).
* PL/pgSQL converts nothing: `RETURN`, `RETURN NEXT` and `RETURN QUERY` must give
  exactly the listed count and types (42804 with PostgreSQL's DETAIL). A value
  that a listed type modifier or domain would change or refuse counts as a
  mismatch; PostgreSQL compares the declared modifiers and domains themselves.

## Attribute and function notation

`t.f` and `(row).f` call `f(row)` when the row has no column `f`, and `f(t)`
reads the column `f` when no function `f` takes the row. A column wins over a
function in the first form and a function over a column in the second.

## The languages

The languages are `internal`, `c`, `sql` and `plpgsql`. `CREATE LANGUAGE x`
without a `HANDLER` is `CREATE EXTENSION x`, with `OR REPLACE` as `IF NOT
EXISTS`. None can be dropped. `COMMENT ON LANGUAGE` is kept.

## Procedural language

* DECLARE with defaults, CONSTANT, NOT NULL, table.column%TYPE,
  table%ROWTYPE, var%TYPE (also with `[]`), RECORD and every user type.
  Use := or = for assignment.
* A variable of a composite or row type, NEW, OLD and a record work both
  field by field and as a whole value: `to_jsonb(NEW)`, `f(r)`,
  `INSERT INTO log SELECT NEW.*`, `NEW IS DISTINCT FROM OLD`, `SELECT INTO r`,
  `RETURN r` and `RETURN QUERY` into a SETOF row type.
* IF / ELSIF / ELSE, simple and searched CASE, labeled LOOP, EXIT,
  CONTINUE, WHILE, integer FOR with REVERSE and BY, query FOR and FOREACH over arrays.
* Use `a[i] := value` or `NEW.a[1:2] := ARRAY[3,4]` to change elements
  or slices. Subscripts can span multiple dimensions. Assignment checks
  the element type and any modifier on the array variable or column.
* `FOREACH x IN ARRAY a LOOP ... END LOOP` visits elements in row-major
  order, including nulls. `FOREACH x SLICE 1 IN ARRAY a` visits rows of a
  matrix. A positive SLICE count keeps that many trailing dimensions,
  including their original lower bounds. The loop evaluates a once and
  sets FOUND on exit.
* RETURN, RETURN NEXT, RETURN QUERY and RETURN QUERY EXECUTE.
* PERFORM, SELECT INTO [STRICT], DML RETURNING INTO, EXECUTE with
  INTO and USING, FOUND and GET DIAGNOSTICS ROW_COUNT.
* RAISE with levels, percent placeholders, SQLSTATE, named conditions
  and USING MESSAGE, ERRCODE, DETAIL, HINT, CONSTRAINT, TABLE, SCHEMA,
  COLUMN and DATATYPE. ASSERT and NULL statements.
* Nested EXCEPTION blocks with OR, OTHERS, SQLSTATE, SQLERRM and
  GET STACKED DIAGNOSTICS for the state, message, detail, hint, context and constraint, table, schema, column and
  data type names.

## Cursors

Bound cursors (`c [[NO] SCROLL] CURSOR [(args)] {FOR | IS} query`), `refcursor`
variables, arguments and results, `OPEN` (with positional or named arguments,
`FOR query` and `FOR EXECUTE ... USING`), `FETCH`, `MOVE`, `CLOSE` and `FOR r IN
cursor LOOP` follow PostgreSQL. A portal that a function opens is an ordinary
[cursor](query.md#cursors): the caller can `FETCH ALL IN "name"` until its
transaction ends, and a name not given is `<unnamed portal n>`.

`refcursor` is stored and reported as `text` (OID 25, not 1790), so any text
variable can name a cursor. A bound cursor's query sees the variables declared
up to the cursor. Mistakes that PostgreSQL finds when it compiles a body (wrong
cursor arguments, `FETCH ALL ... INTO`, an unknown cursor variable) are raised
when the statement runs, without a position.

`UPDATE` and `DELETE ... WHERE CURRENT OF` take a cursor's name or a
`refcursor` variable; see [queries](query.md#where-current-of). A null
variable gives 42704 `cursor variable "c" is null`, where PostgreSQL says
`no value found for parameter N`.

## Transactions in procedures

Procedures and `DO` blocks may `COMMIT` and `ROLLBACK`; see
[transactions in procedures](procedures.md).

## Engine interface and rollback

The plpgsql crate parses the control structure with the SQL lexer.
The engine implements plpgsql::Spi. It binds scalars and record fields
to typed parameters. Expressions run as SELECTs. Dynamic statements
receive only USING values. A per-session cache holds up to 512 static
plans keyed by catalog generation, effective search path, SQL text and variable names and types.
Record shapes participate in the key. DDL and undo invalidate plans.
SQL-language bodies and dynamic EXECUTE are planned at invocation.

Declarations use the SQL type grammar. An assignment to a local, a
column%TYPE variable, a %ROWTYPE field or a trigger's NEW field enforces
the destination modifier. For example, numeric(5,2) rounds before it
checks for overflow (22003). PostgreSQL drops modifiers from routine
signatures, so a numeric(5,2) argument or result is unconstrained numeric.
Use a constrained local or a cast to round it. EXECUTE USING and RETURNING
preserve typed values through the procedural interface.

Nested calls inherit the caller's transaction and statement clocks,
time zone, interval output style, read-only status and cancellation
deadline. The read-only check also runs for cached write plans. Recovery
installs the catalog and physical edits from WAL without firing triggers.

An exception block takes Txn::mark before executing its statements.
On error the interpreter asks the host to call rollback_to and reload
the transactional catalog, then searches for a handler. Heap, index,
registry and catalog edits roll back together. Local assignments survive.
Errors that escape a routine propagate to the outer statement mark.
A PL/pgSQL loop checks the cancellation flag even when its body is empty.
There is no iteration quota. The parser accepts up to 128 statement
levels, including the root block and its leaf statement. Nested SQL,
PL/pgSQL, DO, dynamic queries and trigger cascades share a native stack
budget. Excess depth reports 54001.

The [catalog format](catalog.md#persistence-and-visibility) identifies
routines by namespace and input signature. Trigger references use stable
table and routine OIDs. A qualified declaration such as
`v sales.invoice.total%TYPE` resolves when the block runs. Static plans
include the caller's effective path so the next call after SET search_path
binds against the new path.

## Stack budget

The server reserves 64 MiB per session thread. On entry to a function,
trigger or DO block, the engine compares a local variable's address with
one in the outermost call. The byte difference includes intervening SQL
evaluation, nested blocks and EXECUTE. At 48 MiB it returns 54001. The
remaining 16 MiB allows two of the former 8 MiB stacks for the caller,
the work between checks and unwinding. The max_stack_depth hint describes
a build-time limit. There is no runtime setting. Embedded engines default
to a 1 MiB call budget unless the caller provisions a session stack.

Queries check the same budget, measured from the start of the session's
engine: planning a query, running a plan and binding an expression each
compare addresses first. A deeply nested query or view therefore reports
54001 and never ends the server. The parser also limits nesting by count
(see [compat.md](compat.md)), because it runs before any of these checks.

The initial address probe in rattled measured 27,584 bytes per recursive
PL/pgSQL call and 16,304 per SQL call between levels 100 and 900. A
self-firing trigger used 19,232 bytes per call and an alternating EXECUTE
and SQL chain averaged 19,024. The original binary without logging reached
1,209 and 2,060 respectively for pd_pl and pd_sql in plpgsql_depth.sql.
At a 32 MiB cutoff these correspond to approximately 27.1 and 15.9 KiB
per level. The first failing inputs were 1,210 and 2,061. Depth depends
on the expression, compiler and build. The engine recursion_budget test
uses the same reservation and searches for adjacent success and failure
on both paths without hardcoding frame sizes. In the proved test build,
PL/pgSQL passed at 1,208 and failed at 1,209. SQL passed at 2,058 and
failed at 2,059. On the merged query and DML build, SPI constructs
plans in a separate function so the planning temporaries leave the stack
before execution. The proved engine test passed at 1,017 PL/pgSQL levels
and 1,488 SQL levels. The next level in each case returned 54001.

## Trigger execution

INSERT, INSERT SELECT, COPY FROM, UPDATE and DELETE share a statement
queue. BEFORE STATEMENT runs first. BEFORE ROW can return NULL to skip
the row or replace NEW before constraints and index maintenance.
AFTER ROW evaluates WHEN at enqueue time and runs after all edits,
before AFTER STATEMENT. Within an event triggers run in name order.
TRUNCATE uses statement triggers. A nested write has its own queue.
COPY keeps its queue across frames and fires it on CopyDone.

`REFERENCING OLD TABLE AS o NEW TABLE AS n` gives an AFTER trigger's
function the rows that the statement removed and added, as relations named `o`
and `n`, in static and dynamic SQL, for statement and row triggers. They are
kept only for a statement with such a trigger, in memory. Each action of an
upsert or a MERGE, and each referential action, has its own. A row that moves
between partitions counts as updated. The refusals are PostgreSQL's. Only the
function itself sees the relations, not the functions that it calls.

Triggers receive OLD and NEW fields, TG_OP, TG_NAME, TG_WHEN, TG_LEVEL,
TG_TABLE_NAME, TG_TABLE_SCHEMA, TG_NARGS and zero-based TG_ARGV subscripts.
Use ALTER TABLE ... ENABLE or DISABLE TRIGGER with a name, ALL or USER. ALL
also turns the foreign keys of the table off, for superusers only as in
PostgreSQL: the referencing table then checks no written row, and the
referenced table refuses nothing and runs no action. Partitions follow, a check
that already waits refuses the command (55006), and rows written meanwhile are
never checked later. `pg_dump --disable-triggers` and the fixture loaders of
ORMs need this. `key_triggers.rs` owns it; `pg_trigger` doesn't list the
internal triggers.
DROP TABLE removes the table's triggers.

`suppress_redundant_updates_trigger()` is the built-in BEFORE UPDATE trigger
that skips a row that the update doesn't change; `search_triggers.rs` runs it,
with the ones for `tsvector` columns.

`ALTER TABLE ... ENABLE REPLICA TRIGGER` and `ENABLE ALWAYS TRIGGER` name one
trigger, and `pg_trigger.tgenabled` shows `O`, `D`, `R` or `A`. A superuser
sets `session_replication_role` to `origin` (the default), `local` or
`replica`; others get 42501, also for a function's `SET` clause, which is
checked when the function is created and, for the role that it runs as, when
it's called. `ORIGIN` triggers fire under `origin` and `local`, `REPLICA`
triggers under `replica`, and `ALWAYS` triggers under all three. Under
`replica`, foreign keys aren't checked and their actions don't run. CHECK,
NOT NULL, UNIQUE, exclusion constraints and generated columns still apply.
A deferred check or constraint trigger is queued, or not, under the role at
the row change, not at COMMIT. An INSTEAD OF trigger that doesn't fire leaves
the row unwritten, and RETURNING still returns it.

## Event triggers

`CREATE EVENT TRIGGER` takes `ddl_command_start`, `ddl_command_end`,
`sql_drop` and `table_rewrite`, with `WHEN TAG IN (...)`. A superuser makes
them, and their functions are PL/pgSQL with `RETURNS event_trigger`, which
see `TG_EVENT` and `TG_TAG`. They fire in name order inside the statement's
transaction, so an error undoes the statement. ALTER (DISABLE, ENABLE
[REPLICA | ALWAYS], OWNER TO, RENAME TO), DROP, COMMENT and
`SET event_triggers = off` work as in PostgreSQL.

`pg_event_trigger_ddl_commands()`, `pg_event_trigger_dropped_objects()`,
`pg_event_trigger_table_rewrite_oid()` and `..._reason()` report what the
statement did. It is worked out by comparing an inventory of the database's
objects before and after (`event_objects.rs`, `event_changes.rs`), so a DDL
statement costs time in proportion to the number of objects while the
database has an event trigger. Without one it costs a look at an empty map.

The record has catalog tag 150, the name, event, function, owner, state
and tags.

## Constraint triggers

`CREATE CONSTRAINT TRIGGER name AFTER events ON table [FROM other] [timing] FOR
EACH ROW [WHEN (...)] EXECUTE FUNCTION f()` makes a row trigger whose time
`SET CONSTRAINTS` can change. `timing` is `NOT DEFERRABLE` (the default),
`DEFERRABLE` or `INITIALLY DEFERRED`.

* A deferred event keeps its rows and the result of WHEN. It fires at `SET
  CONSTRAINTS ... IMMEDIATE` or at the commit, in the order the events
  happened. Events that those functions cause fire in the same commit.
* `ROLLBACK TO` forgets the events since the savepoint, and those that fired
  since it wait again.
* An error in a function at the commit rolls the transaction back. Notices
  arrive before the answer to `COMMIT`.
* The functions run while the transaction is still private, so other sessions
  keep writing. If one does what a private transaction can't, such as `CREATE
  TABLE`, all of them run again on the serialized path. Only that second run
  has any effect.
* `TRUNCATE`, `DROP TABLE`, `ALTER TABLE` and `CREATE INDEX` fail with 55006
  while events of the table wait. A deferred foreign key that still has rows to
  check doesn't stop them, as it does in PostgreSQL: it is checked at the commit,
  also after `DISABLE TRIGGER ALL`.
* `pg_constraint` has a row of type `t` for each. Only `DROP TRIGGER` removes it.

`ALTER TRIGGER ... RENAME TO` and `ALTER TABLE ... RENAME CONSTRAINT` change
only the name they say. On a partitioned table the new constraint name also
shows for the partitions, where PostgreSQL keeps the old one.

Not supported: `PREPARE TRANSACTION` when a waiting function needs the
serialized path (0A000).

## Limits

* LEAKPROOF, PARALLEL, COST and ROWS are recorded and have no effect on
  plans. STRICT skips execution on null inputs.
* Not supported: the field names of a multi-OUT row or of a `record` result
  that has passed through a subquery (42809).
* No `login` event triggers.
* A record variable's pg_typeof is `record`. `VALUES (NEW.*)` expands, with
  the fields' names where PostgreSQL has `column1`. No lateral table functions or full
  set-returning target-list expansion.
  A single scalar SETOF target expands its rows. Use FROM for tables.
* Validation of embedded SQL can be deferred until execution. Error
  positions, nested context stacks and diagnostics for unsupported
  constructs can differ. The condition table covers common rattleDB
  errors. Function bodies are not dependencies, except SQL-standard ones.
* Execution materializes results and queued trigger rows in memory.
  Scans can materialize input before invoking a writer in an expression.
  Avoid changing the active table's definition from inside a routine.

Run the SQL cases and wire transcripts under tests/e2e, the cancellation
test under tests/clients and the restart, crash and audit modes of
tests/crash/server.py. The audit mode checks both tables after every kill.
