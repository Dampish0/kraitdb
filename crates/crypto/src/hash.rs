//! FIPS 180-4. Keep just the partial block when cloning a transcript.
use super::{words, wipe, Secret};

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

fn schedule(a: u32, b: u32, c: u32, d: u32) -> u32 {
    let s0 = b.rotate_right(7) ^ b.rotate_right(18) ^ (b >> 3);
    let s1 = d.rotate_right(17) ^ d.rotate_right(19) ^ (d >> 10);
    a.wrapping_add(s0).wrapping_add(c).wrapping_add(s1)
}

/// Eight rounds return the state to its original register order.
/// Each input word already includes the corresponding round constant.
fn compress([a,b,c,d,e,f,g,h]: [u32; 8], [w0,w1,w2,w3,w4,w5,w6,w7]: [u32; 8]) -> [u32; 8] {
    let t = h.wrapping_add(w0).wrapping_add(choose(e,f,g));
    let d = d.wrapping_add(t);
    let h = t.wrapping_add(vote(a,b,c));
    let t = g.wrapping_add(w1).wrapping_add(choose(d,e,f));
    let c = c.wrapping_add(t);
    let g = t.wrapping_add(vote(h,a,b));
    let t = f.wrapping_add(w2).wrapping_add(choose(c,d,e));
    let b = b.wrapping_add(t);
    let f = t.wrapping_add(vote(g,h,a));
    let t = e.wrapping_add(w3).wrapping_add(choose(b,c,d));
    let a = a.wrapping_add(t);
    let e = t.wrapping_add(vote(f,g,h));
    let t = d.wrapping_add(w4).wrapping_add(choose(a,b,c));
    let h = h.wrapping_add(t);
    let d = t.wrapping_add(vote(e,f,g));
    let t = c.wrapping_add(w5).wrapping_add(choose(h,a,b));
    let g = g.wrapping_add(t);
    let c = t.wrapping_add(vote(d,e,f));
    let t = b.wrapping_add(w6).wrapping_add(choose(g,h,a));
    let f = f.wrapping_add(t);
    let b = t.wrapping_add(vote(c,d,e));
    let t = a.wrapping_add(w7).wrapping_add(choose(f,g,h));
    let e = e.wrapping_add(t);
    let a = t.wrapping_add(vote(b,c,d));
    [a,b,c,d,e,f,g,h]
}

fn choose(e: u32, f: u32, g: u32) -> u32 {
    let sigma = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
    sigma.wrapping_add(g ^ (e & (f ^ g)))
}

fn vote(a: u32, b: u32, c: u32) -> u32 {
    let sigma = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
    sigma.wrapping_add((a & b) ^ (c & (a ^ b)))
}

/// Scalar path for single blocks and final padding.
fn sha_block(state: &mut [u32; 8], block: &[u8]) {
    let mut expanded = [0; 64];
    for (dst, word) in expanded.iter_mut().zip(words(block, false)) {
        *dst = word;
    }
    for i in 0..48 {
        let w = schedule(expanded.get(i).copied().unwrap_or(0),
            expanded.get(i+1).copied().unwrap_or(0), expanded.get(i+9).copied().unwrap_or(0),
            expanded.get(i+14).copied().unwrap_or(0));
        if let Some(slot) = expanded.get_mut(i+16) {
            *slot = w;
        }
    }
    let mut v = *state;
    for (group, constants) in expanded.chunks_exact(8).zip(SHA_K.chunks_exact(8)) {
        let mut words = [0; 8];
        for ((dst, w), k) in words.iter_mut().zip(group).zip(constants) {
            *dst = w.wrapping_add(*k);
        }
        v = compress(v, words);
    }
    for (dst, value) in state.iter_mut().zip(v) {
        *dst = dst.wrapping_add(value);
    }
    expanded.fill(0);
    v.fill(0);
    std::hint::black_box((&v, &expanded));
}

type Batch = std::simd::Simd<u32, 8>;

fn extend(a: Batch, b: Batch, c: Batch, d: Batch) -> Batch {
    let s0 = ((b >> 7) | (b << 25)) ^ ((b >> 18) | (b << 14)) ^ (b >> 3);
    let s1 = ((d >> 17) | (d << 15)) ^ ((d >> 19) | (d << 13)) ^ (d >> 10);
    a + c + s0 + s1
}

