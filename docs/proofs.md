# Functional proofs

The build proves all of rattleDB memory safe. For the functions below it also proves what they compute. Each claim is a
contract (`ensures`) or a lemma, checked by the normal build: a false one fails it.

## CRC32C (`crates/crc32c`)

`extend(crc, data)` and `crc32c(data)` return what the textbook bit-at-a-time CRC32C returns (reflected polynomial
`0x82f63b78`, register inverted before and after), for every `crc` and every `data`. Both are `#[total]`: they do not
panic and they end.

* Definition: `specs/Lib.antt` (`extend`, `byte_step`, `bit_step`).
* Contracts: `src/castagnoli.rt`: `result ≡ specs.extend crc data.now` and `result ≡ specs.extend 0 data.now`.
* `proofs/Castagnoli.antt`: `table` says that all 256 entries of the code's table are their index after eight bit
  steps. `check_value` says that the definition gives the published value `0xe3069283` for `123456789`.
* `proofs/Words.antt`: `eight_steps`, why one table lookup and one shift equal eight bit steps.

## The row's place in a B-tree key (`crates/btree`)

Every stored index key ends in 6 bytes: the block number (4) and line number (2), most significant byte first.

* Definition: `specs/Lib.antt` (`suffix`, `Unpacked`, `RoundTrip`).
* Contracts, in `src/suffix.rt`:
  * `physical(key, tid)` returns `key` followed by `specs.suffix tid.0 tid.1`.
  * `unpack(key)`, when it succeeds, splits `key` into a nonempty prefix and the suffix of the returned place. It
    fails only if `key` is shorter than 7 bytes.
* `proofs/RoundTrip.antt`, `round_trip`: for a nonempty prefix, any answer that meets `unpack`'s contract on
  `prefix ++ suffix block line` is success with that prefix, block and line. With `physical`'s contract this is
  decode (encode x) = x. It is a lemma about the two contracts, not about a run that calls both.

## What is trusted

* The Rattle compiler and the AnTT proof checker.
* The contracts of `core` and `std` that the proofs use (slice iteration and lookup, `to_be_bytes`,
  `from_be_bytes`, `Vec::extend_from_slice`).
* The definitions in each `specs/Lib.antt` and the statements quoted above: read them to see what is claimed.
* No axioms, and no `proved = False`.

## Not proved

* That pages, WAL records or control files call the checksum over the right bytes, or act on a mismatch.
* Any error-detection property of CRC32C, or that checksumming in pieces equals checksumming the whole.
* Anything about the encoding of the columns before the suffix, or that byte order of keys is row order.
* For `physical` and `unpack`: that they end without panicking (no such mark; a contract holds if they return).
* Everything else in the server: WAL, pages, transactions, visibility and queries are proved memory safe only.
