# Namespaces and metadata

rattleDB resolves a relation by namespace OID and local identifier. Unqualified
names use the connection's `search_path`. The default is `"$user", public`.
Only existing schemas participate. Unless listed explicitly, `pg_catalog`
precedes ordinary schemas for reads. The first existing explicit entry is the creation
target. Quoted identifiers can contain dots. The session's temporary namespace precedes
the implicit catalog entry unless the path explicitly positions pg_temp.
The writer attaches this namespace only during the owning session's batch.
See [objects](objects.md).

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

`CREATE SCHEMA` takes the objects to make in it: tables, sequences, views,
indexes, triggers and grants, in any order. They belong to the schema's owner,
are found there first, and are made in PostgreSQL's order (sequences, tables,
views, indexes, triggers, grants). One that names another schema is refused
(42P15), and `IF NOT EXISTS` takes none (0A000). `CREATE SCHEMA AUTHORIZATION
role` names the schema after the role. `CREATE RECURSIVE VIEW` isn't accepted
as an element (42601); PostgreSQL accepts it.

## Persistence and visibility

The opaque catalog heap and WAL carry all changes. The first byte identifies the record.

An index in memory finds a record by its database and key, so a schema change costs the same with
ten tables or ten thousand. The first change after a start builds it, a rollback discards it, and
nothing of it is stored.

