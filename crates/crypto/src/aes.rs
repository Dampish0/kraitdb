//! FIPS 197 forward transform. Each plane carries one bit from each
//! of 256 bytes across 16 blocks, eight blocks in each 128-bit half.
use super::aead::block;
use super::wipe;
use std::simd::ToBytes;

type Plane = std::simd::Simd<u32, 8>;
type State = [Plane; 8];

/// Transpose one stage of each 8x8 bit matrix in parallel.
fn exchange(x: Plane, y: Plane, mask: u32, shift: u32) -> (Plane, Plane) {
    let t = ((x >> shift) ^ y) & Plane::splat(mask);
    (x ^ (t << shift), y ^ t)
}

fn transpose([a,b,c,d,e,f,g,h]: State) -> State {
    let (a,b) = exchange(a,b,0x55555555,1);
    let (c,d) = exchange(c,d,0x55555555,1);
    let (e,f) = exchange(e,f,0x55555555,1);
    let (g,h) = exchange(g,h,0x55555555,1);
    let (a,c) = exchange(a,c,0x33333333,2);
    let (b,d) = exchange(b,d,0x33333333,2);
    let (e,g) = exchange(e,g,0x33333333,2);
    let (f,h) = exchange(f,h,0x33333333,2);
    let (a,e) = exchange(a,e,0x0f0f0f0f,4);
    let (b,f) = exchange(b,f,0x0f0f0f0f,4);
    let (c,g) = exchange(c,g,0x0f0f0f0f,4);
    let (d,h) = exchange(d,h,0x0f0f0f0f,4);
    [a,b,c,d,e,f,g,h]
}

/// Boyar-Peralta Boolean AES S-box circuit. x0 and s0 are the high bits.
/// The input and output plane order here is low bit first.
fn sub([x7,x6,x5,x4,x3,x2,x1,x0]: State) -> State {
    let y14 = x3 ^ x5;
    let y13 = x0 ^ x6;
    let y9 = x0 ^ x3;
    let y8 = x0 ^ x5;
    let t0 = x1 ^ x2;
    let y1 = t0 ^ x7;
    let y4 = y1 ^ x3;
    let y12 = y13 ^ y14;
    let y2 = y1 ^ x0;
    let y5 = y1 ^ x6;
    let y3 = y5 ^ y8;
    let t1 = x4 ^ y12;
    let y15 = t1 ^ x5;
    let y20 = t1 ^ x1;
    let y6 = y15 ^ x7;
    let y10 = y15 ^ t0;
    let y11 = y20 ^ y9;
    let y7 = x7 ^ y11;
    let y17 = y10 ^ y11;
    let y19 = y10 ^ y8;
    let y16 = t0 ^ y11;
    let y21 = y13 ^ y16;
    let y18 = x0 ^ y16;

    let t2 = y12 & y15;
    let t3 = y3 & y6;
    let t4 = t3 ^ t2;
    let t5 = y4 & x7;
    let t6 = t5 ^ t2;
    let t7 = y13 & y16;
    let t8 = y5 & y1;
    let t9 = t8 ^ t7;
    let t10 = y2 & y7;
    let t11 = t10 ^ t7;
    let t12 = y9 & y11;
    let t13 = y14 & y17;
    let t14 = t13 ^ t12;
    let t15 = y8 & y10;
    let t16 = t15 ^ t12;
    let t17 = t4 ^ t14;
    let t18 = t6 ^ t16;
    let t19 = t9 ^ t14;
    let t20 = t11 ^ t16;
    let t21 = t17 ^ y20;
    let t22 = t18 ^ y19;
    let t23 = t19 ^ y21;
    let t24 = t20 ^ y18;
    let t25 = t21 ^ t22;
    let t26 = t21 & t23;
    let t27 = t24 ^ t26;
    let t28 = t25 & t27;
    let t29 = t28 ^ t22;
    let t30 = t23 ^ t24;
    let t31 = t22 ^ t26;
    let t32 = t31 & t30;
    let t33 = t32 ^ t24;
    let t34 = t23 ^ t33;
    let t35 = t27 ^ t33;
    let t36 = t24 & t35;
    let t37 = t36 ^ t34;
    let t38 = t27 ^ t36;
    let t39 = t29 & t38;
    let t40 = t25 ^ t39;
    let t41 = t40 ^ t37;
    let t42 = t29 ^ t33;
    let t43 = t29 ^ t40;
    let t44 = t33 ^ t37;
    let t45 = t42 ^ t41;
    let z0 = t44 & y15;
    let z1 = t37 & y6;
    let z2 = t33 & x7;
    let z3 = t43 & y16;
    let z4 = t40 & y1;
    let z5 = t29 & y7;
    let z6 = t42 & y11;
    let z7 = t45 & y17;
    let z8 = t41 & y10;
    let z9 = t44 & y12;
    let z10 = t37 & y3;
    let z11 = t33 & y4;
    let z12 = t43 & y13;
    let z13 = t40 & y5;
    let z14 = t29 & y2;
    let z15 = t42 & y9;
    let z16 = t45 & y14;
    let z17 = t41 & y8;

    let t46 = z15 ^ z16;
    let t47 = z10 ^ z11;
    let t48 = z5 ^ z13;
    let t49 = z9 ^ z10;
    let t50 = z2 ^ z12;
    let t51 = z2 ^ z5;
    let t52 = z7 ^ z8;
    let t53 = z0 ^ z3;
    let t54 = z6 ^ z7;
    let t55 = z16 ^ z17;
    let t56 = z12 ^ t48;
    let t57 = t50 ^ t53;
    let t58 = z4 ^ t46;
    let t59 = z3 ^ t54;
    let t60 = t46 ^ t57;
    let t61 = z14 ^ t57;
    let t62 = t52 ^ t58;
    let t63 = t49 ^ t58;
    let t64 = z4 ^ t59;
    let t65 = t61 ^ t62;
    let t66 = z1 ^ t63;
    let s0 = t59 ^ t63;
    let s6 = t56 ^ !t62;
    let s7 = t48 ^ !t60;
    let t67 = t64 ^ t65;
    let s3 = t53 ^ t66;
    let s4 = t51 ^ t66;
    let s5 = t47 ^ t65;
    let s1 = t64 ^ !s3;
    let s2 = t55 ^ !t67;
    [s7,s6,s5,s4,s3,s2,s1,s0]
}

