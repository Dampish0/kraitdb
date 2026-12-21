# Cryptographic primitives

This crate is experimental. Keep TLS disabled until an independent implementation
review, generated-code constant-time and erasure checks, and protocol tests are
complete. Rattle's normal build checks memory safety. It gives no timing guarantee.

## How to call the crate

* Depend on `//crates/crypto`. Treat `None`, `false` and I/O errors as failures.
  Map errors at the protocol boundary. Never substitute empty keys or retry with
  a weaker cipher. Never log inputs or derived material.
* Choose `Hash::Sha256` or `Hash::Sha384` per cipher suite. Feed handshake
  messages including their headers to `start().update(bytes)`. Snapshot via
  `transcript.clone().finish()`. `digest` and `hmac` are one-shot operations.
  SHA-512 is available for Ed25519. The free `sha256`, `hmac`, `pbkdf2` and
  `md5` functions preserve auth's interface. Keep MD5 confined to legacy login.
* `extract(salt, ikm)`, `expand(prk, info, n)`, `expand_label(key, label, ctx, n)`
  and `derive_secret(key, label, digest)` are Hash methods. Supply labels without
  the TLS prefix. For empty messages pass the digest of the empty string to
  `derive_secret`. Pass an empty context for traffic keys and IVs. HKDF enforces
  its 255-block output limit and TLS enforces its two single-byte length fields.
* Generate a fresh `Secret::generate()?` per key share. `x25519_public` and
  `x25519` use raw 32-byte little-endian inputs. Reject all-zero results.
  `p256_public` and `p256_ecdh` take a big-endian scalar in [1,n) and exchange
  65-byte uncompressed SEC1 points. Discard invalid random scalars before use.
  Both exchanges return a Secret. Never reuse signing keys for key exchange.
* Construct `Aead::aes_gcm` with 16 or 32 bytes, or `Aead::chacha20_poly1305`
  with 32 bytes. `seal(&nonce, aad, &mut data)` returns a detached 16-byte tag.
  `open(&nonce, aad, &mut data, tag)` authenticates before writing plaintext.
  The caller owns sequence numbers, nonce uniqueness, TLS record limits, key
  usage limits and key updates. Use separate read and write keys.
* Load unencrypted PKCS#8 v1 or named-curve P-256 SEC1 keys using
  `PrivateKey::from_der` or `from_pem` (maximum 4096 bytes). No attributes,
  encrypted keys, explicit curves or compressed points. Use `public()` to
  match the leaf key and `sign(message)` for CertificateVerify. Ed25519 takes
  a raw 32-byte seed. ECDSA hashes the message once with SHA-256 and emits DER.
  `ed25519_verify` and `ecdsa_verify` take public key, message and signature.
* `certificates_pem` accepts up to 64 ordered blocks in 1 MiB. `certificate_der`
  accepts one nonempty outer SEQUENCE. Inner X.509 data is opaque. Enforce
  chain trust, key usage, validity, names and the key match elsewhere.

## Constant-time rules and source review

Lengths, algorithms, message boundaries, public keys, signatures, syntax and
final validity are public. Keep key material, scalar bits, ECDH results,
plaintext contents and all unpublished intermediate values secret. No secret
indices, loop bounds, early exits or division. The optimized implementation
uses fixed-width wrapping products, including u64 by u64 widened to u128.
It assumes operand-independent multiply latency on the target x86-64 CPU.
The following source inventory describes the intended implementation. No
compiler-level timing proof or generated instruction audit was performed.

