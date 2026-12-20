//! Decimal elementary functions. Guard digits stay internal. All public
//! results use PostgreSQL's 16-significant-digit, 1000-place scale policy.
use super::*;

fn scale(estimate: i32, minimum: i32) -> i32 {
    (16 - estimate).max(minimum).max(0).min(1000)
}

pub(super) fn ten(exponent: i32) -> Numeric {
    let rem = ((exponent % 4) + 4) % 4;
    let group = match rem {
        0 => 1,
        1 => 10,
        2 => 100,
        _ => 1000,
    };
    Numeric::finite(false, (exponent - rem) / 4, (-exponent).max(0), vec![group])
}

impl Numeric {
    /// Principal square root. Result scale uses the weight of the leading
    /// base-10000 group, even when the group has only one significant digit.
    pub fn sqrt(&self) -> Result<Self, SqlError> {
        self.root(scale(2 * self.weight + 1, self.dscale))
    }

    pub(super) fn root(&self, places: i32) -> Result<Self, SqlError> {
        if self.negative() {
            return Err(error("2201F", "cannot take square root of a negative number"));
        }
        if !self.is_finite() {
            return Ok(self.clone());
        }
        if self.is_zero() || self.exponent() < -2 * places - 1 {
            return Ok(Self::zero(places));
        }
        // Newton from a power-of-ten upper bound. Even at the largest
        // weight 24 steps suffice (initial ratio <= 10, then quadratic).
        let mut x = ten(self.exponent() / 2 + if self.exponent() < 0 && self.exponent() % 2 != 0 { 0 } else { 1 });
        let two = Self::from_i64(2);
        for _ in 0..24 {
            let ratio = self.quotient(&x, places + 8, false)?;
            let y = x.sum(&ratio).quotient(&two, places + 8, false)?;
            if y == x {
                break;
            }
            x = y;
        }
        // Compare the exact square of the rounding midpoint, so no guard
        // digit assumption is needed at a half-unit boundary.
        let mut lo = x.quantize(places, false);
        let unit = ten(-places);
        if lo.product(&lo) > *self {
            lo = lo.sum(&unit.neg());
        }
        let midpoint = lo.sum(&unit.quotient(&two, places + 1, false)?);
        if midpoint.product(&midpoint) <= *self {
            lo = lo.sum(&unit);
        }
        Ok(lo.quantize(places, false))
    }

    fn log_domain(&self) -> Result<(), SqlError> {
        if self.is_zero() {
            return Err(error("2201E", "cannot take logarithm of zero"));
        }
        if self.negative() {
            return Err(error("2201E", "cannot take logarithm of a negative number"));
        }
        Ok(())
    }

    // Estimate the decimal weight of ln(x). Near one PostgreSQL estimates
    // from x-1, which also avoids floating point cancellation.
    fn ln_weight(&self, ln: &Self) -> i32 {
        let delta = self.sum(&Self::from_i64(-1));
        if delta.is_zero() {
            return 0;
        }
        if delta.abs() <= ten(-1) {
            return delta.exponent();
        }
        let e = ln.exponent();
        if e < 0 { e + 1 } else { e }
    }

    // Repeated square roots reduce to |z| < 0.06 for z=(x-1)/(x+1).
    // ln(x) = 2(z + z^3/3 + ...). Factor out x-1 before rounding so
    // a tiny logarithm remains usable as a divisor in log(base,x).
    fn ln_reduced(&self, places: i32) -> Result<Self, SqlError> {
        let one = Self::from_i64(1);
        let mut x = self.clone();
        let mut multiplier = 2;
        for _ in 0..8 {
            if x.sum(&one.neg()).abs() <= ten(-1) {
                break;
            }
            x = x.root(places)?;
            multiplier *= 2;
        }
        let delta = x.sum(&one.neg());
        let inv = one.quotient(&x.sum(&one), places, true)?;
        let z = delta.product(&inv);
        let short = z.quantize(places, true);
        let step = short.product(&short).quantize(places, true);
        let mut sum = one.clone();
        let mut power = one;
        for i in 1..=places + 2 {
            power = power.product(&step).quantize(places, true);
            let term = power.quotient(&Self::from_i64(2 * i as i64 + 1), places, true)?;
            if term.is_zero() {
                break;
            }
            sum = sum.sum(&term);
        }
        Ok(z.product(&sum).product(&Self::from_i64(multiplier)))
    }

