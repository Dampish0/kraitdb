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
yesterday and one-argument age. Allballs is midnight for time. A `Zone` also
carries the session's `Style`: DateStyle, IntervalStyle, `bytea_output` and
`extra_float_digits` ([Settings](settings.md)). Years are Gregorian. The civil year before
1 AD is 1 BC, represented internally as year zero. The first representable
date is J0 (4714-11-24 BC). The final years are 5874897 and 294276 respectively.

`Zone::UTC` is the default. A `Zone` is a fixed offset, an abbreviation, or
an IANA zone with its rules. `Zone::setting(name)` resolves the TimeZone
setting and returns the spelling SHOW reports, as PostgreSQL does: a bare
number of hours is east (`3` shows `<+03>-03`), zone files are matched
case-insensitively and shown with the file's spelling, and POSIX strings
are shown uppercase. Abbreviations are refused there. `Zone::parse(name)`
serves AT TIME ZONE, timezone(), date_trunc and make_timestamptz: it tries
the abbreviation table, then UTC/GMT/Z and fixed POSIX offsets, then zone
files, then POSIX strings, else `22023 time zone "X" not recognized`. POSIX
offsets are positive west, so +05:30 means UTC minus five and a half hours.
A literal such as `2024-02-29 13:45:00+05:30` uses ISO signs, yielding 08:15
UTC. For an explicit east-positive displacement use `Zone::east(seconds)`;
`Zone::parse_iso(name)` adds east-positive numeric offsets for
make_timestamptz.

As in PostgreSQL, quotes, brackets, commas and other punctuation in a literal
only end a field: `'2012-01-02'` with its quotes, `(2012-01-02)` and `1 day; 2
hours` are read. Signs, dots, and colons or slashes inside a field still count.

### Named zones

Zones are read at run time from compiled TZif files (RFC 8536, versions 1-3)
under `/usr/share/zoneinfo`, or the directory given by `rattled
--timezone-dir DIR`, as PostgreSQL built `--with-system-tzdata` does.
Version 2+ files use the 64-bit section; instants after the last transition
follow the POSIX TZ footer, so DST rules continue past 2037. Parsing is
total: a truncated or corrupt file, leap-second data, files over 1 MiB, more
than 65536 transitions or out-of-range offsets are refused (the zone is then
"not recognized"). Names must be at most 255 bytes of letters, digits,
`_-+` and `/`, with no empty or dot-led component. A zone file is parsed
once per real file (links share it) and kept for the life of the process,
so that memory is bounded by the directory. Lookups by spelling, hits and
misses alike, are memoized in a map of at most 8192 entries that is
cleared when full; file I/O runs outside its lock. A POSIX string (at most
255 bytes) is never cached: its rule travels inside the `Zone` value in 15
bytes, and only its abbreviations are interned, at most 4096. Past that
cap a new POSIX zone still works but prints numeric offsets for TZ. No
lookup fails because a cache is full. The engine parses a zone argument of
timezone() and date_trunc() once per statement while it repeats.

Local times map to UTC with PostgreSQL's DetermineTimeZoneOffset rule: a
time in a spring-forward gap uses the offset before the gap (02:30 becomes
03:30 summer time); a repeated autumn hour uses the standard offset. Input
literals may carry a zone name (`2024-07-01 12:00 Europe/Stockholm`) or an
abbreviation from PostgreSQL 17's Default set (195 entries, compiled in;
`MSK` and other dynamic entries take their zone's meaning at that instant).
`timestamp` and `date` input ignore a zone name, as in PostgreSQL. `to_char`
TZ/tz print the zone's abbreviation for that instant and OF its offset.
to_timestamp's TZ accepts what PostgreSQL 17 does: the longest abbreviation
that starts the text (`ESTX` reads as EST), else a numeric offset as for OF
(`5` is +05). A zone name is `22007 invalid value "..." for "TZ"` with
DETAIL `Time zone abbreviation is not recognized.`
The engine exposes `zone_names(now)` and `zone_abbrevs(now)` as the
`pg_timezone_names` and `pg_timezone_abbrevs` views; files that fail to load
are left out. `session.parse_timetz(text)` follows DecodeTimeOnly: no zone
means the session zone's offset for the current date; an abbreviation is
its fixed offset (dynamic ones for today); a zone name or POSIX string with
a single offset (`Etc/GMT+5`, `Etc/UTC`, `XXX3`) uses it, as
pg_get_timezone_offset does, while one that changes offset needs a date in
the text to choose one, else 22007.

Results follow the host's tzdata, so a zone whose rules changed between
releases can differ from a PostgreSQL built against another tzdata
version.

The parser accepts common numeric dates, English month and weekday names,
Julian and year-day dates, ISO and compact clocks, numeric displacements,
BC/AD and AM/PM. Intervals support unit lists, ago, SQL year-month and
day-time forms, ISO designators and basic or extended alternative durations.
Use `parse_interval(text, qualifier)` for a field range such as DAY TO SECOND.
Input is bounded to 128 bytes. Exotic field permutations and malformed token
diagnostics are outside the subset. The precision of `time(p)`,
`timestamp(p)` and `interval(p)` rounds the value; above 6 it counts as 6,
without PostgreSQL's warning.
For ambiguous month/day overflow the error has PostgreSQL's hint about a
different datestyle.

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