| Functions | Treatment |
|---|---|
| `random`, `Secret::generate` | Read exactly from /dev/urandom, wipe on error, no fallback. I/O timing is public. |
| `equal` | Public length check, XOR and OR over every byte through black_box, one final decision. |
| `words`, `schedule`, `choose`, `vote`, `compress`, `sha_block`, `sha_batch`, `extend`, `transpose`, `wide_block`, `md5_block`, `hex` | Fixed rounds, public positions and rotations, masked hex letters. SHA-256 expands eight message schedules in parallel, then compresses blocks in order. |
| `Hash::start/digest`, `Transcript::update/finish/clone`, `sha256`, `md5` | Public algorithm, padding and block count. No message-dependent state lookup. |
| `mac`, both `hmac` functions, `pbkdf2`, `extract`, `expand`, `expand_label`, `derive_secret` | Public key and output sizes, iteration count and label framing. Hash contents flow through XOR and compression. |
| Aead constructors, `fits`, `seal`, `open`, `xor`, `block`, `tag` | Dispatch by public algorithm and length. Authenticate the full ciphertext with a fixed-width tag. |
| AES `new`, `first`, `stream`, `exchange`, `transpose`, `sub`, `subword`, `rows`, `pair`, `join`, `mix` | Transpose 16 blocks into eight planes. The key schedule and rounds use the same Boyar-Peralta Boolean S-box. Fixed byte shuffles implement the linear layer. |
| GHASH `spread`, `parity`, `pair_product`, `Factor`, `Multiplier`, `fold`, `coefficient` | Four public positions use fixed powers of H. Sparse products, masked low bits, two fixed reduction steps. |
| ChaCha `new`, `stream`, `quarter`, `rounds` | Eight counter blocks per vector batch. Twenty rounds of wrapping adds, shifts and XOR. Counter zero is reserved. |
| Poly `new`, `absorb`, `mul`, `finish` | Clamped r, radix 2^44 with a 42-bit high limb. Fixed carry passes and masked final reduction. |
| Num `read/write/bit/column`, `select/same`, `plus/minus` | Public endian, lengths and digit positions. Full-width masks, wrapping carries and borrows. |
| Ring `canonical/reduce/add/sub`, `mul/sq/enter/leave`, `inv`, `mac/adc/sbb` | Four 64-bit Montgomery steps. P-256 reduction uses the prime's sparse words. Inversion table positions depend only on the public exponent. |
| Fe `from_num`, `num`, `canonical`, `same`, `select`, `add/sub/mul/sq`, `product`, `carry`, `scale`, `chain/squares/inv/root` | Five 51-bit digits, fixed carries and addition chains. Fixed-size stack storage. |
| `clamp`, `swap`, `x25519_public`, `x25519` | Fixed 255-step ladder, masked swaps, declassify all-zero failure only. |
| Edwards `complete/add/double/encode`, `scalar`, `challenge`, `expand`, `ed25519_public/sign` | Complete extended formulas. The fixed-base comb scans all 15 entries for each of 64 columns, masking in the chosen coordinates. Hash and reduce the full nonce. |
| P-256 `valid/private`, `fixed/twice`, `select/double/add/times/affine`, `p256_public/ecdh` | Fixed-base comb as above. Variable-base four-bit windows scan the entire stack table. Mask exceptional cases. Decode only public peer points. |
| `digest`, `ecdsa_sign`, DER `signature` | Generate four RFC 6979 candidates. Mask in the first in range and sign once. Fail closed on exhaustion or zero r or s. DER lengths depend on published components. |
| `PrivateKey::from_der/from_pem/public/sign`, `pkcs8/sec1`, `Reader`, `line/frame/range/digit` | Bounded schema, public OIDs and lengths. Base64 uses arithmetic masks. Private OCTET STRING contents go straight to fixed-width key handling. |
| Both `decode` and `verify` paths | Verification branches on public inputs. Edwards `public_times` branches on bits of the group order and the verification challenge. Only use verification on public messages. Canonical encoding, scalar and subgroup checks apply. |

## Measured timing

`tests/crypto/leaks.py` runs a fixed-vs-random timing test in the style of
dudect (Reparaz, Balasch and Verbauwhede, 2016) against the probe's `leaks`
mode. The probe generates every input before timing starts. Class 0 uses one
fixed secret and class 1 a fresh random secret, interleaved at random, with
identical public inputs. Comparison targets differ in the first byte (class 0)
or the last byte (class 1), so both classes fail the same way. Fast targets
time batches of 8 or 64 calls. The script reports the largest |t| from Welch's
test on the raw samples and on ten upper-cropped subsets, plus a second-order
test on centred squares. |t| above 4.5 is treated as a possible leak.

The `control` target is an early-exit comparison and must be flagged. It shows
the harness can see a leak of a few nanoseconds.

Measured December 20 on WSL x86-64, pinned to one CPU while other builds ran
(noise lowers sensitivity but cannot create a class difference):

| Target | Secret | Samples | Median | Max \|t\| 1st | \|t\| 2nd | Verdict |
|---|---|---:|---:|---:|---:|---|
| control (early exit) | position of difference | 1M | 309 ns / 64 | 2135.11 | 3.75 | detected, as intended |
| `equal`, 32 B | position of difference | 1M | 827 ns / 64 | 1.81 | 1.44 | no leak found |
| ChaCha20-Poly1305 open, bad tag | position of difference | 1M | 2145 ns / 8 | 2.77 | 0.81 | no leak found |
| HMAC-SHA-256 | key | 1M | 930 ns | 1.57 | 0.36 | no leak found |
| AES-128-GCM key setup and seal, 64 B | key | 1M | 1916 ns | 0.73 | 0.88 | no leak found |
| ChaCha20-Poly1305 key setup and seal, 64 B | key | 1M | 631 ns | 0.96 | 0.75 | no leak found |
| X25519 | scalar | 1M | 24.5 µs | 1.54 | 1.13 | no leak found |
| P-256 ECDH | scalar | 1M | 109 µs | 2.46 | 0.73 | no leak found |
| Ed25519 sign | seed (scalar and nonce) | 1M | 38.1 µs | 1.58 | 0.42 | no leak found |
| P-256 public key (fixed-base comb) | scalar | 1M | 50.6 µs | 1.87 | 2.31 | no leak found |
| ECDSA P-256 sign | key (and so the nonce) | 1M / 4M | 59–69 µs | 5.94 / 9.74 | 1.12 / 2.04 | public-data effect, see below |
| ECDSA P-256 sign, DER shape matched | key (and so the nonce) | 4M | 57.8 µs | 1.81 | 0.92 | no leak found |

