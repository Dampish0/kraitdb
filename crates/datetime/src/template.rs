//! Common English date/time templates. Walk the pattern once, consuming
//! quoted literals as a unit and matching the longest field first.

use super::*;

pub(super) const MONTHS: [&str;12] = ["January","February","March","April","May","June",
    "July","August","September","October","November","December"];
pub(super) const DAYS: [&str;7] = ["Sunday","Monday","Tuesday","Wednesday","Thursday","Friday","Saturday"];

struct Pattern<'a> {
    rest: &'a str,
}

impl<'a> Pattern<'a> {
    fn new(fmt: &'a str) -> Res<Self> {
        if fmt.len() > 4096 { return Err(err("54000","format string too long")); }
        Ok(Pattern { rest:fmt })
    }

    /// Return the normalized key and original spelling. An empty key denotes a literal.
    fn next(&mut self) -> Option<(&'static str,&'a str)> {
        let s = self.rest;
        if let Some(after) = s.strip_prefix('"') {
            let (literal,rest) = after.split_once('"').unwrap_or((after,""));
            self.rest = rest;
            return Some(("",literal));
        }
        for key in ["MONTH","HH24","HH12","YYYY","MON","DAY","DY","DD","MM","HH",
                    "MI","SS","MS","US","AM","PM","TZ","AD","BC","FM"] {
            if let Some(prefix) = s.get(..key.len()) {
                if prefix.eq_ignore_ascii_case(key) {
                    self.rest = s.get(key.len()..)?;
                    return Some((key,prefix));
                }
            }
        }
        let len = s.chars().next()?.len_utf8();
        self.rest = s.get(len..)?;
        Some(("",s.get(..len)?))
    }
}

fn letter_case(word: &str, template: &str) -> String {
    if template == template.to_ascii_uppercase() { word.to_ascii_uppercase() }
    else if template == template.to_ascii_lowercase() { word.to_ascii_lowercase() }
    else { word.to_string() }
}

fn label(name: &str, spelling: &str, fill: bool) -> String {
    let short = spelling.eq_ignore_ascii_case("Mon") || spelling.eq_ignore_ascii_case("Dy");
    let mut s = letter_case(if short { name.get(..3).unwrap_or(name) } else { name }, spelling);
    if !short && !fill {
        for _ in s.len()..9 { s.push(' '); }
    }
    s
}

fn pad(n: i64, width: usize, fill: bool) -> String {
    if fill { return n.to_string(); }
    let digits = n.to_string();
    let mut out = String::new();
    if n < 0 { out.push('-'); }
    for _ in digits.len()..width { out.push('0'); }
    out.push_str(digits.strip_prefix('-').unwrap_or(&digits));
    out
}

impl Temporal {
    /// Format common SQL templates. Infinite inputs return SQL NULL.
    pub fn to_char(self, fmt: &str, zone: Zone) -> Res<Option<String>> {
        if !self.isfinite() { return Ok(None); }
        let mut pattern = Pattern::new(fmt)?;
        let (n,local) = self.local(zone);
        let (y,m,d,t) = match self.0 {
            I(months,d,t) => (months as i64/12,months as i64%12,d as i64,t),
            T(t) => (0,0,0,t),
            _ => {
                let (y,m,d) = civil(n);
                (y,m,d,local)
            }
        };
        let duration = matches!(self.0,I(..) | T(_));
        let h = t/HOUR;
        let mut out = String::new();
        let mut fill = false;
        while let Some((key,word)) = pattern.next() {
            if key == "FM" { fill = true; continue; }
            if duration && matches!(key,"MON" | "MONTH" | "DAY" | "DY" | "AD" | "BC" | "TZ") {
                return Err(err("22007","invalid format specification for an interval value"));
            }
            let piece = match key {
                "YYYY" => pad(if y <= 0 && !duration { 1-y } else { y },if y < 0 && duration { 5 } else { 4 },fill),
                "MM" => pad(m,if m < 0 { 3 } else { 2 },fill),
                "DD" => pad(d,2,fill),
                "MON" | "MONTH" => label(MONTHS.get((m-1) as usize).unwrap_or(&""),word,fill),
                "DAY" | "DY" => label(DAYS.get((n+6).rem_euclid(7) as usize).unwrap_or(&""),word,fill),
                "HH24" => pad(h,2,fill),
                "HH12" | "HH" => pad(if h%12 == 0 { 12 } else { h%12 },2,fill),
                "MI" => pad(t/MINUTE%60,2,fill),
                "SS" => pad(t/SECOND%60,2,fill),
                "MS" => pad(t%SECOND/1000,3,false),
                "US" => pad(t%SECOND,6,false),
                "AM" | "PM" => letter_case(if h%24 >= 12 { "PM" } else { "AM" },word),
                "AD" | "BC" => letter_case(if y <= 0 { "BC" } else { "AD" },word),
                "TZ" if self.kind() != Timestamp => {
                    letter_case(&zone.abbrev_at(match self.0 { Tz(us) => us, _ => 0 }),word)
                }
                "TZ" => String::new(),
                _ => word.to_string(),
            };
            out.push_str(&piece);
            fill = false;
        }
        Ok(Some(out))
    }
}

