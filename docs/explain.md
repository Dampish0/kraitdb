# EXPLAIN

    EXPLAIN [ANALYZE] [VERBOSE] statement
    EXPLAIN (option [value], ...) statement

The statement is a query, `VALUES`, `INSERT`, `UPDATE`, `DELETE`, `MERGE`,
`EXECUTE`, `DECLARE CURSOR`, `CREATE TABLE AS`, `SELECT INTO` or
`CREATE MATERIALIZED VIEW ... AS`. The plan comes from the same path
selection as execution. How index paths print is in
[indexes.md](indexes.md#explain).

## Options

| Option | Effect |
|---|---|
| `ANALYZE` | Runs the statement, with all its effects, and reports rows and time |
| `TIMING` | With `ANALYZE`: times on the plan (on unless turned off) |
| `SUMMARY` | `Planning Time`, and with `ANALYZE` `Execution Time` (on with `ANALYZE`) |
| `FORMAT` | `TEXT`, `JSON`, `XML` or `YAML` |
| `GENERIC_PLAN` | Plans a statement that has `$1` parameters without values |
| `COSTS`, `VERBOSE`, `BUFFERS`, `SETTINGS`, `WAL`, `MEMORY`, `SERIALIZE` | Checked, but add nothing |

Unknown options, bad values and combinations that make no sense fail with
PostgreSQL's messages and SQLSTATEs.

The three structured formats return one row with PostgreSQL's field names in
its order. The column's type is `json`, `xml` (OID 142) or `text`.

`EXPLAIN EXECUTE` plans the prepared statement for the given values and shows
them in the conditions.

`EXPLAIN ANALYZE` needs the rights, locks and transaction mode of the
statement it runs: in a read-only transaction a change fails with 25006. A
query under `ANALYZE` stays on the concurrent read path.

A set operation shows `Append` with the plan of every arm below it, under
`HashAggregate` (UNION) or `HashSetOp Intersect|Except`; EXPLAIN ANALYZE adds
the rows of each arm. There are no `Subquery Scan` nodes around the arms, and
arms have no times.

## Differences from PostgreSQL

- There are no cost estimates. Every plan prints as with `COSTS OFF`.
- `ANALYZE` counts rows and time for the whole statement, on the top node.
  The nodes below it, `Rows Removed by Filter`, sort and hash memory, buffers
  and trigger times are not reported. The two times of the top node are equal,
  because a result is complete before its first row is sent.
- `EXPLAIN ANALYZE` of `CREATE TABLE AS`, `SELECT INTO` and
  `CREATE MATERIALIZED VIEW` fails with 0A000, and so does `EXPLAIN` of a
  query with a data-changing `WITH`.
- Scans show the table's name without the query's alias.
