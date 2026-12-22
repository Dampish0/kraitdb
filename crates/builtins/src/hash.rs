//! SQL digest functions over arbitrary bytes. Only the final one or two blocks need padding.
//! MD5 uses the sine constants and little endian words. SHA-2 uses the fractional parts
//! of the square and cube roots of successive primes, in big endian order.
use super::bytea::hex;

const MD5: [u32; 64] = [
    0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee,
    0xf57c0faf, 0x4787c62a, 0xa8304613, 0xfd469501,
    0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be,
    0x6b901122, 0xfd987193, 0xa679438e, 0x49b40821,
    0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa,
    0xd62f105d, 0x02441453, 0xd8a1e681, 0xe7d3fbc8,
    0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed,
    0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a,
    0xfffa3942, 0x8771f681, 0x6d9d6122, 0xfde5380c,
    0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70,
    0x289b7ec6, 0xeaa127fa, 0xd4ef3085, 0x04881d05,
    0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665,
    0xf4292244, 0x432aff97, 0xab9423a7, 0xfc93a039,
    0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
    0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1,
    0xf7537e82, 0xbd3af235, 0x2ad7d2bb, 0xeb86d391,
];

fn md5_block(h: &mut [u32; 4], bytes: &[u8]) {
    let mut m = [0u32; 16];
    for (word, octets) in m.iter_mut().zip(bytes.chunks_exact(4)) {
        if let Ok(o) = octets.try_into() { *word = u32::from_le_bytes(o); }
    }
    let [mut a, mut b, mut c, mut d] = *h;
    for (i, &k) in MD5.iter().enumerate() {
        let (f, j, rotations) = match i / 16 {
            0 => (d ^ (b & (c ^ d)), i, [7, 12, 17, 22]),
            1 => (c ^ (d & (b ^ c)), (5 * i + 1) % 16, [5, 9, 14, 20]),
            2 => (b ^ c ^ d, (3 * i + 5) % 16, [4, 11, 16, 23]),
            _ => (c ^ (b | !d), (7 * i) % 16, [6, 10, 15, 21]),
        };
        let r = rotations.get(i % 4).copied().unwrap_or(0);
        let x = a.wrapping_add(f).wrapping_add(k).wrapping_add(m.get(j).copied().unwrap_or(0));
        let next = b.wrapping_add(x.rotate_left(r));
        a = d;
        d = c;
        c = b;
        b = next;
    }
    for (v, x) in h.iter_mut().zip([a, b, c, d]) { *v = v.wrapping_add(x); }
}

fn blocks(data: &[u8], width: usize, length: &[u8], mut compress: impl FnMut(&[u8])) {
    let mut full = data.chunks_exact(width);
    for block in full.by_ref() { compress(block); }
    let mut tail = full.remainder().to_vec();
    tail.push(128);
    while (tail.len() + length.len()) % width != 0 { tail.push(0); }
    tail.extend_from_slice(length);
    for block in tail.chunks_exact(width) { compress(block); }
}

pub fn md5(b: &[u8]) -> String {
    let mut h = [0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476];
    let len = (b.len() as u64).wrapping_mul(8).to_le_bytes();
    blocks(b, 64, &len, |block| md5_block(&mut h, block));
    let mut out = Vec::new();
    for x in h { out.extend_from_slice(&x.to_le_bytes()); }
    hex(&out)
}

