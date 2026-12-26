//! Decode the civil date, clock and zone separately. SQL date and timestamp
//! without time zone check an explicit displacement but do not apply it.

use super::*;

pub(super) fn syntax(k: Kind, src: &str) -> SqlError {
    let name = match k { Time => "time", Timestamp => "timestamp", _ => k.name() };
    SqlError::new("22007", format!("invalid input syntax for type {}: \"{}\"", name, src))
}

fn field(src: &str) -> SqlError {
    SqlError::new("22008", format!("date/time field value out of range: \"{}\"", src))
}

/// The text in lower case with a space for each character that PostgreSQL only
/// takes as the end of a field: quotes, brackets, commas and other punctuation.
/// A colon and a slash count inside a field, `_` only in the name of a zone.
pub(super) fn spaced(src: &str) -> String {
    let mut out = String::new();
    let mut first = ' ';
    let mut mark = ' ';
    for c in src.trim().to_ascii_lowercase().chars() {
        let kept = match c {
            '+' | '-' | '.' => true,
            ':' => first.is_ascii_alphabetic() || first != ' ' && matches!(mark,' ' | ':' | '+'),
            '/' => first.is_ascii_alphabetic() || first.is_ascii_digit() && matches!(mark,' ' | '/'),
            '_' => first.is_ascii_alphabetic() && mark != ' ',
            _ => !c.is_ascii_punctuation() && !c.is_ascii_whitespace(),
        };
        if !kept {
            out.push(' ');
            first = ' ';
            mark = ' ';
            continue;
        }
        // The T between a date and a time starts a field, and so does a sign
        // after a time.
        if first == ' ' || c == 't' && first.is_ascii_digit() || c == '+' && first.is_ascii_digit() || c == '-' && mark == ':' {
            first = c;
            mark = ' ';
        } else if !c.is_ascii_alphanumeric() && mark == ' ' { mark = c; }
        out.push(c);
    }
    out.trim().to_string()
}

fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit())
}

fn displacement(s: &str, posix: bool) -> Option<i32> {
    let raw = s.strip_prefix('+').or_else(|| s.strip_prefix('-')).unwrap_or(s);
    let (a,b,c) = if let Some((a,rest)) = raw.split_once(':') {
        let (b,c) = rest.split_once(':').unwrap_or((rest,"0"));
        (a,b,c)
    } else if !posix && (raw.len() == 3 || raw.len() == 4) {
        let p = raw.len() - 2;
        (raw.get(..p)?, raw.get(p..)?, "0")
    } else { (raw,"0","0") };
    if !digits(a) || !digits(b) || !digits(c) { return None; }
    let h = a.parse::<i32>().ok()?;
    let m = b.parse::<i32>().ok()?;
    let sec = c.parse::<i32>().ok()?;
    let max = if posix { 167 } else { 15 };
    if h > max || m > 59 || sec > 59 { return None; }
    Some((h*3600 + m*60 + sec) * if s.starts_with('-') { -1 } else { 1 })
}

/// UTC, GMT or a displacement such as `UTC+3` or `-05:30`, with the POSIX
/// west-positive sign. Named zones are looked up after this.
pub(super) fn fixed(name: &str) -> Option<Zone> {
    let lower = name.trim().to_ascii_lowercase();
    let s = lower.as_str();
    if matches!(s, "utc" | "z") { return Some(Zone::UTC); }
    if s == "gmt" { return Some(Zone::of(0,"GMT",None)); }
    let (raw,label) = if let Some(r) = s.strip_prefix("utc") { (r,"UTC") }
        else if let Some(r) = s.strip_prefix("gmt") { (r,"GMT") }
        else { (s,"") };
    displacement(raw,true).map(|v| Zone::of(-v,label,None))
}

