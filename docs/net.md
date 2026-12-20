# Network types

`//crates/net` implements PostgreSQL 17 network values independently of SQL.
The caller supplies the SQL type and propagates NULLs.

## SQL integration

The engine exposes all four address types as columns, parameters and array elements.
SQL comparisons and index scans share the family-specific order. The binder resolves
CIDR to inet for arithmetic and predicates and retains CIDR for network constructors.
The explicit text cast and normal type output use separate formatters.

## IP addresses

Use `Inet::parse(Kind::Inet, input)` or `Inet::parse(Kind::Cidr, input)`.
The value stores the address, family and mask. CIDR input rejects host bits
with SQLSTATE 22P02 and a DETAIL. The explicit cast `v.cidr()` clears them.
The SQL type stays with the column or expression so implicit conversions
to inet leave comparison unchanged.

- `v.format(kind)` gives type output, `v.text()` the explicit text cast,
  `v.abbrev(kind)` the abbreviated spelling, and `v.host()` the address.
  The text cast includes even /32 and /128.
- `v.send(kind)` and `Inet::recv(kind, bytes)` operate on a single payload,
  excluding the protocol length. Family codes are 2 and 3. The next three
  bytes give mask bits, sender's cidr flag and address length (4 or 16).
  The destination decides whether host bits are legal. Both flag values
  are accepted for either destination. Invalid frames return 22P03.
- `family`, `masklen`, `netmask`, `hostmask`, `broadcast`, `network`,
  `set_masklen(bits, kind)`, `inet_merge(rhs)` and `inet_same_family(rhs)`
  correspond to the SQL names. Use cidr output for network, inet_merge
  and cidr set_masklen. A mask of -1 sets the full width.
- `subnet(rhs, inclusive)` implements << and <<=. Swap operands for >> and >>=.
  `overlaps` implements &&. Use `bitand`, `bitor` and `complement` for &, | and ~.
- `add(i64)` and `sub(i64)` return inet. `distance(rhs)` returns int8.
  Arithmetic preserves mask length and reports overflow with 22003.
  PostgreSQL negates the offset at int8 width and forms IPv6 differences
  at 128-bit width before the int8 fit check.
- `Ord` and `key()` use family, masked address, prefix length and raw address.
  Zero padding ensures that a network sorts before its subnets, including
  when they have different host bits. Compare keys as unsigned bytes.

IPv4 cidr accepts abbreviated decimal and hexadecimal networks. Its default
mask depends on the network class and supplied octets. IPv4 inet permits
an abbreviated address when the whole octets of an explicit mask fit.
IPv6 handles compressed words and embedded IPv4 and rejects zone IDs.

## Link-layer addresses

`MacAddr` and `MacAddr8` both expose `parse`, `format`, `send`, `recv`, `Ord`,
`key`, `trunc`, `bitand`, `bitor` and `complement`. The binary representation
and ascending key are the six or eight network-order octets. Truncation
keeps the first three. `MacAddr::expand` inserts ff:fe, as do the six-byte
input paths of MacAddr8. `MacAddr8::macaddr8_set7bit` sets bit 0x02 in
the first octet.

## Reproducing the tests

Start the local PostgreSQL 17 reference as described in [range.md](range.md)
and run `python crates/net/record.py` from the repository root. Stop the
reference after recording. The recorder uses the server's output function
via format('%s', value), which preserves the distinction from text(inet).

The fixture has 3,378 rows, including 518 errors. It covers 2,334 inet,
469 cidr, 171 macaddr and 404 macaddr8 expressions. The tests also check
round trips, random key ordering and malformed binary inputs without a
running database. Run `bazel test //crates/net/...` with proofs enabled.
