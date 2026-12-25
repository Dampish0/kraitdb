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
    /// Seconds east of UTC. timetz on the wire uses the opposite sign.
    pub fn seconds(self) -> i32 { self.0 }

    pub fn text(self) -> String {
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
            Tz(t) => t as i128 + zone.at(t).micros() as i128,
            I(_, d, t) => return (d as i64, t),
        };
        (us.div_euclid(DAY as i128) as i64, us.rem_euclid(DAY as i128) as i64)
    }

    /// The text form in the DateStyle and IntervalStyle that travel with the
    /// zone. Only timestamptz uses the offset.
    pub fn format(self, zone: Zone) -> String {
        match self.infinity() {
            -1 => return "-infinity".to_string(),
            1 => return "infinity".to_string(),
            _ => {}
        }
        match self.0 {
            T(t) => return clock_text(t as i128),
            I(m,d,t) => return match zone.style().intervals {
                Intervals::Postgres => interval_text(m,d,t),
                other => interval_styled(m as i128,d as i128,t as i128,other),
            },
            _ => {}
        }
        let (n, t) = self.local(zone);
        let (y,m,d) = civil(n);
        let bc = y <= 0;
        let y = if bc { 1-y } else { y };
        let Style { dates, order, .. } = zone.style();
        let day_first = order == Order::Dmy;
        let (a,b) = if day_first { (d,m) } else { (m,d) };
        let timed = self.kind() != Date;
        let mut out = match dates {
            Dates::Iso => format!("{:04}-{:02}-{:02}",y,m,d),
            Dates::Sql => format!("{:02}/{:02}/{:04}",a,b,y),
            Dates::German => format!("{:02}.{:02}.{:04}",d,m,y),
            Dates::Postgres if !timed => format!("{:02}-{:02}-{:04}",a,b,y),
            Dates::Postgres => {
                let month = short(&template::MONTHS,m-1);
                let weekday = short(&template::DAYS,(n+6).rem_euclid(7));
                if day_first { format!("{} {:02} {}",weekday,d,month) } else { format!("{} {} {:02}",weekday,month,d) }
            }
        };
        if timed {
            out.push(' ');
            out.push_str(&clock_text(t as i128));
            if dates == Dates::Postgres { out.push_str(&format!(" {:04}",y)); }
            if let Tz(us) = self.0 {
                if dates == Dates::Iso { out.push_str(&zone.at(us).text()); }
                else { out.push(' '); out.push_str(&zone.abbrev_at(us)); }
            }
        }
        if bc { out.push_str(" BC"); }
        out
    }

    /// The form JSON and XML use whatever DateStyle is: a T before the time
    /// and minutes in every offset.
    pub fn xsd(self, zone: Zone) -> String {
        let plain = self.format(zone.styled(Style { dates: Dates::Iso, ..zone.style() }));
        if self.infinity() != 0 || !matches!(self.kind(), Timestamp | Timestamptz) { return plain; }
        let out = plain.replacen(' ',"T",1);
        let (body,era) = out.strip_suffix(" BC").map_or((out.as_str(),""),|s| (s," BC"));
        // The offset's sign is the only one after the time began.
        let bare = self.kind() == Timestamptz && body.split('T').nth(1)
            .and_then(|t| t.split(['+','-']).nth(1)).map_or(false,|offset| !offset.contains(':'));
        format!("{}{}{}",body,if bare { ":00" } else { "" },era)
    }
}

/// The first three letters of a month or weekday.
fn short(from: &[&'static str], at: i64) -> &'static str {
    usize::try_from(at).ok().and_then(|i| from.get(i)).and_then(|s| s.get(..3)).unwrap_or("")
}

/// IntervalStyle changes only presentation. Keep month, day and time
/// signs separate, widening before negating the extreme field values.
fn interval_styled(m: i128, d: i128, t: i128, style: Intervals) -> String {
    let h = t / HOUR as i128;
    let min = t / MINUTE as i128 % 60;
    let us = t % MINUTE as i128;
    let seconds = |v: i128| {
        let frac = (v % SECOND as i128).abs();
        let sign = if v < 0 { "-" } else { "" };
        let mut s = format!("{}{}",sign,v.abs()/SECOND as i128);
        if frac != 0 { s.push_str(format!(".{:06}",frac).trim_end_matches('0')); }
        s
    };
    match style {
        Intervals::Iso => {
            let mut out = String::from("P");
            for (n,u) in [(m/12,"Y"),(m%12,"M"),(d,"D")] {
                if n != 0 { out.push_str(&format!("{}{}",n,u)); }
            }
            if t != 0 || out.len() == 1 { out.push('T'); }
            if h != 0 { out.push_str(&format!("{}H",h)); }
            if min != 0 { out.push_str(&format!("{}M",min)); }
            if us != 0 || out == "PT" { out.push_str(&format!("{}S",seconds(us))); }
            out
        }
        Intervals::Standard => {
            if m == 0 && d == 0 && t == 0 { return "0".to_string(); }
            let mixed = (m != 0 && (d != 0 || t != 0)) || (d < 0 && t > 0) || (d > 0 && t < 0);
            let mut out = String::new();
            let sign = |v: i128| if v < 0 { "-" } else if mixed { "+" } else { "" };
            if m != 0 || mixed {
                out.push_str(&format!("{}{}-{}",sign(m),m.abs()/12,m.abs()%12));
                if !mixed { return out; }
                out.push(' ');
            }
            if d != 0 || mixed { out.push_str(&format!("{}{} ",sign(d),d.abs())); }
            let clock = clock_text(t.abs());
            let suffix = clock.split_once(':').map_or("",|(_,s)| s);
            out.push_str(&format!("{}{}:{}",if d == 0 || mixed { sign(t) } else { "" },h.abs(),suffix));
            out
        }
        Intervals::Verbose => {
            let mut out = String::from("@");
            let negative = if m != 0 { m < 0 } else if d != 0 { d < 0 } else { t < 0 };
            let k = if negative { -1 } else { 1 };
            for (v,u) in [(m/12,"year"),(m%12,"mon"),(d,"day"),(h,"hour"),(min,"min"),(us,"sec")] {
                if v == 0 { continue; }
                let n = k*v;
                let sec = u == "sec";
                let s = if sec { seconds(n) } else { n.to_string() };
                out.push_str(&format!(" {} {}",s,u));
                if n != (if sec { SECOND as i128 } else { 1 }) { out.push('s'); }
            }
            if out.len() == 1 { out.push_str(" 0"); }
            if negative { out.push_str(" ago"); }
            out
        }
        Intervals::Postgres => String::new(),
    }
}