/// Turn eight blocks into eight four-byte word positions, and back.
/// Pair rows four apart first so the last merge interleaves even and odd.
fn transpose([a,b,c,d,e,f,g,h]: [Batch; 8]) -> [Batch; 8] {
    let (a,e) = a.interleave(e);
    let (b,f) = b.interleave(f);
    let (c,g) = c.interleave(g);
    let (d,h) = d.interleave(h);
    let (a,c) = a.interleave(c);
    let (b,d) = b.interleave(d);
    let (e,g) = e.interleave(g);
    let (f,h) = f.interleave(h);
    let (a,b) = a.interleave(b);
    let (c,d) = c.interleave(d);
    let (e,f) = e.interleave(f);
    let (g,h) = g.interleave(h);
    [a,b,c,d,e,f,g,h]
}

/// Schedule eight consecutive blocks together. Their message words are
/// independent, but the compression states must still be chained in order.
fn sha_batch(state: &mut [u32; 8], blocks: &[u8]) {
    use std::simd::ToBytes;
    let zero = Batch::splat(0);
    let mut schedule = [zero; 64];
    let mut rows = [zero; 8];
    let mut input = blocks.chunks_exact(32);
    let mut upper = [zero; 8];
    for (lo, hi) in rows.iter_mut().zip(upper.iter_mut()) {
        for dst in [lo, hi] {
            if let Some(chunk) = input.next() {
                let bytes = std::simd::Simd::<u8, 32>::from_slice(chunk);
                *dst = Batch::from_le_bytes(bytes.swizzle([
                    3,2,1,0,7,6,5,4,11,10,9,8,15,14,13,12,
                    19,18,17,16,23,22,21,20,27,26,25,24,31,30,29,28,
                ]));
            }
        }
    }
    for (dst, src) in schedule.chunks_exact_mut(8).zip([transpose(rows), transpose(upper)]) {
        dst.copy_from_slice(&src);
    }
    for i in 0usize..48 {
        let a = schedule.get(i).copied().unwrap_or(zero);
        let b = schedule.get(i+1).copied().unwrap_or(zero);
        let c = schedule.get(i+9).copied().unwrap_or(zero);
        let d = schedule.get(i+14).copied().unwrap_or(zero);
        if let Some(row) = schedule.get_mut(i+16) {
            *row = extend(a,b,c,d);
        }
    }
    // Store eight ready-to-compress word groups per block in round order.
    let mut ordered = [[zero; 8]; 8];
    for (i,(group, constants)) in schedule.chunks_exact(8).zip(SHA_K.chunks_exact(8)).enumerate() {
        for ((dst, word), k) in rows.iter_mut().zip(group).zip(constants) {
            *dst = *word + Batch::splat(*k);
        }
        for (block, words) in ordered.iter_mut().zip(transpose(rows)) {
            if let Some(dst) = block.get_mut(i) {
                *dst = words;
            }
        }
    }
    for block in ordered.iter() {
        let mut v = *state;
        for words in block.iter() {
            v = compress(v, words.to_array());
        }
        for (dst, word) in state.iter_mut().zip(v) {
            *dst = dst.wrapping_add(word);
        }
        v.fill(0);
        std::hint::black_box(&v);
    }
    rows.fill(zero);
    upper.fill(zero);
    ordered.fill([zero; 8]);
    schedule.fill(zero);
    std::hint::black_box((&schedule, &ordered, &rows, &upper));
}

