# Databases

A rattleDB cluster holds several databases, as PostgreSQL does. One data
directory, one WAL, one commit order and one installer serve all of them.
Each database has its own catalog, relations, snapshot image and lock
table. A connection belongs to exactly one database for its lifetime.

```sql
CREATE DATABASE shop TEMPLATE template1 OWNER alice CONNECTION LIMIT 20;
ALTER DATABASE shop SET search_path = sales, public;
ALTER ROLE clerk IN DATABASE shop SET statement_timeout = '5s';
GRANT CONNECT, TEMPORARY ON DATABASE shop TO clerk;
\c shop
SELECT current_database(), pg_database_size(current_database());
DROP DATABASE shop WITH (FORCE);
```

## Shared and local objects

Cluster-wide (the *shared partition*): roles (catalog tag 140),
memberships (141), database entries (200), login settings (201) and the
ACLs (142) of databases. Every database sees the same shared objects, and
a commit that changes them is visible to every database's next statement.
Everything else is local: schemas, tables, indexes, sequences, types,
routines, triggers, views, policies, default privileges, comments and the
ACLs of local objects.

| OID | Database | Notes |
|---|---|---|
| 1 | template1 | default template, accepts connections |
| 4 | template0 | pristine template, `datallowconn = false` |
| 5 | postgres | maintenance database, empty at creation |
| 16384 | rattledb | the bootstrap role's database; holds the data of an upgraded directory |

All four are owned by the bootstrap role and use encoding UTF8, provider
libc and collate/ctype `C`, as PostgreSQL 17 initialized with `--locale=C`.
The templates' ACL `{=c/rattledb,rattledb=CTc/rattledb}` is implicit (no record):
PUBLIC may connect but not create temporary tables there.

## Physical layout and WAL addressing

Relation files stay flat in `base/<physical>`. Physical relation numbers
come from the single cluster allocator, so they are unique across
databases and every WAL record keeps naming a physical relation. No WAL
record format changed: page redo, slot undo, index pair undo, allocation
and checkpoint records are as in [wal](wal.md). Database membership lives
in the WAL-logged system heap (relation 1), so replication, archiving,
PITR and base backups need no new record kinds.

Engine OIDs are *logical* and scoped to a database. An object created in
a database gets a fresh allocator OID, which is also its physical number.
A template copy keeps the template's logical OIDs, so definitions,
defaults and dependencies copy unchanged, and gives each copied relation
a new physical number. The store translates (database, logical) to
physical on every heap and index access. Snapshot images, private write
sets, lock tags and change journals stay logical within their database.
Live sequence counters are keyed by physical relation. A template copy
starts each copied sequence at the template's live value, as PostgreSQL
copies the sequence page, and then counts on its own; a committed drop,
DROP DATABASE included, forgets the counter. Each database has its own
lock table; `pg_locks` lists all of them. Exclusion constraint
announcements ([indexes](indexes.md)) are keyed by (database, index), so
copies of one template never wait on or retire each other's keys.
`pg_statistic`, `reltuples` and installed extensions (tag 247) are catalog
rows of the database, so a copy carries the template's; the cumulative
`pg_stat_*` counters are kept per database and start at zero in a copy;
`pg_stat_statements` is cluster-wide with `dbid` (see
[statistics](statistics.md)). `ANALYZE` and `VACUUM` without a table cover
the current database only.

System heap rows (first byte):

| Tag | Key | Value | Meaning |
|---|---|---|---|
| 0 | rel | empty | relation in `postgres`, physical = logical (pre-databases format) |
| 1 | key | bytes | catalog entry of `postgres` (pre-databases format) |
| 2 | physical rel | database u32, logical u32 | relation of any other database |
| 3 | database | key u32, bytes | catalog entry; database 0 is the shared partition |

Tags 0 and 1 are the pre-databases format; `postgres` (5) keeps using
them for its own objects. Catalog layouts of tags 200 and 201 are in
[catalog](catalog.md). A database's catalog key in the shared partition
is normally its OID; an upgraded `rattledb` keeps OID 16384 but its entry
and ACL use a fresh key (tag 200 version 2 stores the OID), because 16384
may already name an object of the old database.

