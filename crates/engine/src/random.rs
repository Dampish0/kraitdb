//! `random()`, `random_normal()` and `setseed()`: PostgreSQL's xoroshiro128**
//! generator, so that a seed gives the same numbers as there.
use super::*;

/// The state of a session's generator, zero until it is first used.
pub(super) type Prng = std::sync::Arc<std::sync::Mutex<(u64,u64)>>;

fn splitmix(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut v = *state;
    v = (v ^ (v >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    v = (v ^ (v >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    v ^ (v >> 31)
}

fn seeded(mut seed: u64) -> (u64,u64) {
    let s0 = splitmix(&mut seed);
    (s0,splitmix(&mut seed))
}

fn next(state: &mut (u64,u64)) -> u64 {
    let (s0,sx) = (state.0,state.1 ^ state.0);
    let value = s0.wrapping_mul(5).rotate_left(7).wrapping_mul(9);
    *state = (s0.rotate_left(24) ^ sx ^ (sx << 16),sx.rotate_left(37));
    value
}

/// A number in [0, 1).
fn unit(state: &mut (u64,u64)) -> f64 { (next(state) >> 12) as f64 * (1.0 / 4_503_599_627_370_496.0) }

/// A number from 0 to `range`, included.
fn below(state: &mut (u64,u64),range: u64) -> u64 {
    if range == 0 { return 0; }
    let shift = range.leading_zeros();
    // Under half of the draws are over the range.
    for _ in 0..1000 {
        let v = next(state) >> shift;
        if v <= range { return v; }
    }
    0
}

fn reversed() -> SqlError { SqlError::new("22023","lower bound must be less than or equal to upper bound".to_string()) }

/// A numeric from `low` to `high`, both included, with the larger scale of
/// the two. It draws four decimal digits at a time, as PostgreSQL does.
fn numeric(state: &mut (u64,u64),low: &types::Numeric,high: &types::Numeric) -> Result<types::Numeric,SqlError> {
    for (n,side) in [(low,"lower"),(high,"upper")] {
        let what = if n.is_nan() { "NaN" } else if !n.is_finite() { "infinity" } else { continue };
        return Err(SqlError::new("22023",format!("{} bound cannot be {}",side,what)));
    }
    let scale = usize::try_from(low.scale().max(high.scale()).unwrap_or(0)).unwrap_or(0);
    let length = high.sub(low)?;
    if length < types::Numeric::from_i64(0) { return Err(reversed()); }
    if length.is_zero() { return length.add(low); }
    // The length as groups of four digits around the decimal point.
    let text = length.to_string();
    let (whole,fraction) = text.split_once('.').unwrap_or((text.as_str(),""));
    let groups = scale.div_ceil(4);
    let lead = whole.len().div_ceil(4).saturating_mul(4);
    let digits = format!("{:0>lead$}{:0<tail$}",whole,fraction,lead = lead,tail = groups.saturating_mul(4));
    let first = digits.bytes().position(|b| b != b'0').unwrap_or(0) / 4;
    let count = (digits.len() / 4).saturating_sub(first);
    // The last group must be a multiple of this.
    let step = 10u64.saturating_pow(u32::try_from(groups.saturating_mul(4).saturating_sub(scale)).unwrap_or(0));
    let leading = count.min(4);
    let start = first.saturating_mul(4);
    let bound = digits.get(start..start.saturating_add(leading.saturating_mul(4))).and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
    let point = (lead / 4).saturating_sub(first);
    // More than half of the draws are in the range.
    for _ in 0..1000 {
        let head = if leading == count { below(state,bound / step).saturating_mul(step) } else { below(state,bound) };
        let mut drawn = format!("{:0>width$}",head,width = leading.saturating_mul(4));
        let full = if step == 1 { count } else { count.saturating_sub(1) };
        let mut n = leading;
        while n.saturating_add(3) < full {
            // The lowest four digits of a draw come first.
            let mut four = below(state,9_999_999_999_999_999);
            for _ in 0..4 {
                drawn.push_str(&format!("{:04}",four % 10_000));
                four /= 10_000;
            }
            n = n.saturating_add(4);
        }
        while n < full {
            drawn.push_str(&format!("{:04}",below(state,9999)));
            n = n.saturating_add(1);
        }
        if n < count { drawn.push_str(&format!("{:04}",below(state,(10_000 / step).saturating_sub(1)).saturating_mul(step))); }
        // Leading groups that the length has only after the point.
        let zeros = first.saturating_sub(lead / 4).saturating_mul(4);
        let split = point.saturating_mul(4).min(drawn.len());
        let (a,b) = (drawn.get(..split).unwrap_or(""),drawn.get(split..).unwrap_or(""));
        let fraction = format!("{:0>zeros$}{}","",b,zeros = zeros);
        let text = format!("0{}.{}",a,fraction.get(..scale).unwrap_or(&fraction));
        let found = types::Numeric::parse(text.trim_end_matches('.'))?;
        if found <= length { return found.add(low); }
    }
    length.add(low)
}

/// A number from `low` to `high`, both included.
fn between(state: &mut (u64,u64),low: i64,high: i64) -> Result<i64,SqlError> {
    if low > high { return Err(reversed()); }
    Ok(low.wrapping_add(below(state,high.wrapping_sub(low) as u64) as i64))
}

impl Engine {
    fn draw<T>(&self,f: impl FnOnce(&mut (u64,u64)) -> T) -> Result<T,SqlError> {
        let mut state = self.settings.prng.lock().map_err(|_| SqlError::new("XX000","random state lost".to_string()))?;
        if *state == (0,0) {
            let bytes = builtins::uuid::gen_random_uuid()?.send();
            *state = seeded(bytes.iter().fold(0u64,|n,&b| n.rotate_left(8) ^ u64::from(b)));
        }
        Ok(f(&mut state))
    }

    /// The functions of this module; the arguments are not NULL.
    pub(super) fn random_function(&self,name: &str,a: &[Value]) -> Result<Value,SqlError> {
        use Value::*;
        match (name,a) {
            ("random",[]) => Ok(Float8(self.draw(unit)?)),
            ("random",[Int4(low),Int4(high)]) => {
                let n = self.draw(|s| between(s,i64::from(*low),i64::from(*high)))??;
                Ok(Int4(i32::try_from(n).map_err(|_| scalar::bad())?))
            }
            ("random",[Int8(low),Int8(high)]) => Ok(Int8(self.draw(|s| between(s,*low,*high))??)),
            ("random",[Number(low),Number(high)]) => Ok(Number(self.draw(|s| numeric(s,low,high))??)),
            ("random_normal",_) => {
                let number = |i: usize,or: f64| match a.get(i) { Some(Float8(x)) => *x, _ => or };
                let (mean,deviation) = (number(0,0.0),number(1,1.0));
                let z = self.draw(|s| {
                    let (u,v) = (1.0 - unit(s),1.0 - unit(s));
                    (-2.0 * u.ln()).sqrt() * (2.0 * builtins::math::PI * v).sin()
                })?;
                Ok(Float8(mean + deviation * z))
            }
            ("setseed",[Float8(seed)]) => {
                if !(-1.0..=1.0).contains(seed) {
                    return Err(SqlError::new("22023",format!("setseed parameter {} is out of allowed range [-1,1]",
                        types::format_text(&Float8(*seed)).unwrap_or_default())));
                }
                let seed = (((1u64 << 52) - 1) as f64 * *seed) as i64 as u64;
                self.draw(|s| *s = seeded(seed))?;
                Ok(Text(String::new()))
            }
            _ => Err(scalar::bad()),
        }
    }
}
