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
EXPLAIN (COSTS OFF) uses the same path selection as execution.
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
SRFs expand during projection. Aggregates in scalar subqueries whose
arguments refer exclusively to the immediately enclosing SELECT are
computed by that SELECT and passed down as finished values.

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
Sorting and intermediate results currently reside in memory.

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

A top-level WITH may contain INSERT, UPDATE or DELETE and feed another
write or SELECT. The executor checks the statement before running its
writers once in definition order. RETURNING supplies typed rows even
when used more than once. Reading the changed table directly uses a
materialized pre-write image. The statement shares one rollback mark.
The image costs memory proportional to the modified tables. Avoid writing
the same row twice in sibling commands. Recursive writes are unsupported.

A lateral subquery or table function receives the preceding row as its
outer scope. LEFT JOIN pads an empty or filtered result with NULLs.
ROWS FROM and multiple target SRFs zip by position, padding shorter sets.
WITH ORDINALITY numbers the zipped result from one.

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
TEST_TMPDIR and KRAIT_PORT set. It loads a million rows into a fresh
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

One run against a fresh durable Krait in WSL, from a Windows simple-query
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
