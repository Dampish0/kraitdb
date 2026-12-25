# Scalar functions

## SQL integration

The engine binds int2, float4, bytea and uuid with their native widths and OIDs. It uses this crate for arithmetic, integer bitwise operations, text, bytea, UUID and math functions. Bytea output uses hex. Bit strings (bit and varbit) have no standalone value implementation.

## Named notation

Built-in functions take `name => value` and `name := value` for the parameters
that PostgreSQL 17 names in `pg_proc` (`make_interval`, `make_date`,
`jsonb_set`, `jsonb_path_query`, `parse_ident`, ...). The names, default counts
and modes are `syscat/src/argnames.rs`, which also fills `pg_proc.proargnames`,
`proargmodes`, `proallargtypes` and `pronargdefaults`. A named call binds as
the positional call with the left-out defaults written in. As in PostgreSQL 17,
`regexp_replace` and the other regular expression functions have no parameter
names (42883). Variadic functions take no names here.

## Library boundary

Only `sqlbase::SqlError` crosses the crate boundary. No SQL parser, Value, catalog or session state is involved.
The engine binds overloads, enforces typmods, propagates SQL NULL for strict functions and passes
`extra_float_digits` and the selected bytea output mode. All signatures below use
`type Result<T> = std::result::Result<T, SqlError>`. Public module names precede each group.

## numbers and math

```rust
// numbers
fn integer(s: &str, bits: u8) -> Result<i64>;
fn smallint(s: &str) -> Result<i16>;
fn int2_out(x: i16) -> String;
fn int2(op: &str, a: i16, b: i16) -> Result<i16>;
fn bitwise(bits: u8, op: &str, a: i64, b: i64) -> Result<i64>;
fn float4(s: &str) -> Result<f32>;
fn float8(s: &str) -> Result<f64>;
fn real_out(x: f32, extra: i32) -> String;
fn double_out(x: f64) -> String;
fn narrow(x: f64) -> Result<f32>;
fn widen(x: f32) -> f64;
fn real(op: &str, a: f32, b: f32) -> Result<f32>;
// math
const PI: f64;
fn unary(name: &str, x: f64) -> Result<f64>;
fn atan2(y: f64, x: f64, degrees: bool) -> f64;
```

Widths are 16, 32 or 64. Use +, -, *, /, %, abs or neg with int2 and +, -, * or / with real.
Use &, |, #, ~, << or >> with bitwise. Supply zero for unused operands. Shifts use the left type and
an int4 count. The reference masks by 31 even for int2 and by 63 for int8. Signed right shifts extend the sign.
For mixed arithmetic coerce both operands to the result type first, then use existing wider arithmetic.

| + - * / % | int2 | int4 | int8 |
|---|---|---|---|
| int2 | int2 | int4 | int8 |
| int4 | int4 | int4 | int8 |
| int8 | int8 | int8 | int8 |

The float parser accepts signed NaN, infinity and hexadecimal literals. Float4 output uses six as the
scientific cutoff for shortest output. Nonpositive extra digits select a minimum of one significant digit.
`math::unary` takes cbrt, sin, cos, tan, cot, asin, acos, atan, their d suffixes, sinh, cosh, tanh, asinh,
acosh, atanh, degrees, radians, pi, log, log10 or ln. Pass zero for pi. Log means base ten.
The Alpine reference accepts hex overflow to infinity until the leading hexadecimal digit's binary exponent
exceeds 177 for real or 1102 for double precision. Decimal overflow produces 22003.
Math uses Rattle elementary functions, so the last digit may vary from the reference libm outside tested cases.

## bytea, hash and uuid

```rust
// bytea
fn input(s: &str) -> Result<Vec<u8>>;
fn output(b: &[u8], as_hex: bool) -> String;
fn hex(bytes: &[u8]) -> String;
fn encode(bytes: &[u8], fmt: &str) -> Result<String>;
fn decode(s: &str, fmt: &str) -> Result<Vec<u8>>;
fn send(b: &[u8]) -> Vec<u8>;
fn recv(b: &[u8]) -> Result<Vec<u8>>;
fn compare(a: &[u8], b: &[u8]) -> Ordering;
fn concat(a: &[u8], b: &[u8]) -> Result<Vec<u8>>;
fn length(b: &[u8]) -> i32;
fn octet_length(b: &[u8]) -> i32;
fn bit_length(b: &[u8]) -> Result<i32>;
fn get_byte(b: &[u8], i: i32) -> Result<i32>;
fn set_byte(b: &[u8], i: i32, x: i32) -> Result<Vec<u8>>;
fn get_bit(b: &[u8], i: i64) -> Result<i32>;
fn set_bit(b: &[u8], i: i64, x: i32) -> Result<Vec<u8>>;
fn substring(b: &[u8], start: i32, len: Option<i32>) -> Result<Vec<u8>>;
fn overlay(b: &[u8], new: &[u8], start: i32, len: Option<i32>) -> Result<Vec<u8>>;
fn position(b: &[u8], part: &[u8]) -> i32;
fn trim(b: &[u8], set: &[u8], left: bool, right: bool) -> Vec<u8>;
fn convert_to(s: &str, name: &str) -> Result<Vec<u8>>;
fn convert_from(b: &[u8], name: &str) -> Result<String>;
// hash
fn md5(b: &[u8]) -> String;
fn sha224(b: &[u8]) -> Vec<u8>;
fn sha256(b: &[u8]) -> Vec<u8>;
fn sha384(b: &[u8]) -> Vec<u8>;
fn sha512(b: &[u8]) -> Vec<u8>;
fn lookup3(b: &[u8]) -> u32;                      // hashtext, hashint4
fn lookup3_seeded(b: &[u8], seed: u64) -> u64;    // hashtextextended
// uuid
trait Entropy { fn fill(&mut self, b: &mut [u8]) -> Result<()>; }
struct Urandom;
fn random_with(source: &mut impl Entropy) -> Result<Uuid>;
fn gen_random_uuid() -> Result<Uuid>;
impl Uuid {
    fn input(s: &str) -> Result<Self>;
    fn output(&self) -> String;
    fn compare(&self, rhs: &Self) -> Ordering;
    fn key(&self) -> [u8; 16];
    fn send(&self) -> [u8; 16];
    fn recv(b: &[u8]) -> Result<Self>;
    fn extract_version(&self) -> Option<i16>;
    fn extract_timestamp(&self) -> Option<i64>;
}
```

