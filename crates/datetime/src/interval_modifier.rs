//! The type modifiers of date and time types: how many digits of the seconds'
//! fraction stay. The one of `interval` also has a mask of fields in the high
//! half, as PostgreSQL packs it.

use super::*;

/// The modifier that keeps every field, and the precision that keeps every digit.
pub const INTERVAL_ALL_FIELDS: i32 = 0x7fff;
pub const INTERVAL_ANY_PRECISION: i32 = 0xffff;

/// The field bits in order, from the largest field.
const FIELDS: [(&str, i32); 6] = [("year", 4), ("month", 2), ("day", 8), ("hour", 1024), ("minute", 2048), ("second", 4096)];

/// The words of the fields, as in `day to second`; empty for every field.
pub fn interval_fields(typmod: i32) -> String {
    let mask = (typmod >> 16) & INTERVAL_ALL_FIELDS;
    if mask == INTERVAL_ALL_FIELDS { return String::new(); }
    let mut named = FIELDS.iter().filter(|f| mask & f.1 != 0).map(|f| f.0);
    let Some(first) = named.next() else { return String::new(); };
    match named.last() {
        Some(last) => format!("{} to {}", first, last),
        None => first.to_string(),
    }
}

/// `time` rounded to `precision` digits after the second, halves away from zero.
fn round(time: i64, precision: i32) -> Option<i64> {
    let scale: i64 = match precision { 0 => 1_000_000, 1 => 100_000, 2 => 10_000, 3 => 1_000, 4 => 100, 5 => 10, _ => return Some(time) };
    let half = scale / 2;
    let rounded = time.checked_add(if time < 0 { -half } else { half })?;
    Some(rounded - rounded % scale)
}

/// `value` rounded to the precision of `typmod`, and an interval also cut to
/// its fields. An infinite value and a date stay as they are.
pub fn temporal_modify(value: &Temporal, typmod: i32) -> Result<Temporal, SqlError> {
    if typmod >= 0 && value.isfinite() {
        match value.0 {
            Repr::T(t) => return Ok(Temporal(Repr::T(round(t, typmod).ok_or_else(|| range(Time))?))),
            Repr::Ts(t) => return Ok(Temporal(Repr::Ts(round(t, typmod).ok_or_else(|| range(Timestamp))?))),
            Repr::Tz(t) => return Ok(Temporal(Repr::Tz(round(t, typmod).ok_or_else(|| range(Timestamptz))?))),
            _ => {}
        }
    }
    let Repr::I(mut months, mut days, mut time) = value.0 else { return Ok(*value); };
    if typmod < 0 || !value.isfinite() { return Ok(*value); }
    let mask = (typmod >> 16) & INTERVAL_ALL_FIELDS;
    let has = |bit: i32| mask & bit != 0;
    if mask != INTERVAL_ALL_FIELDS && !has(4096) {
        let unit = if has(2048) { MINUTE } else if has(1024) { HOUR } else { 0 };
        if unit != 0 {
            time -= time % unit;
        } else {
            time = 0;
            if !has(8) {
                days = 0;
                if !has(2) { months -= months % 12; }
            }
        }
    }
    let precision = typmod & INTERVAL_ANY_PRECISION;
    time = round(time, precision).ok_or_else(|| range(Interval))?;
    interval::interval(months as i128, days as i128, time as i128)
}
