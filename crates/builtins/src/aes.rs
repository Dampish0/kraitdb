//! AES (FIPS 197) in ECB and CBC mode for pgcrypto's `encrypt` and `decrypt`.
//! Table lookups by secret bytes are not constant time; TLS uses the
//! constant-time cipher in `crates/crypto`, which has no inverse.
use super::*;

/// How a message is chained and padded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mode {
    pub cbc: bool,
    pub pkcs: bool,
}

fn double(x: u8) -> u8 { (x << 1) ^ (if x & 0x80 != 0 { 0x1b } else { 0 }) }

fn product(mut a: u8, mut b: u8) -> u8 {
    let mut out = 0;
    while b != 0 {
        if b & 1 != 0 { out ^= a; }
        a = double(a);
        b >>= 1;
    }
    out
}

/// The expanded key with the substitution boxes, built from the field
/// arithmetic that defines them.
struct Cipher {
    sbox: [u8; 256],
    inverse: [u8; 256],
    keys: Vec<u8>,
    rounds: usize,
}

fn at(table: &[u8], i: u8) -> u8 { table.get(usize::from(i)).copied().unwrap_or(0) }

impl Cipher {
    /// pgcrypto's rule: the key length chooses AES-128, 192 or 256, a
    /// short key is padded with zeros and a long one cut at 32 bytes.
    fn new(key: &[u8]) -> Self {
        let mut sbox = [0u8; 256];
        let mut inverse = [0u8; 256];
        // 3 generates the field, so p runs over its nonzero elements while
        // q stays p's multiplicative inverse (0xf6 is the inverse of 3).
        let (mut p, mut q) = (1u8, 1u8);
        let affine = |q: u8| q ^ q.rotate_left(1) ^ q.rotate_left(2) ^ q.rotate_left(3) ^ q.rotate_left(4) ^ 0x63;
        for _ in 0..255 {
            if let Some(slot) = sbox.get_mut(usize::from(p)) { *slot = affine(q); }
            p = product(p, 3);
            q = product(q, 0xf6);
        }
        if let Some(slot) = sbox.first_mut() { *slot = 0x63; }
        for i in 0..=255u8 {
            if let Some(slot) = inverse.get_mut(usize::from(at(&sbox, i))) { *slot = i; }
        }
        let size = if key.len() <= 16 { 16 } else if key.len() <= 24 { 24 } else { 32 };
        let mut keys: Vec<u8> = key.iter().copied().take(size).collect();
        keys.resize(size, 0);
        let rounds = size / 4 + 6;
        let mut rcon = 1u8;
        let total = 16 * (rounds + 1);
        while keys.len() < total {
            let n = keys.len();
            let mut word = [0u8; 4];
            for (i, w) in word.iter_mut().enumerate() { *w = keys.get(n - 4 + i).copied().unwrap_or(0); }
            if n % size == 0 {
                word.rotate_left(1);
                for w in &mut word { *w = at(&sbox, *w); }
                if let Some(w) = word.first_mut() { *w ^= rcon; }
                rcon = double(rcon);
            } else if size == 32 && n % size == 16 {
                for w in &mut word { *w = at(&sbox, *w); }
            }
            for (i, w) in word.iter().enumerate() {
                let old = keys.get(n + i - size).copied().unwrap_or(0);
                keys.push(old ^ w);
            }
        }
        Cipher { sbox, inverse, keys, rounds }
    }

    fn add_key(&self, state: &mut [u8; 16], round: usize) {
        for (s, k) in state.iter_mut().zip(self.keys.iter().skip(round.saturating_mul(16))) { *s ^= k; }
    }

    /// Row `r` of the column-major state rotates left by `r`.
    fn shift(state: &mut [u8; 16], inverse: bool) {
        let old = *state;
        for (i, s) in state.iter_mut().enumerate() {
            let (row, column) = (i % 4, i / 4);
            let from = if inverse { (column + 4 - row) % 4 } else { (column + row) % 4 };
            *s = old.get(from * 4 + row).copied().unwrap_or(0);
        }
    }

    fn mix(state: &mut [u8; 16], matrix: [u8; 4]) {
        for column in state.chunks_exact_mut(4) {
            let old: [u8; 4] = match (&*column).try_into() { Ok(c) => c, Err(_) => continue };
            for (row, s) in column.iter_mut().enumerate() {
                *s = (0..4).fold(0, |sum, i| sum ^ product(old.get((row + i) % 4).copied().unwrap_or(0),
                    matrix.get(i).copied().unwrap_or(0)));
            }
        }
    }

