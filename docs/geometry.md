# Geometric types

`point` (600), `lseg` (601), `path` (602), `box` (603), `polygon` (604),
`line` (628) and `circle` (718), with their arrays, as in PostgreSQL 17.
The values, operators and functions are in `crates/builtins/src/geo/`, and
`crates/engine/src/geometry.rs` says which operand types each takes.

```sql
SELECT point(1,2) <-> point '(4,6)', box '(2,2),(0,0)' @> point '(1,1)';
CREATE TABLE site (id int PRIMARY KEY, at point, area polygon);
SELECT id FROM site WHERE at <@ circle '<(0,0),5>' ORDER BY at <-> point '(0,0)';
```

Text and binary input and output, the constructors and accessors (`p[0]`,
`area`, `center`, `npoints`, `pclose` and the rest), the operators that
`\do` lists and the casts between the types match PostgreSQL, including its
tolerance of 1.0E-6 in comparisons. Output follows `extra_float_digits`.
Arrays of `box` separate elements with `;`.
`tests/e2e/cases/geometric.sql` is recorded from PostgreSQL 17.11.

As in PostgreSQL, the types have no equality or btree order. `ORDER BY`,
`DISTINCT`, `GROUP BY` and `UNION` refuse them with 42883, and a unique
constraint or a btree index with 42704.

Rows store them with tags 43 (`point`), 44 (`lseg`), 45 (`path`), 46
(`box`), 47 (`polygon`), 48 (`line`) and 49 (`circle`), each a u32 length and
the binary wire form. Older servers cannot read such rows.

## Differences

- No GiST or SP-GiST operator class (`CREATE INDEX ... USING gist` on a
  `point`, `box`, `polygon` or `circle` is 0A000).
  The GiST framework buckets ranges by the length of a range and has no place
  for a bounding box key. Queries scan, so there is no KNN ordering either.
- Exclusion constraints over these types are refused for the same reason.
- `IS DISTINCT FROM`, `IN (column)`, `GREATEST`, `LEAST`, `NULLIF` and array
  equality over these types are not refused as PostgreSQL refuses them.
- A NaN coordinate compares as PostgreSQL's tolerance rules say for points
  and lines. Other shapes with NaN or infinite coordinates are not verified.
- Writing one coordinate or corner (`UPDATE ... SET p[0] = 9`) is 0A000. Reading
  it works.
