//! Gregorian day arithmetic. March starts each calculation year so the leap
//! day always falls at its end. Internal year zero means 1 BC.

use super::*;

pub(super) fn month_days(y: i64, m: i64) -> i64 {
    match m {
        2 if y % 4 == 0 && (y % 100 != 0 || y % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// The callers bound years to signed 32-bit or smaller calendar offsets.
pub(super) fn days(y: i64, m: i64, d: i64) -> i64 {
    let a = if m <= 2 { y - 1 } else { y };
    let b = if m <= 2 { m + 9 } else { m - 3 };
    a * 365 + a.div_euclid(4) - a.div_euclid(100) + a.div_euclid(400)
        + (153 * b + 2) / 5 + d - 730426
}

/// Invert the day count by splitting into 400-year cycles, then centuries.
pub(super) fn civil(n: i64) -> (i64, i64, i64) {
    let z = n + 730425;
    let r = z.rem_euclid(146097);
    let year = (r - r / 1460 + r / 36524 - r / 146096) / 365;
    let doy = r - year * 365 - year / 4 + year / 100;
    let month = (5 * doy + 2) / 153;
    let y = z.div_euclid(146097) * 400 + year;
    let d = doy - (153 * month + 2) / 5 + 1;
    if month >= 10 { (y + 1, month - 9, d) } else { (y, month + 3, d) }
}

pub(super) fn valid(y: i64, m: i64, d: i64) -> bool {
    m >= 1 && m <= 12 && d >= 1 && d <= month_days(y, m)
}

pub(super) fn clock_text(us: i128) -> String {
    let mut s = format!("{:02}:{:02}:{:02}", us / HOUR as i128,
        us / MINUTE as i128 % 60, us / SECOND as i128 % 60);
    let frac = us % SECOND as i128;
    if frac != 0 {
        s.push_str(format!(".{:06}", frac).trim_end_matches('0'));
    }
    s
}

fn interval_text(m: i32, d: i32, t: i64) -> String {
    let mut s = String::new();
    let mut negative = false;
    for (n, unit) in [(m / 12, "year"), (m % 12, "mon"), (d, "day")] {
        if n != 0 {
            if !s.is_empty() { s.push(' '); }
            if negative && n > 0 { s.push('+'); }
            s.push_str(&format!("{} {}", n, unit));
            if n != 1 { s.push('s'); }
            negative = n < 0;
        }
    }
    if t != 0 || s.is_empty() {
        if !s.is_empty() { s.push(' '); }
        if t < 0 { s.push('-'); } else if negative { s.push('+'); }
        s.push_str(&clock_text((t as i128).abs()));
    }
    s
}

impl Zone {
    pub(super) fn text(self) -> String {
        let v = self.0.abs();
        let mut s = format!("{}{:02}", if self.0 < 0 { "-" } else { "+" }, v / 3600);
        if v % 3600 != 0 { s.push_str(&format!(":{:02}", v / 60 % 60)); }
        if v % 60 != 0 { s.push_str(&format!(":{:02}", v % 60)); }
        s
    }
}

impl Temporal {
    /// A finite date or timestamp as local days and nonnegative time of day.
    pub(super) fn local(self, zone: Zone) -> (i64, i64) {
        let us = match self.0 {
            D(n) => return (n as i64, 0),
            Ts(t) | T(t) => t as i128,
            Tz(t) => t as i128 + zone.micros() as i128,
            I(_, d, t) => return (d as i64, t),
        };
        (us.div_euclid(DAY as i128) as i64, us.rem_euclid(DAY as i128) as i64)
    }

    /// ISO DateStyle and postgres IntervalStyle. Only timestamptz uses the offset.
    pub fn format(self, zone: Zone) -> String {
        match self.infinity() {
            -1 => return "-infinity".to_string(),
            1 => return "infinity".to_string(),
            _ => {}
        }
        match self.0 {
            T(t) => return clock_text(t as i128),
            I(m,d,t) => return interval_text(m,d,t),
            _ => {}
        }
        let (n, t) = self.local(zone);
        let (y,m,d) = civil(n);
        let mut out = format!("{:04}-{:02}-{:02}", if y <= 0 { 1-y } else { y }, m, d);
        if self.kind() != Date {
            out.push(' ');
            out.push_str(&clock_text(t as i128));
            if self.kind() == Timestamptz { out.push_str(&zone.text()); }
        }
        if y <= 0 { out.push_str(" BC"); }
        out
    }
}