/// A TimeZone setting that is a plain number of hours, like strtod would read it.
pub(super) fn hours(s: &str) -> Option<f64> {
    let body = s.strip_prefix('+').or_else(|| s.strip_prefix('-')).unwrap_or(s);
    if body.is_empty() || !body.bytes().all(|c| c.is_ascii_digit() || c == b'.')
        || !body.bytes().any(|c| c.is_ascii_digit()) { return None; }
    s.strip_prefix('+').unwrap_or(s).parse::<f64>().ok().filter(|v| v.is_finite())
}

impl Zone {

    /// Zone argument of make_timestamptz. Offsets are east-positive and need their sign.
    pub fn parse_iso(name: &str) -> Res<Self> {
        let s = name;
        if s.starts_with(|c: char| c.is_ascii_digit()) {
            return Err(SqlError::new("22023",format!("invalid input syntax for type numeric time zone: \"{}\"",name))
                .with_hint(String::from("Numeric time zones must have \"-\" or \"+\" as first character.")));
        }
        if s.starts_with('+') || s.starts_with('-') {
            return displacement(s,false).map(|v| Zone::of(v,"",None)).ok_or_else(||
                SqlError::new("22023",format!("numeric time zone \"{}\" out of range",name)));
        }
        Zone::parse(name)
    }
}

pub(super) fn literal_zone(s: &str, src: &str, bad: impl FnOnce() -> SqlError) -> Res<Zone> {
    if s.starts_with('+') || s.starts_with('-') {
        // A sign that no number follows is a mistake in the text, not in its value.
        let hours = s.get(1..).unwrap_or("");
        if hours.is_empty() || !hours.bytes().all(|c| c.is_ascii_digit() || c == b':') { return Err(bad()); }
        return displacement(s,false).map(|v| Zone::of(v,"",None)).ok_or_else(|| SqlError::new("22009",
            format!("time zone displacement out of range: \"{}\"", src)));
    }
    Zone::parse(s)
}

fn month(s: &str) -> Option<i64> {
    Some(match s {
        "jan" | "january" => 1, "feb" | "february" => 2, "mar" | "march" => 3,
        "apr" | "april" => 4, "may" => 5, "jun" | "june" => 6, "jul" | "july" => 7,
        "aug" | "august" => 8, "sep" | "sept" | "september" => 9,
        "oct" | "october" => 10, "nov" | "november" => 11, "dec" | "december" => 12,
        _ => return None,
    })
}

fn number(s: &str, k: Kind, src: &str) -> Res<i64> {
    if !digits(s) { return Err(syntax(k,src)); }
    s.parse::<i32>().map(|n| n as i64).map_err(|_| field(src))
}

fn year(s: &str, bc: bool, k: Kind, src: &str) -> Res<i64> {
    let y = number(s,k,src)?;
    if !bc && s.len() <= 2 { return Ok(y + if y < 70 { 2000 } else { 1900 }); }
    if y == 0 { return Err(field(src)); }
    Ok(if bc { 1-y } else { y })
}

fn calendar_day(parts: &[&str], bc: bool, order: Order, k: Kind, src: &str) -> Res<i64> {
    let bad = || syntax(k,src);
    let first = *parts.first().ok_or_else(bad)?;
    let (a,b,c) = match parts.len() {
        1 if digits(first) && (first.len() == 6 || first.len() == 8) => {
            let p = first.len()-4;
            (first.get(..p).ok_or_else(bad)?, first.get(p..p+2).ok_or_else(bad)?,
                first.get(p+2..).ok_or_else(bad)?)
        }
        2 if first.len() >= 3 => {
            let part = *parts.get(1).ok_or_else(bad)?;
            let n = number(part,k,src)?;
            if part.len() != 3 || n < 1 || n > 366 { return Err(bad()); }
            return Ok(days(year(first,bc,k,src)?,1,1) + n - 1);
        }
        3 => (first,*parts.get(1).ok_or_else(bad)?,*parts.get(2).ok_or_else(bad)?),
        _ => return Err(bad()),
    };
    // Three digits can only be a year. DateStyle decides the rest, except
    // that a month's name always leaves the day before the year.
    let named = [(a,b,c),(b,a,c),(c,a,b)].into_iter().find_map(|(name,p,q)| month(name).map(|m| (m,p,q)));
    let (ys,m,ds) = if let Some((m,p,q)) = named {
        if p.len() >= 3 || (order == Order::Ymd && q.len() < 3) { (p,m,q) } else { (q,m,p) }
    } else if a.len() >= 3 || parts.len() == 1 || order == Order::Ymd {
        (a,number(b,k,src)?,c)
    } else if order == Order::Dmy {
        (c,number(b,k,src)?,a)
    } else {
        (c,number(a,k,src)?,b)
    };
    let y = year(ys,bc,k,src)?;
    let d = number(ds,k,src)?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return Err(field(src).with_hint("Perhaps you need a different \"datestyle\" setting.".to_string()));
    }
    if !valid(y,m,d) { return Err(field(src)); }
    Ok(days(y,m,d))
}

