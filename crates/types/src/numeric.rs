//! A small `numeric`: a decimal with up to 38 significant digits, as a scaled `i128`.
//!
//! PostgreSQL's `numeric` has arbitrary precision. M1 covers what its literals and `sum(bigint)`
//! need; anything larger gives a clear "not supported yet" error instead of a wrong answer.

use std::cmp::Ordering;

use crate::{codes, SqlError};

/// The largest scale (digits after the point) that fits.
pub const MAX_SCALE: u32 = 30;

/// `mantissa / 10^scale`. The scale is kept as written, so `1.50` prints as `1.50`, as in PostgreSQL.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Decimal {
    pub mantissa: i128,
    pub scale: u32,
}

fn too_big() -> SqlError {
    SqlError::new(
        codes::FEATURE_NOT_SUPPORTED,
        String::from("numeric values with more than 38 digits are not supported yet"),
    )
}

fn pow10(n: u32) -> Option<i128> {
    10i128.checked_pow(n)
}

fn invalid(input: &str) -> SqlError {
    SqlError::new(
        codes::INVALID_TEXT_REPRESENTATION,
        format!("invalid input syntax for type numeric: \"{}\"", input),
    )
}

impl Decimal {
    pub fn from_i64(n: i64) -> Decimal {
        Decimal { mantissa: n as i128, scale: 0 }
    }

    /// Parses PostgreSQL's numeric input: optional whitespace and sign, digits with an optional
    /// point, and an optional exponent.
    pub fn parse(input: &str) -> Result<Decimal, SqlError> {
        let trimmed = input.trim_matches(|c: char| matches!(c, ' ' | '\t' | '\n' | '\r' | '\u{b}' | '\u{c}'));
        let lower = trimmed.to_ascii_lowercase();
        if matches!(lower.as_str(), "nan" | "infinity" | "+infinity" | "-infinity" | "inf" | "+inf" | "-inf") {
            return Err(SqlError::new(
                codes::FEATURE_NOT_SUPPORTED,
                String::from("numeric NaN and infinity are not supported yet"),
            ));
        }
        let (negative, rest) = match trimmed.strip_prefix('-') {
            Some(r) => (true, r),
            None => (false, trimmed.strip_prefix('+').unwrap_or(trimmed)),
        };
        let (number, exponent_text) = match rest.find(|c| c == 'e' || c == 'E') {
            Some(i) => (rest.get(..i).unwrap_or(""), rest.get(i + 1..)),
            None => (rest, None),
        };
        let (int_part, frac_part) = match number.split_once('.') {
            Some((a, b)) => (a, b),
            None => (number, ""),
        };
        let digits_ok = int_part.chars().all(|c| c.is_ascii_digit()) && frac_part.chars().all(|c| c.is_ascii_digit());
        if !digits_ok || (int_part.is_empty() && frac_part.is_empty()) {
            return Err(invalid(input));
        }
        let exponent: i64 = match exponent_text {
            None => 0,
            Some(t) => match t.parse::<i64>() {
                Ok(e) if e >= -1000 && e <= 1000 => e,
                Ok(_) => return Err(too_big()),
                Err(_) => return Err(invalid(input)),
            },
        };
        let mut mantissa: i128 = 0;
        for c in int_part.chars().chain(frac_part.chars()) {
            let digit = (c as i128) - ('0' as i128);
            mantissa = mantissa.checked_mul(10).and_then(|m| m.checked_add(digit)).ok_or_else(too_big)?;
        }
        let mut scale = frac_part.len() as i64 - exponent;
        if scale < 0 {
            let factor = u32::try_from(-scale).ok().and_then(pow10).ok_or_else(too_big)?;
            mantissa = mantissa.checked_mul(factor).ok_or_else(too_big)?;
            scale = 0;
        }
        if scale > MAX_SCALE as i64 {
            return Err(too_big());
        }
        if negative {
            mantissa = -mantissa;
        }
        Ok(Decimal { mantissa, scale: scale as u32 })
    }

