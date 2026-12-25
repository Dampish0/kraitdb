# Large objects

Large objects work as in PostgreSQL 17: the server functions, the libpq
client interface (`lo_open`, `lo_read`, `lo_write` and the rest, which go
through the protocol's FunctionCall message), psql's `\lo_*` commands'
functions, ownership and privileges.

## Functions

`lo_creat`, `lo_create`, `lo_from_bytea`, `lo_get` (whole and ranged),
`lo_put`, `lo_unlink`, `lo_open`, `lo_close`, `loread`, `lowrite`,
`lo_lseek`, `lo_lseek64`, `lo_tell`, `lo_tell64`, `lo_truncate` and
`lo_truncate64`. A large object holds up to 4 TB (2^31 - 1 pages of 2 kB).
Pages never written read as zeros and take no space.

A descriptor from `lo_open` lasts until `lo_close` or the end of the
transaction, and `ROLLBACK TO` closes those opened after the savepoint.
With `INV_WRITE` it sees the current data. With only `INV_READ` it sees the
object as it was when opened.

Functions that write fail with 25006 in a read-only transaction and on a
standby. Reading works on both. A statement that calls a writing function
runs on the serialized write path.

## Privileges

`GRANT` and `REVOKE` of `SELECT` and `UPDATE ON LARGE OBJECT`,
`ALTER LARGE OBJECT ... OWNER TO`, `COMMENT ON LARGE OBJECT`, `DROP OWNED`,
`REASSIGN OWNED`, and `DROP ROLE` refusing a role that owns or was granted
one. `lo_compat_privileges` turns the checks off. `pg_largeobject` is
readable by superusers only; `pg_largeobject_metadata` by everyone.

## FunctionCall

Any function can be called by its OID with text or binary arguments and
result. It runs as `SELECT schema.name($1, ...)`, so EXECUTE and schema
privileges, transaction states and admission are those of that statement.
Aggregates, procedures and set-returning functions are refused with 0A000.

## Storage

Each database gets two heaps, pages and metadata, each with a unique
B-tree, when it makes its first large object. One catalog record names them
([tag 155](catalog.md#large-objects-tag-155)). They are ordinary heaps, so
MVCC, savepoints, the WAL, replication, crash recovery, `CREATE DATABASE
... TEMPLATE` and `DROP DATABASE` cover large objects.

## Differences from PostgreSQL

| Case | PostgreSQL | rattleDB |
|---|---|---|
| `lo_import`, `lo_export` by a superuser | read and write server files | 0A000, as server-side `COPY` is. psql's `\lo_import` and `\lo_export` don't use them |
| `loread` or `lo_get` of 1 GB or more | XX000 memory error | 54000 |
| `GRANT ... ON ALL LARGE OBJECTS`, `ALTER DEFAULT PRIVILEGES ... ON LARGE OBJECTS` | not in 17 | not supported |
| `REVOKE EXECUTE` on a built-in large object function | takes effect | not checked |
| A function that needs a collation, by FunctionCall | 42P22 | runs |
| `lo_open(INV_READ)` in a transaction that writes on the concurrent path | snapshot at `lo_open` | may see later commits |
