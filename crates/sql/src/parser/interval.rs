//! The fields of an `INTERVAL` type, `YEAR` to `SECOND(p)`: in a type name
//! and after an interval literal.
use super::*;

/// PostgreSQL's field bits, as `INTERVAL_MASK` numbers them.
const FIELDS: [(&str, i64); 6] = [("year", 4), ("month", 2), ("day", 8), ("hour", 1024), ("minute", 2048), ("second", 4096)];

impl<'a> Parser<'a> {
    fn interval_field(&mut self) -> Option<usize> {
        let found = FIELDS.iter().position(|f| self.is_kw(f.0))?;
        self.bump();
        Some(found)
    }

    /// The modifiers of `interval YEAR TO MONTH`: `[precision, mask]` with
    /// -1 for no precision, or none when no field follows.
    pub(super) fn interval_fields(&mut self) -> Result<Vec<i64>, SqlError> {
        let Some(first) = self.interval_field() else { return Ok(Vec::new()); };
        let mut last = first;
        if self.is_kw("to") {
            // YEAR TO MONTH, or DAY, HOUR or MINUTE to a later field of the day.
            let ends = match first { 0 => 1..=1, 2..=4 => first.saturating_add(1)..=5, _ => return Ok(vec![-1, mask(first, first)]) };
            self.bump();
            if !ends.clone().any(|n| FIELDS.get(n).is_some_and(|f| self.is_kw(f.0))) { return Err(self.unexpected()); }
            last = self.interval_field().ok_or_else(|| self.unexpected())?;
        }
        let mut precision = -1;
        if last == 5 {
            if let Some(&p) = self.type_modifiers()?.first() {
                if p < 0 { return Err(self.unexpected()); }
                precision = p;
            }
        }
        Ok(vec![precision, mask(first, last)])
    }
}

fn mask(first: usize, last: usize) -> i64 {
    FIELDS.iter().skip(first).take(last.saturating_sub(first).saturating_add(1)).fold(0, |m, f| m | f.1)
}
