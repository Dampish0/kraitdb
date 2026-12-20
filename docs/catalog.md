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
| 4 | Legacy table. An exact end after the indexes identifies the types/PL layout. Otherwise a complete namespace trailer is required. |
| 5 | Current table, with a little-endian u16 declared array rank after each column type OID, element typmods and mandatory namespace trailer |
| 83 | Namespace |
| 140 | Role attributes, optional SCRAM verifier, expiry and settings |
| 141 | Membership edge, grantor and ADMIN, INHERIT and SET bits |
| 142 | Object ACL, owner OID and row security flags |
| 143 | Policy target, command, roles and expressions |
| 144 | Default ACL for a creator, schema and object kind |
| 241 | Routine |
| 242, 243 | Enabled and disabled trigger, respectively |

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

Tags 140 through 144 have a second version byte, normally 1.
Tag 140 version 2 uses the same payload for a server-provisioned external
identity. A SQL-created role cannot acquire this marker by renaming.
They use catalog OIDs, little-endian u32 references and u16 counts and
UTF-8 lengths. The record key identifies the role, membership, ACL or policy.
Object ACLs name their target separately. A default ACL uses its own record
key as the target and namespace zero for cluster-wide defaults. Tables, user schemas
and routines always carry owner OIDs in tag 142 after startup upgrade.
The v5 name remains for compatibility. Indexes follow the table.
Legacy routines belong to krait. An upgraded SECURITY DEFINER routine
without a previous ACL starts without PUBLIC EXECUTE. See
[roles](roles.md) for admission, defaults and replay.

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

- User functions and procedures appear in pg_proc, routines and parameters.
  Triggers belong to the table and appear once per event in information_schema.
  The definitions use current names after a schema rename. Deparsing preserves
  executable bodies but can differ in whitespace and SQL-standard body syntax.
- pg_type describes PostgreSQL 17 built-ins, including more types than the
  executor supports. pg_range lists the six supported range families.
  int2vector and oidvector use zero-based arrays and space-separated output.
  OID elements use the engine's widened integer representation.
- Role and membership metadata comes from the current transaction. The
  committed snapshot is published to login at commit and replay boundaries.
  pg_roles and pg_user mask passwords. Only superusers can read pg_authid
  and pg_shadow.
- Krait has one physical database. The compatibility rows for postgres,
  template0 and template1 have datallowconn false when not current. A startup
  database name is still an alias for the single database. There is no
  separate storage or template cloning.
- Register casts use integer values internally with symbolic display at the
  query boundary. User-defined types, composite row types and stored reg*
  columns remain incomplete.

## Utility statements

The engine accepts ACCESS SHARE locks inside transactions under its existing
writer reservation. Restores can set table, routine and schema owners
and apply grants and policies. Create referenced roles before restoring a database dump.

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
network and UUID columns, two schemas and comments. Each restore checks the
function result, trigger effect, table comment, ownership, grants and policy
visibility. The full restore also compares ordered COPY checksums. Sixteen
of seventeen psql commands match. The runner reports a difference and exits
nonzero for `\dt+`. PostgreSQL includes TOAST storage
and reports 16 kB for goods. Krait has one 8192-byte heap page. Both
servers format 8192 as `8192 bytes` with pg_size_pretty.