ECDSA signing first exceeded the threshold, and the effect grew with more
samples. The cause was public. The DER encoder in `der::signature` branches
on the signature itself: it strips leading zero bytes and pads high-bit
integers. With a fixed key, class 0 always produces the same signature, so
those branches predict perfectly. Class 1 signatures vary, so they mispredict.
The `ecdsa-matched` target resamples class-1 keys (untimed) until their
signature has the same DER shape as the fixed key's. That removes the effect
(|t| 1.81 at 4M samples). The fixed-base comb alone (`p256-public`) is also
clean. The signature is public output, so this is not a leak of the key or
nonce.

These results are evidence, not proof. They cover one CPU, one compiler build
(proved, whole-program O3) and these input classes. They do not cover cache
attacks from co-resident processes beyond what the timing shows, or other
microarchitectures. Re-run after changing the arithmetic or the compiler:

```sh
bazel build //tests/crypto:probe
python3 -B tests/crypto/leaks.py            # 1M samples per target
python3 -B tests/crypto/leaks.py 4000000 ecdsa-matched
```

## Storage and limits

`Secret::bytes()` borrows. Secret buffers, loaded keys, AEAD schedules, Poly
state and transcripts clear owned storage on Drop. `wipe` and `Num::clear`
overwrite then pass the storage to black_box. Explicitly wipe caller-owned
key files, nonces, raw hash/MAC outputs and plaintext after use. This is
best effort. Safe std provides no verified volatile erase here. Copies in
registers, stack temporaries, moved objects, allocator storage and legacy
auth Vecs may remain. Abort skips destructors. Complete erasure is unverified.

## Reproduction