/// Keep fractional seconds separate from the whole seconds until rounding.
/// A float conversion of the entire clock loses precision near a half microsecond.
fn fraction(s: &str, unit: i64) -> Option<i64> {
    if s.is_empty() { return Some(0); }
    if !digits(s) { return None; }
    let f = format!("0.{}",s).parse::<f64>().ok()?;
    Some((f * unit as f64).round_ties_even() as i64)
}

/// Returns None for syntax, or a negative value for a field overflow.
/// Interval hours can be larger than i32 even though the result fits i64.
pub(super) fn clock(s: &str, pm: Option<bool>, minute_second: bool) -> Option<i128> {
    let (body,frac) = s.split_once('.').unwrap_or((s,""));
    let (a,b,c) = if let Some((x,y)) = body.split_once(':') {
        match y.split_once(':') {
            Some((v,w)) => (x,v,w),
            None if minute_second || !frac.is_empty() => ("0",x,y),
            None => (x,y,"0"),
        }
    } else if body.len() == 4 || body.len() == 6 {
        (body.get(..2)?,body.get(2..4)?,if body.len() == 6 { body.get(4..)? } else { "0" })
    } else { return None; };
    if !digits(a) || !digits(b) || !digits(c) { return None; }
    let mut h = a.parse::<i64>().unwrap_or(i64::MAX);
    let m = b.parse::<i64>().unwrap_or(i64::MAX);
    let sec = c.parse::<i64>().unwrap_or(i64::MAX);
    if m > 59 || sec > 60 { return Some(-1); }
    if let Some(after) = pm {
        if h > 12 { return Some(-1); }
        h = h%12 + if after { 12 } else { 0 };
    }
    Some(h as i128 * HOUR as i128 + (m*MINUTE + sec*SECOND + fraction(frac,SECOND)?) as i128)
}

fn civil_input(k: Kind, src: &str, lower: &str, session: Session) -> Res<Temporal> {
    civil(k,src,lower,session).map(|(t,_,_)| t)
}

