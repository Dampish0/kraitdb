# Query execution

The planner binds one SELECT level at a time. Source columns precede any
outer columns in the evaluation row. Aggregate slots grow from the front
of a separate result vector. Window and set-returning function slots grow
from the back, so late aggregate discovery in ORDER BY preserves indexes.

## Execution order

1. Bind FROM, choose a scan, and evaluate WHERE.
2. Update the groups, finish aggregate states, and apply HAVING.
3. Compute window columns for surviving rows.
4. Expand SELECT-list set-returning functions in lockstep and project.
5. Apply the final ordering, DISTINCT or DISTINCT ON, OFFSET, and LIMIT.

[Locking SELECT](locks.md) locks sorted candidates before OFFSET and LIMIT.
LIMIT, OFFSET and window frame offsets can read the columns of outer queries,
as in `LATERAL (… LIMIT t.n)`, but not those of their own (42P10).
Other simple queries without grouping, windows or SRFs retain the direct projection
path and can stop a scan early. A comparison against a row-independent
expression can supply an index endpoint. Binding folds immutable operands
such as `md5('5')::uuid`. A stable operand such as `now() - interval '1 day'`
keeps the original expression for EXPLAIN. The value comes from the current
execution's plan. The complete predicate remains a scan recheck.
Clock reads that change per call, UUID generation and replication functions
are excluded from folding.

Expression keys match the bound expression tree without source positions.
For a partial index the planner requires every predicate conjunct in the
query. A weaker filter falls back to another index or a sequential scan.
[EXPLAIN](explain.md) uses the same path selection as execution.
FETCH FIRST or NEXT WITH TIES requires ORDER BY and extends the requested
page through the last peer group using all sort keys and NULL ordering.

## Aggregates and grouping

FILTER runs before the aggregate argument. DISTINCT uses the same canonical
value encoding as GROUP BY. Ordered aggregates sort their admitted inputs
at finalization. This includes JSON, array and string aggregation. Mode,
scalar percentiles and single-key hypothetical ranks consume the ordered
values directly. Integer and numeric dispersion reuse exact decimal sums
and squares. Floating statistics use corrected sums of products.

GROUPING SETS, ROLLUP and CUBE expand to a bounded list of alternatives.
Keys are bound after target expansion to resolve aliases and ordinals.
GROUP BY DISTINCT removes repeated sets after resolution. The map key
includes the grouping set number so real NULL values, omitted columns and
duplicate grouping sets stay separate. An empty set starts with one group,
even on empty input. GROUPING reads the omitted keys, with its last
argument in the low bit.

An SRF used as a grouping key expands before aggregate transition. Its
output slot is retained with the representative group row. Other target
SRFs expand during projection. An aggregate in a subquery whose arguments
read only an outer query belongs to that query, in whichever clause of the
subquery it stands. That query computes it and passes it down as a finished
value (`Lift` in bind.rs).

`sum` and `avg` of `interval` keep a running total by interval addition, and
`avg` divides it as `interval / n` does; `time` is taken as an interval, as
is the argument of `date_trunc(text, time)`. `any_value` returns the first
value that is not NULL in the order the rows arrive, or in its ORDER BY.

A parenthesised query after `IN`, `ANY`, `ALL`, `EXISTS` or as a value may
itself begin with parentheses, as in `((SELECT ..) UNION (SELECT ..))`.
`IN ((1), (2))` and `IN ((SELECT 1), 2)` stay lists. The parser looks past
at most 64 opening parentheses to tell them apart.

## Windows

A window call binds its partition and order expressions separately from
the final sort. A named window may inherit an earlier definition. The
executor sorts by partition and ordering keys and builds a vector of peer
group boundaries for each partition. ROWS counts physical rows, GROUPS
counts peer groups, and RANGE finds numeric or temporal bounds by binary
search. The default frame ends after the current peer group.