const WIDE_K: [u64; 80] = [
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

fn wide_block(state: &mut [u64; 8], block: &[u8]) {
    let mut w = [0u64; 80];
    for (dst, src) in w.iter_mut().zip(block.chunks_exact(8)) {
        let mut bytes = [0u8; 8];
        bytes.copy_from_slice(src);
        *dst = u64::from_be_bytes(bytes);
    }
    // Generate the 64 remaining words from the preceding window of 16.
    for i in 0usize..64 {
        let x = w.get(i + 1).copied().unwrap_or(0);
        let y = w.get(i + 14).copied().unwrap_or(0);
        let s0 = x.rotate_right(1) ^ x.rotate_right(8) ^ (x >> 7);
        let s1 = y.rotate_right(19) ^ y.rotate_right(61) ^ (y >> 6);
        let sum = w.get(i).copied().unwrap_or(0).wrapping_add(s0)
            .wrapping_add(w.get(i + 9).copied().unwrap_or(0)).wrapping_add(s1);
        if let Some(slot) = w.get_mut(i + 16) {
            *slot = sum;
        }
    }
    let mut work = *state;
    for (k, word) in WIDE_K.iter().zip(w.iter()) {
        let [a, b, c, d, e, f, g, h] = work;
        let s1 = e.rotate_right(14) ^ e.rotate_right(18) ^ e.rotate_right(41);
        let choose = (e & f) ^ (!e & g);
        let t1 = h.wrapping_add(s1).wrapping_add(choose).wrapping_add(*k).wrapping_add(*word);
        let s0 = a.rotate_right(28) ^ a.rotate_right(34) ^ a.rotate_right(39);
        let majority = (a & b) ^ (a & c) ^ (b & c);
        let t2 = s0.wrapping_add(majority);
        work = [t1.wrapping_add(t2), a, b, c, d.wrapping_add(t1), e, f, g];
    }
    for (dst, value) in state.iter_mut().zip(work) {
        *dst = dst.wrapping_add(value);
    }
    w.fill(0);
    work.fill(0);
    std::hint::black_box((&w, &work));
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Hash {
    Sha256,
    Sha384,
    Sha512,
}

#[derive(Clone)]
pub struct Transcript {
    kind: Hash,
    short: [u32; 8],
    wide: [u64; 8],
    count: u128,
    tail: [u8; 128],
}

impl Drop for Transcript {
    fn drop(&mut self) {
        self.short.fill(0);
        self.wide.fill(0);
        wipe(&mut self.tail);
        std::hint::black_box((&self.short, &self.wide));
    }
}

impl Transcript {
    pub fn update(&mut self, mut bytes: &[u8]) {
        let block = self.kind.block();
        let used = self.count as usize % block;
        self.count = self.count.wrapping_add(bytes.len() as u128);
        if used != 0 {
            let take = (block - used).min(bytes.len());
            if let (Some(dst), Some(src)) = (self.tail.get_mut(used..used + take), bytes.get(..take)) {
                dst.copy_from_slice(src);
            }
            if used + take < block {
                return;
            }
            if block == 64 {
                sha_block(&mut self.short, &self.tail);
            } else {
                wide_block(&mut self.wide, &self.tail);
            }
            bytes = bytes.get(take..).unwrap_or_default();
        }
        if block == 64 && bytes.len() >= 512 {
            let mut batches = bytes.chunks_exact(512);
            for batch in batches.by_ref() {
                sha_batch(&mut self.short, batch);
            }
            bytes = batches.remainder();
        }
        let mut blocks = bytes.chunks_exact(block);
        for chunk in blocks.by_ref() {
            if block == 64 {
                sha_block(&mut self.short, chunk);
            } else {
                wide_block(&mut self.wide, chunk);
            }
        }
        let rest = blocks.remainder();
        if let Some(dst) = self.tail.get_mut(..rest.len()) {
            dst.copy_from_slice(rest);
        }
    }

    pub fn finish(mut self) -> Vec<u8> {
        let block = self.kind.block();
        let used = self.count as usize % block;
        let bits = self.count << 3;
        let pad = (2 * block - block / 8 - 1 - used) % block;
        self.update(&[128]);
        self.update([0; 128].get(..pad).unwrap_or_default());
        let mut result = Vec::with_capacity(self.kind.size());
        if block == 64 {
            self.update(&(bits as u64).to_be_bytes());
            for word in self.short {
                result.extend_from_slice(&word.to_be_bytes());
            }
        } else {
            self.update(&bits.to_be_bytes());
            for word in self.wide.iter().take(self.kind.size() / 8) {
                result.extend_from_slice(&word.to_be_bytes());
            }
        }
        result
    }
}

impl Hash {
    pub fn size(self) -> usize {
        match self {
            Hash::Sha256 => 32,
            Hash::Sha384 => 48,
            Hash::Sha512 => 64,
        }
    }

    fn block(self) -> usize {
        if self == Hash::Sha256 { 64 } else { 128 }
    }

    pub fn start(self) -> Transcript {
        Transcript {
            kind: self,
            short: [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
                0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
            ],
            wide: if self == Hash::Sha384 {
                [
                    0xcbbb9d5dc1059ed8, 0x629a292a367cd507, 0x9159015a3070dd17, 0x152fecd8f70e5939,
                    0x67332667ffc00b31, 0x8eb44a8768581511, 0xdb0c2e0d64f98fa7, 0x47b5481dbefa4fa4,
                ]
            } else {
                [
                    0x6a09e667f3bcc908, 0xbb67ae8584caa73b, 0x3c6ef372fe94f82b, 0xa54ff53a5f1d36f1,
                    0x510e527fade682d1, 0x9b05688c2b3e6c1f, 0x1f83d9abfb41bd6b, 0x5be0cd19137e2179,
                ]
            },
            count: 0,
            tail: [0; 128],
        }
    }

    pub fn digest(self, bytes: &[u8]) -> Vec<u8> {
        let mut hash = self.start();
        hash.update(bytes);
        hash.finish()
    }

    pub fn hmac(self, key: &[u8], data: &[u8]) -> Vec<u8> {
        self.mac(key, &[data])
    }

    pub(crate) fn mac(self, key: &[u8], parts: &[&[u8]]) -> Vec<u8> {
        let mut pad = [0x36u8; 128];
        let block = pad.get_mut(..self.block()).unwrap_or_default();
        let reduced = Secret(if key.len() > self.block() { self.digest(key) } else { Vec::new() });
        let bytes = if key.len() > self.block() { reduced.bytes() } else { key };
        for (dst, src) in block.iter_mut().zip(bytes) {
            *dst ^= *src;
        }
        let mut inner = self.start();
        inner.update(block);
        for part in parts {
            inner.update(part);
        }
        for byte in block.iter_mut() {
            *byte ^= 0x36 ^ 0x5c;
        }
        let mut outer = self.start();
        outer.update(block);
        wipe(block);
        let digest = Secret(inner.finish());
        outer.update(digest.bytes());
        outer.finish()
    }

    pub fn extract(self, salt: &[u8], ikm: &[u8]) -> Secret {
        Secret(self.hmac(salt, ikm))
    }

    /// RFC 5869 uses a one-byte block number, starting at one.
    pub fn expand(self, prk: &[u8], info: &[u8], len: usize) -> Option<Secret> {
        if prk.len() < self.size() || len > 255 * self.size() {
            return None;
        }
        let mut result = Vec::with_capacity(len);
        let mut prev = Secret(Vec::new());
        for i in 1..=(len + self.size() - 1) / self.size() {
            prev = Secret(self.mac(prk, &[prev.bytes(), info, &[i as u8]]));
            let take = (len - result.len()).min(self.size());
            result.extend_from_slice(prev.bytes().get(..take)?);
        }
        Some(Secret(result))
    }

    pub fn expand_label(self, key: &[u8], label: &[u8], context: &[u8], len: usize) -> Option<Secret> {
        if label.is_empty() || label.len() > 249 || context.len() > 255 || len > 65535 {
            return None;
        }
        let mut info = Vec::with_capacity(10 + label.len() + context.len());
        info.extend_from_slice(&(len as u16).to_be_bytes());
        info.push((6 + label.len()) as u8);
        info.extend_from_slice(b"tls13 ");
        info.extend_from_slice(label);
        info.push(context.len() as u8);
        info.extend_from_slice(context);
        self.expand(key, &info, len)
    }

    /// Takes an already hashed transcript, including Hash("") for no messages.
    pub fn derive_secret(self, key: &[u8], label: &[u8], digest: &[u8]) -> Option<Secret> {
        if digest.len() != self.size() {
            return None;
        }
        self.expand_label(key, label, digest, self.size())
    }
}

pub fn sha256(input: &[u8]) -> Vec<u8> {
    Hash::Sha256.digest(input)
}

pub fn hmac(key: &[u8], data: &[u8]) -> Vec<u8> {
    Hash::Sha256.hmac(key, data)
}

/// SCRAM's Hi() needs exactly one 32-byte block. Callers validate iterations >= 1.
pub fn pbkdf2(password: &[u8], salt: &[u8], iterations: u32) -> Vec<u8> {
    let mut u = Secret(Hash::Sha256.mac(password, &[salt, &1u32.to_be_bytes()]));
    let mut output = u.0.clone();
    for _ in 1..iterations {
        u = Secret(hmac(password, u.bytes()));
        for (dst, byte) in output.iter_mut().zip(u.bytes()) {
            *dst ^= *byte;
        }
    }
    output
}