## Format version, upgrade and downgrade

`krait.control` version 3 marks the databases format. Its layout equals
version 2; the server rewrites it as version 3 on every start before
accepting writes. Version 2 builds accept only versions 1 and 2, so they
refuse an upgraded directory with `invalid control file magic or
version`; their system heap reader would also reject tags 2 and 3.
Tag 4 holds one part of a [large catalog entry](catalog.md#persistence-and-visibility).

On the first start of a pre-databases directory, in one transaction:

1. Roles, memberships and the database ACL move from the old partition
   to the shared one, keeping their keys.
2. Entries for template1 (1), template0 (4), postgres (5) and `rattledb`
   (16384, the OID the old build reported in `pg_database`) are written.
3. Every relation and catalog row of the old database moves to `rattledb`:
   its system heap rows are rewritten as tags 2 and 3 with the same
   logical and physical numbers, so no relation file is touched.

An upgraded cluster thus looks like a fresh one, where `rattledb` is a copy
of template1, and `dbname=rattledb` clients keep working. template0,
template1 and postgres start empty apart from the built-in objects,
which rattleDB keeps virtual. The old single database accepted any name;
now only these exist. A standby never bootstraps: it receives the rows
through WAL. Downgrade: restore a backup taken by the older build.

## CREATE DATABASE

Runs outside a transaction block, function or multi-statement Query
(`25001`). Options are PostgreSQL 17's. Accepted values: `ENCODING` UTF8
(names, aliases or 6), locales `C`, `POSIX`, `C.UTF-8`/`C.utf8`,
`LOCALE_PROVIDER` libc or builtin (`C`, `C.UTF-8`), `STRATEGY` wal_log or
file_copy, `TABLESPACE` pg_default. Errors follow PostgreSQL's order:
unknown option `42601`, missing template `3D000`, bad encoding `42704`,
locale or encoding incompatible with the template `22023` (with the
template0 hint), duplicate name `42P04`, template in use `55006` (after
waiting up to 5 s for leaving sessions, as PostgreSQL does; see below). A valid
non-UTF8 encoding gives `0A000` after all of these, so an existing name
always gives `42P04` (Django's `--keepdb` relies on it). ICU and `OID`
give `0A000` while their options are checked, before the name.

The copy is one transaction: allocate the database OID, register a new
physical relation for each template relation (tag 2), copy every page as
a redo-only full image, copy the template's catalog rows into the new
partition, write the entry, commit synchronously. A crash before the
commit undoes the registry rows; recovery removes the unregistered files.

## DROP DATABASE

Also standalone. Missing gives `3D000` (a notice with `IF EXISTS`); a
template `42809`; the current database `55006`; other sessions `55006`
with a DETAIL counting them, unless `WITH (FORCE)` first terminates them
(`57P01`, with pg_terminate_backend's permission rules). One transaction
deletes the relation rows, catalog partition, entry, ACL and settings.
Files are unlinked only after the durable commit. A crash before it
leaves the database intact; after it, recovery removes the files.

## Waiting for sessions

CREATE (on its template), DROP and ALTER ... RENAME wait up to 5 s for
the sessions they exclude to leave, and DROP ... WITH (FORCE) first
signals them, all before taking the cluster-wide installer lease, so an
idle session never stalls commits in other databases. Under the lease the
command checks once more without waiting and gives `55006` if a session
is still there. The `busy` mode of `tests/crash/server.py` checks this
while another database commits every 20 ms.

## ALTER DATABASE

`RENAME TO` (not the current database, `0A000`; not while others are
connected, `55006`), `OWNER TO` (moves the ACL's grantor as PostgreSQL
does), `SET`/`RESET` (validated like `SET`; applied at login),
`ALLOW_CONNECTIONS`, `CONNECTION LIMIT`, `IS_TEMPLATE`, `SET TABLESPACE
pg_default` and `REFRESH COLLATION VERSION` (always "version has not
changed"). `ALTER ROLE r IN DATABASE d SET ...` stores a role-in-database
setting. Login applies database, then role, then role-in-database
settings, then the settings in the startup packet ([auth.md](auth.md#settings-at-login)),
so the most specific wins
(PostgreSQL's startup > role in database > role > database > default).
Each becomes the session's reset value: `RESET x`, `RESET ALL` and `SET x
TO DEFAULT` return to it (`tests/e2e/cases/settings_precedence.sql`).

## Login

Order, as in PostgreSQL: HBA (database names, `all`, `sameuser`,
`samerole`/`samegroup` by membership, lists, `@file`), role checks, then
existence (`3D000 database "x" does not exist`), `datallowconn` (`55000`),
CONNECT privilege (`42501` with DETAIL), and for non-superusers the role
and database connection limits (`53300`). The startup `database` defaults
to the user name. Physical replication connections skip the database
checks; `replication=database` connections get them.

## Catalogs and functions

`pg_database` rows come from the entries. `pg_db_role_setting` shows
database and role-in-database settings in the order set.
`pg_stat_activity.datid/datname`, `pg_locks` (locks of every database)
and
`pg_stat_database` (one row for shared objects plus one per database that
accepts connections; `numbackends` counts sessions, other counters are 0)
report the real database. `current_database()`, `pg_database_size()`
(bytes of the database's relation files; needs CONNECT or
pg_read_all_stats), `has_database_privilege()` and
`shobj_description(oid,'pg_database')` work as in PostgreSQL.
Out-of-range OID arguments give `22003 OID out of range`.
`db.schema.table` and the column forms `db.schema.table.column` and
`db.schema.table.*` naming the current database resolve; any other
database gives `0A000 cross-database references are not implemented`,
after the earlier statements of the same simple Query have run, as in
PostgreSQL. The parser rejects a relation name (quoted in the message);
the binder rejects a column reference (unquoted), each with PostgreSQL's
position (`tests/e2e/cases/qualified_databases.sql`). DROP ROLE counts what the role owns or may use in every
database (`2BP01`, DETAIL "N objects in database d").

## Server structure

rattled keeps one *space* per database: published image, definitions,
effect summary, reader counts and lock manager. Spaces load at start and
on CREATE DATABASE, under the installer lease; DROP marks a space dropped
so its remaining sessions get `3D000` at their next statement. The
installer lease and the WAL are shared. Each space's image draws from its
own meter, whose parent is the cluster meter. The cluster meter caps the
total at `RATTLEDB_SNAPSHOT_BYTES` ([default](mvcc.md#budget-and-reclamation)) and refuses any charge beyond it. Before
each build, under the lease, the image is capped at what the other
databases' images leave. If that is less than an equal share
(`RATTLEDB_SNAPSHOT_BYTES / (1 + other databases holding an image)`), the
databases holding more than an equal share are cut down to it, largest
first, and the build gets the equal share. What they lose goes to the
[scratch file](mvcc.md#budget-and-reclamation), which all databases share. If
that has no room the image is retired; its database rebuilds after its
backoff, within its share, and falls back to serialized reads until then, as
a single database over both limits does.

A commit that changes the shared partition (roles, memberships,
databases, their ACLs and settings) gives every other space those rows
under the same lease, taken from the committing session's definitions
without reading any catalog. Their sessions rebind before the next
statement, but their own definitions are unchanged, so in-flight private
writers do not fail with `40001`. Only a commit that also changed the
committing database's own catalog bumps that database's definition
version. These steps run after the durable commit and cannot fail it: a
database that cannot follow is marked offline (`55000`) and logged, the
others continue.

## Not yet

Tablespaces other than pg_default, per-database encodings other than
UTF8, ICU, `COMMENT ON DATABASE`, event triggers, reclaiming the space of
dropped databases inside B+tree allocations (files of dropped databases
are removed), and `pg_stat_database` counters.