/// PostgreSQL's OF field: an optional sign, hours and optional `:MM`.
fn offset_field(s: &str) -> Option<(Zone, usize)> {
    let b = s.as_bytes();
    let (sign, mut at) = match b.first() { Some(b'-') => (-1, 1), Some(b'+') | Some(b' ') => (1, 1), _ => (1, 0) };
    let digits = |from: usize| b.get(from..).map_or(0, |r| r.iter().take(2).take_while(|c| c.is_ascii_digit()).count());
    let n = digits(at);
    if n == 0 { return None; }
    let hours: i32 = s.get(at..at + n)?.parse().ok()?;
    at += n;
    let mut minutes = 0;
    if b.get(at) == Some(&b':') {
        let m = digits(at + 1);
        if m == 0 { return None; }
        minutes = s.get(at + 1..at + 1 + m)?.parse().ok()?;
        at += 1 + m;
    }
    Zone::east(sign * (hours * 3600 + minutes * 60)).ok().map(|z| (z, at))
}

fn invalid(s: &str, word: &str) -> SqlError {
    SqlError::new("22007",format!("invalid value \"{}\" for \"{}\"",s,word))
}

fn read_name(s: &str, names: &[&str], short: bool) -> Option<(i64,usize)> {
    for (i,name) in names.iter().enumerate() {
        let len = if short { 3 } else { name.len() };
        if let (Some(a),Some(b)) = (s.get(..len),name.get(..len)) {
            if a.eq_ignore_ascii_case(b) { return Some((i as i64+1,len)); }
        }
    }
    None
}

fn read_template(src: &str, fmt: &str, k: Kind, default: Zone) -> Res<Temporal> {
    let mut pat = Pattern::new(fmt)?;
    let bad = || SqlError::new("22008",format!("date/time field value out of range: \"{}\"",src));
    let mut s = src.trim();
    let (mut y,mut m,mut d) = (0i64,1i64,1i64);
    let (mut h,mut min,mut sec,mut frac) = (0i64,0i64,0i64,0i64);
    let (mut bc,mut pm,mut twelve) = (false,false,false);
    let mut zone = default;
    while let Some((key,word)) = pat.next() {
        if s.is_empty() { break; }
        if key == "" {
            if let Some(after) = s.strip_prefix(word) { s = after; }
            else if let Some(c) = s.chars().next() {
                if !c.is_ascii_alphanumeric() { s = s.get(c.len_utf8()..).ok_or_else(bad)?; }
            }
            continue;
        }
        if key == "FM" { continue; }
        s = s.trim_start();
        let len = match key {
            "MON" | "MONTH" | "DY" | "DAY" => {
                let mon = key == "MON" || key == "MONTH";
                let names: &[&str] = if mon { &MONTHS } else { &DAYS };
                let (value,len) = read_name(s,names,key == "MON" || key == "DY")
                    .ok_or_else(|| invalid(s,word))?;
                if mon { m = value; }
                len
            }
            "BC" | "AD" | "AM" | "PM" => {
                let mark = s.get(..2).ok_or_else(|| invalid(s,word))?.to_ascii_uppercase();
                if key == "BC" || key == "AD" {
                    if mark != "AD" && mark != "BC" { return Err(invalid(s,word)); }
                    bc = mark == "BC";
                } else {
                    if mark != "AM" && mark != "PM" { return Err(invalid(s,word)); }
                    pm = mark == "PM";
                    twelve = true;
                }
                2
            }
            "TZ" => {
                // PostgreSQL 17: the longest abbreviation prefix, else a
                // numeric offset as for OF. Zone names are not accepted.
                if let Some((z,len)) = zones::abbrev_prefix(s) { zone = z; len }
                else if s.chars().next().map_or(false, |c| c.is_ascii_alphabetic()) {
                    return Err(invalid(s,word).with_detail("Time zone abbreviation is not recognized.".to_string()));
                } else {
                    let (z,len) = offset_field(s).ok_or_else(|| invalid(s,word))?;
                    zone = z;
                    len
                }
            }
            _ => {
                let width = match key { "YYYY" => 4, "US" => 6, "MS" => 3, _ => 2 };
                let n = s.bytes().take(width).take_while(|c| c.is_ascii_digit()).count();
                let raw = s.get(..n).ok_or_else(bad)?;
                let v = raw.parse::<i64>().map_err(|_| invalid(s,word))?;
                match key {
                    "YYYY" => y = v, "MM" => m = v, "DD" => d = v,
                    "HH" | "HH12" => { h = v; twelve = true; }
                    "HH24" => h = v, "MI" => min = v, "SS" => sec = v,
                    "MS" | "US" => frac += v*10i64.pow(6-n as u32),
                    _ => return Err(bad()),
                }
                n
            }
        };
        s = s.get(len..).ok_or_else(bad)?;
    }
    if bc { y = 1-y; }
    if twelve {
        if h < 1 || h > 12 {
            return Err(SqlError::new("22007",format!("hour \"{}\" is invalid for the 12-hour clock",h)));
        }
        h = h%12 + if pm { 12 } else { 0 };
    }
    if !valid(y,m,d) || h > 23 || min > 59 || sec > 59 || frac >= SECOND { return Err(bad()); }
    let n = days(y,m,d);
    if k == Date { date(n) }
    else { local_stamp(k,n,h*HOUR+min*MINUTE+sec*SECOND+frac,zone) }
}

/// SQL to_date(text, format), for common Gregorian templates.
pub fn to_date(text: &str, fmt: &str) -> Res<Temporal> {
    read_template(text,fmt,Date,Zone::UTC)
}

impl Session {
    /// SQL to_timestamp(text, format) produces a timestamptz.
    pub fn to_timestamp(self, text: &str, fmt: &str) -> Res<Temporal> {
        read_template(text,fmt,Timestamptz,self.zone)
    }
}
