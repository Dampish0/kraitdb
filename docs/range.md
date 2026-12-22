# Ranges and multiranges

`//crates/range` provides standalone PostgreSQL 17 semantics. Resolve each
operand's type and handle SQL NULLs in the caller.

| SQL prefix | Subtype | Range | Multirange |
|---|---|---|---|
| int4 | i32 | Int4Range | Int4Multirange |
| int8 | i64 | Int8Range | Int8Multirange |
| num | numeric::Numeric | NumRange | NumMultirange |
| date | Date | DateRange | DateMultirange |
| ts | Timestamp | TsRange | TsMultirange |
| tstz | Timestamptz | TstzRange | TstzMultirange |

The temporal wrappers accept a `datetime::Temporal` via `new`, check its
kind and expose it via `value()`. Datetime syntax and fixed-offset time
zones follow the datetime crate.

## SQL integration

`types/src/spans.rs` stores a range as zero or one normalized components. Its SQL type chooses
the wire codec and preserves errors for noncontiguous results. The engine resolves constructors,
predicates, arithmetic, `range_agg`, `range_intersect_agg` and multirange `unnest` by subtype.
The B-tree and grouping keys use each range family's canonical key.

## Range types made by CREATE TYPE

`CREATE TYPE name AS RANGE (SUBTYPE = type, ...)` makes a range type and its
multirange over a scalar type with a btree order, an enum, a domain or a
composite type. They have the constructors, operators, functions and
aggregates of the built-in ranges, arrays of both, casts from range to
multirange, btree indexes and unique constraints, and pg_type and pg_range
rows. `SUBTYPE_OPCLASS`, `COLLATION`, `SUBTYPE_DIFF` and
`MULTIRANGE_TYPE_NAME` are read and checked. `CANONICAL` gets PostgreSQL's
42P17, since there are no shell types to declare such a function over.

The engine (`ranges_user.rs`) keeps the definition. Values are
`Span::User` in `types/src/spans.rs`, over `range::Range` of the subtype's
values, so they compare and normalize as the built-in ones do. The
constructors keep the name the type was made with, as PostgreSQL's do:
`ALTER TYPE ... RENAME` renames the type only. `SET SCHEMA` leaves the
multirange where it was. `DROP TYPE` takes both and refuses to take the
multirange alone.

What differs from PostgreSQL is in [compat.md](compat.md).

## Construction and codecs

- Use `Range::<T>::new(lo, hi)` for the two-argument constructor and
  `with_bounds(lo, hi, flags)` for the three-argument one. A missing
  endpoint is unbounded. A missing flags argument in the three-argument
  form is an error. Empty ranges and unbounded ranges are distinct.
- `Multirange::new(Vec<Range<T>>)` sorts, drops empty ranges and coalesces
  overlaps and adjacent ranges. `r.multirange()` promotes one range.
  `m.unnest()` yields references to normalized components in order.
- Both types have `parse_in(text, session)` and `format(zone)`. The engine
  should supply its transaction clock and session zone. The convenience
  `parse(text)` fixes UTC and time zero at 2000-01-01.
- `send()` and `recv(bytes)` return Results and operate on the PostgreSQL
  binary payload without a protocol length. Range flags use bits 0 through
  4 for empty, lower inclusive, upper inclusive, lower infinite and upper
  infinite. Present bounds carry signed int32 lengths in network order.
  Multiranges start with an int32 count and length-prefix each range.
  Decoders reject reserved or contradictory flags, negative lengths,
  truncated payloads and trailing bytes. Malformed framing gives 22P03.
  Every decoder constructs canonical values.
- `Subtype` requires Clone and Ord, text and binary codecs and a key.
  The optional `canonical` method operates per endpoint. Integers and
  finite dates increment exclusive lower and inclusive upper bounds,
  with overflow reported as an error. Literal date infinities retain their
  inclusivity. `subtype_diff` returns an optional f64 for index estimates.

## SQL operations

Use `Ord` for comparisons and the following methods on either type.
For mixed range and multirange predicates, promote the range with
`multirange()`. Reverse the arguments for <@ and >>.

| Operator | Method |
|---|---|
| @> | contains or contains_elem |
| && | overlaps |
| << | left_of |
| &< and &> | overleft and overright |
| -\|- | adjacent |
| + | union |
| * | intersection |
| - | difference |

Range union and difference return 22000 if the result needs two components.
Multirange subtraction keeps both fragments. Multirange adjacency compares
the outer bounds. A range that just fills an interior gap is not adjacent.

`lower`, `upper`, `isempty`, `lower_inc`, `upper_inc`, `lower_inf` and
`upper_inf` follow the SQL names. `a.range_merge(&b)` and `m.range_merge()`
give the enclosing range, including any gaps.

For range_agg use `RangeAgg::<T>::new()`. For range_intersect_agg use
`IntersectAgg::<Range<T>>::new()` or `IntersectAgg::<Multirange<T>>::new()`.
Call `add` for ranges or `add_multi` for multiranges. Skip NULL rows.
`finish()` returns None when there were no non-NULL inputs.

## Keys and hashing

Compare `key()` bytes in unsigned lexicographic order within one SQL type.
Empty comes first. Lower and upper bounds carry separate infinity tags,
escaped subtype keys and inclusivity tie-breakers. A zero byte in a subtype
key becomes 00 ff and 00 00 ends the key. Multiranges concatenate their
nonempty component keys and end with zero. Equal subtype values must have
identical keys even when their text differs, as with numeric display scale.
Both Hash implementations hash the entire key with the caller's Hasher.
These are internal keys and hashes, with no PostgreSQL hash ABI guarantee.

## Reproducing the tests

From the repository root in Git Bash, with postgres:17-alpine cached locally,
run the following commands. The recorders require Python 3.10 or later.

```sh
export RATTLEDB_REF_NAME=rattledb-ref-range RATTLEDB_REF_PORT=54391
(cd tests/e2e && ./reference.sh start)
python crates/range/record.py
(cd tests/e2e && ./reference.sh stop)
```

The recorder fixes UTC and ISO dates. Each row has a type, operation, two
input fields and the expected text or SQLSTATE and primary message.
The 9,972 cases include 5,795 range and 4,177 multirange left operands,
with 547 errors overall. Run `bazel test //crates/range/...` offline for
these fixtures and the randomized round-trip, normalization, ordering
and malformed input tests.
