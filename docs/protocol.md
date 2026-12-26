# Wire protocol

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

## Error and notice fields

Besides severity, SQLSTATE, message, detail, hint, position and context, an
error carries the object that it is about, as PostgreSQL does: `s` schema, `t`
table, `c` column, `d` data type and `n` constraint, each only when known.
Constraint violations (23502, 23503, 23505, 23514, 23P01) and errors of rows
that a new constraint does not fit have them; so does RAISE with the matching
USING options.

`pg_prepared_statements` lists the session's named statements, from PREPARE
and from Parse. Every execution plans anew: `custom_plans` counts executions
of a statement with parameters and `generic_plans` those of one without.

A parameter compared with a column of `oid`, `name` or a `reg*` type is
described as that type (`= ANY($1)` as its array).

## Cursors and portals

SQL cursors (see [queries](query.md#cursors)) and protocol portals share one
namespace. Describe, Execute and Close Portal work on a SQL cursor by name,
which is how psycopg3's `ServerCursor` reads one: Describe returns its columns
in text format, Execute reads forward up to the row limit and Close closes it.
Bind to the name of an open cursor, and DECLARE with the name of an open
portal, give 42P03. `FETCH` itself can be prepared and bound like a query, and
Bind chooses text or binary results. A simple-query `FETCH` from a `DECLARE
BINARY` cursor returns binary rows.

## Session reset

A pooler hands a session to its next client with `DISCARD ALL`. It returns
the session to the login role (ending SET SESSION AUTHORIZATION and SET
ROLE), does RESET ALL, drops every named prepared statement and portal and
every temporary relation, closes every cursor, and forgets `currval`, `lastval` and cached
sequence values. It does `UNLISTEN *` and releases the session's
[advisory locks](mvcc.md#advisory-locks). Permanent definitions that use a temporary sequence are
dropped with it (see [sequences](dml.md#sequences)). It commits at once. It is refused
with 25001 in a transaction block, a query of several statements, a
function, and after another Execute in the same pipeline.

`DISCARD SEQUENCES` and `DISCARD TEMP` (or `TEMPORARY`) do their part of
that and are allowed in a transaction block. A rollback restores dropped
temporary relations but not sequence values. No ownership check applies.
`DISCARD PLANS` is accepted and does nothing, as there are no cached
generic plans. A DISCARD from a session without temporary relations does
not wait for the writer lock.

## Notifications

`LISTEN name`, `UNLISTEN name | *`, `NOTIFY name [, 'payload']`,
`pg_notify(channel, payload)` and `pg_listening_channels()` follow PostgreSQL
17. All are transactional: LISTEN and UNLISTEN take effect at commit, and a
notification is delivered only if its transaction commits, after the data is
visible and in commit order. ROLLBACK and ROLLBACK TO drop what they undo.
The same channel and payload twice in one transaction is delivered once.
Channels belong to a database. A channel name is shorter than 64 bytes and a
payload shorter than 8000. On a standby LISTEN and NOTIFY give 25006.
Nothing is written to disk and nothing is replicated.

Delivery is a `NotificationResponse` carrying the sender's process ID, the
channel and the payload. An idle session is sent it within about 10 ms,
without asking. A session in a transaction block is sent it when the block
ends, before ReadyForQuery. A session that listens to a channel also gets its
own notifications.

At most 16 MB may wait for one session, and each notification counts its two
strings and 64 bytes. A session that goes over is ended with FATAL 54000, so
one that doesn't read can't slow the others or grow memory without bound. A
session whose client takes no bytes for 30 s while notifications are written
to it is closed. One transaction may raise 64 MB of notifications.

## Transactions

`COMMIT` or `ROLLBACK AND CHAIN` (also `END` and `ABORT`) starts a new block
with the old one's isolation level, read-only and deferrable flags. In a failed
block it rolls back and chains. Outside a block, including in an implicit batch
of several statements or a pipeline, it gives 25P01. `CHECKPOINT` (superuser
or `pg_checkpoint`) runs the store's fuzzy checkpoint, as the server does by
itself when the log has grown.

A simple Query or an extended series through Sync is one implicit batch.
BEGIN extends the batch across Sync and Query boundaries. ReadyForQuery
reports I outside a transaction, T in a transaction and E after a failure.
COMMIT in E rolls back. Portals close at transaction end. On disconnect
the session rolls back any open batch. If a definition was given one of its
temporary sequences, it then runs `DISCARD ALL` to drop that definition
durably.

Metadata-only Parse, Describe and Bind can use a snapshot of committed
definitions without reserving the single writer. Recovery initializes
that snapshot and only a successful DDL commit publishes a replacement.
Once execution acquires the store transaction, the session sees its own
DDL. Other sessions can still prepare against the committed schema.

The session retains its [transaction locks](locks.md) through Sync or
transaction end. Other executions can wait behind an idle holder.
An unrecoverable statement error aborts the transaction and releases
its locks even in E. A suspended portal retains materialized values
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

COPY accepts table columns for STDIN and STDOUT, or a SELECT for STDOUT. All
options of PostgreSQL 17 work, in parentheses and in the older syntax:
HEADER (also MATCH), DELIMITER, NULL, DEFAULT, ENCODING, ON_ERROR,
LOG_VERBOSITY, and QUOTE, ESCAPE and the three FORCE options for CSV. FREEZE
does nothing, because the store keeps no age of a row. `COPY FROM ... WHERE`
drops the rows that don't match before they reach a trigger. COPY FROM
assembles one logical record at a time across CopyData boundaries and
inserts into the session's heap transaction under one statement mark.
CopyFail, bad fields, constraints and disconnect roll back the load. COPY TO
reads through the same transaction, materializes the query and emits one
CopyData per record. Server files and programs are unsupported.

ON_ERROR ignore skips a row when a type refuses one of its values or a
domain's constraint does, and ends with a notice of how many. Any other
error, such as a missing column or a duplicate key, still ends the COPY.

`COPY ... BINARY`, `WITH BINARY` and `(FORMAT binary)` use PostgreSQL's
binary file layout in both directions: the signature, flags and header
extension, then per row its field count and each field after its length, and
a count of -1 at the end. A field has the binary form that a parameter or a
result of its type has. A malformed file is `22P04` with the line and column,
and is reported before any row is written.

## Client encoding

The server stores and works in UTF8. `client_encoding` is `UTF8`, `LATIN1`
(also `ISO_8859_1`) or `SQL_ASCII`, set at startup, by `SET`, `SET NAMES` or
`set_config`; other names give `22023`.

Under `LATIN1` the session converts at the protocol border: query text,
statement and portal names, text and binary parameters, `COPY` data both
ways, column names, row values, notices, errors and notification payloads.
A character that LATIN1 lacks gives `22P05` in place of the message that
holds it (rows sent before it stand); in a notification it closes the
connection. `SQL_ASCII` converts nothing, and input must still be UTF8.
A binary `xml` value is read in the encoding that its declaration names, or
UTF8, whatever `client_encoding` is, and is sent declared as `LATIN1`.

`convert`, `convert_from` and `convert_to` accept `UTF8`, `LATIN1` and
`SQL_ASCII`. `pg_client_encoding()` gives the session's encoding.

Differences from PostgreSQL:

- PostgreSQL has many more encodings. `pg_char_to_encoding` returns -1 for
  them.
- Not converted: the startup packet's user, database and application name,
  the parameter values reported at startup, fatal errors at login, and the
  fast-path function call's arguments and result.
- A non-ASCII `application_name` is not escaped as `\x..`.

## Cancellation

BackendKeyData contains a session ID and four bytes from /dev/urandom.
A separate registry lets CancelRequest signal the executing session while
it holds the engine lock. Requests get no reply. A matching request sets
an atomic flag checked during heap decoding, row processing, writes and
at sort completion. Queued requests check cancellation, disconnect and
statement_timeout between timed waits. lock_timeout limits each logical
lock acquisition. Blocking socket I/O can delay cancellation.

After ReadyForQuery the session waits for the next message no longer than
its [idle and transaction timeouts](settings.md#timeouts) allow, then sends a
FATAL error and closes.

See [client checks](../tests/clients/README.md) for reproduction commands.