/// SHA-1 (FIPS 180-4). Broken for signatures; pgcrypto and UUID version 5
/// still name it.
pub fn sha1(b: &[u8]) -> Vec<u8> {
    let mut h: [u32; 5] = [0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476, 0xc3d2e1f0];
    let len = (b.len() as u64).wrapping_mul(8).to_be_bytes();
    blocks(b, 64, &len, |block| {
        let mut w = [0u32; 16];
        for (slot, word) in w.iter_mut().zip(block.chunks_exact(4)) {
            if let Ok(bytes) = word.try_into() { *slot = u32::from_be_bytes(bytes); }
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for i in 0..80usize {
            let word = |n: usize| w.get(n & 15).copied().unwrap_or(0);
            let next = if i < 16 { word(i) } else {
                (word(i + 13) ^ word(i + 8) ^ word(i + 2) ^ word(i)).rotate_left(1)
            };
            if let Some(slot) = w.get_mut(i & 15) { *slot = next; }
            let (f, k) = match i {
                0..=19 => ((b & c) | (!b & d), 0x5a827999u32),
                20..=39 => (b ^ c ^ d, 0x6ed9eba1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8f1bbcdc),
                _ => (b ^ c ^ d, 0xca62c1d6),
            };
            let t = a.rotate_left(5).wrapping_add(f).wrapping_add(e).wrapping_add(k).wrapping_add(next);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = t;
        }
        for (v, x) in h.iter_mut().zip([a, b, c, d, e]) { *v = v.wrapping_add(x); }
    });
    h.iter().flat_map(|x| x.to_be_bytes()).collect()
}

/// MD5 as bytes, where `md5()` returns hex.
pub fn md5_bytes(b: &[u8]) -> Vec<u8> {
    let mut h = [0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476];
    let len = (b.len() as u64).wrapping_mul(8).to_le_bytes();
    blocks(b, 64, &len, |block| md5_block(&mut h, block));
    h.iter().flat_map(|x| x.to_le_bytes()).collect()
}

/// HMAC (RFC 2104) over `digest`, whose block size is `block` bytes.
pub fn hmac(digest: fn(&[u8]) -> Vec<u8>, block: usize, key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut pad = if key.len() > block { digest(key) } else { key.to_vec() };
    pad.resize(block, 0);
    let mut inner: Vec<u8> = pad.iter().map(|b| b ^ 0x36).collect();
    inner.extend_from_slice(data);
    let mut outer: Vec<u8> = pad.iter().map(|b| b ^ 0x5c).collect();
    outer.extend_from_slice(&digest(&inner));
    digest(&outer)
}

const K256: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5,
    0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3,
    0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc,
    0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
    0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13,
    0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3,
    0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5,
    0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208,
    0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];
const IV256: [u32; 8] = [
    0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
    0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
];
const IV224: [u32; 8] = [
    0xc1059ed8, 0x367cd507, 0x3070dd17, 0xf70e5939,
    0xffc00b31, 0x68581511, 0x64f98fa7, 0xbefa4fa4,
];

fn compress256(state: &mut [u32; 8], block: &[u8]) {
    let mut w = [0u32; 64];
    for (slot, word) in w.iter_mut().zip(block.chunks_exact(4)) {
        if let Ok(bytes) = word.try_into() { *slot = u32::from_be_bytes(bytes); }
    }
    for i in 16..64 {
        let word = |n: usize| w.get(i - n).copied().unwrap_or(0);
        let x = word(15);
        let y = word(2);
        let s0 = x.rotate_right(7) ^ x.rotate_right(18) ^ (x >> 3);
        let s1 = y.rotate_right(17) ^ y.rotate_right(19) ^ (y >> 10);
        let next = word(16).wrapping_add(s0).wrapping_add(word(7)).wrapping_add(s1);
        if let Some(slot) = w.get_mut(i) { *slot = next; }
    }
    let [mut a,mut b,mut c,mut d,mut e,mut f,mut g,mut h] = *state;
    for (&k, &word) in K256.iter().zip(w.iter()) {
        let choose = (e & f) ^ (!e & g);
        let majority = (a & b) ^ (a & c) ^ (b & c);
        let big0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
        let big1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
        let t1 = h.wrapping_add(big1).wrapping_add(choose).wrapping_add(k).wrapping_add(word);
        let t2 = big0.wrapping_add(majority);
        h = g;
        g = f;
        f = e;
        e = d.wrapping_add(t1);
        d = c;
        c = b;
        b = a;
        a = t1.wrapping_add(t2);
    }
    for (v, x) in state.iter_mut().zip([a,b,c,d,e,f,g,h]) { *v = v.wrapping_add(x); }
}

fn digest256(b: &[u8], mut state: [u32; 8], n: usize) -> Vec<u8> {
    let len = (b.len() as u64).wrapping_mul(8).to_be_bytes();
    blocks(b, 64, &len, |block| compress256(&mut state, block));
    let mut out = Vec::new();
    for x in state.iter().take(n) { out.extend_from_slice(&x.to_be_bytes()); }
    out
}

pub fn sha224(b: &[u8]) -> Vec<u8> { digest256(b, IV224, 7) }
pub fn sha256(b: &[u8]) -> Vec<u8> { digest256(b, IV256, 8) }

