//! Arithmetic modulo 2^255-19. Five radix-2^51 limbs, low limb first.
//! Sums and differences may be loose until the next product. All product
//! inputs stay below 8*2^51 per digit, so even 77 weighted terms fit u128.
use super::field::Num;

const MASK: u64 = (1u64 << 51) - 1;
pub(super) const ZERO: Fe = Fe([0; 5]);
pub(super) const ONE: Fe = Fe([1, 0, 0, 0, 0]);
const PRIME: Num = Num(0xffffffffffffffed, 0xffffffffffffffff, 0xffffffffffffffff, 0x7fffffffffffffff);

#[derive(Clone, Copy)]
pub(super) struct Fe(pub [u64; 5]);

fn product(a: u64, b: u64) -> u128 {
    (a as u128).wrapping_mul(b as u128)
}

fn carry(words: [u128; 5]) -> Fe {
    let [a,b,c,d,e] = words;
    let b = b.wrapping_add(a >> 51);
    let c = c.wrapping_add(b >> 51);
    let d = d.wrapping_add(c >> 51);
    let e = e.wrapping_add(d >> 51);
    let a = (a as u64 & MASK).wrapping_add(((e >> 51) as u64).wrapping_mul(19));
    let b = (b as u64 & MASK).wrapping_add(a >> 51);
    Fe([a & MASK, b, c as u64 & MASK, d as u64 & MASK, e as u64 & MASK])
}

impl Fe {
    pub fn from_num(x: Num) -> Fe {
        Fe([x.0 & MASK, ((x.0 >> 51) | (x.1 << 13)) & MASK,
            ((x.1 >> 38) | (x.2 << 26)) & MASK, ((x.2 >> 25) | (x.3 << 39)) & MASK,
            (x.3 >> 12) & MASK])
    }

    pub fn canonical(x: Num) -> u64 {
        x.minus(PRIME).1
    }

    pub fn num(self) -> Num {
        let [a,b,c,d,e] = self.0;
        let Fe([a,b,c,d,e]) = carry([a as u128,b as u128,c as u128,d as u128,e as u128]);
        let bcarry = b >> 51;
        let c = c.wrapping_add(bcarry);
        let d = d.wrapping_add(c >> 51);
        let e = e.wrapping_add(d >> 51);
        let raw = Num(a | ((b & MASK) << 51), ((b & MASK) >> 13) | ((c & MASK) << 38),
            ((c & MASK) >> 26) | ((d & MASK) << 25), ((d & MASK) >> 39) | (e << 12));
        let (reduced, borrow) = raw.minus(PRIME);
        reduced.select(raw, borrow)
    }

    pub fn same(self, other: Fe) -> u64 {
        self.num().same(other.num())
    }

    pub fn select(self, b: Fe, bit: u64) -> Fe {
        let mask = std::hint::black_box(0u64.wrapping_sub(bit));
        let [a,b0,c,d,e] = self.0;
        let [f,g,h,i,j] = b.0;
        Fe([a ^ ((a ^ f) & mask), b0 ^ ((b0 ^ g) & mask), c ^ ((c ^ h) & mask),
            d ^ ((d ^ i) & mask), e ^ ((e ^ j) & mask)])
    }

    pub fn add(self, rhs: Fe) -> Fe {
        let [a,b,c,d,e] = self.0;
        let [f,g,h,i,j] = rhs.0;
        Fe([a.wrapping_add(f), b.wrapping_add(g), c.wrapping_add(h),
            d.wrapping_add(i), e.wrapping_add(j)])
    }

    pub fn sub(self, rhs: Fe) -> Fe {
        let [a,b,c,d,e] = self.0;
        let [f,g,h,i,j] = rhs.0;
        const PAD: u64 = MASK << 2;
        Fe([a.wrapping_add(PAD - 72).wrapping_sub(f), b.wrapping_add(PAD).wrapping_sub(g),
            c.wrapping_add(PAD).wrapping_sub(h), d.wrapping_add(PAD).wrapping_sub(i),
            e.wrapping_add(PAD).wrapping_sub(j)])
    }

    pub fn mul(self, rhs: Fe) -> Fe {
        let [a,b,c,d,e] = self.0;
        let [f,g,h,i,j] = rhs.0;
        let g19 = g.wrapping_mul(19);
        let h19 = h.wrapping_mul(19);
        let i19 = i.wrapping_mul(19);
        let j19 = j.wrapping_mul(19);
        carry([
            product(a, f).wrapping_add(product(b, j19)).wrapping_add(product(c, i19))
                .wrapping_add(product(d, h19)).wrapping_add(product(e, g19)),
            product(a, g).wrapping_add(product(b, f)).wrapping_add(product(c, j19))
                .wrapping_add(product(d, i19)).wrapping_add(product(e, h19)),
            product(a, h).wrapping_add(product(b, g)).wrapping_add(product(c, f))
                .wrapping_add(product(d, j19)).wrapping_add(product(e, i19)),
            product(a, i).wrapping_add(product(b, h)).wrapping_add(product(c, g))
                .wrapping_add(product(d, f)).wrapping_add(product(e, j19)),
            product(a, j).wrapping_add(product(b, i)).wrapping_add(product(c, h))
                .wrapping_add(product(d, g)).wrapping_add(product(e, f)),
        ])
    }

    pub fn sq(self) -> Fe {
        let [a,b,c,d,e] = self.0;
        let d19 = d.wrapping_mul(19);
        let e19 = e.wrapping_mul(19);
        carry([
            product(a,a).wrapping_add(product(b << 1,e19)).wrapping_add(product(c << 1,d19)),
            product(a << 1,b).wrapping_add(product(c << 1,e19)).wrapping_add(product(d,d19)),
            product(a << 1,c).wrapping_add(product(b,b)).wrapping_add(product(d << 1,e19)),
            product(a << 1,d).wrapping_add(product(b << 1,c)).wrapping_add(product(e,e19)),
            product(a << 1,e).wrapping_add(product(b << 1,d)).wrapping_add(product(c,c)),
        ])
    }

    pub fn scale(self, factor: u64) -> Fe {
        let [a,b,c,d,e] = self.0;
        carry([product(a,factor), product(b,factor), product(c,factor),
            product(d,factor), product(e,factor)])
    }

    fn squares(mut self, count: usize) -> Fe {
        for _ in 0..count {
            self = self.sq();
        }
        self
    }

    /// Build x^(2^250-1) and x^11 for inversion and square root.
    fn chain(self) -> (Fe, Fe) {
        let x2 = self.sq();
        let x9 = x2.squares(2).mul(self);
        let x11 = x9.mul(x2);
        let a5 = x11.sq().mul(x9);
        let a10 = a5.squares(5).mul(a5);
        let a20 = a10.squares(10).mul(a10);
        let a40 = a20.squares(20).mul(a20);
        let a50 = a40.squares(10).mul(a10);
        let a100 = a50.squares(50).mul(a50);
        let a200 = a100.squares(100).mul(a100);
        (a200.squares(50).mul(a50), x11)
    }

    pub fn inv(self) -> Fe {
        let (a, x11) = self.chain();
        a.squares(5).mul(x11)
    }

    pub fn root(self) -> Fe {
        self.chain().0.squares(2).mul(self).mul(self)
    }

    pub fn clear(&mut self) {
        *self = ZERO;
        std::hint::black_box(self);
    }
}
