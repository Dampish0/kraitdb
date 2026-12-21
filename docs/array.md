# PostgreSQL arrays

## SQL integration

The engine uses one scalar OID per array type. The rank and lower bounds travel with each value.
The array element adapter in `types/src/arrays.rs` uses scalar text and binary codecs for all types.
`send_with` and `recv_with` accept the runtime scalar OID and its codec. SQL constructors,
subscripts, slice assignment, ANY/ALL, aggregates and table functions share the shape checks below.
Column typmods apply to each element. The B-tree compares elements first, then rank, lengths
and lower bounds. Catalog v5 upgrades earlier text array indexes on open.

The standalone `array` crate imports only `sqlbase::SqlError`.
Use `Option<Array<T>>` for a nullable column. A missing element is an `Option<T>` inside the flat row-major
buffer. The last dimension varies fastest. `Dim` is **(length, lower bound)** in binary protocol order.
All empty results have rank zero. Bounds are signed, subscripts are SQL subscripts and dimension numbers start at one.

## Row and catalog compatibility

The self-describing row still starts with version 1. Tags 0 through 19 keep their
payloads, including text[] at 18. Each additional field has a one-byte tag,
a little-endian u32 byte count, then the payload below.

| Tag | Payload |
|---|---|
| 20 | int2 binary |
| 21 | float4 binary |
| 22 | bytea bytes |
| 23 | uuid bytes |
| 24, 25 | inet, cidr binary respectively |
| 26, 27 | macaddr, macaddr8 binary respectively |
| 28 | Other arrays in PostgreSQL binary form with a scalar OID in the header |
| 29 | Little-endian u32 range or multirange OID followed by PostgreSQL binary form |

The types branch's v4 kept the v3 layout. Catalog v5 adds declared rank and the [namespace trailer](catalog.md#persistence-and-visibility). A column's OID distinguishes a scalar from an
array and the existing typmod field stores the element modifier for numeric,
varchar and character arrays. V1, both v2 layouts and v3 are readable.
Only text array indexes need replacement because earlier keys lacked shape bytes.

## Integration API

Signatures below omit visibility and function bodies. The default `quote` tests the delimiter, whitespace,
empty strings, braces, quotes, backslashes and case-insensitive NULL. Override `extra` for owned heap data.
Supply each element's scalar (not array) OID. Comparison must agree with the caller's element key.

```rust
type Result<T> = std::result::Result<T, SqlError>;
type Dim = (i32, i32);
trait Element: Clone {
    const OID: u32;
    const DELIM: char = ',';
    fn input(s: &str) -> Result<Self>;
    fn output(&self) -> String;
    fn send(&self) -> Vec<u8>;
    fn recv(bytes: &[u8]) -> Result<Self>;
    fn compare(&self, other: &Self) -> Ordering;
    fn extra(&self) -> usize; // defaults to zero
    fn quote(s: &str) -> bool; // default array_out rule
}
impl<T: Element> Array<T> {
    fn empty() -> Self;
    fn new(dims: Vec<Dim>, data: Vec<Option<T>>) -> Result<Self>;
    fn fill(x: Option<T>, dims: &[Dim]) -> Result<Self>;
    fn input(raw: &str) -> Result<Self>;
    fn output(&self) -> String;
    fn recv(input: &[u8]) -> Result<Self>;
    fn send(&self) -> Result<Vec<u8>>;
    fn shape(&self) -> &[Dim];
    fn ndims(&self) -> Option<i32>;
    fn dims(&self) -> Option<String>;
    fn length(&self, d: i32) -> Option<i32>;
    fn lower(&self, d: i32) -> Option<i32>;
    fn upper(&self, d: i32) -> Option<i32>;
    fn cardinality(&self) -> i32;
    fn compare(&self, other: &Self) -> Ordering;
    fn key(&self, encode: impl Fn(&T) -> Vec<u8>) -> Vec<u8>;
    fn contains(&self, rhs: &Self) -> bool;
    fn contained_by(&self, rhs: &Self) -> bool;
    fn overlaps(&self, rhs: &Self) -> bool;
    fn get(&self, subs: &[i32]) -> Option<&T>;
    fn slice(&self, ranges: &[(Option<i32>, Option<i32>)]) -> Self;
    fn assign_slice(&self, ranges: &[(Option<i32>, Option<i32>)], source: &Self) -> Result<Self>;
    fn assign(&self, subs: &[i32], x: Option<T>) -> Result<Self>;
    fn append(&self, x: Option<T>) -> Result<Self>;
    fn prepend(&self, x: Option<T>) -> Result<Self>;
    fn cat(&self, rhs: &Self) -> Result<Self>;
    fn position(&self, x: Option<&T>, start: Option<i32>) -> Result<Option<i32>>;
    fn positions(&self, x: Option<&T>) -> Result<Array<i32>>;
    fn remove(&self, x: Option<&T>) -> Result<Self>;
    fn replace(&self, x: Option<&T>, y: Option<T>) -> Result<Self>;
    fn trim(&self, n: i32) -> Result<Self>;
    fn to_string_sep(&self, sep: &str, null: Option<&str>) -> Result<String>;
    fn generate_subscripts(&self, d: i32, reverse: bool) -> impl Iterator<Item = i32>;
    fn unnest(&self) -> std::slice::Iter<'_, Option<T>>;
}
fn string_to_array(s: &str, sep: Option<&str>, null: Option<&str>) -> Result<Array<String>>;
fn quantify<T,U>(left: Option<&U>, array: Option<&Array<T>>, all: bool,
                 op: impl Fn(&U,&T) -> bool) -> Option<bool>;
impl<T: Element> ArrayAgg<T> {
    fn new() -> Self;
    fn push(&mut self, x: Option<T>) -> Result<()>;
    fn push_array(&mut self, row: Option<&Array<T>>) -> Result<()>;
    fn finish(self) -> Option<Array<T>>;
}
```