EXCLUDE can split a frame into three disjoint spans. First, last and nth
value locate a row by span lengths. Lag and lead use partition positions.
Aggregates reuse their ordinary transition functions. Prefixes extend one
running state. Identical frames reuse the previous answer. Wide moving
frames with mergeable states combine a tree of 32-row blocks, scanning
the two partial blocks directly. Collections still have to construct the
individual output values and can require quadratic total output space.
Sorting and intermediate results reside in memory, within the limits of
[Memory](#memory).

## CTEs and FROM

CTE identifiers use definition positions to distinguish shadowed names.
Each invocation of the enclosing query owns its cache. MATERIALIZED uses
this shared result. Simple repeatable NOT MATERIALIZED projections may run
separately at each use.

Recursive UNION evaluates a seed, exposes only the current working table
to the recursive term, and iterates until the next table is empty. UNION
deduplicates across all iterations. UNION ALL preserves duplicates. SEARCH
and CYCLE track ancestry per parent. A cycle-closing row is emitted once
and never expanded. Each iteration checks cancellation and charges the
retained rows against an estimated 128 MiB budget. A direct, unsorted
LIMIT can stop the iteration early.

A top-level WITH may contain INSERT, UPDATE, DELETE or MERGE and feed another
write or SELECT (`changes.rs`). The whole statement is checked first. Then the
queries that the body reads run, then the body, then the other writers from
the last to the first; a SELECT that nothing reads doesn't run. RETURNING
supplies typed rows even when used more than once. Every part reads the tables
as they were before the statement: a table is copied before it is written, but
only if a later part reads it. Foreign keys, deferred uniqueness and AFTER
triggers follow at the end of the whole statement (`settle.rs`), and one
statement trigger call covers all writes of the same kind in a table.
[Which of two writes of one row wins](dml.md#rows-written-twice) is as in
PostgreSQL. Recursive writes are unsupported.

A lateral subquery or table function receives the preceding row as its
outer scope. LEFT JOIN pads an empty or filtered result with NULLs.
ROWS FROM and multiple target SRFs zip by position, padding shorter sets.
WITH ORDINALITY numbers the zipped result from one.

A subquery that reads no outer column runs once per statement. One that
equates a column of its own with an outer value, as in `EXISTS (SELECT 1
FROM b WHERE b.aid = a.id)`, reads its tables twice at most: from the second
outer row on, the rows that pass its own conditions are kept by the equated
values, and the subquery runs over those that match. This covers EXISTS, IN,
scalar, ARRAY and LATERAL subqueries over tables, views and CTEs. A subquery
whose WHERE calls a volatile or user-defined function, that locks rows, or
whose rows need more than 128 MB is still read for every outer row.

`x IN (…)`, `x = ANY (array)` and their negations over constants or parameters
are the same thing here (`in_list.rs`). An index on `x` serves both, and they
prune partitions. With nine items or more, and a type whose values compare byte
by byte once normalized, the items become a set the first time a row needs them,
so a scan costs one lookup per row and not one comparison per item.

Tables in a FROM list are joined in the written order, with one exception: with
three or more and no LATERAL among them, `join.rs` `linked` takes the next table
that an equality in WHERE links to those already joined. `FROM a, b, c WHERE
a.x = c.x AND c.y = b.y` thus never pairs all rows of `a` and `b`. Explicit JOINs
keep their order, no statistics are used, and EXPLAIN shows the written order.

Conditions in WHERE that cannot fail and always give the same value are applied
as soon as their columns are there (`join.rs` `narrowed`): for `a LEFT JOIN b …
WHERE a.id = 5` before the join, with an index of `a` if one fits. A later RIGHT
or FULL JOIN puts them off, since it can turn the columns to NULL. The whole
WHERE is still applied at the end.

## SELECT INTO

`SELECT ... INTO [TEMP | UNLOGGED] [TABLE] t ...` is `CREATE TABLE t AS SELECT`
and reports `SELECT n`. INTO belongs to the first SELECT of the statement's own
query: subqueries, CTE bodies, INSERT ... SELECT, cursors and views refuse it.

## System columns

`ctid` (`tid`), `xmin` and `xmax` (`xid`), `cmin` and `cmax` (`cid`) can be read
beside `tableoid` in expressions and RETURNING. `*` omits them, and no table
may name a column after one. A statement that names none of them does not
read or carry them.

- `xmin` is the 32-bit id of the transaction that last wrote the row, so it
  changes with every committed update. All writes of one transaction share it,
  savepoints included. Rows written before row format two report 2.
- `ctid` is the row's page and line. It can change on UPDATE, but an update in
  place keeps it, where PostgreSQL always makes a new one.
- `xmax` is 0, except for the writer's id in DELETE RETURNING and in the
  RETURNING of ON CONFLICT DO UPDATE, so `xmax = 0` still marks an insert.
  `cmin` and `cmax` are 0.
- A concurrent writer's row has no address until commit: a statement that
  names `ctid` then reruns on the serialized path.
- Catalog rows are numbered as they are read and report `xmin` 2.

## Qualified names

A column reference may name its relation as `t.c`, `schema.t.c` or
`rattledb.schema.t.c`, and `schema.t.*` or `rattledb.schema.t.*` expand a
relation, as in PostgreSQL. The parser joins the qualifier parts with NUL
into the column's `table` string; the binder (`bind.rs` `qualifier`)
checks the catalog part and matches the rest against FROM entries in
`join.rs` `Scope`. An entry with an alias answers only to the alias; an
unaliased relation answers to its name and to `schema.name`. Two unaliased
relations with the same name in different schemas may both appear in one
FROM; an unqualified reference to that name is then 42P09 ambiguous.
Errors follow PostgreSQL 17: a qualifier naming no FROM entry is 42P01
`missing FROM-clause entry`, or, when an entry exists at some level but is
out of reach, `invalid reference to FROM-clause entry` (errorMissingRTE)
with the HINT `Perhaps you meant to reference the table alias` if the
entry's alias is visible, else the DETAIL `There is an entry for table
...` plus the LATERAL HINT when LATERAL would reach it; a database other than the current one is 0A000
`cross-database references are not implemented`, and five or more parts
are 42601 `improper qualified name (too many dotted names)`. There is no
`table.column.field` fallback for composite columns, as in PostgreSQL.

A name that is no column at any level but names a FROM entry is that
entry's whole row (`SELECT t`, `count(t.*)`, `to_json(s)`); `t.*` as a
function argument means the same, and inside `ROW(...)` it expands. A table
or view gives its row type, so `pg_typeof(t)` is `t`; a subquery, CTE,
VALUES or join alias gives `record`; a function with one scalar column
gives that scalar. The unmatched side of an outer join gives NULL, not a
row of NULLs. System and dropped columns are left out. `(t).col` and
`(t).*` read it back. The functional form `t.col_function` is not
supported.

Stored views keep their source text and bind relations by OID. A relation
renamed or moved since is read with its original name as an alias, and
qualified references to it (matched by schema and name) name that alias.
Two unaliased relations sharing a name (`FROM public.t, s.t`) cannot both
take one, so their qualified references are rewritten to the current
schema and name instead. Either way the view survives renames as in
PostgreSQL. Functional dependence on a primary key (selecting other
columns of a table grouped by its key) is tracked per FROM entry, so such
twins keep separate keys.

`OPERATOR(op)` and `OPERATOR(pg_catalog.op)` mean the built-in operator and
keep the precedence of other operators; a comparison operator written this
way may be followed by ANY, SOME or ALL (`relkind OPERATOR(pg_catalog.=)
ANY (array[...])`, as pg_dump and psql send).

## Cursors

`DECLARE name [BINARY] [ASENSITIVE | INSENSITIVE] [[NO] SCROLL] CURSOR [WITH |
WITHOUT HOLD] FOR query`, `FETCH` and `MOVE` with every direction, `CLOSE
name | ALL` and the `pg_cursors` view behave as in PostgreSQL 17.

A cursor without HOLD ends with its transaction, and outside a transaction
block DECLARE gives 25P01. A cursor WITH HOLD survives COMMIT. ROLLBACK drops
what the transaction declared, and ROLLBACK TO what was declared after the
savepoint; a closed cursor stays closed and positions are not undone. CLOSE
ALL and DISCARD ALL close all.

DECLARE runs the whole query and keeps the result in the session until the
cursor closes, so the rows are those of DECLARE's snapshot. Consequences:

- The whole result is in memory, within the limits of [Memory](#memory), until
  the cursor closes. `work_mem` does not apply.
- An error in any row (`1/(a-1)`) is reported by DECLARE, not by the FETCH
  that would reach it. Volatile functions have all run by then.
- `FOR UPDATE` and `FOR SHARE` lock every row at DECLARE, not as it is
  fetched.

Without SCROLL or NO SCROLL, PostgreSQL allows backward fetches when its plan
can run backwards. rattleDB decides from the query's shape: an ORDER BY can,
and so can a plain read of one table, view, subquery or VALUES list. Joins,
grouping, aggregates, DISTINCT, window functions, set-returning target lists,
EXISTS and IN subqueries, set operations other than UNION ALL, and locking
clauses can't. PostgreSQL's answer also depends on the plan it picks (an
unsorted join can come out either way), so declare SCROLL to rely on it.

### WHERE CURRENT OF

The cursor of a simple query also keeps each row's table and tid, and
`UPDATE` or `DELETE ... WHERE CURRENT OF` compares `tableoid` and `ctid` with
them. Without `FOR UPDATE` the query reads one table, has no grouping,
DISTINCT, aggregates, window or set functions, and orders, if at all, by a
prefix of an index. With it, the named tables of a join are remembered. The
errors are PostgreSQL's. A row that changed since the cursor was opened is left
alone (`UPDATE 0`), also when another transaction changed it, where PostgreSQL
under READ COMMITTED may follow it to its new version. A cursor over a view
is not updatable, and PostgreSQL may refuse or accept an `ORDER BY` query
differently, as its plan decides.

## Memory

PostgreSQL spills large sorts and hashes to disk. rattleDB keeps them in
memory and limits them, so that one statement can't use up the machine and
take every session down with it. A statement over a limit fails with `53200`
"out of memory" and a DETAIL that names the limit. It fails like any other
statement: its transaction is aborted and the other sessions go on.

`RATTLEDB_QUERY_MEMORY` is the limit in bytes for all statements of the server
together. The default is half of the machine's memory, or of the container's
limit if that is lower. No statement gets more than three quarters of it. When the
total is reached, statements that hold less than 16 MB still run.

The count is an estimate from the sizes of the values, for the rows that a
statement keeps: rows of scans and joins, results, sorts, groups and what
their aggregates collect, keys of joins, DISTINCT and set operations, windows,
subquery and CTE results, rows that a write keeps for triggers, RETURNING or
its own second pass, the rows of PL/pgSQL's query loops and `RETURN NEXT`, and
open cursors. A statement that runs a subquery or a function for every row
counts what that holds only while it runs.

Not counted: the rows that a transaction has written and not yet committed,
PL/pgSQL variables, the state of a user-defined aggregate, the rows of a table
while a join reads it from storage, and a result while it is sent to a slow
client. `work_mem` does not apply. `WITH RECURSIVE` also has its own limit of
128 MB, with the error "recursive query exceeded working memory limit".

## TABLESAMPLE

`t TABLESAMPLE BERNOULLI (percent) | SYSTEM (percent) [REPEATABLE (seed)]`
reads a part of a table, materialized view or partitioned table. A row's
fate is a hash of the seed, the table and the row's place: BERNOULLI hashes
each row, SYSTEM each heap page, so it keeps whole pages. The same seed gives
the same rows while the table doesn't change. Without REPEATABLE each
statement takes another seed. The rows chosen differ from PostgreSQL's.
The scan is sequential and `EXPLAIN` shows it as `Sample Scan`.

## Limits

- Query nesting, expression height, set-operation height, and CTE count
  are bounded by the parser. Grouping expansion allows up to 4096 sets
  and 512 input keys. Inline VALUES uses a bounded UNION ALL tree.
- Recursive planning covers a direct self-reference in the right arm of
  UNION. Mutual recursion is outside this subset.
- SEARCH and CYCLE compare typed record fields and paths. General
  composite operations remain limited. Record, record array and regtype
  results support text output only.
- Multi-column hypothetical ranks, arrays of percentile fractions and
  interval interpolation are outside the current ordered-set support.
- Top-level SRFs return a single column. Nested SRF levels and record
  expansion in the SELECT list still need separate projection stages.
- Floating moment merges can differ in rounding from sequential evaluation.

## Checks

The PostgreSQL 17.11 fixtures are in
[query_aggregate.sql](../tests/e2e/cases/query_aggregate.sql),
[query_window.sql](../tests/e2e/cases/query_window.sql) and
[query_sources.sql](../tests/e2e/cases/query_sources.sql).
[protocol.py](../tests/e2e/protocol.py) covers extended query descriptions,
binding and execution, plus function hints and array details.
[cancel.py](../tests/clients/cancel.py) cancels an unbounded UNION ALL and
checks the same connection remains usable.

Use scalar reductions to include all input rows in timing runs without
sending a million text rows over the wire.

```sql
SELECT count(DISTINCT x) FROM generate_series(1,1000000) x;
SELECT max(r) FROM (SELECT row_number() OVER (PARTITION BY x%100 ORDER BY x) AS r
  FROM generate_series(1,1000000) x) t;
SELECT max(s) FROM (SELECT sum(x) OVER (ORDER BY x ROWS UNBOUNDED PRECEDING) AS s
  FROM generate_series(1,1000000) x) t;
SELECT x%100,count(*) FROM generate_series(1,1000000) x GROUP BY ROLLUP(x%100);
WITH RECURSIVE q(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM q WHERE x<100000)
  SELECT count(*) FROM q;
```

### Stored expression and partial index lookups

Run [stored.py](../tests/crash/stored.py) from a WSL build copy with
TEST_TMPDIR and RATTLEDB_PORT set. It loads a million rows into a fresh
durable database, builds both unique indexes, checks both plans and
compares results with and without the partial predicate. The client
times 100 simple queries per index after one warm-up. On this shared
WSL host the median round trips were 0.360 ms and 0.340 ms respectively.

    SELECT id FROM million WHERE lower(email)='user765432';
    Index Scan using folded_email on million
      Index Cond: (lower(email) = 'user765432'::text)

    SELECT id FROM million WHERE email='User765432' AND deleted_at IS NULL;
    Index Scan using live_email on million
      Index Cond: (email = 'User765432'::text)

### Local measurements

One run against a fresh durable rattleDB in WSL, from a Windows simple-query
client. Times include result transfer. The two window queries reduce the
output with max as shown above.

| Query | Input rows | Result | Seconds |
|---|---:|---|---:|
| Count distinct | 1,000,000 | 1,000,000 | 0.314 |
| Partitioned row number | 1,000,000 | 10,000 | 2.248 |
| Running sum | 1,000,000 | 500,000,500,000 | 0.826 |
| Rollup | 1,000,000 | 101 groups | 0.425 |
| Recursive UNION ALL | 100,000 | 100,000 | 0.099 |

Stock pgbench 17.11 used fresh durable databases, scale 1, simple queries,
four clients and 500 transactions per client. All six runs completed 2,000
transactions each without failures. TPS excludes initial connection time.

| Run order | w7-types TPS | w8-query TPS |
|---|---:|---:|
| Parent first | 49.17 | 37.16 |
| Query first | 45.92 | 37.13 |
| Simultaneous, seed 42 | 30.72 | 30.90 |

The simultaneous pair shared the host and disk. Linux process CPU deltas
during pgbench were 4.39 s and 4.28 s respectively. The standalone decrease
of 19% to 24% remains unexplained. The simultaneous run cannot establish
standalone throughput parity.
