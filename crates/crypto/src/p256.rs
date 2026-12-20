//! secp256r1. Jacobian coordinates, a = -3, cofactor one.
use super::{der, field::{Num, P, N, ZERO, ONE}, Hash, Secret, sha256, wipe};

const B: Num = Num(0xd89cdf6229c4bddf, 0xacf005cd78843090, 0xe5a220abf7212ed6, 0xdc30061d04874834);

#[derive(Clone, Copy)]
struct Point {
    x: Num,
    y: Num,
    z: Num,
}

const ID: Point = Point { x: ZERO, y: ZERO, z: ZERO };

/// Affine Montgomery coordinates. Entry j-1 is the sum of [2^(64i)]G
/// for all set bits i in j. Visit all 15 entries for every column.
const COMB: [(Num, Num); 15] = [
    (Num(0x79e730d418a9143c, 0x75ba95fc5fedb601, 0x79fb732b77622510, 0x18905f76a53755c6),
     Num(0xddf25357ce95560a, 0x8b4ab8e4ba19e45c, 0xd2e88688dd21f325, 0x8571ff1825885d85)),
    (Num(0x4f922fc516a0d2bb, 0xd5cc16c1a623499, 0x9241cf3a57c62c8b, 0x2f5e6961fd1b667f),
     Num(0x5c15c70bf5a01797, 0x3d20b44d60956192, 0x4911b37071fdb52, 0xf648f9168d6f0f7b)),
    (Num(0x9e566847e137bbbc, 0xe434469e8a6a0bec, 0xb1c4276179d73463, 0x5abe0285133d0015),
     Num(0x92aa837cc04c7dab, 0x573d9f4c43260c07, 0xc93156278e6cc37, 0x94bb725b6b6f7383)),
    (Num(0x62a8c244bfe20925, 0x91c19ac38fdce867, 0x5a96a5d5dd387063, 0x61d587d421d324f6),
     Num(0xe87673a2a37173ea, 0x2384800853778b65, 0x10f8441e05bab43e, 0xfa11fe124621efbe)),
    (Num(0x1c891f2b2cb19ffd, 0x1ba8d5bb1923c23, 0xb6d03d678ac5ca8e, 0x586eb04c1f13bedc),
     Num(0xc35c6e527e8ed09, 0x1e81a33c1819ede2, 0x278fd6c056c652fa, 0x19d5ac0870864f11)),
    (Num(0x62577734d2b533d5, 0x673b8af6a1bdddc0, 0x577e7c9aa79ec293, 0xbb6de651c3b266b1),
     Num(0xe7e9303ab65259b3, 0xd6a0afd3d03a7480, 0xc5ac83d19b3cfc27, 0x60b4619a5d18b99b)),
    (Num(0xbd6a38e11ae5aa1c, 0xb8b7652b49e73658, 0xb130014ee5f87ed, 0x9d0f27b2aeebffcd),
     Num(0xca9246317a730a55, 0x9c955b2fddbbc83a, 0x7c1dfe0ac019a71, 0x244a566d356ec48d)),
    (Num(0x56f8410ef4f8b16a, 0x97241afec47b266a, 0xa406b8e6d9c87c1, 0x803f3e02cd42ab1b),
     Num(0x7f0309a804dbec69, 0xa83b85f73bbad05f, 0xc6097273ad8e197f, 0xc097440e5067adc1)),
    (Num(0x846a56f2c379ab34, 0xa8ee068b841df8d1, 0x20314459176c68ef, 0xf1af32d5915f1f30),
     Num(0x99c375315d75bd50, 0x837cffbaf72f67bc, 0x613a41848d7723f, 0x23d0f130e2d41c8b)),
    (Num(0xed93e225d5be5a2b, 0x6fe799835934f3c6, 0x4314092622626ffc, 0x50bbb4d97990216a),
     Num(0x378191c6e57ec63e, 0x65422c40181dcdb2, 0x41a8099b0236e0f6, 0x2b10011801fe49c3)),
    (Num(0xfc68b5c59b391593, 0xc385f5a2598270fc, 0x7144f3aad19adcbb, 0xdd55899983fbae0c),
     Num(0x93b88b8e74b82ff4, 0xd2e03c4071e734c9, 0x9a7a9eaf43c0322a, 0xe6e4c551149d6041)),
    (Num(0x5fe14bfe80ec21fe, 0xf6ce116ac255be82, 0x98bc5a072f4a5d67, 0xfad27148db7e63af),
     Num(0x90c0b6ac29ab05b3, 0x37a9a83c4e251ae6, 0xa7dc875c2aade7d, 0x77387de39f0e1a84)),
    (Num(0x1e9ecc49a56c0dd7, 0xa5cffcd846086c74, 0x8f7a1408f505aece, 0xb37b85c0bef0c47e),
     Num(0x3596b6e4cc0e6a8f, 0xfd6d4bbf6b388f23, 0xaba453fac39cef4e, 0x9c135ac8f9f628d5)),
    (Num(0xa1c729495c8f8be, 0x2961c4803bf362bf, 0x9e418403df63d4ac, 0xc109f9cb91ece900),
     Num(0xc2d095d058945705, 0xb9083d96ddeb85c0, 0x84692b8d7a40449b, 0x9bc3344f2eee1ee1)),
    (Num(0xd5ae35642913074, 0x55491b2748a542b1, 0x469ca665b310732a, 0x29591d525f1a4cc1),
     Num(0xe76f5b6bb84f983f, 0xbe7eef419f5f84e1, 0x1200d49680baa189, 0x6376551f18ef332c)),
];