    /// Converts a `double precision` as PostgreSQL does, through 15 significant digits.
    pub fn from_f64(f: f64) -> Result<Decimal, SqlError> {
        if !f.is_finite() {
            return Err(SqlError::new(
                codes::FEATURE_NOT_SUPPORTED,
                String::from("numeric NaN and infinity are not supported yet"),
            ));
        }
        let mut d = Decimal::parse(&format!("{:.14e}", f))?;
        while d.scale > 0 && d.mantissa % 10 == 0 {
            d.mantissa /= 10;
            d.scale -= 1;
        }
        Ok(d)
    }

    pub fn to_f64(&self) -> f64 {
        self.to_string().parse::<f64>().unwrap_or(0.0)
    }

    /// Rounds to an integer, with halves away from zero, as PostgreSQL's numeric casts do.
    pub fn to_i64_rounded(&self) -> Option<i64> {
        let divisor = pow10(self.scale)?;
        let quotient = self.mantissa / divisor;
        let remainder = (self.mantissa % divisor).checked_abs()?;
        let rounded = if remainder.checked_mul(2)? >= divisor && divisor > 1 {
            if self.mantissa < 0 { quotient.checked_sub(1)? } else { quotient.checked_add(1)? }
        } else {
            quotient
        };
        i64::try_from(rounded).ok()
    }

    fn rescaled(&self, scale: u32) -> Option<i128> {
        let factor = pow10(scale.checked_sub(self.scale)?)?;
        self.mantissa.checked_mul(factor)
    }

    pub fn compare(&self, other: &Decimal) -> Ordering {
        let scale = self.scale.max(other.scale);
        match (self.rescaled(scale), other.rescaled(scale)) {
            (Some(a), Some(b)) => a.cmp(&b),
            _ => self.to_f64().partial_cmp(&other.to_f64()).unwrap_or(Ordering::Equal),
        }
    }

    pub fn add(&self, other: &Decimal) -> Result<Decimal, SqlError> {
        let scale = self.scale.max(other.scale);
        let a = self.rescaled(scale).ok_or_else(too_big)?;
        let b = other.rescaled(scale).ok_or_else(too_big)?;
        Ok(Decimal { mantissa: a.checked_add(b).ok_or_else(too_big)?, scale })
    }

    pub fn sub(&self, other: &Decimal) -> Result<Decimal, SqlError> {
        self.add(&other.neg()?)
    }

    pub fn mul(&self, other: &Decimal) -> Result<Decimal, SqlError> {
        let scale = self.scale.checked_add(other.scale).ok_or_else(too_big)?;
        if scale > MAX_SCALE {
            return Err(too_big());
        }
        Ok(Decimal { mantissa: self.mantissa.checked_mul(other.mantissa).ok_or_else(too_big)?, scale })
    }

    /// Weight and first nonzero digit in PostgreSQL's base 10000 representation.
    /// Alignment matters even when the fractional scale isn't a multiple of four.
    fn leading(&self) -> (i32, u32) {
        if self.mantissa == 0 {
            return (0, 0);
        }
        let digits = self.mantissa.unsigned_abs().to_string();
        let places = digits.len() as i32 - self.scale as i32 - 1;
        let width = places.rem_euclid(4) + 1;
        let mut first = 0;
        for byte in digits.bytes().chain(std::iter::repeat(b'0')).take(width as usize) {
            first = first * 10 + u32::from(byte - b'0');
        }
        (places.div_euclid(4), first)
    }

    /// PostgreSQL's select_div_scale requests at least 16 significant digits and
    /// preserves both input scales. Equal leading digits round the weight down.
    pub fn div(&self, other: &Decimal) -> Result<Decimal, SqlError> {
        if self.scale > MAX_SCALE || other.scale > MAX_SCALE {
            return Err(too_big());
        }
        let (w1, d1) = self.leading();
        let (w2, d2) = other.leading();
        let weight = w1 - w2 - if d1 <= d2 { 1 } else { 0 };
        let scale = (16 - 4 * weight).max(0) as u32;
        self.quotient(other, scale.max(self.scale).max(other.scale), true)
    }