fn rows(x: Plane) -> Plane {
    Plane::from_le_bytes(x.to_le_bytes().swizzle([
        0,5,10,15,4,9,14,3,8,13,2,7,12,1,6,11,
        16,21,26,31,20,25,30,19,24,29,18,23,28,17,22,27,
    ]))
}

fn mix(mut state: State) -> State {
    let mut pairs = [Plane::splat(0); 8];
    for (x, p) in state.iter_mut().zip(pairs.iter_mut()) {
        *p = *x ^ Plane::from_le_bytes(x.to_le_bytes().swizzle([
            1,2,3,0,5,6,7,4,9,10,11,8,13,14,15,12,
            17,18,19,16,21,22,23,20,25,26,27,24,29,30,31,28,
        ]));
        *x ^= *p ^ (*p >> 16) ^ (*p << 16);
    }
    // Multiply the adjacent-row differences by x modulo x^8+x^4+x^3+x+1.
    let [a,b,c,d,e,f,g,h] = pairs;
    let doubled = [h,a^h,b,c^h,d^h,e,f,g];
    for (x, y) in state.iter_mut().zip(doubled) {
        *x ^= y;
    }
    state
}

fn subword(x: u32) -> u32 {
    let planes = transpose([Plane::splat(x); 8]);
    let [p,..] = transpose(sub(planes));
    let [out,..] = p.to_array();
    out
}

fn pair(a: u128, b: u128) -> Plane {
    Plane::from_array([a as u32,(a >> 32) as u32,(a >> 64) as u32,(a >> 96) as u32,
        b as u32,(b >> 32) as u32,(b >> 64) as u32,(b >> 96) as u32])
}

fn join(a: u32, b: u32, c: u32, d: u32) -> u128 {
    a as u128 | ((b as u128) << 32) | ((c as u128) << 64) | ((d as u128) << 96)
}

// Pack every fourth bit at the low end of its nibble. A product
// has at most 15 terms per nibble after removing a's bottom nibble.
const SPARSE: u64 = 0x1111111111111111;
const PARITY: u128 = 0x11111111111111111111111111111111;

fn spread(x: u64) -> [u64; 4] {
    [x & SPARSE, (x >> 1) & SPARSE, (x >> 2) & SPARSE, (x >> 3) & SPARSE]
}

