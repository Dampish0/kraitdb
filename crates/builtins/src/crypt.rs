//! `crypt()` password hashes: bcrypt (Provos and Mazieres, "A Future-Adaptable
//! Password Scheme", 1999) and the MD5-based `$1$` scheme.
use super::*;
use std::sync::OnceLock;

/// Words of Blowfish's state: 18 subkeys and four S-boxes of 256.
const WORDS: usize = 18 + 4 * 256;
const BCRYPT: &str = "./ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
const MD5CRYPT: &str = "./0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

/// Stops a long hash when its statement is cancelled.
pub type Cancel<'a> = &'a dyn Fn() -> Result<()>;

/// `scale / divisor` in place, most significant limb first. False once zero.
fn divide(number: &mut [u32], divisor: u32) -> bool {
    let mut rest = 0u64;
    let mut any = false;
    for limb in number.iter_mut() {
        let value = (rest << 32) | u64::from(*limb);
        let quotient = value.checked_div(u64::from(divisor)).unwrap_or(0);
        rest = value.checked_rem(u64::from(divisor)).unwrap_or(0);
        *limb = quotient as u32;
        any |= quotient != 0;
    }
    any
}

fn accumulate(sum: &mut [u32], term: &[u32], negative: bool) {
    let mut carry = false;
    for (s, t) in sum.iter_mut().rev().zip(term.iter().rev()) {
        let (a, first) = if negative { s.overflowing_sub(*t) } else { s.overflowing_add(*t) };
        let (b, second) = if negative { a.overflowing_sub(u32::from(carry)) } else { a.overflowing_add(u32::from(carry)) };
        *s = b;
        carry = first || second;
    }
}

/// `sum += sign * factor * atan(1/x)` by its power series.
fn arctangent(sum: &mut [u32], factor: u32, x: u32, negative: bool) {
    let mut power = vec![0u32; sum.len()];
    if let Some(first) = power.first_mut() { *first = factor; }
    divide(&mut power, x);
    let square = x.wrapping_mul(x);
    let mut n = 0u32;
    loop {
        let mut term = power.clone();
        divide(&mut term, n.wrapping_mul(2).wrapping_add(1));
        accumulate(sum, &term, negative != (n % 2 == 1));
        if !divide(&mut power, square) { break; }
        n = n.wrapping_add(1);
    }
}

/// Blowfish's initial state is the fraction of pi in hexadecimal. Machin's
/// formula, `pi = 16 atan(1/5) - 4 atan(1/239)`, gives it once per process
/// instead of a kilobyte-sized table typed by hand.
fn initial() -> &'static Vec<u32> {
    static STATE: OnceLock<Vec<u32>> = OnceLock::new();
    STATE.get_or_init(|| {
        // The integer limb, the words needed and guard limbs for truncation.
        let mut pi = vec![0u32; WORDS + 4];
        arctangent(&mut pi, 16, 5, false);
        arctangent(&mut pi, 4, 239, true);
        pi.into_iter().skip(1).take(WORDS).collect()
    })
}

struct Blowfish {
    state: Vec<u32>,
}

impl Blowfish {
    fn word(&self, i: usize) -> u32 { self.state.get(i).copied().unwrap_or(0) }

    fn round(&self, x: u32) -> u32 {
        let box_word = |n: usize, byte: u32| self.word(18 + n * 256 + (byte & 255) as usize);
        (box_word(0, x >> 24).wrapping_add(box_word(1, x >> 16)) ^ box_word(2, x >> 8))
            .wrapping_add(box_word(3, x))
    }

    fn encrypt(&self, mut left: u32, mut right: u32) -> (u32, u32) {
        for i in 0..16 {
            left ^= self.word(i);
            right ^= self.round(left);
            std::mem::swap(&mut left, &mut right);
        }
        (right ^ self.word(17), left ^ self.word(16))
    }

    /// The key schedule, with the salt mixed into each block (`ExpandKey`).
    fn expand(&mut self, key: &[u8], salt: &[u8]) {
        let mut bytes = key.iter().copied().cycle();
        for p in self.state.iter_mut().take(18) {
            let mut word = 0u32;
            for _ in 0..4 { word = (word << 8) | u32::from(bytes.next().unwrap_or(0)); }
            *p ^= word;
        }
        let mut salted = salt.iter().copied().cycle();
        let (mut left, mut right) = (0u32, 0u32);
        let mut i = 0;
        while i + 1 < self.state.len() {
            let mut next = || (0..4).fold(0u32, |w, _| (w << 8) | u32::from(salted.next().unwrap_or(0)));
            left ^= next();
            right ^= next();
            (left, right) = self.encrypt(left, right);
            if let Some(s) = self.state.get_mut(i) { *s = left; }
            if let Some(s) = self.state.get_mut(i + 1) { *s = right; }
            i += 2;
        }
    }
}