const K512: [u64; 80] = [
    0x428a2f98d728ae22, 0x7137449123ef65cd, 0xb5c0fbcfec4d3b2f, 0xe9b5dba58189dbbc,
    0x3956c25bf348b538, 0x59f111f1b605d019, 0x923f82a4af194f9b, 0xab1c5ed5da6d8118,
    0xd807aa98a3030242, 0x12835b0145706fbe, 0x243185be4ee4b28c, 0x550c7dc3d5ffb4e2,
    0x72be5d74f27b896f, 0x80deb1fe3b1696b1, 0x9bdc06a725c71235, 0xc19bf174cf692694,
    0xe49b69c19ef14ad2, 0xefbe4786384f25e3, 0x0fc19dc68b8cd5b5, 0x240ca1cc77ac9c65,
    0x2de92c6f592b0275, 0x4a7484aa6ea6e483, 0x5cb0a9dcbd41fbd4, 0x76f988da831153b5,
    0x983e5152ee66dfab, 0xa831c66d2db43210, 0xb00327c898fb213f, 0xbf597fc7beef0ee4,
    0xc6e00bf33da88fc2, 0xd5a79147930aa725, 0x06ca6351e003826f, 0x142929670a0e6e70,
    0x27b70a8546d22ffc, 0x2e1b21385c26c926, 0x4d2c6dfc5ac42aed, 0x53380d139d95b3df,
    0x650a73548baf63de, 0x766a0abb3c77b2a8, 0x81c2c92e47edaee6, 0x92722c851482353b,
    0xa2bfe8a14cf10364, 0xa81a664bbc423001, 0xc24b8b70d0f89791, 0xc76c51a30654be30,
    0xd192e819d6ef5218, 0xd69906245565a910, 0xf40e35855771202a, 0x106aa07032bbd1b8,
    0x19a4c116b8d2d0c8, 0x1e376c085141ab53, 0x2748774cdf8eeb99, 0x34b0bcb5e19b48a8,
    0x391c0cb3c5c95a63, 0x4ed8aa4ae3418acb, 0x5b9cca4f7763e373, 0x682e6ff3d6b2b8a3,
    0x748f82ee5defb2fc, 0x78a5636f43172f60, 0x84c87814a1f0ab72, 0x8cc702081a6439ec,
    0x90befffa23631e28, 0xa4506cebde82bde9, 0xbef9a3f7b2c67915, 0xc67178f2e372532b,
    0xca273eceea26619c, 0xd186b8c721c0c207, 0xeada7dd6cde0eb1e, 0xf57d4f7fee6ed178,
    0x06f067aa72176fba, 0x0a637dc5a2c898a6, 0x113f9804bef90dae, 0x1b710b35131c471b,
    0x28db77f523047d84, 0x32caab7b40c72493, 0x3c9ebe0a15c9bebc, 0x431d67c49c100d4c,
    0x4cc5d4becb3e42b6, 0x597f299cfc657e2a, 0x5fcb6fab3ad6faec, 0x6c44198c4a475817,
];
const IV512: [u64; 8] = [
    0x6a09e667f3bcc908, 0xbb67ae8584caa73b, 0x3c6ef372fe94f82b, 0xa54ff53a5f1d36f1,
    0x510e527fade682d1, 0x9b05688c2b3e6c1f, 0x1f83d9abfb41bd6b, 0x5be0cd19137e2179,
];
const IV384: [u64; 8] = [
    0xcbbb9d5dc1059ed8, 0x629a292a367cd507, 0x9159015a3070dd17, 0x152fecd8f70e5939,
    0x67332667ffc00b31, 0x8eb44a8768581511, 0xdb0c2e0d64f98fa7, 0x47b5481dbefa4fa4,
];

fn compress512(state: &mut [u64; 8], block: &[u8]) {
    let mut w = [0u64; 80];
    for (slot, word) in w.iter_mut().zip(block.chunks_exact(8)) {
        if let Ok(bytes) = word.try_into() { *slot = u64::from_be_bytes(bytes); }
    }
    for i in 16..80 {
        let word = |n: usize| w.get(i - n).copied().unwrap_or(0);
        let x = word(15);
        let y = word(2);
        let s0 = x.rotate_right(1) ^ x.rotate_right(8) ^ (x >> 7);
        let s1 = y.rotate_right(19) ^ y.rotate_right(61) ^ (y >> 6);
        let next = word(16).wrapping_add(s0).wrapping_add(word(7)).wrapping_add(s1);
        if let Some(slot) = w.get_mut(i) { *slot = next; }
    }
    let [mut a,mut b,mut c,mut d,mut e,mut f,mut g,mut h] = *state;
    for (&k, &word) in K512.iter().zip(w.iter()) {
        let choose = (e & f) ^ (!e & g);
        let majority = (a & b) ^ (a & c) ^ (b & c);
        let big0 = a.rotate_right(28) ^ a.rotate_right(34) ^ a.rotate_right(39);
        let big1 = e.rotate_right(14) ^ e.rotate_right(18) ^ e.rotate_right(41);
        let t1 = h.wrapping_add(big1).wrapping_add(choose).wrapping_add(k).wrapping_add(word);
        let t2 = big0.wrapping_add(majority);
        h = g;
        g = f;
        f = e;
        e = d.wrapping_add(t1);
        d = c;
        c = b;
        b = a;
        a = t1.wrapping_add(t2);
    }
    for (v, x) in state.iter_mut().zip([a,b,c,d,e,f,g,h]) { *v = v.wrapping_add(x); }
}

