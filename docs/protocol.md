# Protocol v3

Startup, authentication and parameter status are described in [auth.md](auth.md).
After startup, a session handles simple Query and the extended protocol on
the same TCP connection. Messages larger than 1 GiB and unknown tags cause
a fatal 08P01. Errors in an extended operation discard messages up to Sync.
Flush writes pending replies without ending the transaction.

## Statements and portals

Parse accepts at most one SQL statement. The binder resolves parameters
from Parse OIDs, casts, operators and assignment targets. A bare output
parameter becomes text. An unresolved slot such as the argument of
`$1 IS NULL` gives 42P18. Describe uses the bound metadata, so describing
a write or `SELECT 1 / 0` has no execution side effects. Bind converts
each parameter to an engine value. The original SQL is never interpolated.

SQL PREPARE, EXECUTE and DEALLOCATE share the named statement map with
protocol clients. Named statements live until Close, DEALLOCATE or
disconnect. A new unnamed Parse or simple Query drops the unnamed
statement. Bind replaces the unnamed portal. A portal retains its statement
even after Close on the statement. A positive Execute row limit suspends
a portal when that many rows have been delivered, including an exact
multiple. A later Execute completes with the number delivered in that call.

The first Execute materializes the engine result. Suspension limits delivery,
so a large query can still use memory proportional to its entire result.
Describe and Bind refresh SELECT metadata. Execution rebinds against the
transaction's current catalog. A dropped relation can give 42P01. A change
in column count, type or type modifier gives 0A000 (cached plan must not
change result type). SQL EXECUTE checks the same result contract. Transaction
control prepared over the wire must be run through Bind and Execute.
Plan caching and constant folding at Bind remain future work.

## Transactions

A simple Query or an extended series through Sync is one implicit batch.
BEGIN extends the batch across Sync and Query boundaries. ReadyForQuery
reports I outside a transaction, T in a transaction and E after a failure.
COMMIT in E rolls back. Portals close at transaction end. On disconnect
the session rolls back any open batch.

Metadata-only Parse, Describe and Bind can use a snapshot of committed
definitions without reserving the single writer. Recovery initializes
that snapshot and only a successful DDL commit publishes a replacement.
Once execution acquires the store transaction, the session sees its own
DDL. Other sessions can still prepare against the committed schema.

The session reserves the writer through Sync or transaction end, releasing
the mutex between messages and during socket I/O. Other executions can
wait behind an idle writer. An error aborts the transaction and releases
the reservation even in E. A suspended portal retains materialized values
without page pins or latches. Flush can expose provisional CommandComplete
messages. For an implicit extended batch, wait for CommandComplete and
ReadyForQuery after Sync with no intervening error before recording an ACK.
The final simple-query tag and explicit COMMIT wait for durable commit.

## Data formats

Format zero uses UTF-8. Format one uses network byte order for integers,
OIDs and IEEE floats, a byte for bool, UTF-8 for string types, and
base-10000 digits with weight, sign and scale for numeric results.
The engine lacks native int2, float4, name and oid columns. These wire
parameters use wider values internally and retain their OIDs and binary
widths for direct projection. Operations on them use the engine types.
Numeric parameter binary input is outside the results-only numeric scope.

COPY accepts table columns for STDIN and STDOUT, or a SELECT for STDOUT.
Text and CSV support HEADER, DELIMITER and NULL. CSV also accepts QUOTE,
ESCAPE and FORCE_QUOTE on output. COPY FROM accepts FREEZE
as a no-op because the store has no tuple ages. It assembles one logical
record at a time across CopyData boundaries and inserts into the session's
heap transaction under one statement mark. CopyFail, bad fields, constraints
and disconnect roll back the load. COPY TO reads through the same transaction,
materializes the query and emits one CopyData per record. Server
files, programs and binary COPY are unsupported.

## Cancellation

BackendKeyData contains a session ID and four bytes from /dev/urandom.
A separate registry lets CancelRequest signal the executing session while
it holds the engine lock. Requests get no reply. A matching request sets
an atomic flag checked during heap decoding, row processing, writes and
at sort completion. Blocking socket I/O or waiting for the writer can delay
cancellation.
SET is unsupported in this checkout. Add statement_timeout when session
settings are available.

See [client checks](../tests/clients/README.md) for reproduction commands.
