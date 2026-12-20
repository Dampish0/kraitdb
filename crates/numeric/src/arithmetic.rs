use super::*;

fn division_zero() -> SqlError {
    error("22012", "division by zero")
}

// Add a decimal rounding unit to the last group, propagating carries.
fn increment(groups: &mut Vec<u16>, mut unit: i32) -> bool {
    for g in groups.iter_mut().rev() {
        let v = *g as i32 + unit;
        *g = (v % BASE) as u16;
        unit = v / BASE;
        if unit == 0 {
            return false;
        }
    }
    groups.insert(0, 1);
    true
}

impl Numeric {
    // All callers bound places. Internal operations may request extra precision.
    pub(super) fn quantize(&self, places: i32, nearest: bool) -> Self {
        if !self.is_finite() {
            return self.clone();
        }
        let scale = places.max(0);
        let keep = (self.weight + 1) * 4 + places;
        if self.is_zero() || keep >= self.digits.len() as i32 * 4 {
            return Self { dscale: scale, ..self.clone() };
        }
        if keep < 0 {
            return Self::zero(scale);
        }
        let n = ((keep + 3) / 4) as usize;
        let mut digits = self.digits.get(..n).unwrap_or_default().to_vec();
        let unit = match keep % 4 {
            1 => 1000,
            2 => 100,
            3 => 10,
            _ => 1,
        };
        let mut up = self.digit(n) >= 5000;
        if unit > 1 {
            if let Some(last) = digits.last_mut() {
                let lost = *last as i32 % unit;
                up = lost * 2 >= unit;
                *last -= lost as u16;
            }
        }
        let carry = nearest && up && increment(&mut digits, unit);
        Self::finite(self.negative(), self.weight + if carry { 1 } else { 0 }, scale, digits)
    }

    /// Round halves away from zero. Negative places round left of the point.
    pub fn round(&self, places: i32) -> Result<Self, SqlError> {
        self.quantize(places.max(-131073).min(MAX_SCALE), true).checked()
    }

    /// Discard digits toward zero. Use zero places for SQL trunc(x).
    pub fn trunc(&self, places: i32) -> Self {
        self.quantize(places.max(-131073).min(MAX_SCALE), false)
    }

    /// Smallest integer at least as large as self (also SQL ceiling).
    pub fn ceil(&self) -> Result<Self, SqlError> {
        let t = self.trunc(0);
        if self > &t { t.add(&Self::from_i64(1)) } else { Ok(t) }
    }

    /// Largest integer no greater than self.
    pub fn floor(&self) -> Result<Self, SqlError> {
        let t = self.trunc(0);
        if self < &t { t.sub(&Self::from_i64(1)) } else { Ok(t) }
    }

    /// Apply numeric(p,s), checking the integral digit limit after rounding.
    pub fn coerce(&self, p: i32, s: i32) -> Result<Self, SqlError> {
        if !(1..=1000).contains(&p) {
            return Err(SqlError::new("22023", format!("NUMERIC precision {} must be between 1 and 1000", p)));
        }
        if !(-1000..=1000).contains(&s) {
            return Err(SqlError::new("22023", format!("NUMERIC scale {} must be between -1000 and 1000", s)));
        }
        let x = self.quantize(s, true);
        if x.is_nan() || x.is_zero() || (x.is_finite() && x.exponent() < p - s) {
            return Ok(x);
        }
        let mut detail = format!("A field with precision {}, scale {} ", p, s);
        if x.is_finite() {
            let limit = if p == s { String::from("1") } else { format!("10^{}", p - s) };
            detail.push_str(&format!("must round to an absolute value less than {}.", limit));
        } else {
            detail.push_str("cannot hold an infinite value.");
        }
        Err(error("22003", "numeric field overflow").with_detail(detail))
    }