fn digest512(b: &[u8], mut state: [u64; 8], n: usize) -> Vec<u8> {
    let len = (b.len() as u128).wrapping_mul(8).to_be_bytes();
    blocks(b, 128, &len, |block| compress512(&mut state, block));
    let mut out = Vec::new();
    for x in state.iter().take(n) { out.extend_from_slice(&x.to_be_bytes()); }
    out
}

pub fn sha384(b: &[u8]) -> Vec<u8> { digest512(b, IV384, 6) }
pub fn sha512(b: &[u8]) -> Vec<u8> { digest512(b, IV512, 8) }

/// Bob Jenkins' lookup3, as PostgreSQL's hash indexes and `hashtext` use it.
struct Lookup { a: u32, b: u32, c: u32 }

impl Lookup {
    fn new(len: usize) -> Lookup {
        let n = 0x9e37_79b9u32.wrapping_add(len as u32).wrapping_add(3_923_095);
        Lookup { a: n, b: n, c: n }
    }

    fn mix(&mut self) {
        let Lookup { mut a, mut b, mut c } = *self;
        a = a.wrapping_sub(c) ^ c.rotate_left(4); c = c.wrapping_add(b);
        b = b.wrapping_sub(a) ^ a.rotate_left(6); a = a.wrapping_add(c);
        c = c.wrapping_sub(b) ^ b.rotate_left(8); b = b.wrapping_add(a);
        a = a.wrapping_sub(c) ^ c.rotate_left(16); c = c.wrapping_add(b);
        b = b.wrapping_sub(a) ^ a.rotate_left(19); a = a.wrapping_add(c);
        c = c.wrapping_sub(b) ^ b.rotate_left(4); b = b.wrapping_add(a);
        *self = Lookup { a, b, c };
    }

    fn finish(&mut self) {
        let Lookup { mut a, mut b, mut c } = *self;
        c = (c ^ b).wrapping_sub(b.rotate_left(14));
        a = (a ^ c).wrapping_sub(c.rotate_left(11));
        b = (b ^ a).wrapping_sub(a.rotate_left(25));
        c = (c ^ b).wrapping_sub(b.rotate_left(16));
        a = (a ^ c).wrapping_sub(c.rotate_left(4));
        b = (b ^ a).wrapping_sub(a.rotate_left(14));
        c = (c ^ b).wrapping_sub(b.rotate_left(24));
        *self = Lookup { a, b, c };
    }

    /// The bytes in little-endian order; the last block's third word leaves
    /// its low byte free, as the length already went in.
    fn bytes(&mut self, data: &[u8]) {
        let word = |part: &[u8], from: usize, shift: u32| part.iter().skip(from).take(4).enumerate()
            .fold(0u32, |w, (i, x)| w | u32::from(*x).checked_shl(shift.saturating_add(8 * i as u32)).unwrap_or(0));
        for block in data.chunks(12) {
            let last = block.len() < 12;
            self.a = self.a.wrapping_add(word(block, 0, 0));
            self.b = self.b.wrapping_add(word(block, 4, 0));
            self.c = self.c.wrapping_add(word(block, 8, if last { 8 } else { 0 }));
            if !last { self.mix(); }
        }
        self.finish();
    }
}

/// PostgreSQL's `hash_bytes`.
pub fn lookup3(data: &[u8]) -> u32 {
    let mut state = Lookup::new(data.len());
    state.bytes(data);
    state.c
}

/// PostgreSQL's `hash_bytes_extended`: 64 bits, with a seed.
pub fn lookup3_seeded(data: &[u8], seed: u64) -> u64 {
    let mut state = Lookup::new(data.len());
    if seed != 0 {
        state.a = state.a.wrapping_add((seed >> 32) as u32);
        state.b = state.b.wrapping_add(seed as u32);
        state.mix();
    }
    state.bytes(data);
    u64::from(state.b) << 32 | u64::from(state.c)
}

/// The word that stands for a bigint, equal to the int's for small values.
pub fn fold(n: i64) -> [u8; 4] {
    let high = (n >> 32) as u32;
    (n as u32 ^ if n >= 0 { high } else { !high }).to_le_bytes()
}
