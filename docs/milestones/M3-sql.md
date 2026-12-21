# M3 SQL on the in-memory engine

This work covers the SQL front end and row-at-a-time execution. Storage,
concurrency, COPY and the extended protocol belong to separate workstreams.
The public engine and wire result interfaces stay unchanged.

## Decisions

- Bind names and types before scanning. Keep typed rows until the outer
  query formats its result for the wire.
- Use the catalog's equality encoding for grouping and aggregate DISTINCT.
  It normalizes numeric scale, signed zero and NaN. A group keeps one row
  plus aggregate states. An implicit global group exists even on empty input.
- Check grouped expressions structurally, ignoring source locations.
  Grouping on a table's entire primary key allows its other columns.
- Decimal division follows PostgreSQL's base-10000 weight and leading digit
  rule. Long division avoids a scaled intermediate that might overflow.
  The M1 128-bit mantissa and maximum scale of 30 still apply.
- Table scans and changes go through Table methods and the undo log.
  Explicit joins have separate ON namespaces from comma siblings. Physical
  slots keep both inputs for qualified references, with a separate visible
  order for USING and NATURAL. Outer joins pad unmatched rows with NULL.

## Progress log

- 2026-12-20. Added GROUP BY, HAVING, DISTINCT aggregates, avg, bool_and,
  bool_or and string_agg. Removed both avg exceptions from m1_deviations
  and recorded that case again. rattleDB matched PostgreSQL 17.11 on all
  55 statements in group_by and m1_deviations.
- 2026-12-20. Added comma joins, CROSS, INNER and outer joins with ON,
  USING or NATURAL, plus column alias lists. All 29 statements in joins
  matched, including ambiguity, visibility and duplicate names.
- 2026-12-20. Added DISTINCT and DISTINCT ON, including output names,
  positions and the ORDER BY prefix check. All 17 statements matched.
  Sorting precedes duplicate removal, then OFFSET and LIMIT apply.
- 2026-12-20. Added derived tables, scalar and correlated subqueries,
  EXISTS, IN, NOT IN and comparison with ANY or ALL. All 26 statements
  matched, including cardinality errors and empty and NULL inputs.
- 2026-12-20. Added UNION, INTERSECT and EXCEPT with ALL and DISTINCT,
  pairwise type selection, INTERSECT precedence and top-level ordering
  and pagination. All 25 set_ops statements matched.
- 2026-12-20. Added non-recursive CTEs with column lists, visibility of
  earlier definitions and lazy materialization. A repeated reference reads
  the cached rows. All 16 cte statements matched.
- 2026-12-20. Added ALTER TABLE, TRUNCATE, VACUUM and ANALYZE, fillfactor
  validation and character(n). All 44 ddl_alter statements matched. ALTER
  validates a replacement table and logs the old table for rollback.
  VACUUM and ANALYZE check relation existence and return command tags.
  fillfactor has no effect on the in-memory layout.
- 2026-12-20. Added string and math overloads, SQL keyword forms,
  character-aware string operations and MD5 over UTF-8. Integer inputs
  to one-argument round use float8 and ties to even. Decimal round
  uses ties away from zero. The 67 function statements matched.
- 2026-12-20. Extended subqueries to 33 statements to check grouping
  across query levels, correlated JOIN conditions, scalar output names
  and LIMIT subqueries. PostgreSQL 17.11 passed all 939 statements in
  24 files. Only new cases and m1_deviations were recorded.
- 2026-12-20. The proved rattled build succeeded. All six Bazel test
  targets passed (102 unit tests). rattleDB passed the same 939 statements
  on the simple query protocol. This checks the recorded subset. Running
  pgbench itself awaits the other M3 workstreams.

## Limits

Queries may nest 16 levels below the outer SELECT. The parser returns
54001 beyond that. Set operation trees are limited to height 64.
A statement may define 32 CTEs, bounding recursion through dependencies.
WITH RECURSIVE, LATERAL, GROUPING SETS and window functions give 0A000. The M1 expression depth limit of 200 also applies.
Plans and intermediate results live in memory. Correlated subqueries run
once per outer row, with the enclosing row's slots after the local slots.

- Numeric columns and explicit numeric type declarations remain outside
  the M1 type subset. Decimal power uses checked decimal arithmetic for
  integer and half-integer exponents. Other fractional powers use float8
  internally and may differ in the last digits. Overflow of the bounded
  decimal representation gives 0A000.
- The two-text-argument substring overload handles literal patterns.
  Regular expression metacharacters give 0A000. Aggregate-local ORDER BY
  and FILTER, parenthesized join trees and data-changing CTEs remain
  outside this implementation.
- The row executor materializes joins and sort inputs. It has no spill
  path or cost-based planner. ALTER TABLE copies the in-memory table.
  The storage port should replace these operations and the undo records.
