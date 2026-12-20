//! Four little-endian 64-bit limbs. Montgomery radix R = 2^256.
//! Used for P-256 coordinates and both scalar orders.
use super::wipe;

#[derive(Clone, Copy)]
pub(super) struct Num(pub u64, pub u64, pub u64, pub u64);

pub(super) const ZERO: Num = Num(0, 0, 0, 0);
pub(super) const ONE: Num = Num(1, 0, 0, 0);

pub(super) struct Ring {
    modulus: Num,
    pub one: Num,
    rr: Num,
    factor: u64,
}

// R mod m, R^2 mod m and -1/m mod 2^64.
pub(super) const L: Ring = Ring {
    modulus: Num(0x5812631a5cf5d3ed, 0x14def9dea2f79cd6, 0x0, 0x1000000000000000),
    one: Num(0xd6ec31748d98951d, 0xc6ef5bf4737dcf70, 0xfffffffffffffffe, 0xfffffffffffffff),
    rr: Num(0xa40611e3449c0f01, 0xd00e1ba768859347, 0xceec73d217f5be65, 0x399411b7c309a3d),
    factor: 0xd2b51da312547e1b,
};

// R mod m, R^2 mod m and -1/m mod 2^64.
pub(super) const P: Ring = Ring {
    modulus: Num(0xffffffffffffffff, 0xffffffff, 0x0, 0xffffffff00000001),
    one: Num(0x1, 0xffffffff00000000, 0xffffffffffffffff, 0xfffffffe),
    rr: Num(0x3, 0xfffffffbffffffff, 0xfffffffffffffffe, 0x4fffffffd),
    factor: 0x1,
};

// R mod m, R^2 mod m and -1/m mod 2^64.
pub(super) const N: Ring = Ring {
    modulus: Num(0xf3b9cac2fc632551, 0xbce6faada7179e84, 0xffffffffffffffff, 0xffffffff00000000),
    one: Num(0xc46353d039cdaaf, 0x4319055258e8617b, 0x0, 0xffffffff),
    rr: Num(0x83244c95be79eea2, 0x4699799c49bd6fa6, 0x2845b2392b6bec59, 0x66e12d94f3d95620),
    factor: 0xccd1c8aaee00bc4f,
};

fn adc(a: u64, b: u64, carry: u64) -> (u64, u64) {
    let v = (a as u128).wrapping_add(b as u128).wrapping_add(carry as u128);
    (v as u64, (v >> 64) as u64)
}

fn sbb(a: u64, b: u64, borrow: u64) -> (u64, u64) {
    let v = (a as u128).wrapping_sub(b as u128).wrapping_sub(borrow as u128);
    (v as u64, (v >> 127) as u64)
}

fn mac(a: u64, b: u64, c: u64, carry: u64) -> (u64, u64) {
    let v = (a as u128).wrapping_mul(b as u128)
        .wrapping_add(c as u128).wrapping_add(carry as u128);
    (v as u64, (v >> 64) as u64)
}

impl Num {
    pub fn read(bytes: &[u8], little: bool) -> Option<Num> {
        if bytes.len() != 32 {
            return None;
        }
        let mut buf = [0; 32];
        buf.copy_from_slice(bytes);
        if !little {
            buf.reverse();
        }
        let mut words = [0u64; 4];
        for (dst, src) in words.iter_mut().zip(buf.chunks_exact(8)) {
            let mut word = [0; 8];
            word.copy_from_slice(src);
            *dst = u64::from_le_bytes(word);
            wipe(&mut word);
        }
        wipe(&mut buf);
        let [a,b,c,d] = words;
        words.fill(0);
        std::hint::black_box(&words);
        Some(Num(a,b,c,d))
    }

    pub fn write(self, little: bool) -> [u8; 32] {
        let mut out = [0; 32];
        for (dst, word) in out.chunks_exact_mut(8).zip([self.0, self.1, self.2, self.3]) {
            dst.copy_from_slice(&word.to_le_bytes());
        }
        if !little {
            out.reverse();
        }
        out
    }

    pub fn bit(self, i: usize) -> u64 {
        let limb = match i >> 6 { 0 => self.0, 1 => self.1, 2 => self.2, _ => self.3 };
        (limb >> (i & 63)) & 1
    }

    /// The four teeth of the fixed-base comb are 64 bits apart.
    pub fn column(self, i: usize) -> u64 {
        let shift = i & 63;
        ((self.0 >> shift) & 1) | (((self.1 >> shift) & 1) << 1)
            | (((self.2 >> shift) & 1) << 2) | (((self.3 >> shift) & 1) << 3)
    }

