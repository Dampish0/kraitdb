//! RFC 7748 Montgomery ladder and RFC 8032 pure Ed25519.
use super::field::{Num, L, ONE};
use super::fe::{Fe, ZERO, ONE as UNIT};
use super::{Hash, Secret, equal, wipe};

fn clamp(key: &[u8]) -> Option<Num> {
    let mut k = Num::read(key, true)?;
    k.0 &= !7;
    k.3 = (k.3 & 0x7fffffffffffffff) | (1u64 << 62);
    Some(k)
}

fn swap(a: &mut Fe, b: &mut Fe, bit: u64) {
    let mask = std::hint::black_box(0u64.wrapping_sub(bit));
    for (x,y) in a.0.iter_mut().zip(b.0.iter_mut()) {
        let diff = (*x ^ *y) & mask;
        *x ^= diff;
        *y ^= diff;
    }
}

/// RFC 7748 ignores the high bit and permits unreduced u.
pub fn x25519(key: &[u8], peer: &[u8]) -> Option<Secret> {
    let x = Fe::from_num(Num::read(peer, true)?);
    let mut k = clamp(key)?;
    let (mut x2, mut z2, mut x3, mut z3) = (UNIT, ZERO, x, UNIT);
    let mut prev = 0;
    for i in (0..255).rev() {
        let bit = k.bit(i);
        swap(&mut x2, &mut x3, prev ^ bit);
        swap(&mut z2, &mut z3, prev ^ bit);
        prev = bit;
        let a = x2.add(z2);
        let aa = a.sq();
        let b = x2.sub(z2);
        let bb = b.sq();
        let e = aa.sub(bb);
        let da = x3.sub(z3).mul(a);
        let cb = x3.add(z3).mul(b);
        x3 = da.add(cb).sq();
        z3 = x.mul(da.sub(cb).sq());
        x2 = aa.mul(bb);
        z2 = e.mul(aa.add(e.scale(121665)));
    }
    // Clamping fixes the last bit to zero.
    let mut bytes = x2.mul(z2.inv()).num().write(true);
    k.clear();
    x2.clear();
    x3.clear();
    z2.clear();
    z3.clear();
    let out = Secret(bytes.to_vec());
    wipe(&mut bytes);
    if equal(out.bytes(), &[0; 32]) { None } else { Some(out) }
}

pub fn x25519_public(key: &[u8]) -> Option<[u8; 32]> {
    let share = x25519(key, &Num(9, 0, 0, 0).write(true))?;
    let mut bytes = [0; 32];
    bytes.copy_from_slice(share.bytes());
    Some(bytes)
}


// Edwards d = -121665/121666, sqrt(-1), and prime subgroup order.
const D: Fe = Fe([0x34dca135978a3, 0x1a8283b156ebd, 0x5e7a26001c029, 0x739c663a03cbb, 0x52036cee2b6ff]);
const I: Fe = Fe([0x61b274a0ea0b0, 0xd5a5fc8f189d, 0x7ef5e9cbd0c60, 0x78595a6804c9e, 0x2b8324804fc1d]);
const ORDER: Num = Num(0x5812631a5cf5d3ed, 0x14def9dea2f79cd6, 0x0, 0x1000000000000000);

#[derive(Clone, Copy)]
struct Point {
    x: Fe,
    y: Fe,
    z: Fe,
    t: Fe,
}

const ID: Point = Point { x: ZERO, y: UNIT, z: UNIT, t: ZERO };

impl Point {
    fn complete(a: Fe, b: Fe, c: Fe, d: Fe) -> Point {
        let e = b.sub(a);
        let f = d.sub(c);
        let g = d.add(c);
        let h = b.add(a);
        Point { x: e.mul(f), y: g.mul(h), z: f.mul(g), t: e.mul(h) }
    }

    fn add(self, b: Point) -> Point {
        let a1 = self.y.sub(self.x).mul(b.y.sub(b.x));
        let b1 = self.y.add(self.x).mul(b.y.add(b.x));
        let c = self.t.mul(b.t).mul(D.add(D));
        let zz = self.z.mul(b.z);
        Point::complete(a1, b1, c, zz.add(zz))
    }

    /// Extended Edwards doubling, a=-1. Choose signs so each subtraction
    /// starts with tight inputs or a sum of two tight inputs.
    fn double(self) -> Point {
        let xx = self.x.sq();
        let yy = self.y.sq();
        let zz = self.z.sq();
        let h = xx.add(yy);
        let e = h.sub(self.x.add(self.y).sq());
        let g = xx.sub(yy);
        let f = g.add(zz.add(zz));
        Point { x: e.mul(f), y: g.mul(h), z: f.mul(g), t: e.mul(h) }
    }

