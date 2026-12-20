//! RFC 8439. Block zero supplies a fresh Poly1305 key for each record.
use super::{aead::block, words};

pub(super) struct ChaCha([u32; 8]);

impl Drop for ChaCha {
    fn drop(&mut self) {
        self.0.fill(0);
        std::hint::black_box(self);
    }
}

// One state word per vector, eight consecutive blocks across the lanes.
type Lanes = std::simd::Simd<u32, 8>;

fn quarter(mut a: Lanes, mut b: Lanes, mut c: Lanes, mut d: Lanes) -> (Lanes, Lanes, Lanes, Lanes) {
    a += b;
    d ^= a;
    d = (d << 16) | (d >> 16);
    c += d;
    b ^= c;
    b = (b << 12) | (b >> 20);
    a += b;
    d ^= a;
    d = (d << 8) | (d >> 24);
    c += d;
    b ^= c;
    b = (b << 7) | (b >> 25);
    (a, b, c, d)
}

fn rounds(input: [Lanes; 16]) -> [Lanes; 16] {
    let [a,b,c,d,e,f,g,h,i,j,k,l,m,n,o,p] = input;
    let (a,e,i,m) = quarter(a,e,i,m);
    let (b,f,j,n) = quarter(b,f,j,n);
    let (c,g,k,o) = quarter(c,g,k,o);
    let (d,h,l,p) = quarter(d,h,l,p);
    let (a,f,k,p) = quarter(a,f,k,p);
    let (b,g,l,m) = quarter(b,g,l,m);
    let (c,h,i,n) = quarter(c,h,i,n);
    let (d,e,j,o) = quarter(d,e,j,o);
    [a,b,c,d,e,f,g,h,i,j,k,l,m,n,o,p]
}

impl ChaCha {
    pub(super) fn new(key: &[u8]) -> Option<ChaCha> {
        if key.len() != 32 {
            return None;
        }
        let mut state = ChaCha([0; 8]);
        for (dst, src) in state.0.iter_mut().zip(words(key, true)) {
            *dst = src;
        }
        Some(state)
    }

    /// Unused lanes in the last group are discarded. Only emitted
    /// blocks count towards the RFC counter limit checked by Aead.
    fn stream(&self, nonce: &[u8; 12], counter: u32) -> [[u8; 64]; 8] {
        let [a,b,c,d,e,f,g,h] = self.0;
        let [i,j,k,..] = words(nonce, true);
        let mut start = [
            Lanes::splat(0x61707865), Lanes::splat(0x3320646e),
            Lanes::splat(0x79622d32), Lanes::splat(0x6b206574),
            Lanes::splat(a), Lanes::splat(b), Lanes::splat(c), Lanes::splat(d),
            Lanes::splat(e), Lanes::splat(f), Lanes::splat(g), Lanes::splat(h),
            Lanes::splat(counter) + Lanes::from_array([0,1,2,3,4,5,6,7]),
            Lanes::splat(i), Lanes::splat(j), Lanes::splat(k),
        ];
        let mut state = start;
        for _ in 0..10 {
            state = rounds(state);
        }
        let mut output = [[0; 64]; 8];
        for (i,(a,b)) in start.iter().zip(state.iter()).enumerate() {
            for (dst, word) in output.iter_mut().zip((*a + *b).to_array()) {
                if let Some(slot) = dst.get_mut(i * 4..i * 4 + 4) {
                    slot.copy_from_slice(&word.to_le_bytes());
                }
            }
        }
        start.fill(Lanes::splat(0));
        state.fill(Lanes::splat(0));
        std::hint::black_box((&start, &state));
        output
    }

    pub(super) fn xor(&self, nonce: &[u8; 12], data: &mut [u8]) {
        for (i, chunk) in data.chunks_mut(512).enumerate() {
            let counter = (i as u32).wrapping_shl(3).wrapping_add(1);
            let mut stream = self.stream(nonce, counter);
            for (dst, src) in chunk.chunks_mut(64).zip(stream.iter()) {
                for (a,b) in dst.iter_mut().zip(src.iter()) {
                    *a ^= *b;
                }
            }
            stream.fill([0; 64]);
            std::hint::black_box(&stream);
        }
    }

