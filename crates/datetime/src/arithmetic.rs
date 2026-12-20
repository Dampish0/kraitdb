//! Arithmetic on validated values. Widen before operating, then check each
//! PostgreSQL storage boundary before narrowing.

use super::*;

fn operands() -> SqlError { err("42883","incompatible temporal operands") }

fn as_interval(v: Temporal) -> Res<(i128,i128,i128)> {
    match v.0 {
        I(m,d,t) => Ok((m as i128,d as i128,t as i128)),
        _ => Err(operands()),
    }
}

fn finite_difference(a: i64, b: i64) -> Res<i64> {
    a.checked_sub(b).ok_or_else(|| range(Interval))
}

fn sign_result(k: Kind, a: i32, b: i32) -> Res<Temporal> {
    if a+b == 0 { Err(range(k)) } else { infinite(k,a+b < 0) }
}

impl Temporal {
    /// Date plus signed days.
    pub fn add_days(self, n: i32) -> Res<Self> {
        self.shift_days(n as i64)
    }

    /// Date minus signed days, including i32::MIN.
    pub fn sub_days(self, n: i32) -> Res<Self> {
        self.shift_days(-(n as i64))
    }

    fn shift_days(self, n: i64) -> Res<Self> {
        match self.0 {
            D(d) if self.isfinite() => date(d as i64 + n),
            D(_) => Ok(self),
            _ => Err(operands()),
        }
    }

    /// SQL date minus date.
    pub fn days_since(self, rhs: Self) -> Res<i32> {
        match (self.0,rhs.0) {
            (D(a),D(b)) if self.isfinite() && rhs.isfinite() => Ok(a-b),
            (D(_),D(_)) => Err(err("22008","cannot subtract infinite dates")),
            _ => Err(operands()),
        }
    }

    /// SQL addition. The zone matters for month arithmetic on instants.
    pub fn add(self, rhs: Self, zone: Zone) -> Res<Self> {
        match (self.0,rhs.0) {
            (D(d),T(t)) | (T(t),D(d)) => {
                if d == i32::MIN || d == i32::MAX { return infinite(Timestamp,d < 0); }
                stamp(Timestamp,d as i128 * DAY as i128 + t as i128)
                    .map_err(|_| err("22008","date out of range for timestamp"))
            }
            (_,I(..)) => self.shift(rhs,zone,1),
            (I(..),_) => rhs.shift(self,zone,1),
            _ => Err(operands()),
        }
    }

    /// SQL subtraction, except date-date which returns an integer via days_since.
    pub fn sub(self, rhs: Self, zone: Zone) -> Res<Self> {
        match (self.0,rhs.0) {
            (_,I(..)) => self.shift(rhs,zone,-1),
            (T(a),T(b)) => interval(0,0,(a-b) as i128),
            (Ts(a),Ts(b)) | (Tz(a),Tz(b)) => {
                if !self.isfinite() || !rhs.isfinite() {
                    return sign_result(Interval,self.infinity(),-rhs.infinity());
                }
                let v = finite_difference(a,b)?;
                interval(0,(v/DAY) as i128,(v%DAY) as i128)
            }
            _ => Err(operands()),
        }
    }

    fn shift(self, rhs: Self, zone: Zone, sign: i32) -> Res<Self> {
        let k = if self.kind() == Date { Timestamp } else { self.kind() };
        if !self.isfinite() || !rhs.isfinite() {
            if k == Time {
                return Err(err("22008",if sign > 0 { "cannot add infinite interval to time" }
                    else { "cannot subtract infinite interval from time" }));
            }
            return sign_result(k,self.infinity(),sign*rhs.infinity());
        }
        let (m,d,t) = as_interval(rhs)?;
        let s = sign as i128;
        match self.0 {
            I(a,b,c) => interval(a as i128 + s*m,b as i128 + s*d,c as i128 + s*t),
            T(a) => Ok(Temporal(T((a as i128 + s*t).rem_euclid(DAY as i128) as i64))),
            _ => {
                let (mut n,clock) = self.local(zone);
                if self.kind() == Date && n as i128 * DAY as i128 >= END_TS as i128 {
                    return Err(err("22008","date out of range for timestamp"));
                }
                if m != 0 {
                    let (y,mon,day) = civil(n);
                    let pos = y*12 + mon-1 + (s*m) as i64;
                    let year = pos.div_euclid(12);
                    let month = pos.rem_euclid(12)+1;
                    n = days(year,month,day.min(month_days(year,month)));
                    local_stamp(k,n,clock,zone)?;
                }
                n += (s*d) as i64;
                let base = local_stamp(k,n,clock,zone)?;
                stamp(k,base.span()+s*t)
            }
        }
    }

    /// Interval unary minus.
    pub fn negate(self) -> Res<Self> {
        let (m,d,t) = as_interval(self)?;
        if !self.isfinite() { return infinite(Interval,m > 0); }
        interval(-m,-d,-t)
    }

    /// SQL interval * float8.
    pub fn mul(self, factor: f64) -> Res<Self> { self.scale(factor,false) }

