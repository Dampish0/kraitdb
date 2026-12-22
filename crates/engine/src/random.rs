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

/// A number from `low` to `high`, both included.
fn between(state: &mut (u64,u64),low: i64,high: i64) -> Result<i64,SqlError> {
    if low > high { return Err(SqlError::new("22023","lower bound must be less than or equal to upper bound".to_string())); }
    if low == high { return Ok(low); }
    let range = high.wrapping_sub(low) as u64;
    let shift = range.leading_zeros();
    // Under half of the draws are over the range.
    for _ in 0..1000 {
        let v = next(state) >> shift;
        if v <= range { return Ok(low.wrapping_add(v as i64)); }
    }
    Ok(low)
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