Run proved Bazel tests under `//crates/...` and build `//tests/crypto:probe`.
From the WSL build root run `python3 -B tests/crypto/compare.py 2000` and
`python3 -B tests/crypto/speed.py`. Use the installed Ubuntu Python bindings
and OpenSSL only. The probe communicates over pipes and never listens.
The optional `2000 chacha` arguments isolate the SIMD path. Published vectors
are in the crypto unit tests. Timing-leak measurements are under [Measured timing](#measured-timing).

The December 20 workspace passed 23/23 proved test targets (247
tests, including 14 crypto and 12 auth). OpenSSL 3.0.13 differential
checks passed 2000 randomized cases per algorithm and direction, including
12000 key imports. Fresh PostgreSQL 17 on port 54511 and durable rattleDB on
47481 both passed SCRAM-SHA-256 login, server proof and SELECT 1. Both
servers were stopped.

Defer X25519MLKEM768 and blinded RSA-PSS until the core is verified.

## Profiling and build

WSL did not expose perf, so a temporary proved test used Instant to isolate
the original costs. In microseconds, 10000 products took 18886 for Curve25519,
18134 for P-256 and 18380 for the P-256 order. Each product used 258 serial
iterations. ECDSA repeated the entire signing calculation four times.
The fields were already stack resident. Replacing the product loops and
reducing the number of point operations were the main curve changes.

For 100 records of 16 KiB, AES counter mode took 516934 us and GHASH 31782 us.
ChaCha took 7932 us, Poly1305 70921 us and SHA-256 16897 us. The old AES
S-box used repeated byte products. Poly1305 used 124 bit steps per block.
After vectorization an intermediate optimized probe over 4000 records took
125349 us in AES and 188792 us in GHASH. Scalar and batched SHA-256 took
215110 and 207549 us. This motivated folding four GHASH blocks together
and transposing SHA-256 word groups before compression.

## Throughput on WSL x86-64

The benchmark target uses Rattle's proved `o3 = True` and `whole_program = True`.
The original probe used developer defaults. Results include both algorithm
and build changes. The server build settings are unchanged. The shared
machine adds noise. Use these as approximate single-process rates.
The probe times at least 250 ms per case, including allocations. OpenSSL
3.0.13 uses `speed -elapsed -seconds 1 -mr`. Each populated cell gives
**rattleDB operations/s / reference operations/s / reference-to-rattleDB ratio**.
For random bytes and equality only the rattleDB rate is shown.

| Fixed-size operation | Rate |
|---|---:|
| X25519 | 36614.54 / 44487.00 / 1.22 |
| P-256 ECDH | 11262.74 / 27213.00 / 2.42 |
| 16-byte equality | 40745328.00 |

| Operation | 16 B | 1 KiB | 16 KiB |
|---|---:|---:|---:|
| EdSign | 27873.99 / 35584.00 / 1.28 | 22350.30 / 35584.00 / 1.59 | 10678.33 / 35584.00 / 3.33 |
| EdVerify | 10775.40 / 13657.00 / 1.27 | 10093.94 / 13657.00 / 1.35 | 7337.42 / 13657.00 / 1.86 |
| ECSign | 13434.82 / 66435.00 / 4.94 | 13203.21 / 66435.00 / 5.03 | 8171.67 / 66435.00 / 8.13 |
| ECVerify | 7058.73 / 20729.00 / 2.94 | 6533.62 / 20729.00 / 3.17 | 5262.15 / 20729.00 / 3.94 |
| MD5 | 2933508.00 / 8038851.00 / 2.74 | 232768.00 / 912171.00 / 3.92 | 15075.10 / 63949.00 / 4.24 |
| PBKDF2-4096 | 306.93 / 1219.99 / 3.97 | 261.81 / 1311.65 / 5.01 | 286.28 / 1227.64 / 4.29 |
| SHA256 | 4317100.00 / 9481516.00 / 2.20 | 349164.00 / 1919058.00 / 5.50 | 24032.06 / 150863.00 / 6.28 |
| HMAC256 | 1293012.00 / 6605537.00 / 5.11 | 317974.73 / 1793771.00 / 5.64 | 24109.59 / 148865.00 / 6.17 |
| HKDF256 | 586521.65 / 356596.66 / 0.61 | 240037.12 / 309952.31 / 1.29 | 25096.49 / 103369.13 / 4.12 |
| SHA384 | 3621912.00 / 4640882.00 / 1.28 | 421518.31 / 814349.00 / 1.93 | 36808.91 / 58678.00 / 1.59 |
| HMAC384 | 985076.00 / 2120951.00 / 2.15 | 336051.71 / 673064.00 / 2.00 | 36058.41 / 58547.00 / 1.62 |
| HKDF384 | 424168.00 / 235154.91 / 0.55 | 252264.00 / 205858.92 / 0.82 | 33651.02 / 50519.54 / 1.50 |
| SHA512 | 3491757.91 / 4235755.00 / 1.21 | 501058.00 / 829240.00 / 1.65 | 36783.56 / 63190.00 / 1.72 |
| HMAC512 | 991160.00 / 2463449.00 / 2.49 | 373772.00 / 673808.00 / 1.80 | 35650.15 / 62553.00 / 1.75 |
| HKDF512 | 455934.18 / 291777.48 / 0.64 | 273350.91 / 208226.61 / 0.76 | 34110.77 / 47579.76 / 1.39 |
| AES128 | 1331776.00 / 8642148.00 / 6.49 | 301634.79 / 4078344.00 / 13.52 | 20391.51 / 487801.00 / 23.92 |
| AES256 | 968188.00 / 7420066.00 / 7.66 | 249345.01 / 3791515.00 / 15.21 | 17387.79 / 449785.00 / 25.87 |
| ChaCha | 1985968.00 / 3636016.00 / 1.83 | 803572.00 / 1496357.00 / 1.86 | 69646.05 / 164167.00 / 2.36 |
| random | 914592.00 | 409359.09 | 43258.96 |

Ed and EC mean Ed25519 and ECDSA P-256. rattleDB signs or verifies the full input.
OpenSSL speed's fixed-message public-key results repeat across the columns.
These are per-operation baselines. No complete handshake was measured. AEAD measures
sealing with a preloaded key, fresh counter nonce and empty AAD. OpenSSL's
`-aead` uses its own TLS-like workload. HMAC and SHA suffixes give the digest
size in bits. HKDF measures extraction over the input and one block of expansion.
HKDF and PBKDF2 use Python's OpenSSL-backed hmac and hashlib as references,
including Python overhead. PBKDF2 varies the salt length, with a 32-byte password.

All four handshake operation targets passed at 16 B. Both signing targets
also passed at 1 KiB and 16 KiB. At 16 KiB ChaCha20-Poly1305 achieved 2.36x
against the 3x limit. AES-128-GCM measured 23.92x against 10x. SHA-256
measured 6.28x against 3x. Further SIMD scheduling did not improve SHA-256
throughput at 16 KiB. The digest still requires a sequential compression
chain. GHASH still emulates carryless multiplication with ordinary integer
operations. This build uses neither AES-NI nor external libraries.
