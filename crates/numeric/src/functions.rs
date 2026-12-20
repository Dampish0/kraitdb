use super::*;

impl Numeric {
    /// Euclidean gcd on the common decimal grid. Remainder strictly
    /// decreases, at least halving every two iterations.
    pub fn gcd(&self, rhs: &Self) -> Result<Self, SqlError> {
        if !self.is_finite() || !rhs.is_finite() {
            return Ok(Self::empty(Nan));
        }
        let mut a = self.abs();
        let mut b = rhs.abs();
        let scale = self.dscale.max(rhs.dscale);
        while !b.is_zero() {
            let r = a.modulo(&b)?;
            a = b;
            b = r;
        }
        Ok(Self { dscale: scale, ..a })
    }

    /// Divide out the common factor before multiplication to avoid overflow.
    pub fn lcm(&self, rhs: &Self) -> Result<Self, SqlError> {
        let g = self.gcd(rhs)?;
        if g.is_nan() || self.is_zero() || rhs.is_zero() {
            return Ok(if g.is_nan() { g } else { Self::zero(g.dscale) });
        }
        let q = self.abs().quotient(&g, 0, false)?;
        let result = q.product(&rhs.abs());
        Self { dscale: g.dscale, ..result }.checked()
    }

    /// Exact integer product, grouped into a balanced, iterative product tree.
    pub fn factorial(n: i64) -> Result<Self, SqlError> {
        if n < 0 {
            return Err(error("22003", "factorial of a negative number is undefined"));
        }
        if n > 32177 {
            return Err(overflow());
        }
        let mut factors = Vec::new();
        let mut small = 1i64;
        for i in 2..=n {
            if let Some(v) = small.checked_mul(i) {
                small = v;
            } else {
                factors.push(Self::from_i64(small));
                small = i;
            }
        }
        factors.push(Self::from_i64(small));
        while factors.len() > 1 {
            let mut next = Vec::new();
            while let Some(a) = factors.pop() {
                next.push(match factors.pop() {
                    Some(b) => a.product(&b),
                    None => a,
                });
            }
            factors = next;
        }
        factors.pop().ok_or_else(overflow)
    }

    /// SQL width_bucket with either direction of bounds. Use exact integer
    /// division so a value just below a boundary stays in the lower bucket.
    pub fn width_bucket(&self, low: &Self, high: &Self, count: i32) -> Result<i32, SqlError> {
        if count <= 0 {
            return Err(error("2201G", "count must be greater than zero"));
        }
        if self.is_nan() || low.is_nan() || high.is_nan() {
            return Err(error("2201G", "operand, lower bound, and upper bound cannot be NaN"));
        }
        if !low.is_finite() || !high.is_finite() {
            return Err(error("2201G", "lower and upper bounds must be finite"));
        }
        if low == high {
            return Err(error("2201G", "lower bound cannot equal upper bound"));
        }
        if (low < high && self < low) || (low > high && self > low) {
            return Ok(0);
        }
        let index = if (low < high && self >= high) || (low > high && self <= high) {
            count
        } else {
            let numerator = self.sum(&low.neg()).product(&Self::from_i64(count as i64));
            numerator.div_trunc(&high.sum(&low.neg()))?.to_i32()?
        };
        index.checked_add(1).ok_or_else(|| error("22003", "integer out of range"))
    }
}