    pub fn select(self, b: Num, bit: u64) -> Num {
        let mask = std::hint::black_box(0u64.wrapping_sub(bit));
        Num(self.0 ^ ((self.0 ^ b.0) & mask), self.1 ^ ((self.1 ^ b.1) & mask),
            self.2 ^ ((self.2 ^ b.2) & mask), self.3 ^ ((self.3 ^ b.3) & mask))
    }

    pub fn same(self, b: Num) -> u64 {
        let x = (self.0 ^ b.0) | (self.1 ^ b.1) | (self.2 ^ b.2) | (self.3 ^ b.3);
        ((x as u128).wrapping_sub(1) >> 127) as u64
    }

    fn plus(self, b: Num) -> (Num, u64) {
        let (w,c) = adc(self.0, b.0, 0);
        let (x,c) = adc(self.1, b.1, c);
        let (y,c) = adc(self.2, b.2, c);
        let (z,c) = adc(self.3, b.3, c);
        (Num(w,x,y,z), c)
    }

    pub fn minus(self, b: Num) -> (Num, u64) {
        let (w,c) = sbb(self.0, b.0, 0);
        let (x,c) = sbb(self.1, b.1, c);
        let (y,c) = sbb(self.2, b.2, c);
        let (z,c) = sbb(self.3, b.3, c);
        (Num(w,x,y,z), c)
    }

    pub fn clear(&mut self) {
        *self = ZERO;
        std::hint::black_box(self);
    }
}

impl Ring {
    pub fn canonical(&self, x: Num) -> u64 {
        x.minus(self.modulus).1
    }

    fn finish(&self, x: Num, top: u64) -> Num {
        let (diff, borrow) = x.minus(self.modulus);
        diff.select(x, borrow & (top ^ 1))
    }

    pub fn reduce(&self, x: Num) -> Num {
        self.finish(x, 0)
    }

    pub fn add(&self, a: Num, b: Num) -> Num {
        let (sum, carry) = a.plus(b);
        self.finish(sum, carry)
    }

    pub fn sub(&self, a: Num, b: Num) -> Num {
        let (diff, borrow) = a.minus(b);
        diff.plus(ZERO.select(self.modulus, borrow)).0
    }

    /// Coarsely integrated operand scanning. Each round accumulates one
    /// row and cancels the low word. Keep the 257th bit for final reduction.
    /// a < R, b < m, so the unreduced result is below 2m.
    pub fn mul(&self, a: Num, b: Num) -> Num {
        let m = self.modulus;
        let mut t = ZERO;
        let mut top = 0u64;
        for limb in [a.0, a.1, a.2, a.3] {
            let (w,c) = mac(limb, b.0, t.0, 0);
            let (x,c) = mac(limb, b.1, t.1, c);
            let (y,c) = mac(limb, b.2, t.2, c);
            let (z,c) = mac(limb, b.3, t.3, c);
            let (high, extra) = adc(top, c, 0);
            let (x,y,z,carry) = if self.factor == 1 {
                // P = [-1, 2^32-1, 0, 2^64-2^32+1]. The first
                // multiply-add is exactly w * 2^64.
                let (x,c) = mac(w, 0xffffffff, x, w);
                let (y,c) = adc(y, 0, c);
                let (z,c) = mac(w, 0xffffffff00000001, z, c);
                (x,y,z,c)
            } else {
                let v = w.wrapping_mul(self.factor);
                let (_,c) = mac(v, m.0, w, 0);
                let (x,c) = mac(v, m.1, x, c);
                let (y,c) = mac(v, m.2, y, c);
                let (z,c) = mac(v, m.3, z, c);
                (x,y,z,c)
            };
            let (h,c) = adc(high, carry, 0);
            top = extra.wrapping_add(c);
            t = Num(x,y,z,h);
        }
        self.finish(t, top)
    }

    pub fn enter(&self, x: Num) -> Num {
        self.mul(x, self.rr)
    }

    pub fn leave(&self, x: Num) -> Num {
        self.mul(x, ONE)
    }

    pub fn sq(&self, x: Num) -> Num {
        self.mul(x, x)
    }

    /// Fixed public exponent m-2. Table positions depend only on m.
    pub fn inv(&self, x: Num) -> Num {
        let exponent = self.modulus.minus(Num(2, 0, 0, 0)).0.write(false);
        let mut powers = [self.one; 16];
        let mut power = self.one;
        for dst in powers.iter_mut() {
            *dst = power;
            power = self.mul(power, x);
        }
        let mut acc = self.one;
        for byte in exponent {
            for digit in [byte >> 4, byte & 15] {
                acc = self.sq(self.sq(self.sq(self.sq(acc))));
                if digit != 0 {
                    acc = self.mul(acc, powers.get(digit as usize).copied().unwrap_or(self.one));
                }
            }
        }
        powers.fill(ZERO);
        std::hint::black_box(&powers);
        acc
    }
}
