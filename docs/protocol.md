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
Statements are rebound for execution. PostgreSQL's plan caching, schema
invalidation and constant folding at Bind are outside this implementation.

## Transactions

A simple Query or an extended series through Sync is one implicit batch.
BEGIN extends the batch across Sync and Query boundaries. ReadyForQuery
reports I outside a transaction, T in a transaction and E after a failure.
COMMIT in E rolls back. Portals close at transaction end. On disconnect
the session rolls back any open batch.

The in-memory engine has a single undo log. A session holds the engine
mutex across its batch, including client think time after acquiring it.
Other sessions may wait behind an idle transaction. Parse outside an
active batch reads a schema snapshot refreshed at DDL commit. This keeps
synchronous prepares on a multiplexed client from waiting on another
connection that the same client must service. Replace that guard
with a transaction handle when integrating concurrent storage.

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
ESCAPE and FORCE_QUOTE on output. COPY FROM accepts FREEZE as a no-op on the in-memory engine, which has no tuple ages.
COPY FROM assembles one logical record
at a time across CopyData boundaries. It uses a single append undo entry,
so CopyFail, bad fields, constraints and disconnect all roll back the load.
COPY TO materializes the query and emits one CopyData per record. Server
files, programs and binary COPY are unsupported.

## Cancellation

BackendKeyData contains a session ID and four bytes from /dev/urandom.
A separate registry lets CancelRequest signal the executing session while
it holds the engine lock. Requests get no reply. A matching request sets
an atomic flag checked during row processing and at sort completion. A
blocking socket operation or a wait for the engine mutex may delay delivery.
SET is unsupported in this checkout. Add statement_timeout when session
settings are available.

See [client checks](../tests/clients/README.md) for reproduction commands.