    /// Long division avoids scaling the entire dividend into an overflowing i128.
    /// Add the remainder ten times modulo the divisor to extract each digit.
    pub fn quotient(&self, other: &Decimal, scale: u32, round: bool) -> Result<Decimal, SqlError> {
        if other.mantissa == 0 {
            return Err(SqlError::new(codes::DIVISION_BY_ZERO, String::from("division by zero")));
        }
        if scale > MAX_SCALE || self.scale > MAX_SCALE || other.scale > MAX_SCALE {
            return Err(too_big());
        }
        let a = self.mantissa.unsigned_abs();
        let b = other.mantissa.unsigned_abs();
        let mut q = a / b;
        let mut r = a % b;
        let shift = scale + other.scale;
        if shift < self.scale {
            let factor = pow10(self.scale - shift).ok_or_else(too_big)? as u128;
            let up = q % factor >= factor / 2;
            q /= factor;
            if round && up {
                q = q.checked_add(1).ok_or_else(too_big)?;
            }
        } else {
            for _ in self.scale..shift {
                let add = r;
                r = 0;
                q = q.checked_mul(10).ok_or_else(too_big)?;
                for _ in 0..10 {
                    if r >= b - add {
                        r -= b - add;
                        q = q.checked_add(1).ok_or_else(too_big)?;
                    } else {
                        r += add;
                    }
                }
            }
            if round && r >= b - r {
                q = q.checked_add(1).ok_or_else(too_big)?;
            }
        }
        let m = i128::try_from(q).map_err(|_| too_big())?;
        let mantissa = if (self.mantissa < 0) != (other.mantissa < 0) { -m } else { m };
        Ok(Decimal { mantissa, scale })
    }

    /// Round or truncate to the requested decimal place. A negative scale
    /// clears digits to the left of the point and leaves display scale zero.
    pub fn adjust(&self, places: i32, round: bool) -> Result<Decimal, SqlError> {
        if places > MAX_SCALE as i32 || self.scale > MAX_SCALE { return Err(too_big()); }
        let scale = places.max(0) as u32;
        if scale >= self.scale && places >= 0 {
            return Ok(Decimal { mantissa: self.rescaled(scale).ok_or_else(too_big)?, scale });
        }
        let drop = i64::from(self.scale) - i64::from(places);
        if drop > 38 { return Ok(Decimal { mantissa: 0, scale }); }
        let unit = pow10(drop as u32).ok_or_else(too_big)?;
        let mut m = self.mantissa / unit;
        if round && (self.mantissa % unit).unsigned_abs() >= (unit / 2) as u128 {
            m = m.checked_add(self.mantissa.signum()).ok_or_else(too_big)?;
        }
        if places < 0 {
            m = m.checked_mul(pow10(places.unsigned_abs()).ok_or_else(too_big)?).ok_or_else(too_big)?;
        }
        Ok(Decimal { mantissa: m, scale })
    }

    pub fn modulo(&self, other: &Decimal) -> Result<Decimal, SqlError> {
        if other.mantissa == 0 {
            return Err(SqlError::new(codes::DIVISION_BY_ZERO, String::from("division by zero")));
        }
        let scale = self.scale.max(other.scale);
        let x = self.rescaled(scale).ok_or_else(too_big)?;
        let y = other.rescaled(scale).ok_or_else(too_big)?;
        let mantissa = if y == -1 { 0 } else { x.checked_rem(y).ok_or_else(too_big)? };
        Ok(Decimal { mantissa, scale })
    }

    /// The square root gets two fractional digits per base-10000 place
    /// below the units group. Keep a larger input scale if one was supplied.
    pub fn sqrt(&self) -> Result<Decimal, SqlError> {
        if self.scale > MAX_SCALE { return Err(too_big()); }
        let (weight, _) = self.leading();
        self.sqrt_at((15 - 2 * weight).max(self.scale as i32) as u32)
    }