    /// Only used by verification on a public key and public challenge.
    fn public_times(self, k: Num) -> Point {
        let mut r = ID;
        for i in (0..256).rev() {
            r = r.double();
            if k.bit(i) != 0 {
                r = r.add(self);
            }
        }
        r
    }

    fn encode(self) -> [u8; 32] {
        let iz = self.z.inv();
        let x = self.x.mul(iz).num();
        let mut y = self.y.mul(iz).num();
        y.3 |= (x.0 & 1) << 63;
        y.write(true)
    }

    fn decode(bytes: &[u8]) -> Option<Point> {
        let mut raw = Num::read(bytes, true)?;
        let sign = raw.bit(255);
        raw.3 &= 0x7fffffffffffffff;
        if Fe::canonical(raw) == 0 {
            return None;
        }
        let y = Fe::from_num(raw);
        let yy = y.sq();
        let den = D.mul(yy).add(UNIT);
        let xx = yy.sub(UNIT).mul(den.inv());
        let mut x = xx.root();
        if x.sq().same(xx) == 0 {
            x = x.mul(I);
        }
        if x.sq().same(xx) == 0 || (x.same(ZERO) == 1 && sign == 1) {
            return None;
        }
        if x.num().bit(0) != sign {
            x = Fe::from_num(ZERO.sub(x).num());
        }
        Some(Point { x, y, z: UNIT, t: x.mul(y) })
    }
}