    /// SQL interval / float8. Do each division directly to avoid reciprocal rounding.
    pub fn div(self, divisor: f64) -> Res<Self> { self.scale(divisor,true) }

    fn scale(self, f: f64, divide: bool) -> Res<Self> {
        let (m,d,t) = as_interval(self)?;
        if divide && f == 0.0 { return Err(err("22012","division by zero")); }
        if f.is_nan() { return Err(range(Interval)); }
        if !self.isfinite() || (!divide && f.is_infinite()) {
            if f == 0.0 || self.span() == 0 || (divide && f.is_infinite()) {
                return Err(range(Interval));
            }
            return infinite(Interval,(self.span() < 0) != (f < 0.0));
        }
        let apply = |n: i128| if divide { n as f64 / f } else { n as f64 * f };
        let months = apply(m);
        let days = apply(d);
        let time = apply(t);
        if months.abs() > 2147483648.0 || days.abs() > 2147483648.0 || !time.is_finite() {
            return Err(range(Interval));
        }
        // Round the cascaded fractions at PostgreSQL's six decimal places
        // before separating whole days, avoiding a spurious 23:59:60.
        let round6 = |v: f64| (v*1e6).round_ties_even()/1e6;
        let extra = round6(months.fract()*30.0);
        let mut seconds = round6((days.fract()+extra.fract())*86400.0);
        let mut whole = days as i128 + extra as i128;
        if seconds.abs() >= 86400.0 {
            let carry = (seconds/86400.0) as i128;
            whole += carry;
            seconds -= carry as f64 * 86400.0;
        }
        interval(months as i128,whole,(time + seconds*1e6).round_ties_even() as i128)
    }

    /// Move whole 30-day periods into months.
    pub fn justify_days(self) -> Res<Self> { self.justify(true,false) }
    /// Move whole 24-hour periods into days.
    pub fn justify_hours(self) -> Res<Self> { self.justify(false,true) }
    /// Perform both carries and make all nonzero fields agree in sign.
    pub fn justify_interval(self) -> Res<Self> { self.justify(true,true) }

    fn justify(self, months: bool, hours: bool) -> Res<Self> {
        let (mut m,mut d,mut t) = as_interval(self)?;
        if !self.isfinite() { return Ok(self); }
        let day = DAY as i128;
        if hours {
            d += t/day;
            t %= day;
        }
        if months {
            m += d/30;
            d %= 30;
            let rem = d*day + if hours { t } else { 0 };
            if m > 0 && rem < 0 { m -= 1; d += 30; }
            if m < 0 && rem > 0 { m += 1; d -= 30; }
        }
        if hours {
            if d > 0 && t < 0 { d -= 1; t += day; }
            if d < 0 && t > 0 { d += 1; t -= day; }
        }
        interval(m,d,t)
    }

    /// Symbolic difference. Borrow days from the earlier argument's month.
    pub fn age(self, rhs: Self, zone: Zone) -> Res<Self> {
        if self.kind() != rhs.kind() || !matches!(self.0,Ts(_) | Tz(_)) { return Err(operands()); }
        if !self.isfinite() || !rhs.isfinite() {
            return sign_result(Interval,self.infinity(),-rhs.infinity());
        }
        let (a,b,sign) = if self < rhs { (rhs,self,-1) } else { (self,rhs,1) };
        let (end,t1) = a.local(zone);
        let (start,t2) = b.local(zone);
        let (y,m,d) = civil(end);
        let (y0,m0,d0) = civil(start);
        let mut mon = 12*(y-y0)+m-m0;
        let mut day = d-d0;
        let mut t = t1-t2;
        if t < 0 { day -= 1; t += DAY; }
        while day < 0 { day += month_days(y0,m0); mon -= 1; }
        interval(sign*mon as i128, sign*day as i128, sign*t as i128)
    }

    /// Bin timestamps by elapsed time, flooring negative offsets toward the past.
    pub fn date_bin(self, stride: Self, origin: Self) -> Res<Self> {
        if !matches!(self.0,Ts(_) | Tz(_)) || self.kind() != origin.kind() { return Err(operands()); }
        if !self.isfinite() { return Ok(self); }
        if !origin.isfinite() { return Err(err("22008","origin out of range")); }
        if !stride.isfinite() { return Err(err("22008","timestamps cannot be binned into infinite intervals")); }
        let (m,d,t) = as_interval(stride)?;
        if m != 0 { return Err(err("0A000","timestamps cannot be binned into intervals containing months or years")); }
        let width = d*DAY as i128 + t;
        if width < i64::MIN as i128 || width > i64::MAX as i128 { return Err(range(Interval)); }
        if width <= 0 { return Err(err("22008","stride must be greater than zero")); }
        let delta = finite_difference(self.span() as i64,origin.span() as i64)?;
        stamp(self.kind(),self.span() - (delta as i128).rem_euclid(width))
    }
}

impl Session {
    /// One-argument age uses the current local midnight as the first argument.
    pub fn age(self, value: Temporal) -> Res<Temporal> {
        self.parse(value.kind(),"today")?.age(value,self.zone)
    }
}