    fn ln_at(&self, places: i32) -> Result<Self, SqlError> {
        if self.weight == 0 || (self.weight == -1 && self.digit(0) >= 5000) {
            return self.ln_reduced(places);
        }
        // Separate the radix exponent to keep every Newton iterate small.
        let head = Self { weight: 0, ..self.clone() };
        let bias = Self::from_i64(10000).ln_reduced(places)?.product(&Self::from_i64(self.weight as i64));
        Ok(head.ln_reduced(places)?.sum(&bias))
    }

    /// Natural logarithm.
    pub fn ln(&self) -> Result<Self, SqlError> {
        self.log_domain()?;
        if !self.is_finite() {
            return Ok(self.clone());
        }
        let value = self.ln_at(self.dscale.min(1000).max(20) + 24)?;
        Ok(value.quantize(scale(self.ln_weight(&value), self.dscale), true))
    }

    /// SQL log(base, argument), with the base as receiver.
    pub fn log(&self, argument: &Self) -> Result<Self, SqlError> {
        if self.is_nan() || argument.is_nan() {
            return Ok(Self::empty(Nan));
        }
        if self.kind == MinusInf || argument.kind == MinusInf {
            return Err(error("2201E", "cannot take logarithm of a negative number"));
        }
        self.log_domain()?;
        argument.log_domain()?;
        if self.kind == PlusInf {
            return Ok(if argument.kind == PlusInf { Self::empty(Nan) } else { Self::zero(0) });
        }
        if argument.kind == PlusInf {
            return Ok(argument.clone());
        }
        let minimum = self.dscale.max(argument.dscale);
        let near = self.sum(&Self::from_i64(-1));
        let extra = if near.is_zero() { 0 } else { (-near.exponent()).max(0) };
        let work = minimum.min(1000).max(20) + extra + 24;
        let base_ln = self.ln_at(work)?;
        let arg_ln = argument.ln_at(work)?;
        let estimate = argument.ln_weight(&arg_ln) - self.ln_weight(&base_ln);
        arg_ln.quotient(&base_ln, scale(estimate, minimum), true)?.checked()
    }

    /// SQL log10(x) and one-argument log(x).
    pub fn log10(&self) -> Result<Self, SqlError> {
        Self::from_i64(10).log(self)
    }

    // Only the scale estimate uses binary floating point. Limit the
    // conversion before multiplying so no large float-to-int cast occurs.
    fn exp_weight(&self) -> i32 {
        if self.exponent() > 5 {
            return if self.negative() { -500000 } else { 500000 };
        }
        let v = self.quantize(24, true).to_f64().unwrap_or(0.0);
        (v * 0.4342944819032518) as i32
    }

    /// Natural exponential.
    pub fn exp(&self) -> Result<Self, SqlError> {
        match self.kind {
            Nan | PlusInf => return Ok(self.clone()),
            MinusInf => return Ok(Self::zero(0)),
            _ => {}
        }
        let weight = self.exp_weight();
        self.exp_at(weight, scale(weight, self.dscale))
    }

    // Halve into [-0.1,0.1], sum the Taylor series, then square back.
    // Extra places cover both relative error amplification and the integer
    // digits that will appear during squaring.
    fn exp_at(&self, weight: i32, places: i32) -> Result<Self, SqlError> {
        if weight > 131071 {
            return Err(overflow());
        }
        if weight < -places - 1 {
            return Ok(Self::zero(places));
        }
        let work = places + weight.max(0) + 24;
        let mut x = self.quantize(work, true);
        let mut halves = 0;
        let two = Self::from_i64(2);
        while x.abs() > ten(-1) && halves < 24 {
            x = x.quotient(&two, work, true)?;
            halves += 1;
        }
        let mut sum = Self::from_i64(1);
        let mut term = sum.clone();
        for n in 1..=work + 2 {
            term = term.product(&x).quotient(&Self::from_i64(n as i64), work, true)?;
            if term.is_zero() {
                break;
            }
            sum = sum.sum(&term);
        }
        for _ in 0..halves {
            let square = sum.product(&sum);
            sum = square.quantize(work - square.exponent().max(0), true);
        }
        sum.quantize(places, true).checked()
    }