    fn encrypt(&self, state: &mut [u8; 16]) {
        self.add_key(state, 0);
        for round in 1..=self.rounds {
            for s in state.iter_mut() { *s = at(&self.sbox, *s); }
            Self::shift(state, false);
            if round != self.rounds { Self::mix(state, [2, 3, 1, 1]); }
            self.add_key(state, round);
        }
    }

    fn decrypt(&self, state: &mut [u8; 16]) {
        self.add_key(state, self.rounds);
        for round in (0..self.rounds).rev() {
            Self::shift(state, true);
            for s in state.iter_mut() { *s = at(&self.inverse, *s); }
            self.add_key(state, round);
            if round != 0 { Self::mix(state, [14, 11, 13, 9]); }
        }
    }
}

fn failed(what: &str) -> SqlError { SqlError::new("39000", format!("{} error: {} failed", what,
    if what == "encrypt" { "Encryption" } else { "Decryption" })) }

fn vector(iv: &[u8]) -> [u8; 16] {
    let mut out = [0u8; 16];
    for (o, b) in out.iter_mut().zip(iv) { *o = *b; }
    out
}

pub fn encrypt(data: &[u8], key: &[u8], iv: &[u8], mode: Mode) -> Result<Vec<u8>> {
    check(data.len().saturating_add(16))?;
    let mut data = data.to_vec();
    if mode.pkcs {
        let pad = 16 - data.len() % 16;
        data.resize(data.len().saturating_add(pad), pad as u8);
    } else if data.len() % 16 != 0 {
        return Err(failed("encrypt"));
    }
    let cipher = Cipher::new(key);
    let mut chain = vector(iv);
    let mut out = Vec::new();
    for block in data.chunks_exact(16) {
        let mut state = vector(block);
        if mode.cbc { for (s, c) in state.iter_mut().zip(chain) { *s ^= c; } }
        cipher.encrypt(&mut state);
        chain = state;
        out.extend_from_slice(&state);
    }
    Ok(out)
}

pub fn decrypt(data: &[u8], key: &[u8], iv: &[u8], mode: Mode) -> Result<Vec<u8>> {
    if data.len() % 16 != 0 { return Err(failed("decrypt")); }
    let cipher = Cipher::new(key);
    let mut chain = vector(iv);
    let mut out = Vec::new();
    for block in data.chunks_exact(16) {
        let mut state = vector(block);
        cipher.decrypt(&mut state);
        if mode.cbc { for (s, c) in state.iter_mut().zip(chain) { *s ^= c; } }
        chain = vector(block);
        out.extend_from_slice(&state);
    }
    if mode.pkcs {
        let pad = usize::from(out.last().copied().ok_or_else(|| failed("decrypt"))?);
        let keep = out.len().checked_sub(pad).ok_or_else(|| failed("decrypt"))?;
        if pad == 0 || pad > 16 || out.iter().skip(keep).any(|b| usize::from(*b) != pad) {
            return Err(failed("decrypt"));
        }
        out.truncate(keep);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len() / 2).filter_map(|i| s.get(2 * i..2 * i + 2).and_then(|d| u8::from_str_radix(d, 16).ok())).collect()
    }

    /// FIPS 197 appendix C.
    #[test]
    fn fips197_vectors() {
        let plain = hex("00112233445566778899aabbccddeeff");
        let mode = Mode { cbc: false, pkcs: false };
        for (key, cipher) in [
            ("000102030405060708090a0b0c0d0e0f", "69c4e0d86a7b0430d8cdb78070b4c55a"),
            ("000102030405060708090a0b0c0d0e0f1011121314151617", "dda97ca4864cdfe06eaf70a0ec0d7191"),
            ("000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f", "8ea2b7ca516745bfeafc49904b496089"),
        ] {
            assert!(encrypt(&plain, &hex(key), &[], mode).ok() == Some(hex(cipher)));
            assert!(decrypt(&hex(cipher), &hex(key), &[], mode).ok() == Some(plain.clone()));
        }
    }

    /// NIST SP 800-38A, F.2.1: the second block shows the chaining.
    #[test]
    fn cbc_vector() {
        let key = hex("2b7e151628aed2a6abf7158809cf4f3c");
        let iv = hex("000102030405060708090a0b0c0d0e0f");
        let plain = hex("6bc1bee22e409f96e93d7e117393172aae2d8a571e03ac9c9eb76fac45af8e51");
        let cipher = hex("7649abac8119b246cee98e9b12e9197d5086cb9b507219ee95db113a917678b2");
        let mode = Mode { cbc: true, pkcs: false };
        assert!(encrypt(&plain, &key, &iv, mode).ok() == Some(cipher.clone()));
        assert!(decrypt(&cipher, &key, &iv, mode).ok() == Some(plain));
    }
}