fn parity(x: u64, y: u64) -> u128 {
    (x as u128).wrapping_mul(y as u128) & PARITY
}

/// Precompute the constant factors of both Karatsuba splits.
#[derive(Clone, Copy)]
struct Factor {
    value: u64,
    terms: [[u64; 3]; 3],
}

impl Factor {
    fn new(value: u64) -> Factor {
        let [a,b,c,d] = spread(value);
        Factor {
            value,
            terms: [[a,b,a^b], [c,d,c^d], [a^c,b^d,a^b^c^d]],
        }
    }

    fn clmul(&self, x: u64) -> u128 {
        let [a,b,c,d] = spread(x & !15);
        let [p,q,r] = self.terms;
        let lo = pair_product(a,b,p);
        let hi = pair_product(c,d,q);
        let cross = pair_product(a ^ c,b ^ d,r) ^ lo ^ hi;
        let mut out = lo ^ (cross << 2) ^ (hi << 4);
        for bit in 0..4 {
            out ^= ((self.value as u128) << bit) & 0u128.wrapping_sub(((x >> bit) & 1) as u128);
        }
        out
    }
}

fn pair_product(a: u64, b: u64, [c,d,e]: [u64; 3]) -> u128 {
    let lo = parity(a,c);
    let hi = parity(b,d);
    let cross = parity(a ^ b,e) ^ lo ^ hi;
    lo ^ (cross << 1) ^ (hi << 2)
}

#[derive(Clone, Copy)]
struct Multiplier(Factor, Factor, Factor);

impl Multiplier {
    fn new(h: u128) -> Multiplier {
        let a = h as u64;
        let b = (h >> 64) as u64;
        Multiplier(Factor::new(a), Factor::new(b), Factor::new(a ^ b))
    }

    fn accumulate(&self, x: u128, sum: &mut [u128; 3]) {
        let a = x as u64;
        let b = (x >> 64) as u64;
        let [lo, hi, mid] = sum;
        *lo ^= self.0.clmul(a);
        *hi ^= self.1.clmul(b);
        *mid ^= self.2.clmul(a ^ b);
    }

    fn mul(&self, x: u128) -> u128 {
        let mut sum = [0; 3];
        self.accumulate(x, &mut sum);
        fold(sum)
    }
}

/// Leave blocks in GCM wire bit order. In this reflected representation
/// the reciprocal polynomial is x^128 + x^127 + x^126 + x^121 + 1.
/// Each product divides by x^128 in two 64-bit Montgomery steps. Adjust
/// the key by x once at setup for the reflection about bit 127.
fn fold([lo,hi,mid]: [u128; 3]) -> u128 {
    let cross = mid ^ lo ^ hi;
    let a = lo as u64;
    let b = ((lo >> 64) as u64) ^ (cross as u64) ^ (a << 63) ^ (a << 62) ^ (a << 57);
    let cancel = a as u128 | ((b as u128) << 64);
    hi ^ (cross >> 64) ^ cancel ^ (cancel >> 1) ^ (cancel >> 2) ^ (cancel >> 7)
}

fn coefficient(bytes: &[u8]) -> u128 {
    let mut word = [0; 16];
    if bytes.len() == 16 {
        word.copy_from_slice(bytes);
    } else {
        word = block(bytes);
    }
    u128::from_be_bytes(word)
}

pub(super) struct Aes {
    keys: [State; 15],
    rounds: usize,
    powers: [Multiplier; 4],
}

impl Drop for Aes {
    fn drop(&mut self) {
        self.keys.fill([Plane::splat(0); 8]);
        self.powers.fill(Multiplier::new(0));
        std::hint::black_box(self);
    }
}

