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

The opaque catalog heap and WAL carry all changes. The first byte identifies the record.

| Byte | Contents |
|---|---|
| 1 | Original table, no index list |
| 2 | Types table if the record ends at the primary key, otherwise indexed table with a counted index list |
| 3 | Table with mandatory index list |
| 4 | Legacy only. DML stored a small-key flag and identity mode per column and a mandatory rule list. Types/PL ended after indexes. Catalog appended a namespace trailer. |
| 5 | Ranked columns with element typmods and namespace trailer, without DML flags or rules |
| 6 | Current table. Ranked columns, legacy small-key flag, identity mode, defaults, indexes, named constraints and namespace trailer |
| 83 | Namespace |
| 241 | Routine, versions 1 and 2 |
| 242 | Enabled trigger, versions 1 and 2 |
| 243 | Disabled trigger, versions 1 and 2 |
| 244 | Sequence. Version 1 belongs to public. Version 2 prefixes the encoded row with a little-endian u32 namespace OID. |

Only table tag 6 and object versions 2 are written for new definitions.
For tag 4 the reader tries the complete DML layout, including the rule
count and end-of-record check, then the two earlier layouts. The v6
constraint list stores a u32 OID, name, validation flag and either a CHECK
expression or a foreign key with both column lists, parent relation key,
match mode and referential actions. The key combines the namespace OID and
local name. Moving a referenced table rewrites incoming keys in the same
transaction. Schema renames preserve the OID.

The trailer stores a little-endian namespace OID, owner name and counted
comments keyed by object OID and column number (zero for a table or index).
Strings and counts use u16 framing. Legacy records without a trailer
belong to namespace 2200 and owner krait. Old array columns report rank
one because no declaration rank was stored. Values still carry their own
dimensions. Opening a database replaces pre-types text-array index keys,
including those in the catalog branch's v4.

Routine and trigger records have an independent second byte. Version 1
contains UTF-8 definition SQL in public. Version 2 prefixes the SQL with
two little-endian u32 values. Routines store the namespace OID and zero.
Triggers store the table OID and function OID. Recovery resolves v1 links
after the catalog scan. Startup persists the trigger links before any table
can change namespaces. Record size limits still apply. There is no downgrade.

A namespace record starts with byte 83 followed by name, owner and comment.
The record key is its OID. OID 2200 with an empty name records a dropped
public schema. Without this marker old directories and a deliberate drop
would be indistinguishable. A schema rename updates just this record.
Moving a table changes its namespace, preserving its OID, indexes and
comments. Rollback reloads definitions. Standby replay uses the same loader.

The built-in namespaces include pg_catalog 11, pg_toast 99, public 2200 and
information_schema 13317. New schemas reserve an empty relation in the same
logged allocator as heaps and indexes, starting at 16384. Primary and unique constraint OIDs
reuse their owning index OID in a separate catalog. New CHECK and foreign
key constraints use the logged OID allocator. Imported DML rules have
derived identifiers until rewritten. Attribute defaults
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

`pg_constraint` exposes PRIMARY KEY, UNIQUE, CHECK and foreign keys. NOT NULL is an attribute
flag in PostgreSQL 17. The information schema also represents it as CHECK.
Ordinals follow Krait's dense physical column list. DROP COLUMN leaves no
dropped-column placeholder. The pg_class estimate is -1 until statistics
exist. Size functions count physical Krait pages, including index pages
for total size. There is no separate PostgreSQL TOAST relation.

## Scope and integration

- User functions and procedures appear in pg_proc, routines and parameters.
  Triggers belong to the table and appear once per event in information_schema.
  The definitions use current names after a schema rename. Deparsing preserves
  executable bodies but can differ in whitespace and SQL-standard body syntax.
- pg_type describes PostgreSQL 17 built-ins, including more types than the
  executor supports. pg_range lists the six supported range families.
  int2vector and oidvector use zero-based arrays and space-separated output.
  OID elements use the engine's widened integer representation.
- Role metadata treats the bootstrap name krait as administrator for psql.
  This does not grant replication or promotion privileges. Those still use
  the server's authentication and administrator checks. There is no GRANT
  model. Passwords are never published.
- Krait has one physical database. The compatibility rows for postgres,
  template0 and template1 have datallowconn false when not current. A startup
  database name is still an alias for the single database. There is no
  separate storage or template cloning.
- Register casts use integer values internally with symbolic display at the
  query boundary. User-defined types, composite row types and stored reg*
  columns remain incomplete.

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
the complete stdout from seventeen meta-commands with the PostgreSQL recording.
The dump runner uses pg_dump and psql from the same image, with
ON_ERROR_STOP enabled for restores. It compares SHA-256 of ordered COPY
streams for each table. KRAIT_PORT defaults to 47391 and KRAIT_RESTORE_PORT
to 47392. KRAIT_REF_NAME defaults to krait-ref-catalog.

```sh
python -B tests/clients/psql/run.py --reference
python -B tests/clients/psql/run.py
python -B tests/clients/pgdump.py
```

The fixture includes SQL and trigger functions, a row trigger, array, range,
network and UUID columns, two schemas, comments, a standalone sequence,
serial and identity columns, CHECK, UNIQUE and a cascading foreign key.
PostgreSQL 17 emits the validated CHECK inline and the unique and foreign
keys after COPY. Each restore checks the function result, trigger effect
and table comment. Full restores compare three ordered COPY checksums,
the next values of all three sequences and the result of a cascading delete.

Sixteen of seventeen psql commands match exactly. The runner reports a
difference and exits nonzero for `\dt+`. PostgreSQL includes TOAST storage
and reports 16 kB for goods. Krait has one 8192-byte heap page. Both
servers format 8192 as `8192 bytes` with pg_size_pretty.
