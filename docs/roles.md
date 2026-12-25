# Roles and privileges

## Getting started

The bootstrap login is `rattledb` (OID 10). The historical replication
login `postgres` maps to the same administrator. Protect **both** names
in [HBA](auth.md). Without HBA, a client can claim either name.
There is one physical database, so its ACL applies to every startup
database alias. Use a protected transport such as [native TLS](tls.md).

```sql
CREATE ROLE reporting;
CREATE USER analyst CONNECTION LIMIT 3;
GRANT reporting TO analyst;
CREATE SCHEMA inventory;
GRANT USAGE ON SCHEMA inventory TO reporting;
GRANT SELECT ON ALL TABLES IN SCHEMA inventory TO reporting;
ALTER DEFAULT PRIVILEGES IN SCHEMA inventory
  GRANT SELECT ON TABLES TO reporting;
ALTER ROLE analyst SET search_path = inventory, public;
```

Use `\password analyst` in psql to provision the password. SQL PASSWORD
and ENCRYPTED PASSWORD also accept ordinary strings or PostgreSQL SCRAM
verifiers. A fresh salt and 4,096 iterations protect server-hashed passwords.
NULL clears a password. Protect catalog pages, WAL, backups and role dumps
as secrets. Avoid including plaintext credentials in SQL files or routine
bodies. The server stores routine source for introspection.

LOGIN, SUPERUSER, CREATEDB, CREATEROLE, INHERIT, REPLICATION and BYPASSRLS
have corresponding NO forms. CREATE USER implies LOGIN. VALID UNTIL
applies to password checks. CONNECTION LIMIT counts ordinary sessions
per catalog OID and exempts superusers. Role defaults apply at login.
The users file overrides the verifier and can bootstrap file-only users.
See [authentication](auth.md) for precedence and mock exchanges.

## Operations roles

Grant pg_read_all_stats (3375) only to monitoring accounts that may see
other sessions' SQL, which can include credentials. pg_signal_backend
(4200) permits cancellation and termination of other non-superuser
backends. These permissions follow INHERIT. See [operations](backup.md)
for visibility, timeouts and SQLSTATEs.

## Membership and ownership

Membership edges carry independent INHERIT, SET and ADMIN options.
A new edge inherits the member's INHERIT setting unless overridden.
SET ROLE follows SET edges from the session identity. RESET ROLE restores
that identity. SET SESSION AUTHORIZATION checks the original authenticated
identity. A non-superuser cannot impersonate another session user.
The SQL identity functions return the effective or session role.

The creator owns a table, view, materialized view, named type, schema or routine. Indexes follow their table.
The public schema belongs to pg_database_owner. PUBLIC gets USAGE there.
Grant CREATE explicitly when needed. A table owner can transfer ownership
to a role they can assume with CREATE rights in the schema. REASSIGN OWNED
transfers objects. DROP OWNED drops objects and removes grants. DROP ROLE
reports remaining dependencies. Event triggers count among the objects of all
three, and only a superuser can take one over. Catalog OIDs survive role renames.

Grants on tables cover SELECT, INSERT, UPDATE, DELETE, TRUNCATE, REFERENCES,
TRIGGER and MAINTAIN. Column grants cover the first three and REFERENCES.
Schema ACLs cover CREATE and USAGE. The database supports CREATE, CONNECT
and TEMP. Functions and procedures default to PUBLIC EXECUTE. Revoke it
before granting to a restricted group. WITH GRANT OPTION permits delegation.
REVOKE can remove only the grant option and can cascade to dependent grants.

The binder checks resolved relation OIDs and column origins, including
wildcards, joins, predicates, subqueries and RETURNING. Table COPY TO uses
the SELECT path. COPY FROM checks its target columns. Extended queries are
analyzed when prepared and rebound for execution. SPI plan keys include
the effective role, schema path and catalog generation. A catalog change
invalidates cached plans. Transactions publish the new committed login
snapshot after commit. Standbys rebuild it at the replay boundary.

## Privileges through views

The caller needs privileges on the view, including the columns read by
predicates and RETURNING. Each ordinary view checks its input relations
as its owner. `WITH (security_invoker=true)` uses the caller even beneath
an owner-checked view. Each scan keeps its input OID and role OID. This
also decides RLS bypass and which policies apply. Expressions such as
current_user and invoker functions still see the caller. New views and
trigger WHEN expressions bind user routines, builtins, types and literal
sequence references at creation. Changing the caller's search_path cannot
redirect a bound call. An unavailable routine fails closed.