    pub(super) fn sum(&self, rhs: &Self) -> Self {
        if !self.is_finite() || !rhs.is_finite() {
            if self.is_nan() || rhs.is_nan() || (!self.is_finite() && !rhs.is_finite() && self.kind != rhs.kind) {
                return Self::empty(Nan);
            }
            return if self.is_finite() { rhs.clone() } else { self.clone() };
        }
        let scale = self.dscale.max(rhs.dscale);
        let (a, b) = if self.abs_cmp(rhs) == Ordering::Less { (rhs, self) } else { (self, rhs) };
        if b.is_zero() {
            return Self { dscale: scale, ..a.clone() };
        }
        let sign = if a.kind == b.kind { 1 } else { -1 };
        let mut carry = 0;
        let low = a.low().min(b.low());
        let mut out = Vec::with_capacity((a.weight - low + 2) as usize);
        for w in low..=a.weight {
            let total = a.at(w) + sign * b.at(w) + carry;
            carry = if total < 0 { -1 } else { total / BASE };
            out.push((total - carry * BASE) as u16);
        }
        if carry > 0 {
            out.push(1);
        }
        out.reverse();
        Self::finite(a.negative(), a.weight + carry, scale, out)
    }

    /// Addition retains the larger input scale.
    pub fn add(&self, rhs: &Self) -> Result<Self, SqlError> {
        self.sum(rhs).checked()
    }

    /// Subtract, including the indeterminate infinity cases.
    pub fn sub(&self, rhs: &Self) -> Result<Self, SqlError> {
        self.sum(&rhs.neg()).checked()
    }

    // Convolve into wide columns before propagating carries. Each column
    // receives at most the shorter operand's group count times 9999^2.
    pub(super) fn product(&self, rhs: &Self) -> Self {
        let neg = self.negative() != rhs.negative();
        if !self.is_finite() || !rhs.is_finite() {
            if self.is_nan() || rhs.is_nan() || self.is_zero() || rhs.is_zero() {
                return Self::empty(Nan);
            }
            return Self::empty(if neg { MinusInf } else { PlusInf });
        }
        let scale = self.dscale + rhs.dscale;
        if self.is_zero() || rhs.is_zero() {
            return Self::zero(scale);
        }
        let mut columns = vec![0u64; self.digits.len() + rhs.digits.len()];
        for (i, a) in self.digits.iter().enumerate() {
            if *a != 0 {
                for (col, b) in columns.iter_mut().skip(i + 1).zip(rhs.digits.iter()) {
                    *col += *a as u64 * *b as u64;
                }
            }
        }
        let mut carry = 0;
        let mut groups = Vec::with_capacity(columns.len());
        for v in columns.iter().rev() {
            carry += *v;
            groups.push((carry % 10000) as u16);
            carry /= 10000;
        }
        groups.reverse();
        Self::finite(neg, self.weight + rhs.weight + 1, scale, groups)
    }

    /// Multiply exactly, rounding only at PostgreSQL's display-scale limit.
    pub fn mul(&self, rhs: &Self) -> Result<Self, SqlError> {
        let p = self.product(rhs);
        if p.dscale > MAX_SCALE { p.quantize(MAX_SCALE, true).checked() } else { p.checked() }
    }

    pub(super) fn div_scale(&self, rhs: &Self) -> i32 {
        let mut w = self.weight - rhs.weight;
        if self.digit(0) <= rhs.digit(0) {
            w -= 1;
        }
        (16 - 4 * w).max(self.dscale).max(rhs.dscale).max(0).min(1000)
    }

