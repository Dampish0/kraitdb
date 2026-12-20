//! Floating point moments and ordered-set final functions.
use super::*;

pub fn pair(name: &str) -> Option<&'static str> {
    ["corr","covar_pop","covar_samp","regr_avgx","regr_avgy","regr_count",
     "regr_intercept","regr_r2","regr_slope","regr_sxx","regr_sxy","regr_syy"]
        .into_iter().find(|&s| s == name)
}

/// Corrected sums of products avoid subtracting two nearly equal squares.
/// PostgreSQL accumulates the independent variable in the second argument.
#[derive(Clone, Default)]
pub struct Moments {
    n: i64,
    x: f64,
    y: f64,
    xx: f64,
    yy: f64,
    xy: f64,
}

impl Moments {
    pub fn add(&mut self, op: &str, y: Value, x: Value) -> Result<(), SqlError> {
        let y = match y { Value::Float8(v) => v, _ => return Ok(()) };
        let x = match x { Value::Float8(v) => v, _ if pair(op).is_none() => y, _ => return Ok(()) };
        let old = self.n as f64;
        self.n = self.n.saturating_add(1);
        let n = self.n as f64;
        let finite = self.x.is_finite() && self.y.is_finite() && x.is_finite() && y.is_finite();
        self.x += x;
        self.y += y;
        if old > 0.0 {
            let a = x * n - self.x;
            let b = y * n - self.y;
            let scale = 1.0 / (n * old);
            self.xx += a * a * scale;
            self.yy += b * b * scale;
            self.xy += a * b * scale;
        } else {
            if !x.is_finite() { self.xx = f64::NAN; self.xy = f64::NAN; }
            if !y.is_finite() { self.yy = f64::NAN; self.xy = f64::NAN; }
        }
        if finite && [self.x,self.y,self.xx,self.xy,self.yy].iter().any(|v| v.is_infinite()) {
            return Err(SqlError::new("22003","value out of range: overflow".to_string()));
        }
        Ok(())
    }

    /// Parallel form of the corrected sum-of-products update.
    pub fn merge(&mut self, rhs: &Moments) -> Result<(),SqlError> {
        if rhs.n == 0 { return Ok(()); }
        if self.n == 0 { *self = rhs.clone(); return Ok(()); }
        let a = self.n as f64;
        let b = rhs.n as f64;
        let dx = self.x/a - rhs.x/b;
        let dy = self.y/a - rhs.y/b;
        let scale = a*b/(a+b);
        self.n = self.n.checked_add(rhs.n).ok_or_else(scalar::bad)?;
        self.xx += rhs.xx + dx*dx*scale;
        self.xy += rhs.xy + dx*dy*scale;
        self.yy += rhs.yy + dy*dy*scale;
        self.x += rhs.x;
        self.y += rhs.y;
        Ok(())
    }

    pub fn finish(&self, op: &str) -> Value {
        if op == "regr_count" { return Value::Int8(self.n); }
        let n = self.n as f64;
        if n == 0.0 || (op.ends_with("_samp") && n < 2.0) { return Value::Null; }
        let (xx,xy,yy) = (self.xx,self.xy,self.yy);
        Value::Float8(match op {
            "var_pop" => xx / n, "var_samp" => xx / (n - 1.0),
            "stddev_pop" => (xx / n).sqrt(), "stddev_samp" => (xx / (n - 1.0)).sqrt(),
            "covar_pop" => xy / n, "covar_samp" => xy / (n - 1.0),
            "regr_avgx" => self.x / n, "regr_avgy" => self.y / n,
            "regr_sxx" => xx, "regr_sxy" => xy, "regr_syy" => yy,
            _ if xx == 0.0 => return Value::Null,
            "regr_slope" => xy / xx,
            "regr_intercept" => (self.y - self.x * xy / xx) / n,
            "regr_r2" if yy == 0.0 => 1.0,
            "regr_r2" => xy * xy / (xx * yy),
            "corr" if yy != 0.0 => xy / (xx * yy).sqrt(),
            _ => return Value::Null,
        })
    }
}

pub type Item = (Row,Value,Value);

/// Input is already ordered, including any explicit NULL placement.
pub fn ordered(op: &str, items: &[Item], direct: Value, keys: &[SortKey]) -> Result<Value,SqlError> {
    let n = items.len();
    let get = |i| items.get(i).map(|item: &Item| item.1.clone()).unwrap_or(Value::Null);
    if op == "mode" {
        let (mut run,mut best,mut result) = (0usize,0usize,Value::Null);
        let mut last = Value::Null;
        for (_,v,_) in items {
            run = if types::compare(&last,v)? == Some(Ordering::Equal) { run.saturating_add(1) } else { 1 };
            if run > best { result = v.clone(); best = run; }
            last = v.clone();
        }
        return Ok(result);
    }
    if op.starts_with("percentile") {
        let p = match direct { Value::Float8(p) => p, _ => return Ok(Value::Null) };
        if !(p >= 0.0 && p <= 1.0) {
            return Err(SqlError::new("22003",format!("percentile value {} is not between 0 and 1",types::format_float8(p))));
        }
        if n == 0 { return Ok(Value::Null); }
        if op == "percentile_disc" { return Ok(get(((p * n as f64).ceil() as usize).saturating_sub(1))); }
        let x = p * n.saturating_sub(1) as f64;
        let i = x as usize;
        if x == i as f64 { return Ok(get(i)); }
        return match (get(i),get(i.saturating_add(1))) {
            (Value::Float8(a),Value::Float8(b)) => Ok(Value::Float8(a + (x - i as f64) * (b - a))),
            _ => Err(scalar::bad()),
        };
    }
    let mut less = 0i64;
    let mut equal = 0i64;
    let mut dense = 0i64;
    let mut last: Option<&Row> = None;
    for (row,_,_) in items {
        match compare_keys(row,std::slice::from_ref(&direct),keys) {
            Ordering::Less => {
                less = less.saturating_add(1);
                if last.map_or(true,|prev| compare_keys(prev,row,keys) != Ordering::Equal) { dense = dense.saturating_add(1); }
                last = Some(row);
            }
            Ordering::Equal => equal = equal.saturating_add(1),
            Ordering::Greater => break,
        }
    }
    Ok(match op {
        "rank" => Value::Int8(less.saturating_add(1)),
        "dense_rank" => Value::Int8(dense.saturating_add(1)),
        "percent_rank" => Value::Float8(if n == 0 { 0.0 } else { less as f64 / n as f64 }),
        _ => Value::Float8((less as f64 + equal as f64 + 1.0) / (n as f64 + 1.0)),
    })
}