Bit positions start at the least significant bit of byte zero. The trim flags select ltrim, rtrim or both.
The conversion subset is UTF8 and SQL_ASCII for a UTF8 database. UUID timestamps are **Unix microseconds**
for RFC variant version 1. Convert to the engine epoch when binding. Random UUIDs use /dev/urandom.

## text and escape

```rust
// text
fn chr(n: i32) -> Result<char>;
fn ascii(s: &str) -> i32;
fn octet_length(s: &str) -> i32;
fn char_length(s: &str, bpchar: bool) -> i32;
fn bit_length(s: &str, bpchar: bool) -> Result<i32>;
fn radix(x: i64, int4: bool, base: u8) -> Result<String>;
fn starts_with(s: &str, prefix: &str) -> bool;
fn translate(s: &str, from: &str, to: &str) -> Result<String>;
fn overlay(s: &str, new: &str, start: i32, len: Option<i32>) -> Result<String>;
fn string_to_table<'a>(s: &'a str, sep: Option<&'a str>, null: Option<&'a str>) -> Fields<'a>;
fn quote_ident(s: &str) -> String;
fn quote_literal(s: &str) -> String;
fn quote_nullable(s: Option<&str>) -> String;
fn parse_ident(s: &str, strict: bool) -> Result<Vec<String>>;
fn format(fmt: &str, args: &[Option<&str>]) -> Result<String>;
// escape
fn unicode(s: &str, escape: char) -> Result<String>;
fn unistr(s: &str) -> Result<String>;
fn escape_string(s: &str) -> Result<String>;
```

Fields iterates Option<&str>. Pass padded bpchar to all lengths. Only octet_length counts its trailing spaces.
Use base 2, 8 or 16 for to_bin, to_oct or to_hex. Format consumes scalar text output, including star widths.
Pass literal bodies without outer quotes to unicode and escape_string. Retain doubled SQL quotes.
The C-locale keyword set comes from pg_get_keywords() excluding category U.

## Existing implementations and replay

Keep engine concat, concat_ws, left, right, repeat, reverse, initcap, lpad, rpad, split_part, md5(text),
substring, position, trim, replace, length, lower, upper, abs, power, mod, sign, round, trunc, ceil, floor,
sqrt and div. Keep existing int4/int8 arithmetic. The shared input parser covers all integer widths.
Optional erf and erfc are omitted because std lacks them. The diagnostic comparison covers primary messages
and SQLSTATE. Run `python crates/builtins/record.py` against rattledb-ref-lib to rebuild the embedded fixtures.
The recorded set has 5,245 cases (913 errors). Digest vectors and random round-trips run separately.

## Bit strings

`bit(n)` and `bit varying(n)` (`varbit`), with `B'...'` and `X'...'`
literals. Text and binary input and output, length modifiers, casts to and
from `int4`, `int8` and text, `||`, `&`, `|`, `#`, `~`, `<<`, `>>`,
comparisons, btree keys and indexes, arrays, `length`, `bit_length`,
`octet_length`, `get_bit`, `set_bit`, `bit_count`, `substring`, `overlay`,
`position` and the `bit_and`, `bit_or` and `bit_xor` aggregates behave as in
PostgreSQL 17 (`tests/e2e/cases/bit_strings.sql`).

Rows store them with tags 39 (`bit`) and 40 (`varbit`). Older servers cannot
read such rows.

Differences: an assignment type mismatch has no `HINT`, and the `CONTEXT` of
a failed PL/pgSQL assignment lacks its `PL/pgSQL assignment` line.

## money

`money` (790, array 791) holds an int8 number of cents, read and written in
the `C` / `en_US` form of `lc_monetary` (`$1,234.56`, `-$5.00`, `(5)`), the
only one served. `+ - * /` with money, `int2`, `int4`, `int8`, `float4` and
`float8`, `money / money`, comparisons, `sum`, `min`, `max`, `cash_words`,
`cashlarger`, `cashsmaller`, `cash_cmp`, btree keys and indexes, arrays,
binary protocol and `COPY` behave as in PostgreSQL 17. It casts from `int4`,
`int8` and `numeric`, and to `numeric`. Overflow is 22003
(`tests/e2e/cases/money.sql`). Rows store it with tag 42. Older servers
cannot read such rows.
