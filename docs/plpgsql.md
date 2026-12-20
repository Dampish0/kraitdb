# SQL routines, PL/pgSQL and triggers

## Defining routines

Use CREATE [OR REPLACE] FUNCTION or PROCEDURE in public. SQL bodies
accept a quoted statement list, RETURN expression or BEGIN ATOMIC ... END.
SQL functions use the last statement's result. PL/pgSQL bodies use a
quoted block. DO accepts an anonymous PL/pgSQL block.

```sql
CREATE FUNCTION add_one(x integer) RETURNS integer
  LANGUAGE sql IMMUTABLE STRICT RETURN x + 1;

CREATE FUNCTION stamp() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  NEW.revision := coalesce(OLD.revision, 0) + 1;
  RETURN NEW;
END $$;
CREATE TRIGGER stamp BEFORE INSERT OR UPDATE ON items
  FOR EACH ROW EXECUTE FUNCTION stamp();
```

Arguments accept IN, OUT, INOUT, VARIADIC and trailing defaults. Use positional
calls. Routine bodies can use argument names or $1, $2 and so on.
CALL takes placeholders for OUT arguments and returns a row of OUT and
INOUT values. Use FROM for SETOF and TABLE results, including column
aliases. Scalar and void functions can be called in expressions.

Overloads use input types. The binder ranks compatible candidates by exact
matches, preferred types and the string category for unknown literals.
Ties report 42725. Resolution covers Krait's scalar types and omits
polymorphic types, named call notation and PostgreSQL's full search path.
Use explicit casts to disambiguate. DROP FUNCTION checks trigger
dependencies and supports CASCADE. Replacement preserves the routine OID
and requires a compatible result.

## Procedural language

* DECLARE with defaults, CONSTANT, NOT NULL, table.column%TYPE,
  table%ROWTYPE and RECORD. Use := or = for assignment.
* IF / ELSIF / ELSE, simple and searched CASE, labeled LOOP, EXIT,
  CONTINUE, WHILE, integer FOR with REVERSE and BY, and query FOR.
* RETURN, RETURN NEXT, RETURN QUERY and RETURN QUERY EXECUTE.
* PERFORM, SELECT INTO [STRICT], DML RETURNING INTO, EXECUTE with
  INTO and USING, FOUND and GET DIAGNOSTICS ROW_COUNT.
* RAISE with levels, percent placeholders, SQLSTATE, named conditions
  and USING MESSAGE, ERRCODE, DETAIL and HINT. ASSERT and NULL statements.
* Nested EXCEPTION blocks with OR, OTHERS, SQLSTATE, SQLERRM and
  GET STACKED DIAGNOSTICS for the state, message, detail, hint and context.

## Engine interface and rollback

The plpgsql crate parses the control structure with the SQL lexer.
The engine implements plpgsql::Spi. It binds scalars and record fields
to typed parameters. Expressions run as SELECTs. Dynamic statements
receive only USING values. A per-session cache holds up to 512 static
plans keyed by catalog generation, SQL text and variable names and types.
Record shapes participate in the key. DDL and undo invalidate plans.
SQL-language bodies and dynamic EXECUTE are planned at invocation.

An exception block takes Txn::mark before executing its statements.
On error the interpreter asks the host to call rollback_to and reload
the transactional catalog, then searches for a handler. Heap, index,
registry and catalog edits roll back together. Local assignments survive.
Errors that escape a routine propagate to the outer statement mark.
A PL/pgSQL loop checks the cancellation flag even when its body is empty.
There is no iteration quota. Block nesting is limited to 32 and calls
to 12, including trigger cascades. Excess depth reports 54001.

Catalog values use a kind byte (241 for a routine, 242 for an enabled
trigger, 243 for a disabled trigger), version 1 and UTF-8 definition SQL.
Recovery reparses the source. The store allocates permanent OIDs without
creating heap files. Existing table definitions remain byte-compatible.
The store's single-record size limit applies to the whole definition.

## Trigger execution

INSERT, INSERT SELECT, COPY FROM, UPDATE and DELETE share a statement
queue. BEFORE STATEMENT runs first. BEFORE ROW can return NULL to skip
the row or replace NEW before constraints and index maintenance.
AFTER ROW evaluates WHEN at enqueue time and runs after all edits,
before AFTER STATEMENT. Within an event triggers run in name order.
TRUNCATE uses statement triggers. A nested write has its own queue.
COPY keeps its queue across frames and fires it on CopyDone.

Triggers receive OLD and NEW fields, TG_OP, TG_NAME, TG_WHEN, TG_LEVEL,
TG_TABLE_NAME, TG_TABLE_SCHEMA, TG_NARGS and zero-based TG_ARGV subscripts.
Use ALTER TABLE ... ENABLE or DISABLE TRIGGER with a name, ALL or USER.
DROP TABLE removes the table's triggers.

## Limits

* SECURITY DEFINER is metadata only. It grants no privileges and does
  not switch identities. Volatility, LEAKPROOF, PARALLEL, COST and ROWS
  have no scheduling, snapshot or optimization effects. STRICT skips
  execution on null inputs.
* Procedure transaction control returns 0A000. No cursors, FOREACH,
  constraint triggers, transition tables or INSTEAD OF triggers.
* General arrays are unavailable. VARIADIC array signatures retain the
  element type and allow one-based subscripts on the collected values.
  They cannot expose a first-class array. Numeric columns,
  timestamps and JSON depend on separate type work. The audit example
  uses integer revisions in place of timestamps.
* Record support is field-oriented. No general composite type system,
  lateral table functions or full set-returning target-list expansion.
  A single scalar SETOF target expands its rows. Use FROM for tables.
* Validation of embedded SQL can be deferred until execution. Error
  positions, nested context stacks and diagnostics for unsupported
  constructs can differ. The condition table covers common Krait
  errors. SQL bodies do not track dependencies beyond trigger links.
* Execution materializes results and queued trigger rows in memory.
  Scans can materialize input before invoking a writer in an expression.
  Avoid changing the active table's definition from inside a routine.

Run the SQL cases and wire transcripts under tests/e2e, the cancellation
test under tests/clients and the restart, crash and audit modes of
tests/crash/server.py. The audit mode checks both tables after every kill.
