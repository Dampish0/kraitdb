# Table inheritance

    CREATE TABLE cities(name text, people int CHECK (people > 0));
    CREATE TABLE capitals(country text) INHERITS (cities);
    INSERT INTO capitals VALUES ('Oslo', 700000, 'Norway');
    SELECT tableoid::regclass, * FROM cities;       -- also the rows of capitals
    SELECT * FROM ONLY cities;                      -- its own rows
    ALTER TABLE cities ADD COLUMN area int;         -- in both tables
    ALTER TABLE capitals NO INHERIT cities;

A child has the columns of its parents, in the order of the parents, and
then its own. Columns of the same name become one, with PostgreSQL's notices
and errors; types and conflicting defaults must match. `NOT NULL`, defaults,
generation expressions and `CHECK` constraints come along. Identity, keys,
unique constraints, foreign keys, indexes and triggers do not.

## Queries

A query of a table also reads its descendants. Each table is scanned on its
own, with its own indexes, under an `Append`. `ONLY` leaves the descendants
out. A child may keep the columns in other positions than its parent, so
every scan maps its rows to the parent's layout and `tableoid` tells which
table a row is from.

`UPDATE`, `DELETE`, `MERGE`, `SELECT ... FOR UPDATE` and `WHERE CURRENT OF`
change each row in the table where it is, with the constraints, indexes and
row triggers of that table. Statement triggers fire for the named table only;
its transition tables show rows in its layout. `INSERT` and `COPY FROM`
write to the named table alone. Unique and foreign keys of a parent see only
the rows of the parent itself, as in PostgreSQL.

`TRUNCATE` and `LOCK TABLE` include the descendants unless `ONLY` is written.
`DROP TABLE` of a parent needs `CASCADE`.

## Schema changes

`ALTER TABLE` of a parent reaches the descendants for columns, types,
defaults, `NOT NULL` and `CHECK`. What a child has only from a parent can't
be renamed, retyped or dropped there. A column or constraint that a child
also declares, or has from another parent, stays when one parent drops it.
`CHECK ... NO INHERIT` stays on its table.

`INHERIT parent` requires every column and check of the parent, with the same
types. `NO INHERIT parent` keeps the columns as the table's own.

`pg_inherits`, `pg_class.relhassubclass`, `attinhcount`, `attislocal`,
`coninhcount` and `conislocal` show the hierarchy.

## Stored form

A table of a hierarchy has the partitioning part of the
[table trailer](catalog.md) with a first byte of 2, where a partition has 0
and a partitioned table 1. After it come:

| Field | Type |
|---|---|
| Parents, in order | u16 count, u32 OIDs |
| Columns it has only from parents | u16 count, names |
| Checks it has only from parents | u16 count, names |
| Ever had a child | byte |
| For each index | an empty text |

Versions before this one refuse such a record with `XX001`. No other record
changes, so a database without inheritance can still be opened by them.

## Differences

- Changing the type of a column doesn't repeat the notice about merged
  checks.
- A typed table (`CREATE TABLE ... OF`) can't be given a parent by `OF`, and
  `INHERIT` and `NO INHERIT` refuse it.
