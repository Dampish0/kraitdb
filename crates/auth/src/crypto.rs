//! Hashes for PostgreSQL verifiers. Both hashes work modulo 2^32, even in checked builds.

use std::fs::File;
use std::io::{self, Read};

/// Never substitute a timestamp or a counter for a missing random source.
pub fn random(bytes: &mut [u8]) -> io::Result<()> {
    File::open("/dev/urandom")?.read_exact(bytes)
}

/// Length is public. Accumulate every difference before deciding equality.
pub fn equal(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= std::hint::black_box(*x ^ *y);
    }
    diff == 0
}

/// SHA-256 and MD5 share the padding rule except for the length's byte order.
fn padded(input: &[u8], little: bool) -> Vec<u8> {
    let bits = (input.len() as u64).wrapping_mul(8);
    let mut data = input.to_vec();
    data.push(0x80);
    while data.len() % 64 != 56 {
        data.push(0);
    }
    let suffix = if little { bits.to_le_bytes() } else { bits.to_be_bytes() };
    data.extend_from_slice(&suffix);
    data
}

fn words(block: &[u8], little: bool) -> [u32; 16] {
    let mut out = [0u32; 16];
    for (slot, bytes) in out.iter_mut().zip(block.chunks_exact(4)) {
        let mut word = [0u8; 4];
        for (dst, src) in word.iter_mut().zip(bytes.iter()) {
            *dst = *src;
        }
        *slot = if little { u32::from_le_bytes(word) } else { u32::from_be_bytes(word) };
    }
    out
}

const SHA_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

fn sha_block(state: &mut [u32; 8], block: &[u8]) {
    let mut w = [0u32; 64];
    for (dst, src) in w.iter_mut().zip(words(block, false)) {
        *dst = src;
    }
    // Generate the 48 remaining words from the preceding window of 16.
    for i in 0usize..48 {
        let x = w.get(i + 1).copied().unwrap_or(0);
        let y = w.get(i + 14).copied().unwrap_or(0);
        let s0 = x.rotate_right(7) ^ x.rotate_right(18) ^ (x >> 3);
        let s1 = y.rotate_right(17) ^ y.rotate_right(19) ^ (y >> 10);
        let sum = w.get(i).copied().unwrap_or(0).wrapping_add(s0)
            .wrapping_add(w.get(i + 9).copied().unwrap_or(0)).wrapping_add(s1);
        if let Some(slot) = w.get_mut(i + 16) {
            *slot = sum;
        }
    }
    let mut work = *state;
    for (k, word) in SHA_K.iter().zip(w.iter()) {
        let [a, b, c, d, e, f, g, h] = work;
        let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
        let choose = (e & f) ^ (!e & g);
        let t1 = h.wrapping_add(s1).wrapping_add(choose).wrapping_add(*k).wrapping_add(*word);
        let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
        let majority = (a & b) ^ (a & c) ^ (b & c);
        let t2 = s0.wrapping_add(majority);
        work = [t1.wrapping_add(t2), a, b, c, d.wrapping_add(t1), e, f, g];
    }
    for (dst, value) in state.iter_mut().zip(work) {
        *dst = dst.wrapping_add(value);
    }
}

pub fn sha256(input: &[u8]) -> Vec<u8> {
    let mut state = [
        0x6a09e667u32, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
        0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];
    for block in padded(input, false).chunks_exact(64) {
        sha_block(&mut state, block);
    }
    let mut digest = Vec::new();
    for word in state {
        digest.extend_from_slice(&word.to_be_bytes());
    }
    digest
}

pub fn hmac(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut key = if key.len() > 64 { sha256(key) } else { key.to_vec() };
    key.resize(64, 0);
    let mut inner = Vec::new();
    let mut outer = Vec::new();
    for byte in key {
        inner.push(byte ^ 0x36);
        outer.push(byte ^ 0x5c);
    }
    inner.extend_from_slice(data);
    outer.extend_from_slice(&sha256(&inner));
    sha256(&outer)
}

/// SCRAM's Hi() needs exactly one 32-byte block. Callers validate iterations >= 1.
pub fn pbkdf2(password: &[u8], salt: &[u8], iterations: u32) -> Vec<u8> {
    let mut first = salt.to_vec();
    first.extend_from_slice(&1u32.to_be_bytes());
    let mut u = hmac(password, &first);
    let mut output = u.clone();
    for _ in 1..iterations {
        u = hmac(password, &u);
        for (dst, byte) in output.iter_mut().zip(u.iter()) {
            *dst ^= *byte;
        }
    }
    output
}