fn encode64(data: &[u8]) -> String {
    let alphabet = BCRYPT.as_bytes();
    let mut out = String::new();
    let digit = |v: u32| char::from(alphabet.get((v & 63) as usize).copied().unwrap_or(b'.'));
    for chunk in data.chunks(3) {
        let byte = |i: usize| u32::from(chunk.get(i).copied().unwrap_or(0));
        let bits = (byte(0) << 16) | (byte(1) << 8) | byte(2);
        for i in 0..chunk.len() + 1 { out.push(digit(bits >> (18 - 6 * i as u32))); }
    }
    out
}

fn decode64(text: &[u8], count: usize) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let (mut bits, mut width) = (0u32, 0u32);
    for &b in text {
        let value = BCRYPT.bytes().position(|d| d == b)?;
        bits = ((bits << 6) | value as u32) & 0xffff;
        width += 6;
        if width >= 8 {
            width -= 8;
            out.push((bits >> width) as u8);
        }
        if out.len() >= count { break; }
    }
    if out.len() < count { return None; }
    Some(out)
}

fn invalid_salt() -> SqlError { error("22023", "invalid salt") }

fn bcrypt(password: &[u8], salt: &str, cancel: Cancel) -> Result<String> {
    let bytes = salt.as_bytes();
    let digit = |i: usize| bytes.get(i).filter(|b| b.is_ascii_digit()).map(|b| u32::from(b - b'0'));
    let (Some(tens), Some(ones), Some(b'$')) = (digit(4), digit(5), bytes.get(6)) else { return Err(invalid_salt()); };
    let cost = tens * 10 + ones;
    if !(4..=31).contains(&cost) { return Err(invalid_salt()); }
    let raw = bytes.get(7..29).and_then(|s| decode64(s, 16)).ok_or_else(invalid_salt)?;
    // The key is the password and its terminator, at most 72 bytes.
    let mut key: Vec<u8> = password.iter().copied().take(72).collect();
    if key.len() < 72 { key.push(0); }
    let mut cipher = Blowfish { state: initial().clone() };
    cipher.expand(&key, &raw);
    for i in 0..1u64 << cost {
        if i % 64 == 0 { cancel()?; }
        cipher.expand(&key, &[]);
        cipher.expand(&raw, &[]);
    }
    let mut out = Vec::new();
    for block in b"OrpheanBeholderScryDoubt".chunks_exact(8) {
        let half = |from: usize| block.iter().skip(from).take(4).fold(0u32, |w, b| (w << 8) | u32::from(*b));
        let (mut left, mut right) = (half(0), half(4));
        for _ in 0..64 { (left, right) = cipher.encrypt(left, right); }
        out.extend_from_slice(&left.to_be_bytes());
        out.extend_from_slice(&right.to_be_bytes());
    }
    out.truncate(23);
    let prefix = salt.get(..7).ok_or_else(invalid_salt)?;
    Ok(format!("{}{}{}", prefix, encode64(&raw), encode64(&out)))
}

fn md5crypt(password: &[u8], salt: &str) -> String {
    let rest = salt.strip_prefix("$1$").unwrap_or(salt);
    let salt: Vec<u8> = rest.bytes().take_while(|b| *b != b'$').take(8).collect();
    let mut alternate = password.to_vec();
    alternate.extend_from_slice(&salt);
    alternate.extend_from_slice(password);
    let alternate = hash::md5_bytes(&alternate);
    let mut input = password.to_vec();
    input.extend_from_slice(b"$1$");
    input.extend_from_slice(&salt);
    input.extend(alternate.iter().copied().cycle().take(password.len()));
    let mut n = password.len();
    while n > 0 {
        input.push(if n & 1 != 0 { 0 } else { password.first().copied().unwrap_or(0) });
        n >>= 1;
    }
    let mut digest = hash::md5_bytes(&input);
    for round in 0..1000 {
        let mut input = Vec::new();
        input.extend_from_slice(if round % 2 != 0 { password } else { &digest });
        if round % 3 != 0 { input.extend_from_slice(&salt); }
        if round % 7 != 0 { input.extend_from_slice(password); }
        input.extend_from_slice(if round % 2 != 0 { &digest } else { password });
        digest = hash::md5_bytes(&input);
    }
    let alphabet = MD5CRYPT.as_bytes();
    let mut out = format!("$1${}$", String::from_utf8_lossy(&salt));
    let byte = |i: usize| u32::from(digest.get(i).copied().unwrap_or(0));
    let mut emit = |mut value: u32, count: usize| for _ in 0..count {
        out.push(char::from(alphabet.get((value & 63) as usize).copied().unwrap_or(b'.')));
        value >>= 6;
    };
    for (a, b, c) in [(0, 6, 12), (1, 7, 13), (2, 8, 14), (3, 9, 15), (4, 10, 5)] {
        emit((byte(a) << 16) | (byte(b) << 8) | byte(c), 4);
    }
    emit(byte(11), 2);
    out
}