/// Entry j-1 contains (Y-X, Y+X, 2dXY) for the sum of [2^(64i)]B
/// over the set bits i in j. Digit zero selects the identity.
const COMB: [(Fe, Fe, Fe); 15] = [
    (Fe([0x3905d740913e, 0xba2817d673a2, 0x23e2827f4e67c, 0x133d2e0c21a34, 0x44fd2f9298f81]),
     Fe([0x493c6f58c3b85, 0xdf7181c325f7, 0xf50b0b3e4cb7, 0x5329385a44c32, 0x7cf9d3a33d4b]),
     Fe([0x11205877aaa68, 0x479955893d579, 0x50d66309b67a0, 0x2d42d0dbee5ee, 0x6f117b689f0c6])),
    (Fe([0x38ec78df6b0fe, 0x13caebea36a22, 0x5ebc6e54e5f6a, 0x32804903d0eb8, 0x2102fdba2b20d]),
     Fe([0x265e777d1f515, 0xf1f54c1e39a5, 0x2f01b95522646, 0x4fdd8db9dde6d, 0x654878cba97cc]),
     Fe([0x6e405055ce6a1, 0x5024a35a532d3, 0x1f69054daf29d, 0x15d1d0d7a8bd5, 0xad725db29ecb])),
    (Fe([0x5b8b69c8462a4, 0xacfa639af96e, 0x4d0bd8b761bf, 0x797e68cb97644, 0x975b5970fc12]),
     Fe([0x5c585601e59e8, 0x56cc901cc000a, 0x11791321e4cd0, 0x7959f0a55687f, 0x26ead8e64813c]),
     Fe([0x72303da5ba743, 0x2a5e374dcc79, 0x1cd9f6812fe76, 0x2f5199bc86855, 0x534670479df6c])),
    (Fe([0x27562eb3dbe47, 0x291d7b4170be7, 0x5d1ca67dfa8e1, 0x2a88061f298a2, 0x1304e9e71627d]),
     Fe([0x304bfacad8ea2, 0x502917d108b07, 0x43176ca6dd0f, 0x5d5158f2c1d84, 0x2b5449e58eb3b]),
     Fe([0x14d26adc9cfe, 0x7f1691ba16f13, 0x5e71828f06eac, 0x349ed07f0fffc, 0x4468de2d7c2dd])),
    (Fe([0x22d3b13a339ee, 0x20d9b12a5252a, 0x3d3c3c6154895, 0x2176ff51d6a56, 0x49d76bba79427]),
     Fe([0x278de3bc6748, 0x41a1641dee423, 0x1eec6639c7ff5, 0x6a6faa8df28e3, 0x26a13664d0543]),
     Fe([0x242338d56e61d, 0xd86a2533429f, 0x6b6c6146474e5, 0x6e1123eabb6d3, 0x4e1fafe3a8fce])),
    (Fe([0xe8769c12701c, 0x14073876bffc0, 0xbac6e577370, 0x18660b4a2a586, 0x727021d35f875]),
     Fe([0x7053d236a044c, 0x62771b0fc62bc, 0x486a0a0f376f2, 0x5d228ccb06969, 0x4e559a0f0fc5b]),
     Fe([0x1040727df241e, 0x5565201a6d4ae, 0x29a6b7b7d17be, 0xeff376dae30, 0x64fcb73007bbc])),
    (Fe([0x3cbb43898dc04, 0x64860f6e4f27e, 0xd260741e47fe, 0x7b6ebdec04b67, 0xb598b8e8b849]),
     Fe([0x758cc6fd390ca, 0x6a2e3531f871d, 0x10b597fbde195, 0x377c4285bc7e2, 0x6f34c66d6fd08]),
     Fe([0x7c18a0cc2f689, 0xf6a539c54239, 0x2d6502044518, 0x364054de02360, 0x412128b0b1ac6])),
    (Fe([0x2014385675a6, 0x6155fb53d1def, 0x37ea32e89927c, 0x59a668f5a82e, 0x46115aba1d4dc]),
     Fe([0x5cc9dc80c1ac0, 0x683671486d4cd, 0x76f5f1a5e8173, 0x6d5d3f5f9df4a, 0x7da0b8f68d7e7]),
     Fe([0x71953c3b5da76, 0x6642233d37a81, 0x2c9658076b1bd, 0x5a581e63010ff, 0x5a5f887e83674])),
    (Fe([0x366d1fd41f184, 0x22039fc23dfde, 0x5429d362da528, 0xdd259cf0af00, 0x4013f03d6ad35]),
     Fe([0x560180ca2c1f4, 0x3798d1be80151, 0xbd3a66057ac3, 0x2e06bf33d23dc, 0x45a02890607f1]),
     Fe([0x282dc6ee065cc, 0x7a4495cc8d7a0, 0x2f3a1d0dae653, 0x727a9a74d6c7f, 0x482255c1d9f06])),
    (Fe([0x6114aa3e5638c, 0x525389e41a25b, 0x62c4e8ee8a92a, 0x4a22b58694ebd, 0x6bb91a497b9b7]),
     Fe([0x3eacf71cef800, 0x99515fd76780, 0xa711de40d9d5, 0x2311c1ff51435, 0x4e8593b0bc655]),
     Fe([0x1e646c5e7d206, 0x1b24c7888a549, 0x6ad4a7ac4fbe7, 0x1cda855b67476, 0x20cf7d79b0ebe])),
    (Fe([0x4939df0fe7dca, 0x1f9752a39cfb6, 0x5f87477d43ae4, 0x34e84c5f30e1a, 0x235623788994]),
     Fe([0x28f4e8ae75c48, 0x22880016c197a, 0x2f085c0f3780a, 0x4431b9ddce44c, 0x7c1188539f570]),
     Fe([0x6effae15a4c03, 0x2878ef1c0a41e, 0x267799cbd1c2a, 0x241bcfa8501fe, 0x38d20188d1061])),
    (Fe([0x147f2c7073217, 0x33e75fa419ed8, 0x107e00b1946e4, 0x39f12c7edfeb8, 0x173c4fa94f450]),
     Fe([0x11ad0e6315df, 0xbc55d652047d, 0x57561b02d9434, 0x6f75bdd07acd3, 0x43eedd45e1f4]),
     Fe([0x1ea60928df9c4, 0xc66e6ac5a7ae, 0x2554ac96df9e0, 0x2396cd828a651, 0x1e2a7024993cc])),
    (Fe([0x509b93509fba4, 0x6c0ac636ea620, 0x100721c3636cd, 0x3b9cbef665d29, 0x44649f411b2e]),
     Fe([0x20fbcd45c811f, 0x7b25d81006c03, 0x74901fc92def1, 0x593506573158b, 0x5fcb43ee06225]),
     Fe([0x524ad9598215f, 0x4d986cc518181, 0x5b73a86dfe40, 0x2c799c717aab8, 0xc8a1bfa5cc0e])),
    (Fe([0x256b48b2801c0, 0x5878801f88f3a, 0x4cee905fa7efa, 0x56553a8d58ea3, 0x9de2bf5dd418]),
     Fe([0x703b5681d104c, 0x3224c7968b1bc, 0x395b18cf4bde9, 0x3655738860b8e, 0x6b857c7efcc3e]),
     Fe([0x10ff3eff0687f, 0x69e3c6f74477e, 0x5980d357aeba8, 0x165724f30930e, 0x5b466e2ac3b24])),
    (Fe([0xcb4bdc7ef83c, 0x74bf27844d455, 0x1938e965ad71b, 0x797ea75f58d83, 0x409b4adce5c6c]),
     Fe([0x6eb6747fbb842, 0x6ac102351626f, 0x7e32269e77d71, 0x7e12d15d3b7b8, 0x9952a563bc8f]),
     Fe([0x53db9834350c4, 0xb4bea0b6889a, 0x527fcbe24a64c, 0x6b27d917d512c, 0x69b968a704657])),
];