impl Aes {
    pub(super) fn new(key: &[u8]) -> Option<Aes> {
        if key.len() != 16 && key.len() != 32 {
            return None;
        }
        let nk = key.len() / 4;
        let mut aes = Aes { keys: [[Plane::splat(0); 8]; 15], rounds: nk + 6,
            powers: [Multiplier::new(0); 4] };
        let mut ring = [0u32; 8];
        let mut rc = 1u32;
        let mut round = 0u128;
        let mut last = 0u32;
        for i in 0..4 * (aes.rounds + 1) {
            let slot = ring.get_mut(i % nk)?;
            if i < nk {
                let mut bytes = [0u8; 4];
                bytes.copy_from_slice(key.get(i * 4..i * 4 + 4)?);
                *slot = u32::from_le_bytes(bytes);
                wipe(&mut bytes);
            } else {
                if i % nk == 0 {
                    last = subword(last.rotate_right(8)) ^ rc;
                    rc = ((rc << 1) & 255) ^ (0x1b & 0u32.wrapping_sub(rc >> 7));
                } else if nk == 8 && i % nk == 4 {
                    last = subword(last);
                }
                *slot ^= last;
            }
            last = *slot;
            round |= (last as u128) << (32 * (i % 4));
            if i % 4 == 3 {
                *aes.keys.get_mut(i / 4)? = transpose([pair(round, round); 8]);
                round = 0;
            }
        }
        ring.fill(0);
        std::hint::black_box(&ring);
        let h = coefficient(&aes.first(&[0; 12], 0));
        let h = (h << 1) ^ (0xc2000000000000000000000000000001 & 0u128.wrapping_sub(h >> 127));
        let base = Multiplier::new(h);
        let mut power = h;
        for dst in aes.powers.iter_mut().rev() {
            *dst = Multiplier::new(power);
            power = base.mul(power);
        }
        Some(aes)
    }

    fn stream(&self, nonce: &[u8; 12], counter: u32) -> State {
        let n = u128::from_le_bytes(block(nonce));
        let mut state = [Plane::splat(0); 8];
        for (i,dst) in state.iter_mut().enumerate() {
            let a = counter.wrapping_add((i as u32) << 1);
            let b = a.wrapping_add(1);
            *dst = pair(n | ((a.swap_bytes() as u128) << 96), n | ((b.swap_bytes() as u128) << 96));
        }
        state = transpose(state);
        for (i,key) in self.keys.iter().take(self.rounds + 1).enumerate() {
            if i != 0 {
                state = sub(state);
                for x in state.iter_mut() {
                    *x = rows(*x);
                }
                if i != self.rounds {
                    state = mix(state);
                }
            }
            for (dst, k) in state.iter_mut().zip(key.iter()) {
                *dst ^= *k;
            }
        }
        transpose(state)
    }

    fn first(&self, nonce: &[u8; 12], counter: u32) -> [u8; 16] {
        let mut stream = self.stream(nonce, counter);
        let [first,..] = stream;
        let [a,b,c,d,..] = first.to_array();
        stream.fill(Plane::splat(0));
        std::hint::black_box(&stream);
        join(a,b,c,d).to_le_bytes()
    }

    pub(super) fn xor(&self, nonce: &[u8; 12], data: &mut [u8]) {
        for (i, chunk) in data.chunks_mut(256).enumerate() {
            let mut stream = self.stream(nonce, ((i as u32) << 4).wrapping_add(2));
            for (dst, lanes) in chunk.chunks_mut(32).zip(stream.iter()) {
                let key = lanes.to_le_bytes();
                if dst.len() == 32 {
                    let bytes = std::simd::Simd::<u8, 32>::from_slice(dst);
                    (bytes ^ key).copy_to_slice(dst);
                } else {
                    for (byte, mask) in dst.iter_mut().zip(key.to_array()) {
                        *byte ^= mask;
                    }
                }
            }
            stream.fill(Plane::splat(0));
            std::hint::black_box(&stream);
        }
    }

    pub(super) fn tag(&self, nonce: &[u8; 12], aad: &[u8], data: &[u8]) -> [u8; 16] {
        let mut acc = 0u128;
        let [_,_,_,base] = &self.powers;
        for bytes in [aad, data] {
            // Four Horner steps together, with one final field reduction.
            let mut groups = bytes.chunks_exact(64);
            for group in groups.by_ref() {
                let mut sum = [0u128; 3];
                for (key, chunk) in self.powers.iter().zip(group.chunks_exact(16)) {
                    key.accumulate(acc ^ coefficient(chunk), &mut sum);
                    acc = 0;
                }
                acc = fold(sum);
            }
            for chunk in groups.remainder().chunks(16) {
                acc = base.mul(acc ^ coefficient(chunk));
            }
        }
        let lengths = ((aad.len() as u128) << 67) | ((data.len() as u128) << 3);
        let mut pad = self.first(nonce, 1);
        let hash = base.mul(acc ^ lengths);
        let tag = hash ^ u128::from_be_bytes(pad);
        wipe(&mut pad);
        tag.to_be_bytes()
    }
}
