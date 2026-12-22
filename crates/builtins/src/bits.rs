//! PostgreSQL's `bit` and `bit varying`: strings of bits, packed with the first
//! bit highest in the first byte. Unused bits of the last byte are always zero,
//! so equal strings have equal bytes.
use super::*;
use std::cmp::Ordering;

/// PostgreSQL's limit on the declared length and on a stored value.
pub const MAX_BITS: usize = 83_886_080;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bits {
    len: u32,
    data: Vec<u8>,
}

fn bad(code: &'static str, message: String) -> SqlError { SqlError::new(code, message) }

fn too_long() -> SqlError {
    bad("54000", format!("bit string length exceeds the maximum allowed ({})", MAX_BITS))
}

fn malformed() -> SqlError { error("22P03", "invalid length in external bit string") }

fn negative() -> SqlError { substring_error() }

fn integer_range() -> SqlError { error("22003", "integer out of range") }

impl Bits {
    /// `n` zero bits.
    fn zeros(n: usize) -> Result<Bits> {
        if n > MAX_BITS { return Err(too_long()); }
        let mut data = Vec::new();
        data.try_reserve_exact(n.div_ceil(8)).map_err(|_| error("53200", "out of memory"))?;
        data.resize(n.div_ceil(8), 0);
        Ok(Bits { len: u32::try_from(n).map_err(|_| too_long())?, data })
    }

    pub fn len(&self) -> usize { self.len as usize }

    pub fn is_empty(&self) -> bool { self.len == 0 }

    pub fn bytes(&self) -> &[u8] { &self.data }

    fn bit(&self, i: usize) -> bool {
        i < self.len() && self.data.get(i / 8).is_some_and(|b| b & (0x80 >> (i % 8)) != 0)
    }

    fn put(&mut self, i: usize, on: bool) {
        if i >= self.len() { return; }
        if let Some(b) = self.data.get_mut(i / 8) {
            if on { *b |= 0x80 >> (i % 8); } else { *b &= !(0x80 >> (i % 8)); }
        }
    }

    fn mask(&mut self) {
        let used = self.len() % 8;
        if used != 0 {
            if let Some(b) = self.data.last_mut() { *b &= 0xffu8 << (8 - used); }
        }
    }

    /// Copies `count` bits of `from`, starting at `start`, to position `at`.
    fn copy(&mut self, at: usize, from: &Bits, start: usize, count: usize) {
        for i in 0..count {
            self.put(at.saturating_add(i), from.bit(start.saturating_add(i)));
        }
    }

    /// `bit_in`: binary digits, or hexadecimal ones after an `x`; either
    /// spelling may carry its `b` or `x` prefix.
    pub fn parse(input: &str) -> Result<Bits> {
        let (hex, digits) = match input.as_bytes().first() {
            Some(b'x' | b'X') => (true, input.get(1..).unwrap_or("")),
            Some(b'b' | b'B') => (false, input.get(1..).unwrap_or("")),
            _ => (false, input),
        };
        let width = if hex { 4 } else { 1 };
        let n = digits.len().checked_mul(width).filter(|&n| n <= MAX_BITS).ok_or_else(too_long)?;
        let mut out = Bits::zeros(n)?;
        for (i, c) in digits.chars().enumerate() {
            let value = c.to_digit(if hex { 16 } else { 2 }).ok_or_else(|| {
                let kind = if hex { "hexadecimal" } else { "binary" };
                bad("22P02", format!("\"{}\" is not a valid {} digit", c, kind))
            })?;
            for k in 0..width {
                out.put(i.saturating_mul(width).saturating_add(k), value >> (width - 1 - k) & 1 != 0);
            }
        }
        Ok(out)
    }

    pub fn format(&self) -> String {
        (0..self.len()).map(|i| if self.bit(i) { '1' } else { '0' }).collect()
    }

    /// The binary format: the length in bits, then the bytes.
    pub fn send(&self) -> Vec<u8> {
        let mut out = self.len.to_be_bytes().to_vec();
        out.extend_from_slice(&self.data);
        out
    }

    pub fn recv(bytes: &[u8]) -> Result<Bits> {
        let (head, data) = match bytes {
            [a, b, c, d, rest @ ..] => (i32::from_be_bytes([*a, *b, *c, *d]), rest),
            _ => return Err(error("08P01", "insufficient data left in message")),
        };
        let n = usize::try_from(head).ok().filter(|&n| n <= MAX_BITS).ok_or_else(malformed)?;
        if data.len() < n.div_ceil(8) { return Err(error("08P01", "insufficient data left in message")); }
        if data.len() > n.div_ceil(8) { return Err(error("22P03", "incorrect binary data format")); }
        let mut out = Bits { len: n as u32, data: data.to_vec() };
        out.mask();
        Ok(out)
    }

    /// An explicit cast to `n` bits: cut off or zero-padded on the right.
    pub fn resize(&self, n: usize) -> Result<Bits> {
        let mut out = Bits::zeros(n)?;
        let shared = out.data.len().min(self.data.len());
        if let (Some(to), Some(from)) = (out.data.get_mut(..shared), self.data.get(..shared)) {
            to.copy_from_slice(from);
        }
        out.mask();
        Ok(out)
    }

    /// The `n` rightmost bits of an integer, sign-extended beyond its width.
    pub fn from_int(value: i64, n: usize) -> Result<Bits> {
        let mut out = Bits::zeros(n)?;
        for i in 0..n {
            let shift = n - 1 - i;
            out.put(i, if shift >= 64 { value < 0 } else { value >> shift & 1 != 0 });
        }
        Ok(out)
    }

    /// The value of at most `width` bits as an unsigned number read into a
    /// signed integer of that width.
    fn to_word(&self, width: usize, name: &'static str) -> Result<u64> {
        if self.len() > width { return Err(bad("22003", format!("{} out of range", name))); }
        Ok((0..self.len()).fold(0u64, |n, i| n << 1 | u64::from(self.bit(i))))
    }

    pub fn to_i32(&self) -> Result<i32> { self.to_word(32, "integer").map(|n| n as u32 as i32) }

    pub fn to_i64(&self) -> Result<i64> { self.to_word(64, "bigint").map(|n| n as i64) }

    /// `&`, `|` and `#` take strings of one length.
    pub fn combine(&self, op: &str, other: &Bits) -> Result<Bits> {
        if self.len != other.len {
            let name = match op { "&" => "AND", "|" => "OR", _ => "XOR" };
            return Err(bad("22026", format!("cannot {} bit strings of different sizes", name)));
        }
        let data = self.data.iter().zip(&other.data).map(|(&a, &b)| match op {
            "&" => a & b,
            "|" => a | b,
            _ => a ^ b,
        }).collect();
        Ok(Bits { len: self.len, data })
    }

    pub fn not(&self) -> Bits {
        let mut out = Bits { len: self.len, data: self.data.iter().map(|b| !b).collect() };
        out.mask();
        out
    }

    /// `<<` for a positive `by`, `>>` for a negative one. The length stays.
    pub fn shift(&self, by: i64) -> Result<Bits> {
        let mut out = Bits::zeros(self.len())?;
        let n = usize::try_from(by.unsigned_abs()).unwrap_or(usize::MAX).min(self.len());
        let rest = self.len() - n;
        if by >= 0 { out.copy(0, self, n, rest); } else { out.copy(n, self, 0, rest); }
        Ok(out)
    }

    pub fn concat(&self, other: &Bits) -> Result<Bits> {
        let mut out = self.resize(self.len().saturating_add(other.len()))?;
        out.copy(self.len(), other, 0, other.len());
        Ok(out)
    }

    /// The bits from `from` up to but not including `to`, counted from zero.
    fn slice(&self, from: usize, to: usize) -> Result<Bits> {
        let count = to.min(self.len()).saturating_sub(from);
        let mut out = Bits::zeros(count)?;
        out.copy(0, self, from, count);
        Ok(out)
    }

    /// `substring`, with SQL's 1-based start that may lie before the string.
    pub fn substring(&self, start: i32, count: Option<i32>) -> Result<Bits> {
        let end = match count {
            Some(n) if n < 0 => return Err(negative()),
            Some(n) => i64::from(start) + i64::from(n),
            None => i64::MAX,
        };
        let index = |n: i64| usize::try_from(n.saturating_sub(1).max(0)).unwrap_or(usize::MAX);
        self.slice(index(i64::from(start)), index(end))
    }

    pub fn overlay(&self, with: &Bits, start: i32, count: Option<i32>) -> Result<Bits> {
        if start <= 0 { return Err(negative()); }
        let count = count.unwrap_or(with.len as i32);
        let after = start.checked_add(count).ok_or_else(integer_range)?;
        let head = self.slice(0, (start - 1) as usize)?;
        let tail = self.substring(after, None)?;
        head.concat(with)?.concat(&tail)
    }

    /// The 1-based position of `part`, or zero.
    pub fn position(&self, part: &Bits) -> i32 {
        if self.is_empty() || part.len > self.len { return 0; }
        if part.is_empty() { return 1; }
        // Knuth-Morris-Pratt: long strings must not cost their product.
        let mut back = vec![0usize; part.len()];
        let mut k = 0;
        for i in 1..part.len() {
            while k > 0 && part.bit(i) != part.bit(k) { k = back.get(k - 1).copied().unwrap_or(0); }
            if part.bit(i) == part.bit(k) { k += 1; }
            if let Some(slot) = back.get_mut(i) { *slot = k; }
        }
        k = 0;
        for i in 0..self.len() {
            while k > 0 && self.bit(i) != part.bit(k) { k = back.get(k - 1).copied().unwrap_or(0); }
            if self.bit(i) == part.bit(k) { k += 1; }
            if k == part.len() { return i32::try_from(i + 2 - k).unwrap_or(0); }
        }
        0
    }

    fn index(&self, n: i32) -> Result<usize> {
        usize::try_from(n).ok().filter(|&n| n < self.len()).ok_or_else(||
            bad("2202E", format!("bit index {} out of valid range (0..{})", n, i64::from(self.len) - 1)))
    }

    /// Bit `n`, counted from zero on the left.
    pub fn get(&self, n: i32) -> Result<i32> {
        Ok(i32::from(self.bit(self.index(n)?)))
    }

    pub fn set(&self, n: i32, value: i32) -> Result<Bits> {
        let at = self.index(n)?;
        if !matches!(value, 0 | 1) { return Err(error("22023", "new bit must be 0 or 1")); }
        let mut out = self.clone();
        out.put(at, value == 1);
        Ok(out)
    }

    /// The number of bits that are set.
    pub fn count(&self) -> i64 {
        self.data.iter().map(|b| i64::from(b.count_ones())).sum()
    }

    /// PostgreSQL's order: the bytes, and then the shorter string first.
    pub fn compare(&self, other: &Bits) -> Ordering {
        let n = self.data.len().min(other.data.len());
        self.data.get(..n).cmp(&other.data.get(..n)).then(self.len.cmp(&other.len))
    }
}

/// The assignment and input check of a declared length: `bit(n)` takes exactly
/// `n` bits and `bit varying(n)` at most `n`. An explicit cast pads or cuts.
pub fn fit(value: &Bits, n: usize, varying: bool, explicit: bool) -> Result<Bits> {
    if explicit {
        return if varying && value.len() <= n { Ok(value.clone()) } else { value.resize(n) };
    }
    if varying && value.len() > n {
        return Err(bad("22001", format!("bit string too long for type bit varying({})", n)));
    }
    if !varying && value.len() != n {
        return Err(bad("22026", format!("bit string length {} does not match type bit({})", value.len(), n)));
    }
    Ok(value.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bits(s: &str) -> Bits {
        Bits::parse(s).unwrap_or(Bits { len: 0, data: Vec::new() })
    }

    #[test]
    fn parses_and_formats() {
        assert!(bits("101").format() == "101");
        assert!(bits("x1F").format() == "00011111");
        assert!(bits("b").format() == "");
        assert!(Bits::parse("102").is_err());
        assert!(Bits::parse("xg").is_err());
    }

    #[test]
    fn shifts_slices_and_searches() {
        let v = bits("110010101");
        assert!(v.shift(2).map(|b| b.format()) == Ok("001010100".to_string()));
        assert!(v.shift(-2).map(|b| b.format()) == Ok("001100101".to_string()));
        assert!(v.substring(0, Some(3)).map(|b| b.format()) == Ok("11".to_string()));
        assert!(v.position(&bits("0101")) == 4);
        assert!(v.position(&bits("111")) == 0);
        assert!(v.not().format() == "001101010");
    }

    #[test]
    fn rejects_bad_binary() {
        assert!(Bits::recv(&[0, 0, 0]).is_err());
        assert!(Bits::recv(&[255, 255, 255, 255]).is_err());
        assert!(Bits::recv(&[127, 255, 255, 255, 0]).is_err());
        assert!(Bits::recv(&[0, 0, 0, 9, 0]).is_err());
        assert!(Bits::recv(&[0, 0, 0, 3, 255]).map(|b| b.format()) == Ok("111".to_string()));
    }

    #[test]
    fn converts_integers() {
        assert!(Bits::from_int(-1, 40).and_then(|b| b.to_i64()) == Ok((1 << 40) - 1));
        assert!(Bits::from_int(5, 2).map(|b| b.format()) == Ok("01".to_string()));
        assert!(bits("11111111111111111111111111111111").to_i32() == Ok(-1));
    }
}