/// Decode a civil literal; for time input also report the zone and whether a
/// date was given (its day number), which timetz needs.
fn civil(k: Kind, src: &str, lower: &str, session: Session) -> Res<(Temporal, Option<Zone>, Option<i64>)> {
    let bad = || syntax(k,src);
    let mut fields = Vec::new();
    let mut pm = None;
    let mut bc = None;
    let mut zone = None;
    let mut time = None;
    let mut julian = None;
    let mut relative = None;
    // A T between digits separates ISO date and time, unlike the T in October.
    let mut normalized = String::new();
    let mut digit = false;
    for c in lower.chars() {
        if digit && c == 't' { normalized.push_str(" t "); }
        else { normalized.push(c); }
        digit = c.is_ascii_digit();
    }
    let mut iso = false;
    for token in normalized.split(|c: char| c.is_ascii_whitespace() || c == ',') {
        if token.is_empty() { continue; }
        match token {
            "mon" | "monday" | "tue" | "tues" | "tuesday" | "wed" | "wednesday" |
            "thu" | "thur" | "thurs" | "thursday" | "fri" | "friday" | "sat" |
            "saturday" | "sun" | "sunday" | "at" | "on" => continue,
            "bc" | "ad" if bc.is_none() => { bc = Some(token=="bc"); continue; }
            "am" | "pm" if pm.is_none() => { pm = Some(token=="pm"); continue; }
            "allballs" if time.is_none() => { time = Some("00:00"); continue; }
            "today" | "yesterday" | "tomorrow" if k != Time && relative.is_none() => {
                let day = Temporal(Tz(session.now)).local(session.zone).0;
                relative = Some(day + match token { "yesterday" => -1, "tomorrow" => 1, _ => 0 });
                continue;
            }
            "t" if !iso && !fields.is_empty() && k != Time => { iso = true; continue; }
            _ => {}
        }
        if token.starts_with('+') || token.starts_with('-') || token.starts_with("utc")
            || token.starts_with("gmt") || token == "z"
            || (token.contains('/') && token.starts_with(|c: char| c.is_ascii_alphabetic())) {
            if zone.is_some() { return Err(bad()); }
            zone = Some(literal_zone(token,src,bad)?);
            continue;
        }
        // Any other word that is not a month may be an abbreviation or a zone name.
        if token.starts_with(|c: char| c.is_ascii_alphabetic()) && month(token).is_none()
            && !(token.starts_with('j') && token.get(1..2).map_or(false, |c| digits(c))) {
            if let Ok(z) = Zone::parse(token) {
                if zone.is_some() { return Err(bad()); }
                zone = Some(z);
                continue;
            }
        }
        if let Some(raw) = token.strip_prefix('j') {
            if raw.starts_with(|c: char| c.is_ascii_digit()) {
                let (a,b) = raw.split_once('.').unwrap_or((raw,""));
                if julian.is_some() { return Err(bad()); }
                julian = Some((number(a,k,src)? - JULIAN, fraction(b,DAY).ok_or_else(bad)?));
                continue;
            }
        }
        let mut word = token;
        if let Some(s) = word.strip_suffix('z') {
            if zone.is_some() { return Err(bad()); }
            zone = Some(Zone::UTC);
            word = s;
        }
        if word.ends_with("am") || word.ends_with("pm") {
            if pm.is_some() { return Err(bad()); }
            pm = Some(word.ends_with("pm"));
            word = word.get(..word.len()-2).ok_or_else(bad)?;
        }
        // In a date immediately followed by +hh:mm the colon belongs to the zone.
        let body = word.split_once('+').map(|x| x.0).unwrap_or(word);
        let is_clock = body.contains(':') || iso || (k == Time && !body.contains('-') && !body.contains('/'))
            || (fields.len() >= 3 && digits(word));
        if let Some(p) = word.find(|c| c == '+' || (is_clock && c == '-')) {
            if zone.is_some() { return Err(bad()); }
            zone = Some(literal_zone(word.get(p..).ok_or_else(bad)?,src,bad)?);
            word = word.get(..p).ok_or_else(bad)?;
        }
        if is_clock {
            if time.is_some() { return Err(bad()); }
            time = Some(word);
        } else {
            for part in word.split(|c| c == '-' || c == '/' || c == '.') {
                if part.is_empty() || fields.len() == 3 { return Err(bad()); }
                fields.push(part);
            }
        }
    }
    let dated = relative.is_some() || julian.is_some() || !fields.is_empty();
    let (day,mut t) = if let Some(day) = relative {
        if !fields.is_empty() || julian.is_some() { return Err(bad()); }
        (day,0)
    } else if let Some(pair) = julian {
        if !fields.is_empty() || time.is_some() { return Err(bad()); }
        pair
    } else if k == Time && fields.is_empty() { (0,0) }
    else { (calendar_day(&fields,bc.unwrap_or(false),session.zone.style().order,k,src)?,0) };
    if let Some(word) = time {
        let v = clock(word,pm,false).ok_or_else(bad)?;
        if v < 0 || v > DAY as i128 { return Err(field(src)); }
        t = v as i64;
    } else if k == Time || iso || pm.is_some() { return Err(bad()); }
    let result = match k {
        Date => date(day),
        Time => Ok(Temporal(T(t))),
        _ => local_stamp(k,day,t,zone.unwrap_or(session.zone)),
    };
    result.map(|v| (v, zone, if dated { Some(day) } else { None }))
        .map_err(|e| SqlError::new(e.code, format!("{}: \"{}\"",e.message,src)))
}