Automatic writes map read and written columns at each layer. The base
policies filter old rows and check replacements. CHECK OPTION sees the
result of BEFORE triggers. INSTEAD OF functions run with normal routine
security. Materialized reads use only the snapshot ACL. REFRESH requires
ownership and runs as the owner with a restricted search path.

The PostgreSQL 17 recording in `objects_roles.sql` exercises both nesting
orders, indexed reads, joins, UPDATE, DELETE, INSERT, RETURNING, trigger
identities, grants revoked after creation, role reuse and a shadowing
temporary table inside a subquery. It checks SQLSTATEs and constraint
details, including suppressed keys and failing rows under RLS. The
object crash test checks private ACLs across connections and rechecks
owner and invoker reads after recovery. These checks cover known paths
and do not prove absence of authorization bugs.

## Named types and temporary tables

Enums, composites and domains default to PUBLIC USAGE. Use
`REVOKE USAGE ON TYPE mood FROM PUBLIC` before granting access to a
smaller group. USAGE gates new column and routine dependencies. Revoking
it leaves existing values and casts usable. Table defaults include views
and materialized views. Type defaults include domains. ALTER OWNER,
REASSIGN OWNED and DROP OWNED use the same ACL owner OIDs.

TEMP on the database permits creating session-local tables and views.
Their ACLs share their temporary catalog and undo log. SET ROLE does
not change ownership. Other connections cannot see these relations.

## Sequence privileges

Use GRANT and REVOKE ON SEQUENCE or ON ALL SEQUENCES IN SCHEMA.
The effective user needs USAGE or UPDATE for nextval, USAGE or SELECT
for currval and lastval, and UPDATE for setval. A serial default invokes
nextval with caller privileges. An identity column uses an internal
counter and requires only the table privileges for that write. Linked
sequences follow table ownership changes. An older counter without an
ACL inherits the linked table owner or the bootstrap role if standalone.

## Elevated routines

Use SECURITY INVOKER unless a routine must exercise the owner's rights.
Following PostgreSQL's SECURITY DEFINER guidance, set a trusted search_path
on the routine, put pg_temp last and schema-qualify sensitive references.
Exclude schemas where untrusted users can create objects. In one transaction,
create the routine, revoke PUBLIC EXECUTE and grant EXECUTE to intended callers.
For example, with a trusted inventory schema and an existing items table,

```sql
BEGIN;
CREATE FUNCTION inventory.item_count() RETURNS bigint
  LANGUAGE sql SECURITY DEFINER
  SET search_path = pg_catalog, inventory, pg_temp
  AS 'SELECT count(*) FROM inventory.items';
REVOKE EXECUTE ON FUNCTION inventory.item_count() FROM PUBLIC;
GRANT EXECUTE ON FUNCTION inventory.item_count() TO reporting;
COMMIT;
```

rattleDB uses only pg_catalog when an unpinned definer call changes the
effective role. Calls by the function owner keep the existing path.
PostgreSQL may inherit the caller's path. Function settings and identity are scoped to
the call. The trigger creator needs TRIGGER and EXECUTE. A trigger fires
under the invoking identity unless the trigger function is a definer.

`CREATE INDEX`, `REINDEX`, `ANALYZE` (automatic too) and `VACUUM FULL` run the functions in a
table's index and statistics expressions as the table's owner, with
`search_path` set to `pg_catalog, pg_temp`, whoever gives the command. So a
superuser who maintains someone's table never lends them more rights. Such a
function can't change the role (`42501`). An INSERT or UPDATE runs them as the
current user, as PostgreSQL does.

## Row policies

```sql
CREATE TABLE notes(tenant text, body text);
ALTER TABLE notes ENABLE ROW LEVEL SECURITY;
CREATE POLICY own_notes ON notes TO reporting
  USING (tenant = current_user) WITH CHECK (tenant = current_user);
GRANT SELECT, INSERT, UPDATE, DELETE ON notes TO reporting;
```

Ordinary privileges are required first. For the applicable command and roles,
at least one permissive policy and all restrictive policies must pass.
No matching permissive policy means default deny. USING filters old rows.
WITH CHECK tests new rows after BEFORE ROW triggers and falls back to USING.
Superusers and BYPASSRLS roles bypass policies. Owners bypass them unless
FORCE ROW LEVEL SECURITY is set. COPY FROM rejects protected targets.