    /// Digit-pair square root. Extending the root r by d costs (20r+d)d
    /// from the remainder, so the scaled radicand need never fit in i128.
    fn sqrt_at(&self, scale: u32) -> Result<Decimal, SqlError> {
        if self.mantissa < 0 {
            return Err(SqlError::new(codes::INVALID_ARGUMENT_FOR_POWER_FUNCTION,
                String::from("cannot take square root of a negative number")));
        }
        if scale > MAX_SCALE || self.scale > MAX_SCALE { return Err(too_big()); }
        let mut digits = self.mantissa.to_string();
        let zeros = (scale * 2).checked_sub(self.scale).ok_or_else(too_big)?;
        for _ in 0..zeros { digits.push('0'); }
        let mut root = 0u128;
        let mut rem = 0u128;
        for (i, c) in digits.bytes().enumerate() {
            rem = rem.checked_mul(10).and_then(|v| v.checked_add((c - b'0') as u128)).ok_or_else(too_big)?;
            if (digits.len() - i) % 2 == 0 { continue; }
            let prefix = root.checked_mul(20).ok_or_else(too_big)?;
            for d in (0u128..=9).rev() {
                let cost = prefix.checked_add(d).and_then(|v| v.checked_mul(d));
                if let Some(cost) = cost {
                    if cost <= rem {
                        rem -= cost;
                        root = root.checked_mul(10).and_then(|v| v.checked_add(d)).ok_or_else(too_big)?;
                        break;
                    }
                }
            }
        }
        if rem > root { root = root.checked_add(1).ok_or_else(too_big)?; }
        Ok(Decimal { mantissa: i128::try_from(root).map_err(|_| too_big())?, scale })
    }

    /// Preserve exact integer and half-integer powers, including reciprocal
    /// rounding. Remove insignificant zeros before repeated squaring.
    pub fn power(&self, exponent: &Decimal) -> Result<Decimal, SqlError> {
        if self.scale > MAX_SCALE || exponent.scale > MAX_SCALE { return Err(too_big()); }
        let unit = pow10(exponent.scale).ok_or_else(too_big)?;
        let y = exponent.mantissa;
        if self.mantissa == 0 && y < 0 {
            return Err(SqlError::new(codes::INVALID_ARGUMENT_FOR_POWER_FUNCTION,
                String::from("zero raised to a negative power is undefined")));
        }
        if self.mantissa < 0 && y % unit != 0 {
            return Err(SqlError::new(codes::INVALID_ARGUMENT_FOR_POWER_FUNCTION,
                String::from("a negative number raised to a non-integer power yields a complex result")));
        }
        let estimate = if self.mantissa == 0 { 0.0 } else { self.to_f64().abs().log10() * exponent.to_f64() };
        if !estimate.is_finite() || estimate.abs() > 38.0 { return Err(too_big()); }
        let scale = (16 - estimate.trunc() as i32).max(0) as u32;
        let scale = scale.max(self.scale).max(exponent.scale);
        if scale > MAX_SCALE { return Err(too_big()); }
        let mut base = *self;
        while base.scale > 0 && base.mantissa % 10 == 0 {
            base.mantissa /= 10;
            base.scale -= 1;
        }
        let one = Decimal::from_i64(1);
        if self.mantissa == 0 && y > 0 { return self.adjust(scale as i32, true); }
        let fraction = (y % unit).unsigned_abs();
        let half = fraction != 0 && fraction == (unit as u128) / 2;
        if fraction != 0 && !half {
            let result = self.to_f64().powf(exponent.to_f64());
            return Decimal::parse(&format!("{:.16e}", result))?.adjust(scale as i32, true);
        }
        let mut n = (y / unit).unsigned_abs();
        if half { n = n.checked_mul(2).and_then(|v| v.checked_add(1)).ok_or_else(too_big)?; }
        let mut result = one;
        while n > 0 {
            if n % 2 != 0 { result = result.mul(&base)?; }
            n /= 2;
            if n > 0 { base = base.mul(&base)?; }
        }
        if half {
            let precision = if y < 0 { scale.saturating_add(5).min(MAX_SCALE) } else { scale };
            result = result.sqrt_at(precision)?;
        }
        if y < 0 { one.quotient(&result, scale, true) }
        else { result.adjust(scale as i32, true) }
    }

    pub fn neg(&self) -> Result<Decimal, SqlError> {
        Ok(Decimal { mantissa: self.mantissa.checked_neg().ok_or_else(too_big)?, scale: self.scale })
    }

    pub fn abs(&self) -> Result<Decimal, SqlError> {
        if self.mantissa < 0 { self.neg() } else { Ok(*self) }
    }