    /// SQL power and ^. Integral exponents use squaring. Fractional
    /// exponents use exp(y ln(x)) without rounding the logarithm for SQL.
    pub fn power(&self, y: &Self) -> Result<Self, SqlError> {
        let one = Self::from_i64(1);
        let x = self.abs();
        if self.is_nan() || y.is_nan() {
            return Ok(if y.is_zero() || *self == one { one } else { Self::empty(Nan) });
        }
        if self.is_zero() && y.negative() {
            return Err(error("2201F", "zero raised to a negative power is undefined"));
        }
        if !y.is_finite() {
            if x == one {
                return Ok(one);
            }
            return Ok(if (x > one) == y.negative() { Self::zero(0) } else { Self::empty(PlusInf) });
        }
        let integer = y.min_scale() == Some(0);
        if self.negative() && !integer {
            return Err(error("2201F", "a negative number raised to a non-integer power yields a complex result"));
        }
        let neg = self.negative() && y.at(0) % 2 != 0;
        if !self.is_finite() {
            if y.is_zero() {
                return Ok(one);
            }
            if y.negative() {
                return Ok(Self::zero(0));
            }
            return Ok(if neg { self.clone() } else { x });
        }
        let minimum = self.dscale.max(y.dscale);
        let small = if integer { y.to_i32().ok() } else { None };
        if y.is_zero() || x == one || x.is_zero() {
            let places = if x.is_zero() && small.is_none() { 16 } else { scale(0, minimum) };
            let v = if x.is_zero() && !y.is_zero() { Self::zero(places) } else { one.quantize(places, true) };
            return Ok(if neg { v.neg() } else { v });
        }
        let work = minimum.min(1000).max(20) + 28;
        let exponent = x.ln_at(work)?.product(y);
        let mut weight = exponent.exp_weight();
        // Exact powers of ten can sit directly on a scale boundary.
        if x == ten(x.exponent()) {
            let exact = y.product(&Self::from_i64(x.exponent() as i64));
            weight = exact.trunc(0).to_i32().unwrap_or(weight);
        }
        let places = scale(weight, minimum);
        if weight > 131071 {
            return Err(overflow());
        }
        if weight < -places - 1 {
            return Ok(Self::zero(places));
        }
        let value = if let Some(n) = small {
            x.pow_int(n, places, weight)?
        } else {
            // Recover all integral digits for large nonintegral powers.
            if weight > 12 {
                x.ln_at(work + weight)?.product(y).exp_at(weight, places)?
            } else {
                exponent.exp_at(weight, places)?
            }
        };
        Ok(if neg { value.neg() } else { value })
    }

    fn pow_int(&self, n: i32, places: i32, weight: i32) -> Result<Self, SqlError> {
        let mut k = n.unsigned_abs();
        let mut acc = Self::from_i64(1);
        // A reciprocal or fractional factor can grow many integral digits.
        // Retain those digits from the first multiply through the last.
        let work = places + weight.max(0) + 32;
        let mut factor = if n < 0 {
            acc.quotient(self, work, true)?
        } else {
            self.quantize(work, true)
        };
        while k != 0 {
            if k % 2 == 1 {
                acc = acc.product(&factor).quantize(work, true);
                if acc.weight > MAX_WEIGHT {
                    return Err(overflow());
                }
            }
            k /= 2;
            if k != 0 {
                factor = factor.product(&factor).quantize(work, true);
                if factor.weight > MAX_WEIGHT {
                    return Err(overflow());
                }
            }
        }
        acc.quantize(places, true).checked()
    }
}
