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
                Ok(e) if e.abs() <= 1000 => e,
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
        let scale = self.scale + other.scale;
        if scale > MAX_SCALE {
            return Err(too_big());
        }
        Ok(Decimal { mantissa: self.mantissa.checked_mul(other.mantissa).ok_or_else(too_big)?, scale })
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
}
