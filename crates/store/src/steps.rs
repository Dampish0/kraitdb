//! How nextval moves a sequence's counter.
use crate::sequence::{Change, Counter};
use types::SqlError;

/// PostgreSQL logs this many values ahead of the live counter.
const SEQ_LOG_VALS: i64 = 32;

fn invalid() -> SqlError { SqlError::new("XX001", "invalid sequence".to_string()) }

/// What a sequence's definition says about its values.
#[derive(Clone, Copy)]
pub struct Steps {
    pub min: i64,
    pub max: i64,
    pub step: i64,
    pub cycle: bool,
    pub cache: i64,
}

impl Steps {
    /// PostgreSQL's nextval_internal: hand out up to CACHE values, never
    /// across a cycle boundary, and log SEQ_LOG_VALS more when the logged
    /// room runs out. Returns the first and last values handed out.
    /// Computed in O(1): it runs under the cluster-wide counter lock, and
    /// CACHE may be huge.
    pub fn allocate(&self, name: &str, c: Counter) -> Result<((i64,i64),Change),SqlError> {
        let cache = self.cache as i128;
        let step = self.step as i128;
        let (min, max) = (self.min as i128, self.max as i128);
        let (mut fetch, mut log, mut count) = (cache, c.log as i128, 0i128);
        let (mut result, mut last, mut next) = (c.value as i128, c.value as i128, c.value as i128);
        if !c.called {
            count = 1;
            fetch -= 1;
        }
        let logit = log < fetch || !c.called;
        if logit {
            fetch = fetch.checked_add(SEQ_LOG_VALS as i128).filter(|f| *f <= i64::MAX as i128).ok_or_else(invalid)?;
            log = fetch;
        }
        // The first value after a called counter may wrap (or fail); later
        // steps stop at the bound instead.
        if fetch > 0 && count == 0 {
            let n = next + step;
            if n >= min && n <= max { next = n; } else {
                let (what,limit,wrap) = if step > 0 { ("maximum",max,min) } else { ("minimum",min,max) };
                if !self.cycle {
                    return Err(SqlError::new("2200H",format!("nextval: reached {} value of sequence \"{}\" ({})",what,name,limit)));
                }
                next = wrap;
            }
            fetch -= 1;
            log -= 1;
            count = 1;
            last = next;
            result = next;
        }
        if fetch > 0 {
            let room = if step > 0 { (max - next) / step } else { (next - min) / -step };
            let steps = fetch.min(room.max(0));
            let handed = steps.min((cache - count).max(0));
            if handed > 0 { last = next + handed * step; }
            log -= handed;
            next += steps * step;
            fetch -= steps;
        }
        log -= fetch;
        let narrow = |v: i128| i64::try_from(v).map_err(|_| invalid());
        let live = Counter { value: narrow(last)?, called: true, log: narrow(log.max(i64::MIN as i128))? };
        let logged = if logit { Some((narrow(next)?,true)) } else { None };
        Ok(((narrow(result)?,narrow(last)?),(live, logged)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The direct port of PostgreSQL's loop, as the reference.
    fn looped(s: &Steps, c: Counter) -> Result<((i64,i64),Change),SqlError> {
        let cache = s.cache;
        let (mut fetch, mut log, mut count) = (cache, c.log, 0i64);
        let (mut result, mut last, mut next) = (c.value, c.value, c.value);
        if !c.called {
            count = 1;
            fetch = fetch.checked_sub(1).ok_or_else(invalid)?;
        }
        let logit = log < fetch || !c.called;
        if logit {
            fetch = fetch.checked_add(SEQ_LOG_VALS).ok_or_else(invalid)?;
            log = fetch;
        }
        while fetch > 0 {
            match next.checked_add(s.step).filter(|n| *n >= s.min && *n <= s.max) {
                Some(n) => next = n,
                None => {
                    if count > 0 { break; }
                    if !s.cycle { return Err(SqlError::new("2200H", String::new())); }
                    next = if s.step > 0 { s.min } else { s.max };
                }
            }
            fetch -= 1;
            if count < cache {
                log -= 1;
                count += 1;
                last = next;
                if count == 1 { result = next; }
            }
        }
        log -= fetch;
        let live = Counter { value: last, called: true, log };
        Ok(((result,last),(live, if logit { Some((next,true)) } else { None })))
    }

    fn seq(min: i64, max: i64, step: i64, cycle: bool, cache: i64) -> Steps { Steps { min, max, step, cycle, cache } }

    #[test]
    fn allocation_matches_the_loop() {
        let mut cases = 0;
        for &(min,max) in &[(1i64,10i64),(-5,5),(1,100),(i64::MIN,i64::MAX),(-100,-1)] {
            for &step in &[1i64,2,3,7,-1,-2,-3,i64::MAX,i64::MIN] {
                for &cycle in &[false,true] {
                    for &cache in &[1i64,2,5,20,33,40] {
                        let s = seq(min,max,step,cycle,cache);
                        let mut values: Vec<i64> = vec![min,max,0,1,-1];
                        for v in [min.saturating_add(1),max.saturating_sub(1),min.saturating_add(3),max.saturating_sub(3)] { values.push(v); }
                        for &value in &values {
                            if value < min || value > max { continue; }
                            for &called in &[false,true] {
                                for &log in &[0i64,1,5,31,32,40] {
                                    let c = Counter { value, called, log };
                                    let (a, b) = (s.allocate("s",c), looped(&s,c));
                                    match (a, b) {
                                        (Ok(x), Ok(y)) => assert!(x == y),
                                        (Err(x), Err(y)) => assert!(x.code == y.code),
                                        _ => panic!("allocation differs"),
                                    }
                                    cases += 1;
                                }
                            }
                        }
                    }
                }
            }
        }
        assert!(cases > 1000);
        // A huge CACHE is answered at once, stopping at the bound.
        let s = seq(1,i64::MAX,1,false,10_000_000_000);
        let got = s.allocate("s",Counter { value: 1, called: false, log: 0 });
        let Ok(((first,last),(live,logged))) = got else { panic!("huge cache") };
        assert!(first == 1 && last == 10_000_000_000 && live.value == last && live.log == 32);
        assert!(logged == Some((10_000_000_032,true)));
    }
}