fn fixed(k: Num) -> Point {
    let mut r = ID;
    for i in (0..64).rev() {
        let digit = k.column(i);
        let mut b = ID;
        for (j, &(x, y)) in COMB.iter().enumerate() {
            let bit = (digit ^ (j as u64 + 1)).wrapping_sub(1) >> 63;
            b = b.select(Point { x, y, z: P.one }, bit);
        }
        r = r.double().add(b);
    }
    r
}

fn twice(x: Num) -> Num {
    P.add(x, x)
}

impl Point {
    /// TLS permits only the uncompressed form. Check both coordinates before
    /// reducing, then check the curve equation. Infinity has no such encoding.
    fn decode(peer: &[u8]) -> Option<Point> {
        if peer.len() != 65 || peer.first() != Some(&4) {
            return None;
        }
        let x = Num::read(peer.get(1..33)?, false)?;
        let y = Num::read(peer.get(33..)?, false)?;
        if P.canonical(x) == 0 || P.canonical(y) == 0 {
            return None;
        }
        let (x, y) = (P.enter(x), P.enter(y));
        let rhs = P.add(P.sub(P.mul(P.sq(x), x), P.add(twice(x), x)), B);
        if P.sq(y).same(rhs) == 0 {
            return None;
        }
        Some(Point { x, y, z: P.one })
    }

    fn affine(self) -> (Num, Num) {
        let inv = P.inv(self.z);
        let zz = P.sq(inv);
        (P.leave(P.mul(self.x, zz)), P.leave(P.mul(self.y, P.mul(zz, inv))))
    }

    fn select(self, b: Point, bit: u64) -> Point {
        Point {
            x: self.x.select(b.x, bit),
            y: self.y.select(b.y, bit),
            z: self.z.select(b.z, bit),
        }
    }

    fn double(self) -> Point {
        let zz = P.sq(self.z);
        let yy = P.sq(self.y);
        let s = twice(twice(P.mul(self.x, yy)));
        let t = P.mul(P.sub(self.x, zz), P.add(self.x, zz));
        let m = P.add(twice(t), t);
        let x = P.sub(P.sq(m), twice(s));
        let y = P.sub(P.mul(m, P.sub(s, x)), twice(twice(twice(P.sq(yy)))));
        Point { x, y, z: twice(P.mul(self.y, self.z)) }
    }

    fn add(self, b: Point) -> Point {
        let aa = P.sq(self.z);
        let bb = P.sq(b.z);
        let u = P.mul(self.x, bb);
        let v = P.mul(self.y, P.mul(b.z, bb));
        let h = P.sub(P.mul(b.x, aa), u);
        let r = P.sub(P.mul(b.y, P.mul(self.z, aa)), v);
        let hh = P.sq(h);
        let hhh = P.mul(h, hh);
        let t = P.mul(u, hh);
        let x = P.sub(P.sub(P.sq(r), hhh), twice(t));
        let y = P.sub(P.mul(r, P.sub(t, x)), P.mul(v, hhh));
        let z = P.mul(h, P.mul(self.z, b.z));
        // Opposites already give z=0. Mask in doubling and either identity.
        let sum = Point { x, y, z };
        sum.select(self.double(), h.same(ZERO) & r.same(ZERO))
            .select(b, self.z.same(ZERO)).select(self, b.z.same(ZERO))
    }