fn fixed(k: Num) -> Point {
    let mut r = ID;
    for i in (0..64).rev() {
        r = r.double();
        let digit = k.column(i);
        let (mut u, mut v, mut w) = (UNIT, UNIT, ZERO);
        for (j, &(x,y,z)) in COMB.iter().enumerate() {
            let bit = (digit ^ (j as u64 + 1)).wrapping_sub(1) >> 63;
            u = u.select(x, bit);
            v = v.select(y, bit);
            w = w.select(z, bit);
        }
        r = Point::complete(r.y.sub(r.x).mul(u), r.y.add(r.x).mul(v), r.t.mul(w), r.z.add(r.z));
    }
    r
}

/// Reduce low + high * R, where R is the Montgomery radix.
fn scalar(bytes: &[u8]) -> Num {
    let mut it = bytes.chunks_exact(32);
    let lo = Num::read(it.next().unwrap_or_default(), true).unwrap_or(super::field::ZERO);
    let hi = Num::read(it.next().unwrap_or_default(), true).unwrap_or(super::field::ZERO);
    L.add(L.leave(L.enter(lo)), L.enter(hi))
}

fn challenge(r: &[u8], public: &[u8], msg: &[u8]) -> Num {
    let mut h = Hash::Sha512.start();
    h.update(r);
    h.update(public);
    h.update(msg);
    scalar(&h.finish())
}

fn expand(seed: &[u8]) -> Option<(Num, Secret)> {
    if seed.len() != 32 {
        return None;
    }
    let h = Secret(Hash::Sha512.digest(seed));
    Some((clamp(h.bytes().get(..32)?)?, h))
}

pub fn ed25519_public(seed: &[u8]) -> Option<[u8; 32]> {
    let (mut a, _) = expand(seed)?;
    let public = fixed(a).encode();
    a.clear();
    Some(public)
}

pub fn ed25519_sign(seed: &[u8], msg: &[u8]) -> Option<Vec<u8>> {
    let (mut a, h) = expand(seed)?;
    let public = fixed(a).encode();
    let mut nonce = Hash::Sha512.start();
    nonce.update(h.bytes().get(32..)?);
    nonce.update(msg);
    let wide = Secret(nonce.finish());
    let mut r = scalar(wide.bytes());
    let encoded = fixed(r).encode();
    let k = challenge(&encoded, &public, msg);
    let mut buf = a.write(true);
    let mut reduced = scalar(&buf);
    let s = L.add(r, L.mul(L.enter(k), reduced));
    wipe(&mut buf);
    reduced.clear();
    a.clear();
    r.clear();
    let mut sig = encoded.to_vec();
    sig.extend_from_slice(&s.write(true));
    Some(sig)
}

fn verify(public: &[u8], msg: &[u8], sig: &[u8]) -> Option<bool> {
    let r = sig.get(..32)?;
    let s = Num::read(sig.get(32..)?, true)?;
    let a = Point::decode(public)?;
    let identity = ONE.write(true);
    if L.canonical(s) == 0 || public == identity || r == identity || a.public_times(ORDER).encode() != identity {
        return None;
    }
    // Comparing canonical [s]B - [k]A directly also enforces a canonical,
    // prime-subgroup R without accepting cofactor multiples.
    let neg = Point { x: ZERO.sub(a.x).mul(UNIT), t: ZERO.sub(a.t).mul(UNIT), ..a };
    let k = challenge(r, public, msg);
    Some(fixed(s).add(neg.public_times(k)).encode() == r)
}

pub fn ed25519_verify(public: &[u8], msg: &[u8], sig: &[u8]) -> bool {
    verify(public, msg, sig).unwrap_or(false)
}