const MD5_K: [u32; 64] = [
    0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613, 0xfd469501,
    0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193, 0xa679438e, 0x49b40821,
    0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d, 0x02441453, 0xd8a1e681, 0xe7d3fbc8,
    0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed, 0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a,
    0xfffa3942, 0x8771f681, 0x6d9d6122, 0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70,
    0x289b7ec6, 0xeaa127fa, 0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665,
    0xf4292244, 0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
    0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb, 0xeb86d391,
];

const ROTATIONS: [u32; 16] = [7, 12, 17, 22, 5, 9, 14, 20, 4, 11, 16, 23, 6, 10, 15, 21];

fn md5_block(state: &mut [u32; 4], block: &[u8]) {
    let m = words(block, true);
    let mut work = *state;
    for (i, k) in MD5_K.iter().enumerate() {
        let [a, b, c, d] = work;
        let (f, j) = match i / 16 {
            0 => ((b & c) | (!b & d), i),
            1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
            2 => (b ^ c ^ d, (3 * i + 5) % 16),
            _ => (c ^ (b | !d), (7 * i) % 16),
        };
        let shift = ROTATIONS.get((i / 16) * 4 + i % 4).copied().unwrap_or(0);
        let word = m.get(j).copied().unwrap_or(0);
        let sum = a.wrapping_add(f).wrapping_add(*k).wrapping_add(word);
        work = [d, b.wrapping_add(sum.rotate_left(shift)), b, c];
    }
    for (dst, value) in state.iter_mut().zip(work) {
        *dst = dst.wrapping_add(value);
    }
}

fn hex(bytes: &[u8]) -> String {
    let mut text = String::new();
    for byte in bytes {
        for digit in [*byte >> 4, *byte & 15] {
            text.push((if digit < 10 { b'0' + digit } else { b'a' + (digit - 10) }) as char);
        }
    }
    text
}

/// PostgreSQL uses lowercase hex in both stages of its legacy MD5 challenge.
pub fn md5(input: &[u8]) -> String {
    let mut state = [0x67452301u32, 0xefcdab89, 0x98badcfe, 0x10325476];
    for block in padded(input, true).chunks_exact(64) {
        md5_block(&mut state, block);
    }
    let mut digest = Vec::new();
    for word in state {
        digest.extend_from_slice(&word.to_le_bytes());
    }
    hex(&digest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nist_sha256() {
        assert!(hex(&sha256(b"")) == "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        assert!(hex(&sha256(b"abc")) == "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        let long = b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq";
        assert!(hex(&sha256(long)) == "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1");
        assert!(hex(&sha256(&vec![b'a'; 1000000])) == "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0");
    }

    #[test]
    fn rfc4231() {
        assert!(hex(&hmac(&[0x0b; 20], b"Hi There")) == "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7");
        assert!(hex(&hmac(b"Jefe", b"what do ya want for nothing?")) == "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843");
        let data = b"Test Using Larger Than Block-Size Key - Hash Key First";
        assert!(hex(&hmac(&[0xaa; 131], data)) == "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54");
    }

    #[test]
    fn pbkdf2_vectors() {
        for (count, expected) in [
            (1, "120fb6cffcf8b32c43e7225256c4f837a86548c92ccc35480805987cb70be17b"),
            (2, "ae4d0c95af6b46d32d0adff928f06dd02a303f8ef3c251dfd6e2d85a95474c43"),
            (4096, "c5e478d59288c841aa530db6845c4c8d962893a001ce4e11a4963873aa98134a"),
        ] {
            assert!(hex(&pbkdf2(b"password", b"salt", count)) == expected);
        }
    }

    #[test]
    fn rfc1321() {
        for (input, digest) in [
            ("", "d41d8cd98f00b204e9800998ecf8427e"),
            ("a", "0cc175b9c0f1b6a831c399e269772661"),
            ("abc", "900150983cd24fb0d6963f7d28e17f72"),
            ("message digest", "f96b697d7cb7938d525a2f31aaf161d0"),
            ("abcdefghijklmnopqrstuvwxyz", "c3fcd3d76192e4007dfb496cca67e13b"),
            ("ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789", "d174ab98d277d9f5a5611c2c9f419d9f"),
            ("12345678901234567890123456789012345678901234567890123456789012345678901234567890", "57edf4a22be3c955ac49da2e2107b67a"),
        ] {
            assert!(md5(input.as_bytes()) == digest);
        }
    }

    #[test]
    fn compare_bytes() {
        assert!(equal(b"ab", b"ab"));
        assert!(!equal(b"ab", b"cb"));
        assert!(!equal(b"ab", b"ac"));
        assert!(!equal(b"ab", b"abc"));
    }
}