    pub fn to_string(&self) -> String {
        let digits = self.mantissa.unsigned_abs().to_string();
        let scale = self.scale as usize;
        let mut out = String::new();
        if self.mantissa < 0 {
            out.push('-');
        }
        if scale == 0 {
            out.push_str(&digits);
            return out;
        }
        if digits.len() <= scale {
            out.push_str("0.");
            for _ in 0..(scale - digits.len()) {
                out.push('0');
            }
            out.push_str(&digits);
        } else {
            let split = digits.len() - scale;
            out.push_str(digits.get(..split).unwrap_or(""));
            out.push('.');
            out.push_str(digits.get(split..).unwrap_or(""));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> String {
        match Decimal::parse(s) {
            Ok(d) => d.to_string(),
            Err(e) => format!("ERR {}", e.code),
        }
    }

    #[test]
    fn parses_and_prints_like_postgres() {
        assert!(d("1.50") == "1.50");
        assert!(d(" -0.5 ") == "-0.5");
        assert!(d(".5") == "0.5");
        assert!(d("1e3") == "1000");
        assert!(d("1.5e-3") == "0.0015");
        assert!(d("5.") == "5");
        assert!(d("007") == "7");
        assert!(d("abc") == "ERR 22P02");
        assert!(d("1e") == "ERR 22P02");
        assert!(d("NaN") == "ERR 0A000");
        assert!(d("12345678901234567890") == "12345678901234567890");
        assert!(d("1234567890123456789012345678901234567890") == "ERR 0A000");
    }

    #[test]
    fn computes() {
        let a = Decimal::parse("1.5").unwrap_or(Decimal::from_i64(0));
        let b = Decimal::parse("0.25").unwrap_or(Decimal::from_i64(0));
        assert!(a.add(&b).map(|x| x.to_string()) == Ok(String::from("1.75")));
        assert!(a.sub(&b).map(|x| x.to_string()) == Ok(String::from("1.25")));
        assert!(a.mul(&b).map(|x| x.to_string()) == Ok(String::from("0.375")));
        assert!(a.compare(&b) == Ordering::Greater);
        assert!(Decimal::parse("1.0").map(|x| x.compare(&Decimal::from_i64(1))) == Ok(Ordering::Equal));
        assert!(Decimal::parse("2.5").ok().and_then(|x| x.to_i64_rounded()) == Some(3));
        assert!(Decimal::parse("-2.5").ok().and_then(|x| x.to_i64_rounded()) == Some(-3));
        assert!(Decimal::parse("2.4").ok().and_then(|x| x.to_i64_rounded()) == Some(2));
        assert!(Decimal::from_f64(0.1 + 0.2).map(|x| x.to_string()) == Ok(String::from("0.3")));
        assert!(Decimal::from_f64(1500.0).map(|x| x.to_string()) == Ok(String::from("1500")));
        assert!(Decimal::from_i64(i64::MAX).add(&Decimal::from_i64(i64::MAX)).map(|x| x.to_string()) == Ok(String::from("18446744073709551614")));
        assert!(Decimal { mantissa: i128::MAX, scale: 0 }.add(&Decimal::from_i64(1)).is_err());
    }

    #[test]
    fn division_scale_and_rounding() {
        let one = Decimal::from_i64(1);
        assert!(one.div(&one).map(|d| d.scale) == Ok(20));
        assert!(Decimal::from_i64(10000).div(&one).map(|d| d.scale) == Ok(16));
        assert!(one.div(&Decimal::from_i64(-6)).map(|d| d.to_string()) == Ok(String::from("-0.16666666666666666667")));
        let large = Decimal { mantissa: i128::MAX, scale: 0 };
        assert!(one.div(&Decimal::from_i64(0)).is_err());
        assert!(large.div(&large) == one.div(&one));
    }

    #[test]
    fn decimal_functions() {
        let v = Decimal::from_i64(125);
        assert!(v.adjust(-1, true) == Ok(Decimal::from_i64(130)));
        assert!(v.adjust(-1, false) == Ok(Decimal::from_i64(120)));
        assert!(v.adjust(i32::MIN, false) == Ok(Decimal::from_i64(0)));
        assert!(Decimal::from_i64(2).sqrt().map(|d| d.to_string()) == Ok(String::from("1.414213562373095")));
        assert!(v.modulo(&Decimal::from_i64(2)) == Ok(Decimal::from_i64(1)));
    }
}
