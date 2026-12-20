# Temporal values

`//crates/datetime` implements five PostgreSQL 17 types without SQL dispatch, I/O or
a system clock. It depends on std and `//crates/types`. Errors are `types::SqlError`.
The engine supplies positions, chooses overloads and handles NULL propagation.

## Binding and storage

| Kind | OID | Binary payload |
| --- | ---: | --- |
| Date | 1082 | signed i32 days since 2000-01-01 |
| Time | 1083 | signed i64 microseconds since midnight, inclusive of 24 hours |
| Timestamp | 1114 | signed i64 microseconds since 2000-01-01 00:00 |
| Timestamptz | 1184 | same epoch and units in UTC |
| Interval | 1186 | i64 microseconds, i32 days, i32 months |

`Temporal` is a validated, copyable value. Use `kind()` to dispatch. `send()` and
`Temporal::recv(kind, bytes)` encode and decode exactly one big-endian payload,
excluding the protocol length. Storage and wire formats preserve distinct interval
components, even for values that compare equal. Dates and timestamps use the
integer extrema for infinities. For intervals all three fields must be at the
same extreme. `isfinite()` tests this directly.

For comparison, coerce operands to the same kind first. `Eq`, `Ord` and `Hash`
agree with `key()`, a 16-byte ascending index key for one column of one kind.
Interval comparisons count 30 days per month and 24 hours per day. For example
one month and 30 days share a key. Keys cannot reconstruct the original interval.
Different kinds have an internal tag order with no SQL meaning.

Avoid a Bazel cycle when adding Value variants. Either keep raw fields in types
and call the codecs from engine, or move SqlError and shared float formatting
into a lower-level crate before making types depend on datetime.

## Settings and text

Construct a `Session::new(zone, now)` once per transaction, with finite UTC
microseconds relative to **2000**, then call `session.parse(kind, text)` and
`value.format(session.zone)`. The snapshot supplies now, today, tomorrow,
yesterday and one-argument age. Allballs is midnight for time. ISO, MDY and
postgres IntervalStyle are fixed. Years are Gregorian. The civil year before
1 AD is 1 BC, represented internally as year zero. The first representable
date is J0 (4714-11-24 BC). The final years are 5874897 and 294276 respectively.

`Zone::UTC` is the default. `Zone::parse(name)` accepts UTC, GMT, Z and fixed
POSIX offsets for TimeZone or AT TIME ZONE. Positive is west, so +05:30 means
UTC minus five and a half hours. A timestamp literal such as
`2024-02-29 13:45:00+05:30` uses ISO signs, yielding 08:15 UTC. For an explicit
east-positive displacement use `Zone::east(seconds)`. For the seventh SQL
argument to make_timestamptz call `Zone::parse_iso(name)`, which accepts
east-positive numeric offsets as well as UTC+3 and the named zones.
No IANA database, DST,
historical rules or regional abbreviations are available. Unsupported zone
names such as Europe/Paris return 22023 from Zone::parse.

The parser accepts common numeric dates, English month and weekday names,
Julian and year-day dates, ISO and compact clocks, numeric displacements,
BC/AD and AM/PM. Intervals support unit lists, ago, SQL year-month and
day-time forms, ISO designators and basic or extended alternative durations.
Use `parse_interval(text, qualifier)` for a field range such as DAY TO SECOND.
Input is bounded to 128 bytes. Exotic field permutations, malformed token
diagnostics, precision typmods and non-default styles are outside the subset.
For ambiguous month/day overflow PostgreSQL also suggests a different datestyle.
SqlError currently has no hint slot.

## Operations

- `add(rhs, zone)` and `sub(rhs, zone)` cover compatible temporal pairs.
  Dates with integer operands use `add_days(n)`, `sub_days(n)` and
  `days_since(date)`. Timestamp arithmetic clamps month ends before adding days
  and time. Subtracting timestamps measures elapsed days and microseconds.
- Intervals have `negate()`, `mul(f64)`, `div(f64)`, `justify_days()`,
  `justify_hours()` and `justify_interval()`.
- `age(rhs, zone)` computes a symbolic timestamp difference.
  `session.age(value)` uses the session's local midnight.
- `cast(kind, zone)` returns an optional value. None means SQL NULL, for
  instance when casting an infinite timestamp to time. `timezone(zone)`
  implements AT TIME ZONE for timestamp and timestamptz.
- `extract(field, zone)` returns an optional (String, u32) pair containing
  decimal text with trailing zeros and its scale. Infinity and -Infinity use
  scale zero. `date_part(field, zone)` returns an optional f64. Both use None
  for fields such as the month of an infinite date. Julian scale can reach 28.
- `date_trunc(field, zone)` accepts timestamps and intervals. Resolve date
  inputs to timestamptz first. `source.date_bin(stride, origin)` takes an
  interval and an origin of the same timestamp kind as the source.
- Free functions `make_date`, `make_time`, `make_timestamp`, `make_timestamptz`,
  `make_interval` and `to_timestamp(f64)` follow SQL argument order. Supply
  all defaults explicitly, including the zone for make_timestamptz.
  Numeric to_timestamp takes Unix seconds.
- `value.to_char(fmt, zone)` returns optional text (NULL for infinities).
  `to_date(text, fmt)` and `session.to_timestamp(text, fmt)` parse templates.
  Supported fields include YYYY MM DD HH24 HH12 HH MI SS MS US Mon Month
  Dy Day AM PM BC AD and TZ, with quoted literals and FM for output.
  English names and common separators are supported. Templates are limited
  to 4096 bytes. Other patterns can be treated as literals. Locale-specific
  names, FX, ordinal suffixes, ISO week templates, exhaustive separator
  matching and PostgreSQL's full template diagnostics are outside this subset.

## Reference tests

The tables in src/tests.rs were captured from PostgreSQL 17.11 in the C locale.
The codec cases compare text and exact send bytes and run both round trips.
The field tables pair extract and date_part to retain numeric scale and NULLs.