fn unsupported(what: &str) -> SqlError {
    SqlError::new("0A000", format!("{} password hashes are not supported", what))
}

/// `crypt(password, salt)`: the salt, which may be a whole stored hash,
/// chooses the algorithm, so `crypt(p, stored) = stored` checks `p`.
pub fn crypt(password: &str, salt: &str, cancel: Cancel) -> Result<String> {
    if salt.starts_with("$2a$") || salt.starts_with("$2x$") {
        // `$2x$` reproduces an old sign-extension bug on bytes above 127.
        if salt.starts_with("$2x$") && !password.is_ascii() { return Err(unsupported("$2x$")); }
        return bcrypt(password.as_bytes(), salt, cancel);
    }
    if salt.starts_with("$1$") { return Ok(md5crypt(password.as_bytes(), salt)); }
    if salt.starts_with('_') { return Err(unsupported("Extended DES")); }
    if salt.len() < 2 { return Err(invalid_salt()); }
    Err(unsupported("DES"))
}

/// `gen_salt(type, rounds)` from `random` bytes, of which 16 are needed.
/// `rounds` of zero means the default.
pub fn gen_salt(kind: &str, rounds: i32, random: &[u8]) -> Result<String> {
    let wrong_rounds = || error("22023", "gen_salt: Incorrect number of rounds");
    match kind.to_ascii_lowercase().as_str() {
        "bf" => {
            let rounds = if rounds == 0 { 6 } else { rounds };
            if !(4..=31).contains(&rounds) { return Err(wrong_rounds()); }
            let raw: Vec<u8> = random.iter().copied().take(16).collect();
            Ok(format!("$2a${:02}${}", rounds, encode64(&raw)))
        }
        "md5" => {
            if rounds != 0 && rounds != 1000 { return Err(wrong_rounds()); }
            let alphabet = MD5CRYPT.as_bytes();
            let salt: String = random.iter().take(8)
                .map(|b| char::from(alphabet.get(usize::from(*b & 63)).copied().unwrap_or(b'.'))).collect();
            Ok(format!("$1${}", salt))
        }
        "des" => Err(unsupported("DES")),
        "xdes" => Err(unsupported("Extended DES")),
        _ => Err(error("22023", "gen_salt: Unknown salt algorithm")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(password: &str, salt: &str) -> String {
        crypt(password, salt, &|| Ok(())).unwrap_or_default()
    }

    #[test]
    fn pi_words() {
        let state = initial();
        assert!(state.len() == WORDS);
        assert!(state.first() == Some(&0x243f6a88) && state.get(17) == Some(&0x8979fb1b));
        assert!(state.get(18) == Some(&0xd1310ba6) && state.last() == Some(&0x3ac372e6));
    }

    /// From the test vectors of Solar Designer's crypt_blowfish and jBCrypt.
    #[test]
    fn bcrypt_vectors() {
        for (password, hash) in [
            ("U*U", "$2a$05$CCCCCCCCCCCCCCCCCCCCC.E5YPO9kmyuRGyh0XouQYb4YMJKvyOeW"),
            ("", "$2a$06$DCq7YPn5Rq63x1Lad4cll.TV4S6ytwfsfvkgY8jIucDrjc8deX1s."),
            ("abc", "$2a$06$If6bvum7DFjUnE9p2uDeDu0YHzrHM6tf.iqN8.yx.jNN1ILEf7h0i"),
        ] {
            assert!(run(password, hash) == hash);
        }
        assert!(run("password", "$1$saltsalt") == "$1$saltsalt$qjXMvbEw8oaL.CzflDtaK/");
    }
}