    // Compute enough entire radix groups to include the first discarded
    // decimal digit. No approximation of the remainder enters rounding.
    pub(super) fn quotient(&self, rhs: &Self, scale: i32, nearest: bool) -> Result<Self, SqlError> {
        if self.is_nan() || rhs.is_nan() {
            return Ok(Self::empty(Nan));
        }
        if rhs.is_zero() {
            return Err(division_zero());
        }
        let neg = self.negative() != rhs.negative();
        if !rhs.is_finite() {
            return Ok(if self.is_finite() { Self::zero(0) } else { Self::empty(Nan) });
        }
        if !self.is_finite() {
            return Ok(Self::empty(if neg { MinusInf } else { PlusInf }));
        }
        let w = self.weight - rhs.weight;
        let count = w + 1 + (scale + 4) / 4;
        if self.is_zero() || count <= 0 {
            return Ok(Self::zero(scale.max(0)));
        }
        let n = count as usize;
        let mut result = Vec::with_capacity(n);
        if rhs.digits.len() == 1 {
            let mut carry = 0;
            let divisor = rhs.digit(0);
            for i in 0..n {
                carry = carry * BASE + self.digit(i);
                result.push((carry / divisor) as u16);
                carry %= divisor;
            }
        } else {
            // Normalization ensures the leading divisor group is >= BASE/2.
            let factor = BASE / (rhs.digit(0) + 1);
            let b = normalized(rhs, factor, false);
            let mut a = normalized(self, factor, true);
            a.resize(n + b.len(), 0);
            for i in 0..n {
                let window = a.get_mut(i..=i + b.len()).ok_or_else(overflow)?;
                result.push(divide_group(window, &b)?);
            }
        }
        Ok(Self::finite(neg, w, scale, result).quantize(scale, nearest))
    }

    /// SQL /, choosing at least 16 significant digits by leading groups.
    pub fn div(&self, rhs: &Self) -> Result<Self, SqlError> {
        self.quotient(rhs, self.div_scale(rhs), true)?.checked()
    }

    /// SQL div(a,b) truncates the exact quotient toward zero.
    pub fn div_trunc(&self, rhs: &Self) -> Result<Self, SqlError> {
        self.quotient(rhs, 0, false)?.checked()
    }

    /// SQL % has the dividend's sign and the larger operand scale.
    pub fn modulo(&self, rhs: &Self) -> Result<Self, SqlError> {
        if self.is_nan() || rhs.is_nan() {
            return Ok(Self::empty(Nan));
        }
        if rhs.is_zero() {
            return Err(division_zero());
        }
        if !self.is_finite() {
            return Ok(Self::empty(Nan));
        }
        if !rhs.is_finite() {
            return Ok(self.clone());
        }
        let q = self.quotient(rhs, 0, false)?;
        Ok(self.sum(&q.product(rhs).neg()))
    }
}

fn normalized(x: &Numeric, factor: i32, leading: bool) -> Vec<i32> {
    let mut carry = 0;
    let mut out = Vec::new();
    for d in x.digits.iter().rev() {
        carry += *d as i32 * factor;
        out.push(carry % BASE);
        carry /= BASE;
    }
    if leading {
        out.push(carry);
    }
    out.reverse();
    out
}

// One step of normalized long division. The two-group estimate never
// undershoots, and at most two add-backs correct an overestimate.
fn divide_group(a: &mut [i32], b: &[i32]) -> Result<u16, SqlError> {
    let (hi, rest) = a.split_first_mut().ok_or_else(overflow)?;
    let next = *rest.first().ok_or_else(overflow)?;
    let divisor = *b.first().ok_or_else(overflow)?;
    let mut q = ((*hi * BASE + next) / divisor).min(BASE - 1);
    let mut borrow = 0;
    for (x, y) in rest.iter_mut().zip(b.iter()).rev() {
        let t = q * *y + borrow - *x;
        borrow = (t + BASE - 1) / BASE;
        *x = borrow * BASE - t;
    }
    *hi -= borrow;
    for _ in 0..2 {
        if *hi >= 0 {
            break;
        }
        q -= 1;
        let mut carry = 0;
        for (x, y) in rest.iter_mut().zip(b.iter()).rev() {
            let t = *x + *y + carry;
            *x = t % BASE;
            carry = t / BASE;
        }
        *hi += carry;
    }
    Ok(q as u16)
}