    pub(super) fn tag(&self, nonce: &[u8; 12], aad: &[u8], data: &[u8]) -> [u8; 16] {
        let mut key = self.stream(nonce, 0);
        let mut parts = key.first().map(|b| b.as_slice()).unwrap_or_default().chunks_exact(16);
        let r = u128::from_le_bytes(block(parts.next().unwrap_or_default()))
            & 0x0ffffffc0ffffffc0ffffffc0fffffff;
        let s = u128::from_le_bytes(block(parts.next().unwrap_or_default()));
        key.fill([0; 64]);
        std::hint::black_box(&key);
        let mut poly = Poly::new(r, s);
        for bytes in [aad, data] {
            for chunk in bytes.chunks(16) {
                poly.absorb(u128::from_le_bytes(block(chunk)));
            }
        }
        poly.absorb(aad.len() as u128 | ((data.len() as u128) << 64));
        poly.finish()
    }
}

// Radix 2^44 with a 42-bit high limb. Since 2^132 = 20 mod p,
// wraparound terms use pre-scaled key limbs.
struct Poly {
    r: [u64; 5],
    s: u128,
    acc: [u64; 3],
}

impl Drop for Poly {
    fn drop(&mut self) {
        self.r.fill(0);
        self.s = 0;
        self.acc.fill(0);
        std::hint::black_box(self);
    }
}

const MASK: u64 = (1u64 << 44) - 1;
const HIGH: u64 = (1u64 << 42) - 1;

fn mul(a: u64, b: u64) -> u128 {
    (a as u128).wrapping_mul(b as u128)
}

impl Poly {
    fn new(r: u128, s: u128) -> Poly {
        let a = r as u64 & MASK;
        let b = (r >> 44) as u64 & MASK;
        let c = (r >> 88) as u64;
        Poly { r: [a,b,c,b.wrapping_mul(20),c.wrapping_mul(20)], s, acc: [0; 3] }
    }

    /// The AEAD framing always supplies full zero-padded 16-byte blocks.
    /// Include bit 128 once per block. Each product sum fits in 96 bits.
    fn absorb(&mut self, word: u128) {
        let [a,b,c] = self.acc;
        let a = a.wrapping_add(word as u64 & MASK);
        let b = b.wrapping_add((word >> 44) as u64 & MASK);
        let c = c.wrapping_add((word >> 88) as u64 | (1 << 40));
        let [x,y,z,yy,zz] = self.r;
        let lo = mul(a,x).wrapping_add(mul(b,zz)).wrapping_add(mul(c,yy));
        let mid = mul(a,y).wrapping_add(mul(b,x)).wrapping_add(mul(c,zz)).wrapping_add(lo >> 44);
        let high = mul(a,z).wrapping_add(mul(b,y)).wrapping_add(mul(c,x)).wrapping_add(mid >> 44);
        let lo = (lo as u64 & MASK).wrapping_add(((high >> 42) as u64).wrapping_mul(5));
        self.acc = [lo & MASK, (mid as u64 & MASK).wrapping_add(lo >> 44), high as u64 & HIGH];
    }

    fn finish(&self) -> [u8; 16] {
        let [mut a,mut b,mut c] = self.acc;
        // The first pass propagates the lazy carry in b. A possible wrap
        // adds at most five to a, which the second pass normalizes.
        for _ in 0..2 {
            b = b.wrapping_add(a >> 44);
            c = c.wrapping_add(b >> 44);
            b &= MASK;
            a = (a & MASK).wrapping_add((c >> 42).wrapping_mul(5));
            c &= HIGH;
        }
        let x = a.wrapping_add(5);
        let y = b.wrapping_add(x >> 44);
        let z = c.wrapping_add(y >> 44);
        let mask = 0u128.wrapping_sub((z >> 42) as u128);
        let raw = a as u128 | ((b as u128) << 44) | ((c as u128) << 88);
        let reduced = raw.wrapping_add(5);
        ((raw & !mask) | (reduced & mask)).wrapping_add(self.s).to_le_bytes()
    }
}
