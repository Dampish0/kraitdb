# Transactions in procedures

A PL/pgSQL procedure or `DO` block can end its transaction and go on in a
new one, as in PostgreSQL:

```sql
CREATE PROCEDURE archive() LANGUAGE plpgsql AS $$
DECLARE r record;
BEGIN
  FOR r IN SELECT id FROM orders WHERE closed ORDER BY id LOOP
    UPDATE orders SET archived = true WHERE id = r.id;
    COMMIT;
  END LOOP;
END $$;
CALL archive();
```

`COMMIT` and `ROLLBACK` take `AND CHAIN`, which gives the next transaction
the isolation level, access mode and deferrability of the last one, and
`AND NO CHAIN`. PL/pgSQL has no `WORK` or `TRANSACTION` after them, and no
`BEGIN`, `SAVEPOINT` or `PREPARE TRANSACTION` (0A000).

## Where it is allowed

The transaction has to belong to the statement alone:

| Where the code runs | Result |
|---|---|
| `CALL` or `DO` by itself, in the simple or the extended protocol | allowed |
| A procedure or `DO` that such code calls with `CALL` or `DO` | allowed |
| In a transaction block, or with other statements in one message | 2D000 `invalid transaction termination` |
| In a function, a trigger or an SQL-language routine | 2D000 |
| In a procedure with a `SET` clause or `SECURITY DEFINER` | 2D000 |
| In `EXECUTE 'CALL ...'` | 2D000 |
| In a block with an `EXCEPTION` clause | 2D000 `cannot commit while a subtransaction is active`; the handlers may |
| In a loop over a statement that writes, such as `UPDATE ... RETURNING` | 55000 |
| `EXECUTE 'COMMIT'` | 0A000 |

## What ends with the transaction

* Local variables, `FOUND` and the place in the code stay. `now()` moves on;
  `statement_timestamp()` doesn't.
* `SET LOCAL` and `set_config(..., true)` end. After a rollback `SET` does too.
* Deferred constraints are checked at each `COMMIT`. Its error ends the call.
* Row, table and `pg_advisory_xact_lock` locks are released. Notifications
  are sent.
* Temporary tables follow their `ON COMMIT` action.
* Cursors close, except the one of a `FOR` loop that is running. Such a loop
  goes on with the rows it had at the start, also after a rollback.
* Definitions that a rollback undid are gone for the code that follows.

An error later in the call undoes only the transaction open by then.

## `CALL` in PL/pgSQL

Every `OUT` and `INOUT` parameter needs a variable or a field of a record
variable, and gets its value when the procedure returns. Anything else, or
leaving out one with a default, is 42601 `procedure parameter "x" is an output
parameter but corresponding argument is not writable`. `CALL` doesn't change
`FOUND`.

## How it works

The server lends the engine to the statement together with a `Turn`
(`crates/engine/src/procedures.rs`). At a `COMMIT` the engine goes back to
the session's batch, which commits like for any other statement (WAL flush,
synchronous standbys, publishing the new definitions), begins the next
transaction and lends the engine again. The stack, plans and variables of the
running code move over. A nested call wraps the `Turn` of its caller, so
that each frame gets the settings, definitions and temporary state of the
new transaction. A routine without a `Turn` can't end anything.

`CALL` and `DO` hold the database's writer reservation while a transaction is
open and release it at each `COMMIT`, so other sessions' schema changes and
serialized writes can get in between (see [locks](locks.md)).
