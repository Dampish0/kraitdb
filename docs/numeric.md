# Numeric integration

The Bazel target `//crates/numeric` exports `Numeric`, `Aggregate` and
`Accumulator`. The library uses std and `types::SqlError`. It has no SQL
registration. Keep SQL NULL outside Numeric. NaN is a value.

## Values and conversions

* `Numeric::parse(&str)` reads numeric input. `to_string()` returns plain
  decimal with the stored fractional length. Call `coerce(p, s)` for a column
  or explicit numeric typmod, including negative scales. Validate a declared
  typmod during binding even if all inputs are NULL.
* `from_i64` accepts widened smallint and integer inputs. `to_i16`, `to_i32`
  and `to_i64` round ties away from zero before checking the range.
* `from_f32` and `from_f64` follow direct PostgreSQL casts (6 and 15 significant
  digits). A cast through text instead uses the float type's shortest
  round-trip output followed by `parse`. `to_f32` and `to_f64` parse the full
  decimal and reject overflow or nonzero underflow.
* `is_finite`, `is_nan`, `is_zero` inspect values. `scale` and `min_scale`
  return None on specials. `trim_scale` keeps the value and removes padding.

Typmod overflow has SQLSTATE 22003 and message `numeric field overflow`.
`SqlError.detail` carries one of these forms, substituting p, s and p-s.
For p=s the limit is written as `1`.

    A field with precision 2, scale 4 must round to an absolute value less than 10^-2.
    A field with precision 2, scale 1 cannot hold an infinite value.

## Operators and aggregates

Binary methods take the left operand as receiver. Use `add`, `sub`, `mul`,
`div` for /, `div_trunc` for SQL div, `modulo` for %, and `power` for ^.
`neg`, `abs`, `sign`, `floor`, `ceil`, `round(n)`, `trunc(n)`, `sqrt`, `ln`,
`log10` and `exp` are unary. Pass zero for omitted rounding places.
`base.log(&argument)` implements two-argument log. Also available are
`gcd`, `lcm`, `Numeric::factorial(i64)` and `x.width_bucket(&lo, &hi, count)`.

`Accumulator::new(Aggregate::Sum)` or `Avg` accepts `add(&Numeric)` or
`add_i64(i64)`. For `VarPop`, `VarSamp`, `StddevPop` and `StddevSamp`, state
includes the exact sum of squares. Skip NULLs. `merge(&other)` requires the
same operation. `finish()` returns a Result containing None for SQL NULL.

## Wire and index contracts

`send()` and `Numeric::recv(&bytes)` deal in one payload without the length.
All fields are big-endian 16-bit words. The count is unsigned, weight signed,
then sign, scale and groups. Infinity sends scale 32. Like PostgreSQL 17,
receive validates all groups, strips redundant zeros, truncates to scale and
ignores the validated significand of a special value.

Clones share canonical base-10000 groups. Eq, Ord, Hash and `key()` ignore
scale. NaN equals itself. Compare keys lexicographically as unsigned bytes.
The first byte is 0 for minus infinity, 1 for negatives, 2 for zero, 3 for
positives, 4 for plus infinity and 5 for NaN. Only 1 and 3 have a suffix.
It consists of big-endian u16 words, first weight + 32768, then each
group + 1 from most significant to least, then a zero terminator. Complement all
suffix bytes for negatives. This makes keys prefix-free, including when
one significand extends another. For descending order complement the entire
key. Handle NULL ordering separately. Store display scale in the row.

## Work bounds and limits

* No recursive algorithms. Finite values span at most 36,864 groups
  (131,072 integral and 16,383 fractional places). Parsing scans the input,
  retaining at most 147,456 significant decimal digits. Other radices use
  roughly 48-bit chunks and at most 32,768 integral groups plus one chunk.
* Addition and comparison are linear. Multiplication costs one column
  contribution per pair of groups. Long division costs at most three passes
  over the divisor per quotient group, including two possible corrections.
  Products and aggregate squares can temporarily double the stored width.
  Aggregate counts are checked int8. Euclidean gcd halves the larger
  magnitude at least every two steps. Factorial accepts 0 through 32177.
* Division and elementary functions cap output at 1000 fractional digits.
  Square root uses up to 24 Newton steps and an exact midpoint comparison.
  Integral powers fitting int4 use up to 32 squaring steps. Logarithms use
  up to eight square roots, exponential up to 24 halvings. Each series
  stops at zero contribution or working places + 2. Working precision
  includes guard digits, estimated integral growth and cancellation near
  one. Very wide operations can be expensive. Elementary series use finite
  guards, so last-digit parity on all rounding boundaries is unverified.
* `to_char(pattern)` supports common C-locale pictures with 9, 0, decimal
  point, grouping commas, FM, leading or trailing S, PR, leading L and
  scientific EEEE (which rounds exact halves of an `integer` to the even
  digit, as PostgreSQL does). Patterns are limited to 16383 bytes. Literal text,
  locale changes, unusual token placement and other templates are outside
  the supported subset.
