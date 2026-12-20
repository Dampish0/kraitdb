//! Primitives shared by PostgreSQL authentication and TLS.
mod hash;
mod aead;
mod aes;
mod chacha;
mod field;
mod fe;
mod der;
mod keys;
pub use keys::{PrivateKey, certificate_der, certificates_pem};
mod p256;
pub use p256::{p256_ecdh, p256_public, ecdsa_sign, ecdsa_verify};
mod curve25519;
pub use curve25519::{x25519, x25519_public, ed25519_sign, ed25519_verify, ed25519_public};
#[cfg(test)]
mod vectors;
pub use aead::Aead;
pub use hash::{Hash, Transcript, sha256, hmac, pbkdf2};

use std::fs::File;
use std::io::{self, Read};

/// Never substitute a timestamp or a counter for a missing random source.
pub fn random(bytes: &mut [u8]) -> io::Result<()> {
    let result = File::open("/dev/urandom").and_then(|mut file| file.read_exact(bytes));
    if result.is_err() {
        wipe(bytes);
    }
    result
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


/// Callers keep ownership of input buffers and must clear their own copies.
pub fn wipe(bytes: &mut [u8]) {
    bytes.fill(0);
    std::hint::black_box(bytes);
}

pub struct Secret(Vec<u8>);

impl Secret {
    pub fn bytes(&self) -> &[u8] {
        &self.0
    }

    /// Generates a 32-byte seed. P-256 callers must validate the scalar.
    pub fn generate() -> io::Result<Secret> {
        let mut bytes = vec![0u8; 32];
        random(&mut bytes)?;
        Ok(Secret(bytes))
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        wipe(&mut self.0);
    }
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
    let mut m = words(block, true);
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
    m.fill(0);
    work.fill(0);
    std::hint::black_box((&m, &work));
}

fn hex(bytes: &[u8]) -> String {
    let mut text = String::new();
    for byte in bytes {
        for digit in [*byte >> 4, *byte & 15] {
            let letter = 0u8.wrapping_sub(9u8.wrapping_sub(digit) >> 7);
            text.push((b'0' + digit + (letter & 39)) as char);
        }
    }
    text
}

/// PostgreSQL uses lowercase hex in both stages of its legacy MD5 challenge.
pub fn md5(input: &[u8]) -> String {
    let mut state = [0x67452301u32, 0xefcdab89, 0x98badcfe, 0x10325476];
    let mut blocks = input.chunks_exact(64);
    for block in blocks.by_ref() {
        md5_block(&mut state, block);
    }
    let mut tail = Vec::with_capacity(128);
    tail.extend_from_slice(blocks.remainder());
    tail.push(0x80);
    while tail.len() % 64 != 56 {
        tail.push(0);
    }
    tail.extend_from_slice(&((input.len() as u64) << 3).to_le_bytes());
    for block in tail.chunks_exact(64) {
        md5_block(&mut state, block);
    }
    wipe(&mut tail);
    let mut digest = Vec::with_capacity(16);
    for word in state {
        digest.extend_from_slice(&word.to_le_bytes());
    }
    let out = hex(&digest);
    wipe(&mut digest);
    state.fill(0);
    std::hint::black_box(&state);
    out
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