    /// A variable base gets a stack-local table of multiples 1..15.
    /// The digit only affects masks, never addresses.
    fn times(self, k: Num) -> Point {
        let mut table = [ID; 15];
        let mut next = self;
        for entry in table.iter_mut() {
            *entry = next;
            next = next.add(self);
        }
        let mut r = ID;
        for i in (0usize..64).rev() {
            let shift = i * 4;
            let digit = k.bit(shift) | (k.bit(shift+1) << 1)
                | (k.bit(shift+2) << 2) | (k.bit(shift+3) << 3);
            let mut selected = ID;
            for (j, entry) in table.iter().enumerate() {
                let bit = (digit ^ (j as u64 + 1)).wrapping_sub(1) >> 63;
                selected = selected.select(*entry, bit);
            }
            r = r.double().double().double().double().add(selected);
        }
        r
    }
}

fn valid(x: Num) -> u64 {
    N.canonical(x) & (x.same(ZERO) ^ 1)
}

fn private(key: &[u8]) -> Option<Num> {
    let d = Num::read(key, false)?;
    if valid(d) == 1 { Some(d) } else { None }
}

pub fn p256_public(key: &[u8]) -> Option<Vec<u8>> {
    let mut d = private(key)?;
    let (x, y) = fixed(d).affine();
    d.clear();
    let mut out = vec![4];
    out.extend_from_slice(&x.write(false));
    out.extend_from_slice(&y.write(false));
    Some(out)
}

pub fn p256_ecdh(key: &[u8], peer: &[u8]) -> Option<Secret> {
    let point = Point::decode(peer)?;
    let mut d = private(key)?;
    let (mut x, mut y) = point.times(d).affine();
    d.clear();
    let mut bytes = x.write(false);
    let out = Secret(bytes.to_vec());
    wipe(&mut bytes);
    x.clear();
    y.clear();
    Some(out)
}

fn digest(msg: &[u8]) -> Option<Num> {
    Some(N.reduce(Num::read(&sha256(msg), false)?))
}

/// RFC 6979 section 3.2. Generate four candidates unconditionally and
/// select the first in-range nonce. Fail closed on exhaustion or zero r or s.
pub fn ecdsa_sign(key: &[u8], msg: &[u8]) -> Option<Vec<u8>> {
    let mut d = private(key)?;
    let z = digest(msg)?;
    let h = Hash::Sha256;
    let mut v = Secret(vec![1; 32]);
    let mut k = Secret(vec![0; 32]);
    for control in [0u8, 1] {
        k = Secret(h.mac(k.bytes(), &[v.bytes(), &[control], key, &z.write(false)]));
        v = Secret(h.hmac(k.bytes(), v.bytes()));
    }
    let mut found = 0u64;
    let mut nonce = ONE;
    for i in 0..4 {
        v = Secret(h.hmac(k.bytes(), v.bytes()));
        let mut candidate = Num::read(v.bytes(), false)?;
        let good = valid(candidate);
        nonce = nonce.select(candidate, good & (found ^ 1));
        found |= good;
        candidate.clear();
        if i != 3 {
            k = Secret(h.mac(k.bytes(), &[v.bytes(), &[0]]));
            v = Secret(h.hmac(k.bytes(), v.bytes()));
        }
    }
    let r = N.reduce(fixed(nonce).affine().0);
    let mut inv = N.inv(N.enter(nonce));
    let s = N.mul(inv, N.add(z, N.mul(N.enter(r), d)));
    inv.clear();
    nonce.clear();
    d.clear();
    if found & valid(r) & valid(s) == 0 {
        return None;
    }
    Some(der::signature(&r.write(false), &s.write(false)))
}

fn verify(peer: &[u8], msg: &[u8], sig: &[u8]) -> Option<bool> {
    let mut body = der::Reader(der::Reader(sig).only(48)?);
    let r = Num::read(&body.integer()?, false)?;
    let s = Num::read(&body.integer()?, false)?;
    body.end()?;
    if valid(r) & valid(s) == 0 {
        return None;
    }
    let point = Point::decode(peer)?;
    let inv = N.inv(N.enter(s));
    let a = fixed(N.mul(inv, digest(msg)?));
    let b = point.times(N.mul(inv, r));
    let result = a.add(b);
    Some(result.z.same(ZERO) == 0 && N.reduce(result.affine().0).same(r) == 1)
}

pub fn ecdsa_verify(peer: &[u8], msg: &[u8], sig: &[u8]) -> bool {
    verify(peer, msg, sig).unwrap_or(false)
}