| Byte | Contents |
|---|---|
| 1 | Original table, no index list |
| 2 | Types table if the record ends at the primary key, otherwise indexed table with a counted index list |
| 3 | Table with mandatory index list |
| 4 | Legacy only. DML stored a small-key flag and identity mode per column and a mandatory rule list. Types/PL ended after indexes. Catalog appended a namespace trailer. |
| 5 | Ranked columns with element typmods and namespace trailer, without DML flags or rules |
| 6 | Ordinary table. Ranked columns, legacy small-key flag, identity mode, defaults, indexes, named constraints and namespace trailer |
| 83 | Namespace |
| 119 | Not a record: precedes the column names known to a view, inside its envelope |
| 120 | View envelope followed by the relation definition |
| 121 | Materialized view envelope followed by the relation definition |
| 122 | Security invoker view envelope followed by the relation definition |
| 123 | Column type extension followed by the base table version |
| 158 | The same, when a column has a built-in domain (`oid`, `name`, `reg*`) |
| 159 | Schema of an extension outside `public` (name, schema OID), version 1. Written only then: a server without it refuses the directory. See [extensions](extensions.md#schemas) |
| 124 | Enum definition and changes |
| 125 | Domain definition and changes |
| 126 | Composite definition |
| 140 | Role attributes, optional SCRAM verifier, expiry and settings |
| 141 | Membership edge, grantor and ADMIN, INHERIT and SET bits |
| 142 | Object ACL, owner OID and row security flags |
| 143 | Policy target, command, roles and expressions |
| 144 | Default ACL for a creator, schema and object kind |
| 146 | User aggregate, version 1 |
| 147 | User operator, version 1 |
| 148 | User cast, version 1 |
| 149 | Comment, version 1 |
| 150 | Event trigger, version 1. See [PL/pgSQL](plpgsql.md) |
| 152 | Extended statistics object with what ANALYZE counted, version 1 |
| 153 | Range type made by CREATE TYPE, version 1: schema, multirange's schema, then its statements. It owns four OIDs: range, array, multirange, array |
| 154 | Prepared transaction, version 1, in the partition `u32::MAX` that no database uses. See below |
| 155 | Large object relations of a database, version 1. See below |
| 160 | Table with stored generation expressions, extended index definitions or deferrable foreign keys |
| 200 | Database entry (cluster-wide), versions 1 and 2 |
| 201 | Login settings for a database and role (cluster-wide), version 1 |
| 220 | Access method envelope: hash, GIN and GiST index definitions, followed by the table version |
| 240 | Column statistics (one pg_statistic row), version 1. See [statistics](statistics.md) |
| 245 | Relation statistics (reltuples, relpages, analyze and vacuum times and counts), version 1 |
| 246 | Column statistics target from `SET STATISTICS`, version 1 |
| 247 | Installed extension (name, version), version 1 |
| 241 | Routine, versions 1 through 3 |
| 242 | Enabled trigger, versions 1 through 5 |
| 243 | Disabled trigger, versions 1 through 4 |
| 244 | Sequence. Version 1 belongs to public. Version 2 prefixes the encoded row with a little-endian u32 namespace OID. |

A column's modifier for `time`, `timetz`, `timestamp`, `timestamptz` and
`interval` is its number of fractional digits, 0 to 6. Catalogs written before
w18 kept none for the first four, and those columns stay without one.

An entry that doesn't fit on a page, up to 1 GB, is split over system heap
rows with tag 4: database, key, index and number of parts as u32, then up
to 8,000 bytes. A smaller entry keeps its single row, so a directory
changes only when it gets a large definition. Older builds then refuse
the directory as corrupt. Text of 65,535 bytes or more inside a table
definition has the length 0xffff followed by its length as u32.

`tests/crash/definitions.py` kills the server while four sessions replace
small and large definitions, and checks that each transaction is there
whole or not at all. `tests/crash/reopen.py` checks that every definition
the server accepts can be read again, after a reload and after a crash.

Catalog rows live in partitions: one per database plus the shared
partition (database 0), which holds tags 140, 141, 200, 201 and the 142
ACLs of databases. A pre-databases directory keeps its rows as system
heap tag 1; the first start of this build moves roles, memberships and
the database ACL to the shared partition (system heap tag 3) under their
existing keys and the rest to database `rattledb` (16384). Tag 200 v1: version byte,
name, owner u32, encoding, LC_COLLATE, LC_CTYPE, provider (`c` libc, `b`
builtin), builtin locale, template flag, allow-connections flag and
connection limit as u32 (i32). Key: the database OID. Tag 200 v2 (an
upgraded `rattledb`, whose OID may also name an old object): the OID as u32
after the version byte, then the v1 fields; the key is fresh and also
keys the database's ACL. Tag 201 v1: version
byte, database u32, role u32, a u16 count and that many name/value text
pairs in the order set. Either may be 0 for "all". Layouts and the
upgrade path: [databases](databases.md).

Tags 146 to 149 are additions: older directories hold none of them, and
servers without them refuse a directory that does (XX001). Each record
starts with the tag and a version byte (1); integers are little-endian u32.
Tag 147: schema OID, function OID, u16 name length, name, then the
`CREATE OPERATOR` text without the name it was made under. Tag 148:
function OID (0 for none), then the `CREATE CAST` text. Tag 149: class OID,
object OID, column number (i32), then the comment text. Tag 146 keeps the
aggregate's schema, support function OIDs and definition text
([objects](objects.md#user-aggregates)). The texts are parsed when the
catalog loads, so a record follows renames of the objects it names by OID.

Tag 160 extends the v6 table layout. Views and named types still use their
existing envelopes. Tables without the new features continue to use tag 6.
Each column adds a presence flag and optional expression after the default.
After the owner byte each index stores timing (0 immediate only, 1 initially
immediate, 2 initially deferred), NULL equality and exclusion flags, a byte
for fillfactor (0 means default), counted included ordinals, an optional
predicate and pairs of byte key position and expression terminated by 255.
Key ordinal 65535 selects the expression at that position. The tree's
unique bit records physical enforcement. A deferrable key uses a non-unique
tree and its constraint owner records logical uniqueness. A foreign key
adds the timing byte before the parent name.

Tag 220 follows the optional view prefix and the optional 123 column
extension, immediately before the table version byte. It holds version 1, a u16 count and, per non-btree index, the
u16 index position, a method byte (1 hash, 2 gin, 3 gist, 4 bloom, 5 brin, 6 spgist), counted u32
opclass OIDs, counted exclusion operator texts and counted storage
parameter (name, value) texts. Those indexes store logical key ordinals
with zero order flags. The loader derives the physical B+tree spec from the
opclasses; see [indexes.md](indexes.md). Tables without such an index never
write tag 220, and servers without it refuse the directory (XX001). A server
that doesn't know a method byte or an operator class refuses it the same way:
5, 6 and the classes of GiST over `tsvector`, pg_trgm and geometry are newer
than 1-4. An operator class parameter is stored among the storage parameters
as `column:name`.

The loader accepts the older formats unchanged and rebinds expressions
against the recovered column list before opening each tree. No eager rewrite
or new WAL record is needed. A server without tag 160 support cannot open a
directory after an extended definition is saved. The session-only temporary
catalog also uses this format. Sequence records use version 2. Routines and triggers use
version 3 with expression bindings and version 2 otherwise.
For tag 4 the reader tries the complete DML layout, including the rule
count and end-of-record check, then the two earlier layouts. The v6
constraint list stores a u32 OID, name, validation flag and either a CHECK
expression or a foreign key with both column lists, parent relation key,
match mode and referential actions. The key combines the namespace OID and
local name. Moving a referenced table rewrites incoming keys in the same
transaction. Schema renames preserve the OID.

A view envelope contains a populated flag, check option and SELECT text,
then a u16 count and u32 OIDs for FROM entries, including subqueries.
Byte zero introduces a u16 count of u32 bindings. A leading zero in the
list marks a complete binding list. The remaining entries identify user
functions, named casts and literal reg* references in binding order. A
builtin call consumes a zero. Legacy lists contain only routine OIDs.
After the bindings, byte 119 introduces the names that the source uses for
renamed inputs: a u16 count of lists, one per FROM entry, each with a u16
count of names in column order. An empty list means the present names. A
policy (tag 143) of version 3 has these lists after each clause's bindings,
then one list for the policy's own table.
A changed binding or missing input fails closed. Replace legacy
views with unrecorded nested inputs or routines before use. A column type
extension contains a u16 column count and two u32 OIDs per column, for
the domain and named scalar respectively. Zero indicates absence. The domain
OID is a catalog domain, or a built-in one: `oid` 26, `name` 19, `regproc` 24,
`regprocedure` 2202, `regclass` 2205, `regtype` 2206, `regrole` 4096 or
`regnamespace` 4089. Such a column, or its array, has the layout of `bigint`
(`text` for `name`). The extension then starts with 158 instead of 123, so
that an older server refuses the database (XX001) rather than take the columns
for `bigint` or `text` and check nothing. No upgrade step is needed: 123 is read
as before, and a table is written with 158 once it has such a column. The
underlying table uses text or text[] as a placeholder for a named scalar
or its array. An envelope may contain an extension. Both precede the
ordinary table version byte so the table layout can evolve independently.

Named type records contain version 1, the u32 namespace, a u16 statement
count and length-prefixed SQL for CREATE and subsequent ALTERs. The next
OID after the type is reserved for its array. Row tags 30, 31 and 32 store
enums, flat records and enum arrays. Enum rows preserve both the rank
and label. On ALTER the engine rewrites changed values and index keys.
Temporary definitions use the same encodings inside the session only.

The trailer stores a little-endian namespace OID, owner name and counted
comments keyed by object OID and column number (zero for a table or index).
Strings and counts use u16 framing. Legacy records without a trailer
belong to namespace 2200 and owner rattledb. Old array columns report rank
one because no declaration rank was stored. Values still carry their own
dimensions. Opening a database replaces pre-types text-array index keys,
including those in the catalog branch's v4.

A table record of version 5 or later may end, after its comments, with a second
trailer: version byte 1, a flags byte and the data of each flag that is set, in
this order. It is written only when a flag is set.

| Flag | Data |
|---:|---|
| 1 | Unlogged; no data |
| 2 | Clustered: u16 position of that index in the index list |
| 4 | Partitioning or inheritance; see [partitioning.md](partitioning.md) and [inheritance.md](inheritance.md#stored-form) |
| 8 | Storage parameters: counted (name, value) texts, in order |
| 16 | Replica identity: `f`, `n` or `i`, then the u16 index position plus one, or 0 |
| 32 | For each column its storage byte, its compression byte (0 is the default of the type) and counted (name, value) options; then for each constraint whether it is `NO INHERIT` |
| 64 | Collations written with `COLLATE`: a u16 count of (u16 column position, u32 collation OID) pairs, then a u16 count of (u32 index OID, u16 key position, u32 collation OID) triples |

| 128 | Index details: a u16 count of (u32 index OID, u16 key position, u32 operator class OID) triples for written btree classes, then a u16 count of u32 OIDs of invalid indexes. Key position 0x4000, which no class has, holds `deduplicate_items` in the same triples; the value codes its spelling. Older servers ignore it |

The version byte is 2 when a second flags byte follows the first. It is written
only when a flag in it is set, so older servers read every other record. The
data comes after that of the first byte:

| Flag | Data |
|---:|---|
| 1 | Foreign keys that `DISABLE TRIGGER ALL` turned off on this table: a u16 count of (u32 constraint OID, u8 1 on the referenced table, 0 on the referencing one). `ENABLE TRIGGER ALL` removes them |

Older servers refuse such a record with `XX001`.

The `bloom` extension's objects have fixed OIDs: access method 15520, its
handler 15521, `int4_ops` 15523 in family 15522, `text_ops` 15525 in family
15524, pg_amop rows 15526-15527 and pg_amproc rows 15528-15529.

The `btree_gin` extension has a block of seven fixed OIDs per class from
15600: the family, the class and five `pg_amop` rows (strategies 1 to 5).
In order: bit, bool, bpchar, bytea, cidr, date, enum, float4, float8, inet,
int2, int4, int8, interval, macaddr, macaddr8, money, numeric, text, time,
timestamp, timestamptz, timetz, uuid, varbit, varchar (15600 to 15781).
Later classes are appended. Index definitions store the class OID in the
tag 220 record as for any GIN class; there is no new record or key layout,
and an older server refuses such an index with `XX001`.

Table rows carry the writer for `xmin`. Row format 2 is byte 2, the u32
transaction id, then the values up to the end of the tuple, so a row is as
long as in format 1. Format 1 (byte 1, u32 count, values) still
decodes and counts as written by transaction 2; catalog rows, sequences and
index keys keep it. Row tags 33 and 34 store `xid` and `tid` values. Older
servers cannot read format 2 rows.

Routine and trigger records have an independent second byte. Version 1
contains UTF-8 definition SQL in public. Version 2 prefixes the SQL with
two little-endian u32 values. Routines store the namespace OID and a named result type OID or zero.
Triggers store the table OID and function OID. Recovery resolves v1 links
after the catalog scan. Startup persists the trigger links before any table
can change namespaces. Version 3 adds a u16 word count followed by u32
bindings between the two OIDs and the SQL. A trigger stores one complete
list for WHEN. A routine stores a zero followed by a u32 count and complete
list for each argument default and each SQL-standard body statement.
Version 4 is only written for a constraint trigger with a FROM table or a
constraint that has another name than the trigger. That table's OID or zero
follows the function OID, then the constraint's name (a length byte and UTF-8,
empty when it is the trigger's). The rest is as in version 3, and the count can
be zero. Older servers refuse version 4, and a constraint trigger's
SQL in any version.
Version 5 is only written for a trigger that is `ENABLE REPLICA` or `ENABLE
ALWAYS`, under tag 242: version 4 with one byte, `R` or `A`, after the FROM
table's OID. Disabled triggers and ordinary enabled ones keep the form that
they had, so an old directory opens unchanged and is only rewritten when a
trigger changes. A server from before version 5 refuses such a record with
XX001 `invalid table definition in rattleDB catalog` and doesn't open the
directory. Enable the trigger normally or disable it before going back.

A stored table expression calls a user function as `#user:OID:RESULT:ARGS:PACK`,
with `:ORDER` for named arguments. For a user operator the order, possibly
empty, is followed by `:` and the operator's OID, and the function may be a
built-in one. Older servers refuse that form. Expressions written before it
have no operator OID and open as before.
These names, and `#type:OID` for types, go past a schema's USAGE, so SQL
that a user writes can't hold them (42939): `sql::parse` refuses them, and
only `sql::parse_stored`, for the source of a definition, reads them.
A cast to a user type in a column default, a CHECK (of a table or a domain),
a generated column, an index expression or predicate or a partition key is
stored with the type's pin in place of its name, in the expression tree and
in a domain's history: `#type:OID`, `#type:OID:BASE:MODIFIER` for a domain,
with `[]` after it for an array. It is read without a search path, so it
survives a rename or `SET SCHEMA`, and `DROP TYPE` finds it. Definitions
without pins load as before. A server from before this form can't open a
table or domain that holds one (it refuses the name), and there is no
downgrade. A policy without subqueries stores pins in its source too.
Triggers, views, rules and policies with subqueries record the types that
they bind instead.
Quoted bodies use runtime resolution. Recreate legacy conditional triggers
to record the intended bindings. They use the bootstrap namespace until then.
Record size limits still apply. There is no downgrade.

Tags 140 through 144 have a second version byte, normally 1.
Tag 140 version 2 uses the same payload for a server-provisioned external
identity. A SQL-created role cannot acquire this marker by renaming.
They use catalog OIDs, little-endian u32 references and u16 counts and
UTF-8 lengths. The record key identifies the role, membership, ACL or policy.
Object ACLs name their target separately. A default ACL uses its own record
key as the target and namespace zero for cluster-wide defaults. Tables, views,
materialized views, sequences, user schemas and routines have tag 142 after startup
upgrade. New named types use the same tag. A pre-ACL type lacks an owner
name and reports OID zero until an administrator assigns ownership.
Temporary relation ACLs stay in the local catalog.
The legacy owner name remains for compatibility. Indexes follow the table.
Legacy routines belong to rattledb. An upgraded SECURITY DEFINER routine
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
logged allocator as heaps and indexes, starting at 16384. Primary and unique constraint OIDs
reuse their owning index OID in a separate catalog. New CHECK and foreign
key constraints use the logged OID allocator. Imported DML rules have
derived identifiers until rewritten. Attribute defaults
currently derive an ID from the table and ordinal. That ID can change on
column removal and is not an independent persistent allocation.

## Row value tags

Stored rows mark each value with a tag byte (`crates/store/src/codec.rs`).
The newest ones are 42 (`money`, [builtins](builtins.md#money)), 43 to 49
(the [geometric types](geometry.md)) and 50 and 51, a value of a
[range or multirange made by CREATE TYPE](range.md#range-types-made-by-create-type):
the OIDs of range, multirange and subtype, then each range's flags and its two
bounds as a row. 53 is [`xml`](xml.md): its length
and text. A server from before a tag refuses a row that holds it.

## Query execution

`crates/syscat/src/metadata.rs` contains column layouts, type identifiers
and selected function signatures from PostgreSQL 17.11, C locale. Built-in
OIDs, wire types and array partners are independent of user allocations.
`system.rs` generates rows for a referenced virtual table using the active
definitions. Normal expressions, joins, aggregates and sorts consume them.
Writes to system relations are rejected. The committed snapshot used by
extended Parse includes namespaces. Inside a transaction the writer sees
its uncommitted changes.

The [operations views](backup.md) pg_stat_activity, pg_stat_replication,
pg_stat_wal_receiver and pg_stat_archiver take live samples. Their rows
are independent of transaction snapshots. No new catalog record tags
are required. The [WAL upgrade](wal.md) retains the legacy commit reader.
krait.control is version 2 since the operations work; the first start
upgrades it and earlier builds then refuse the directory (no downgrade,
see [control file versions](wal.md#control-file-versions)).

`pg_constraint` exposes PRIMARY KEY, UNIQUE, btree exclusion, CHECK and foreign keys.
Stored columns have attgenerated = 's' and a pg_attrdef entry. For indexes,
indkey contains zero for expression positions and ends with the included
columns. indnkeyatts excludes those columns. indexprs and indpred expose
deparsed SQL through pg_get_expr. They do not encode PostgreSQL's private
parse tree representation. NOT NULL is an attribute
flag in PostgreSQL 17. The information schema also represents it as CHECK.
Ordinals follow rattleDB's dense physical column list. DROP COLUMN leaves no
dropped-column placeholder. The pg_class estimate is -1 until statistics
exist. Size functions count physical rattleDB pages, including index pages
for total size. There is no separate PostgreSQL TOAST relation.

`pg_depend` has a row for each object that a definition uses, with
PostgreSQL's kinds (`n`, `a`, `i`, `P`, `S`), and `pg_rewrite` one for each
view. Nothing is stored for them: the rows are worked out from the
definitions when they are read. pg_dump takes its order of objects from them.
A view needs the columns that its query reads, found by binding the query
again; `DROP COLUMN` and `ALTER COLUMN ... TYPE` go by the same columns.
`pg_rewrite.ev_action` holds no node tree, so use `pg_get_viewdef` or
`pg_get_ruledef`. As in PostgreSQL, built-in objects have no rows. User
operators show as their functions, and pg_shdepend is empty.

The text search catalogs hold the built-in objects only, and `regconfig` and
`regdictionary` values are their OIDs; see [full-text search](search.md).

## Scope and integration

- User functions and procedures appear in pg_proc, routines and parameters.
  Triggers belong to the table and appear once per event in information_schema.
  The definitions use current names after a schema rename. Deparsing preserves
  executable bodies but can differ in whitespace and SQL-standard body syntax.
- pg_type describes PostgreSQL 17 built-ins, including more types than the
  executor supports. pg_range lists the six supported range families.
  int2vector and oidvector use zero-based arrays and space-separated output.
  OID elements use the engine's widened integer representation.
  Both are also cast targets, from text and from `ARRAY[...]`; there are no
  columns of these types.
- A catalog cannot be written, with one exception: a superuser may `UPDATE
  pg_constraint SET convalidated = true|false` on foreign keys and checks, as
  Rails does before VALIDATE CONSTRAINT. Any other write is 42501.
- Role and membership metadata comes from the current transaction. The
  committed snapshot is published to login at commit and replay boundaries.
  pg_roles and pg_user mask passwords. Only superusers can read pg_authid
  and pg_shadow.
- rattleDB has one physical database. The compatibility rows for postgres,
  template0 and template1 have datallowconn false when not current. A startup
  database name is still an alias for the single database. There is no
  separate storage or template cloning.
- Register casts use integer values internally with symbolic display at the
  query boundary. Named types and table row types have catalog entries. Stored reg*
  columns and nested composite types remain incomplete.

## Utility statements

The engine accepts ACCESS SHARE locks inside transactions under its existing
writer reservation. Restores can set table, routine and schema owners
and apply grants and policies. Create referenced roles before restoring a database dump.

The pg_dump dependency walk uses the same [recursive UNION executor](query.md#ctes-and-from)
as user queries. Each iteration sees the preceding frontier. UNION removes
duplicates across iterations. The executor checks cancellation and limits
estimated working memory to 128 MiB.

## Historical names

rattleDB was called Krait until 2026-12-21. These on-disk and wire names
keep the old spelling so that existing data directories, backups and
standbys keep working; they are formats, not branding, and never change:

| Name | Where |
|---|---|
| magic 0x4b524149 ("KRAI") | bytes 0-3 of the control file ([wal](wal.md)) |
| krait.control, krait.control.tmp | control file and its synced temporary |
| krait.archive (KA1), krait.pgbackup (KB1) | archive setting and base-backup marker ([backup](backup.md)) |
| krait.replication, krait.receive | replication state and partial receive range ([replication](replication.md)) |
| krait.target, krait.restore | recovery receipt and staging ([backup](backup.md)) |
| krait.pid | data-directory lock file ([storage](storage.md)) |
| `Krait` marker in timeline history lines | `krait.replication` and history files |
| owner name `krait` in pre-v5 table definitions | read as the bootstrap role (OID 10) |

All catalog tags are unchanged. A cluster upgraded from a pre-databases
build gets database `rattledb` (16384). A cluster created by a pre-rename
build with databases keeps its stored database name `krait`; connect with
`-d krait` or `ALTER DATABASE krait RENAME TO rattledb`. The bootstrap
role (OID 10) is named `rattledb` unless the old cluster had stored it.

## Reproducing client checks

Use disposable empty databases, the cached postgres:17-alpine image and
the reference server from tests/e2e/reference.sh. The psql runner compares
the complete stdout from the psql script with the PostgreSQL recording.
The dump runner uses pg_dump and psql from the same image, with
ON_ERROR_STOP enabled for restores. It compares SHA-256 of ordered COPY
streams for each table. RATTLEDB_PORT defaults to 47391 and RATTLEDB_RESTORE_PORT
to 47392. RATTLEDB_REF_NAME defaults to rattledb-ref-catalog.

```sh
python -B tests/clients/psql/run.py --reference
python -B tests/clients/psql/run.py
python -B tests/clients/pgdump.py
```

The fixture includes SQL and trigger functions, a row trigger, array, range,
network and UUID columns, two schemas, comments, a standalone sequence,
serial and identity columns, CHECK, UNIQUE, a cascading foreign key, a view, a materialized view,
an enum, a domain, a composite column and a directory table with a generated
column, partial expression index, deferred UNIQUE and btree exclusion key. Each restore checks the
function result, trigger effect, table comment, ownership, grants and
policy visibility. The full restore also compares ordered COPY checksums.
Full restores check three sequence values and a cascading delete.
Of 34 commands, 33 match, including `\d directory`. The runner reports a difference and exits nonzero for `\dt+`. PostgreSQL includes TOAST storage
and reports 16 kB for directory, goods and shipments. rattleDB has one 8192-byte heap page. Both
servers format 8192 as `8192 bytes` with pg_size_pretty.

## Collations

Tag 151 is a user collation: version byte 1, u32 schema OID, i32 encoding,
then the provider, name, `collcollate`, `collctype` and `colllocale`, each a
u32 length and UTF-8 bytes. Its owner is in the ownership records. Older
servers do not open a database that holds one.

## Text search configurations

Tag 190 is a configuration made by `CREATE TEXT SEARCH CONFIGURATION`: version
byte 1, u32 schema OID, the name (u32 length and UTF-8 bytes), a byte counting
the mapped token types, then for each a token type byte, a byte counting its
dictionaries (at most 4) and their u32 OIDs. Integers are little-endian. Its
owner is in the ownership records. The `unaccent` dictionary is OID 16300 and
its template 16301. Older servers do not open a database that holds one.

## Typed tables

Tag 191 names the composite type of a typed table: version byte 1, the table's
OID and the type's OID (u32 little-endian each). Older servers do not open a
database that holds one.

## Access methods (tag 157)

`CREATE ACCESS METHOD` writes one record: tag 157, version 1, a 0 byte, the
kind (`t` or `i`), the handler's OID (u32), then the name. A table made
`USING` one has a second record: tag 157, version 1, a 1 byte, the table's
OID and the method's OID (u32 each). Integers are little-endian. The records
are additions: older directories hold none, and servers without them refuse a
directory that does (XX001).

## Built-in casts and operators

`pg_cast`, `pg_operator` and `pg_conversion` list PostgreSQL 17's built-in rows
under its OIDs, for the types that rattleDB has, and `pg_proc` lists the
functions behind them
([`builtin_objects.rs`](../crates/syscat/src/builtin_objects.rs), taken from a
reference server). The rows are for tools to read: nothing resolves or runs
through them, so a listed function can't always be called by name.

`pg_type` names each type's functions (`typinput`, `typreceive`, `typsend`,
`typmodin`, `typanalyze`, `typsubscript` and the rest) as PostgreSQL does, also
for arrays, enums, composites, ranges, domains and the types of extensions, and
each has its row in `pg_proc`. Drivers join the two to learn what a type is:
Npgsql finds arrays by `typreceive`, Rails by `typinput`.

## Extended statistics

`CREATE STATISTICS` over columns and expressions of one table or
materialized view, with ALTER (RENAME, OWNER, SET SCHEMA, SET STATISTICS),
DROP and COMMENT, shows in `pg_statistic_ext`, `pg_statistic_ext_data`,
`pg_stats_ext`, `pg_get_statisticsobjdef` and psql's `\d` and `\dX`. A
dropped column or table takes its objects along. ANALYZE fills
`n_distinct` from a sample of up to 30000 rows. Functional dependencies and
MCV lists aren't built, and the planner uses none of it.

## Large objects (tag 155)

One record per database that has made a [large object](large_objects.md):
tag 155, version 1, then four u32 relation OIDs, little-endian: the page
heap, its index, the metadata heap, its index. A page row is (`loid` int8,
`pageno` int4, `data` bytea of at most 2048 bytes), unique on the first two.
A metadata row is (`oid` int8, `owner` int8, ACL bytea or null, comment
text or null), unique on `oid`. The ACL is version 1, a u16 count, then per
grant u32 grantor, u32 grantee, one byte for the privilege (0 SELECT,
1 UPDATE) and one for the grant option. The record and relations appear with
the first large object, so older directories open unchanged; an older build
refuses a directory that has the record.

## Prepared transactions (tag 154)

One record per [prepared transaction](mvcc.md#two-phase-commit), cut into
rows of at most 4000 bytes of data: tag 154, version 1, a `u32` that
identifies the record (the same in each of its rows), the `u32` index of
the row, the `u32` number of rows, and the data. The data, joined in index
order, holds the gid, owner OID, database OID, prepared-at time
(PostgreSQL microseconds), 64-bit transaction ID, whether the transaction
was on the serialized path, the logical log (row inserts, updates and
deletes by TID, and index entry additions and removals, each with its
command ID) and the locks with their modes. The exact bytes are those of
`encode` and `decode` in
[`crates/store/src/prepared_codec.rs`](../crates/store/src/prepared_codec.rs). No
catalog load reads this partition, so an older build opens the directory
and ignores the records, without their locks.

## Rules (tag 156)

One record for each rule that `CREATE RULE` made, keyed by the rule's OID,
which is its `pg_rewrite.oid`. A view's `_RETURN` rule has no record: it is
the view's definition, and its `pg_rewrite` OID is still the view's.

Tag 156, version 1, the relation's OID (`u32`), then one byte each for the
event (`pg_rewrite.ev_type`), `INSTEAD`, and `ev_enabled`. Then the name, the
`CREATE RULE` statement, the relation's column names, and each relation that
the statement's condition and actions name: its OID and column names. A string
is a `u32` length and UTF-8; a list is a `u32` count and its entries; all
numbers are little-endian. The names recorded with each OID are those that the
text was written with, so a rename is followed by position.

There is nothing to upgrade: a directory without rules has no such record. A
build without rules doesn't know the tag and doesn't open a directory that
holds one.