## Security and upgrades

For the bootstrap alias, HBA must select the same allowed method for
`postgres` and `rattledb` at the same address, database and replication mode.
An alias match cannot override a rejection or missing canonical match.
The canonical users-file verifier takes precedence. Without HBA, **both
names allow unrestricted administrator access**.

On primary startup, new users-file names and the configured replication
name receive durable role OIDs. These external identities have no SQL
login by default. Configuration enables the file login or sender while
present. Configured names cannot be dropped, renamed or taken over in SQL.
A SQL-created role colliding with a configured name prevents startup.
Provision external names on the primary before standby use.
Removing configuration leaves the role and its ownership in the catalog.
Review grants, reassign objects and drop unused roles explicitly.

New relations, named types, schemas and routines record owner OIDs in ACLs.
Old named types have no stored creator. Only a superuser may administer
them until an explicit ALTER TYPE or ALTER DOMAIN OWNER TO assigns one.
Indexes follow their table. Upgrade the primary first, then refresh older
standbys from a new backup. At upgrade a legacy owner name resolves once.
An unknown name receives a non-superuser identity with SQL login disabled.
For legacy routines without ACLs, ownership goes to the bootstrap role.
An unrecorded SECURITY DEFINER grant is unsafe to assume, so PUBLIC gets
no EXECUTE on those routines. Explicit ACLs survive. Audit the routine
body and path before granting execution.

Only superusers may grant or revoke superuser roles. Membership grants
are tracked separately per grantor. A revoke by another grantor leaves
the original membership intact.

A missing policy clause contributes no qualification. Without a permissive
qualification the operation is denied, even for an unconditional UPDATE
or DELETE. A write that reads target columns also applies SELECT policies,
including to updated rows. Row-level security suppresses failing-row and
duplicate-key details. Otherwise a failing row can show readable and
written columns. A duplicate key requires read access to every key column.

## Boundaries

- Policy expressions can call user functions and hold subqueries. A
  subquery reads its tables as the querying role, through those tables' own
  policies; a policy that needs itself fails with 42P17. A policy depends on
  the tables, columns, views and functions it uses and follows their
  renames. `pg_policies` shows the expression as it was written, where
  PostgreSQL prints it anew. MERGE into a table whose INSERT policy needs
  itself reports 42501 instead of 42P17.
  Combined SELECT and write-policy checks cover common predicates and
  RETURNING. Complex write expressions can differ from PostgreSQL.
- Physical database creation and temporary sequences remain unsupported.
  Row policies require permanent base tables. The current refresh check
  requires ownership even when a role has MAINTAIN on a materialized view.
  Cross-session changes to detached temporary ACLs are unsupported.
  DROP ROLE sees only the current session's temporary objects. A temporary
  object that another session created for a dropped role keeps a dangling
  owner and fails closed: only a superuser can use it, and it disappears
  with its session. PostgreSQL refuses the DROP ROLE instead.
- CREATE VIEW does not check USAGE on domains of computed columns
  (`SELECT 1::d`), because the binder resolves a domain cast to its base
  type. This only lets a user pin the domain; it exposes no data.
- Partial-grant warnings, intricate grant cycles, default privilege lists
  and some ownership dependency diagnostics differ. Catalog records must
  fit the store's row limit. Large ACLs can reach it.
- Only a subset of predefined PostgreSQL roles and catalog rows exists.
  The information schema does not yet filter all unrelated metadata views
  by visibility. pg_roles and pg_user redact credentials. pg_authid and
  pg_shadow require a superuser.
- The proofs check the Rattle program. Authorization and timing properties
  still need independent security review before deployment.

## Tests

Use disposable clusters. The recorded SQL files include `objects_roles.sql`,
`roles.sql`, `role_security.sql` and `role_matrix.sql`. The latter changes database ACLs,
so use a fresh database for the stock client comparison. Set RATTLEDB_REF_NAME
to the reference container, RATTLEDB_PORT to the source and RATTLEDB_RESTORE_PORT
to the empty restore server. Run `tests/clients/roles.py` with Python and
the local PostgreSQL 17 image. The test uses TCP inside the reference
container and host.docker.internal for rattleDB. Both servers need a trust
rule for rattledb followed by SCRAM for other users. Restrict these rules
to the isolated test network. Restore the reference HBA after testing.
