# Namespaces and metadata

Krait resolves a relation by namespace OID and local identifier. Unqualified
names use the connection's `search_path`. The default is `"$user", public`.
Only existing schemas participate. Unless listed explicitly, `pg_catalog`
comes first for reads. The first existing explicit entry is the creation
target. Quoted identifiers can contain dots. There is no temporary storage
manager yet. An absent `pg_temp` is skipped, and CREATE TEMP TABLE is still
unsupported.

```sql
CREATE SCHEMA inventory;
SET search_path = inventory, public;
CREATE TABLE part(id int PRIMARY KEY, label text);
COMMENT ON COLUMN inventory.part.label IS 'Printed label';
SELECT n.nspname, c.relname, a.attname, format_type(a.atttypid,a.atttypmod)
FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace
JOIN pg_attribute a ON a.attrelid=c.oid
WHERE c.oid='inventory.part'::regclass ORDER BY a.attnum;
```

## Persistence and visibility

The store's existing opaque catalog heap and WAL carry all changes. The
table definition version is 4. After the v3 index list come a little-endian
namespace OID, owner name, and a counted list of comments keyed by object
OID and column number (zero for a table or index). Strings and counts use
the existing u16 framing. The per-row storage size limit still applies.
Readers accept versions 1 to 3 with namespace 2200 and default owner krait.
There is no downgrade support once new metadata has been written.

A namespace record starts with byte 83 followed by name, owner and comment.
The record key is its OID. OID 2200 with an empty name records a dropped
public schema. Without this marker old directories and a deliberate drop
would be indistinguishable. A schema rename updates just this record.
Moving a table changes its namespace, preserving its OID, indexes and
comments. Rollback reloads definitions. Standby replay uses the same loader.

The built-in namespaces include pg_catalog 11, pg_toast 99, public 2200 and
information_schema 13317. New schemas reserve an empty relation in the same
logged allocator as heaps and indexes, starting at 16384. Constraint OIDs
reuse their owning index OID in a separate catalog. Attribute defaults
currently derive an ID from the table and ordinal. That ID can change on
column removal and is not an independent persistent allocation.

## Query execution

`crates/engine/src/metadata.rs` contains column layouts, type identifiers
and selected function signatures from PostgreSQL 17.11, C locale. Built-in
OIDs, wire types and array partners are independent of user allocations.
`system.rs` generates rows for a referenced virtual table using the active
definitions. Normal expressions, joins, aggregates and sorts consume them.
Writes to system relations are rejected. The committed snapshot used by
extended Parse includes namespaces. Inside a transaction the writer sees
its uncommitted changes.

`pg_constraint` exposes PRIMARY KEY and UNIQUE. NOT NULL is an attribute
flag in PostgreSQL 17. The information schema also represents it as CHECK.
Ordinals follow Krait's dense physical column list. DROP COLUMN leaves no
dropped-column placeholder. The pg_class estimate is -1 until statistics
exist. Size functions count physical Krait pages, including index pages
for total size. There is no separate PostgreSQL TOAST relation.

## Scope and integration

- The namespace, relation, attribute, index, constraint, default, type,
  settings and description catalogs serve the implemented subset. Some
  optional attributes are NULL. Catalogs for unsupported object kinds,
  including triggers, inheritance, extensions and views, have no user rows.
  Information schema table metadata currently describes user tables.
- Role, database and activity views describe the current connection.
  There is no GRANT model. Privilege probes indicate access to known
  objects under the existing authentication policy. Passwords are never
  published. The administrator flag follows Krait's postgres login.
- Register casts use integer values internally with symbolic display at
  the query boundary. User-defined types, user composite row types, stored
  reg* columns and general overloaded routine lookup remain incomplete.
  `version()` uses a PostgreSQL 17.11 banner identifying Krait.
- Merge the types branch at the wire type mapping in `system.rs`,
  `builtin.rs`, the catalog vector casts in the parser, binder, evaluator
  and `srf.rs`. Vectors use text or the existing text array internally.
  Replace those adapters with native array and smallint values when
  available. The pg_type inventory exceeds the executable type set.
- Merge PL/pgSQL at `pg_proc` and `pg_trigger` generation. Built-in
  signatures are metadata only. Allocate new routine and trigger OIDs
  independently and extend the object-name resolver and dependency checks.

## Utility statements

The engine accepts ACCESS SHARE locks inside transactions under its existing
writer reservation. Restores may restate the existing table or schema owner.
An ownership change still fails. Initial public-schema ACL metadata reflects
PostgreSQL 17 defaults. Krait has no GRANT or REVOKE implementation.

The pg_dump dependency walk uses recursive UNION. Krait supports a direct
reference to the work table in the right arm, with a limit of 1,024 passes
and 100,000 accumulated rows. UNION deduplicates each frontier. The executor
checks cancellation between passes. This subset excludes recursive queries
with a top-level sort or limit in the CTE.

## Reproducing client checks

Use disposable empty databases, the cached postgres:17-alpine image and
the reference server from tests/e2e/reference.sh. The psql runner compares
the complete stdout from twelve meta-commands with the PostgreSQL recording.
The dump runner uses pg_dump and psql from the same image, with
ON_ERROR_STOP enabled for restores. It compares SHA-256 of ordered COPY
streams for each table. KRAIT_PORT defaults to 47391 and KRAIT_RESTORE_PORT
to 47392. KRAIT_REF_NAME defaults to krait-ref-catalog.

```sh
python -B tests/clients/psql/run.py --reference
python -B tests/clients/psql/run.py
python -B tests/clients/pgdump.py
```

On the two-schema fixture, PostgreSQL 17 psql matched all twelve recorded
commands against the reference. Krait matched nine exactly. Both table
detail commands include the indexes and defaults. The differences are
observable properties of these two installations.

| Command | PostgreSQL reference | Krait |
|---|---|---|
| `\dt+` | 16 kB including TOAST storage | 8192 bytes for one heap page |
| `\du` | Bootstrap superuser krait | Ordinary login krait |
| `\l` | Four databases with template ACLs | One database krait |

The runner reports the raw diff and exits nonzero for these differences.
Interactive completion has no automated coverage.

Both schema-only and full pg_dump 17.11 restores passed on PostgreSQL
and Krait. The schema-only restores had two empty tables. Both full
restores matched the source checksums for public.goods and warehouse.stock.

Stock pgbench 17.11 initialized scale one. With four clients, 200 prepared
transactions each and Docker host forwarding to durable Krait in WSL,
the final run completed 800/800 with zero failures. Accounts, branches,
tellers and history all summed to -47,443. Throughput was 89.96 TPS,
below the 160 TPS target. The machine was shared with other builds.
There is no isolated same-host trunk measurement to attribute the gap.