impl Session {
    /// Parse in the order of DateStyle, using a transaction-stable clock for relative words.
    pub fn parse(self, k: Kind, src: &str) -> Res<Temporal> {
        if src.len() > 128 { return Err(syntax(k,src)); }
        let lower = spaced(src);
        let s = lower.as_str();
        match s {
            "infinity" | "+infinity" | "-infinity" if k != Time => infinite(k,s.starts_with('-')),
            _ if k == Interval => {
                let v = parse_interval(src,"")?;
                // The SQL standard's leading minus is for every field, unless
                // a later one has a sign too.
                let mut fields = s.split_whitespace();
                if self.zone.style().intervals != Intervals::Standard || !fields.next().map_or(false,|f| f.starts_with('-')) ||
                    fields.any(|f| f.starts_with(['-','+'])) { return Ok(v); }
                match v {
                    Temporal(I(m,d,t)) => interval(-(m.abs() as i128),-(d.abs() as i128),-(t.abs() as i128)),
                    _ => Ok(v),
                }
            }
            "allballs" if k == Time => Ok(Temporal(T(0))),
            "epoch" if k != Time => match k {
                Date => date(-UNIX / DAY),
                _ => stamp(k,-UNIX as i128),
            },
            "now" => Temporal(Tz(self.now)).cast(k,self.zone)?.ok_or_else(|| range(k)),
            _ => civil_input(k,src,s,self),
        }
    }

    /// timetz input: the time of day and, when the text names one, its fixed
    /// offset. As in PostgreSQL's DecodeTimeOnly, a zone name that changes
    /// its offset needs a date to choose one, while a dynamic abbreviation
    /// uses today's date.
    pub fn parse_timetz(self, src: &str) -> Res<(Temporal, Option<Zone>)> {
        self.timetz(src).map_err(|mut e| {
            e.message = e.message.replacen("for type time:", "for type time with time zone:", 1);
            e
        })
    }

    fn timetz(self, src: &str) -> Res<(Temporal, Option<Zone>)> {
        if src.len() > 128 { return Err(syntax(Time,src)); }
        let lower = spaced(src);
        // The time of day called "allballs" is midnight in UTC, not in the session's zone.
        if lower == "allballs" { return Ok((self.parse(Time,src)?, Some(Zone::east(0)?))); }
        if lower == "now" { return Ok((self.parse(Time,src)?, None)); }
        let (t, zone, day) = civil(Time,src,&lower,self)?;
        let zone = match zone {
            None => return Ok((t, None)),
            Some(z) => z,
        };
        // A zone with one offset needs no date, as in pg_get_timezone_offset.
        if !zone.dynamic() {
            if let Some(o) = zone.fixed_offset() { return Zone::east(o).map(|z| (t, Some(z))); }
        }
        let day = match day {
            Some(d) => d,
            None if zone.dynamic() => Temporal(Tz(self.now)).local(self.zone).0,
            None => return Err(syntax(Time,src)),
        };
        let time = match t.0 { T(us) => us, _ => 0 };
        let offset = zone.local_offset(day as i128 * DAY as i128 + time as i128);
        Zone::east((offset / SECOND) as i32).map(|z| (t, Some(z)))
    }
}