The adapters are bool, i16, i32, i64, f32, f64, String, Varchar(pub String) and Bpchar(pub String).
The caller enforces character typmods. Bpchar comparison ignores right padding. The numeric input adapters
are local so the crate can build independently. Use a local wrapper when implementing Element for engine types.

`PartialEq` and `PartialOrd` provide the six relational operators. NULL sorts last inside an array.
Containment ignores multiplicity and never matches a NULL. Position, removal and replacement match NULLs.
The key escapes each byte with a tag and terminates each item before the next, so prefixes and zeros work.
Length follows implicitly from the stream terminator. Rank, lengths and sign-adjusted lower bounds break ties.

In a slice, use None for an omitted endpoint. A bare subscript in a mixed slice means (Some(1), Some(i)).
The engine handles SQL NULL subscripts separately. Slices and trim rebase all dimensions to one.
`position` uses None for omitted start. Explicit NULL start is 22004, "initial position must not be null".
For array concatenation pass SQL NULL arrays as empty when the other input exists. Both NULL gives NULL.
Prepend preserves the old lower bound. At INT_MIN it raises 22003. Restoring the lower bound may
produce an upper bound of INT_MAX even though direct literal input rejects that bound.
Pass `all = false` for ANY. The predicate is strict. Array aggregation adds one dimension and requires identical
inner lengths and lower bounds. No input rows yield NULL.

## Limits and replay

Rank is capped at six. Dimension products are checked before expanding fills, assignments or wire payloads.
In addition to PostgreSQL's 134217727 item limit, storage is capped at 1073741823 bytes using the host
Option size plus element heap bytes. Large arrays may therefore be rejected earlier than packed PostgreSQL arrays.
The decoder checks the expected scalar OID and full consumption. Some malformed wire errors use a generic
22P03. Recorded diagnostics cover SQLSTATE and primary message, without positions or DETAIL.

Run `python crates/array/record.py` against the dedicated rattledb-ref-lib PostgreSQL 17 container.
The generated Rust strings include area, SQL expression, expected outcome, operation and inputs. N means NULL,
V carries the exact text, E carries SQLSTATE and message. Tabs, CR, LF and percent are escaped.
The fixture test also round-trips valid literals through the text and binary codecs. Additional tests cover
assignment, byte ordering and mutated wire values. The recorded set has 3,452 cases (344 errors),
including assignment via a temporary PostgreSQL function scoped to the recording session.
