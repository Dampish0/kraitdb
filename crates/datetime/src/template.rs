//! The templates of `to_char`, `to_date` and `to_timestamp`: how a template
//! is split into fields and text, and how a value is written with one.
//! `template_input` reads values with them.

use super::*;

pub(super) const MONTHS: [&str;12] = ["January","February","March","April","May","June",
    "July","August","September","October","November","December"];
pub(super) const DAYS: [&str;7] = ["Sunday","Monday","Tuesday","Wednesday","Thursday","Friday","Saturday"];
pub(super) const ROMAN: [&str;12] = ["I","II","III","IV","V","VI","VII","VIII","IX","X","XI","XII"];

/// Every field, a longer one before those it starts with. PostgreSQL also
/// reads them in lower case, and the names of months and days capitalized.
const FIELDS: [&str;54] = ["A.D.","A.M.","AD","AM","B.C.","BC","CC","DAY","DDD","DD","DY","D",
    "FF1","FF2","FF3","FF4","FF5","FF6","FX","HH24","HH12","HH","IDDD","ID","IW","IYYY","IYY","IY","I","J",
    "MI","MM","MONTH","MON","MS","OF","P.M.","PM","Q","RM","SSSSS","SSSS","SS","TZH","TZM","TZ","US",
    "WW","W","Y,YYY","YYYY","YYY","YY","Y"];

/// One field of a template with its modifiers.
#[derive(Clone, Copy)]
pub(super) struct Field<'a> {
    /// The field in upper case.
    pub key: &'static str,
    /// The field as the template spells it.
    pub word: &'a str,
    /// FM: no padding.
    pub fill: bool,
    /// TM: names in the session's language, without padding.
    pub local: bool,
    /// TH or th: an ordinal suffix, in upper case or not.
    pub ordinal: Option<bool>,
}

#[derive(Clone, Copy)]
pub(super) enum Node<'a> {
    Field(Field<'a>),
    Space(char),
    Separator(char),
    Text(char),
}

pub(super) fn space(c: char) -> bool { matches!(c,' ' | '\t' | '\n' | '\r' | '\u{b}' | '\u{c}') }
pub(super) fn separator(c: char) -> bool { c.is_ascii_graphic() && !c.is_ascii_alphanumeric() }

/// Whether `word` spells the field `key`.
fn spells(word: &str, key: &str) -> bool {
    if word == key { return true; }
    let lower = |skip: usize| word.bytes().zip(key.bytes()).skip(skip).all(|(a,b)| a == b.to_ascii_lowercase());
    let name = matches!(key,"MONTH" | "MON" | "DAY" | "DY");
    lower(0) || name && word.as_bytes().first() == key.as_bytes().first() && lower(1)
}

/// The field that starts `s`, and the text after it.
fn field(s: &str) -> Option<(&'static str,&str,&str)> {
    for key in FIELDS {
        if let (Some(word),Some(rest)) = (s.get(..key.len()),s.get(key.len()..)) {
            if spells(word,key) { return Some((key,word,rest)); }
        }
    }
    None
}

/// The parts of a template.
pub(super) fn nodes(fmt: &str) -> Res<Vec<Node<'_>>> {
    if fmt.len() > 4096 { return Err(err("54000","format string too long")); }
    let mut out = Vec::new();
    let mut s = fmt;
    while !s.is_empty() {
        let (mut fill,mut local) = (false,false);
        match s.get(..2) {
            Some("FM") | Some("fm") => fill = true,
            Some("TM") | Some("tm") => local = true,
            _ => {}
        }
        if fill || local { s = s.get(2..).unwrap_or(""); }
        if let Some((key,word,rest)) = field(s) {
            s = rest;
            let ordinal = match s.get(..2) { Some("TH") => Some(true), Some("th") => Some(false), _ => None };
            if ordinal.is_some() || s.starts_with("SP") { s = s.get(2..).unwrap_or(""); }
            out.push(Node::Field(Field { key,word,fill,local,ordinal }));
            continue;
        }
        let mut chars = s.chars();
        let Some(first) = chars.next() else { break; };
        if first == '"' {
            // Quoted text; a backslash quotes the next character.
            loop {
                match chars.next() {
                    None | Some('"') => break,
                    Some('\\') => out.push(Node::Text(chars.next().unwrap_or('\\'))),
                    Some(c) => out.push(Node::Text(c)),
                }
            }
        } else if first == '\\' && chars.as_str().starts_with('"') {
            chars.next();
            out.push(Node::Separator('"'));
        } else {
            out.push(if separator(first) { Node::Separator(first) } else if space(first) { Node::Space(first) }
                else { Node::Text(first) });
        }
        s = chars.as_str();
    }
    Ok(out)
}

/// The Julian day of a date, whose month and day may be out of range as
/// they are in an interval.
pub(super) fn julian(y: i64, m: i64, d: i64) -> i64 {
    let (y,m) = if m > 2 { (y+4800,m+1) } else { (y+4799,m+13) };
    let century = y/100;
    y*365 - 32167 + y/4 - century + century/4 + 7834*m/256 + d
}

/// The Julian day on which the first ISO week of a year starts.
pub(super) fn week_one(y: i64) -> i64 {
    let fourth = julian(y,1,4);
    fourth - fourth.rem_euclid(7)
}

/// ISO year, week and day of the year.
fn iso_date(y: i64, m: i64, d: i64) -> (i64,i64,i64) {
    let day = julian(y,m,d);
    let (mut year,mut start) = (y,week_one(y));
    if day < start { year = y-1; start = week_one(year); }
    else {
        let next = week_one(y+1);
        if day >= next { year = y+1; start = next; }
    }
    (year,(day-start)/7+1,day-start+1)
}

/// `n` with zeros up to `width` characters, the sign included.
fn zeros(n: i64, width: usize) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut out = String::new();
    let mut len = digits.len();
    if n < 0 { out.push('-'); len = len.saturating_add(1); }
    for _ in len..width { out.push('0'); }
    out.push_str(&digits);
    out
}

/// `s`, a number, with its English ordinal suffix.
fn ordinal(mut s: String, upper: bool) -> String {
    let b = s.as_bytes();
    let teen = b.len() > 1 && b.get(b.len()-2) == Some(&b'1');
    let end = match b.last() { Some(b'1') if !teen => "ST", Some(b'2') if !teen => "ND", Some(b'3') if !teen => "RD", _ => "TH" };
    if upper { s.push_str(end); } else { s.push_str(&end.to_ascii_lowercase()); }
    s
}

/// `name` in the case that the template's word has.
fn cased(name: &str, word: &str) -> String {
    let mut letters = word.chars().filter(|c| c.is_ascii_alphabetic());
    let first = letters.next().map_or(false,|c| c.is_ascii_uppercase());
    let second = letters.next().map_or(false,|c| c.is_ascii_uppercase());
    if first && second { name.to_ascii_uppercase() } else if first { name.to_string() } else { name.to_ascii_lowercase() }
}

/// `name` with spaces up to `width` characters.
fn spaced(mut name: String, width: usize) -> String {
    for _ in name.len()..width { name.push(' '); }
    name
}

/// What the fields print: a timestamp in its zone, or an interval.
struct Moment {
    y: i64, m: i64, d: i64,
    /// Microseconds of the day, or of the interval.
    t: i64,
    weekday: i64,
    yearday: i64,
    /// Seconds east of UTC.
    east: i64,
    zone: String,
    interval: bool,
}

impl Moment {
    /// A year as SQL counts it: 1 BC is year 0 inside.
    fn year(&self, y: i64) -> i64 { if y <= 0 && !self.interval { 1-y } else { y } }

    fn hour(&self) -> i64 { self.t/HOUR }

    /// A number that has `width` digits, one more character if `sign` is
    /// negative.
    fn number(&self, f: &Field, n: i64, width: usize, sign: i64) -> String {
        let width = if f.fill { 0 } else if sign < 0 { width.saturating_add(1) } else { width };
        zeros(n,width)
    }

    fn numeric(&self, f: &Field) -> Option<String> {
        let h = self.hour();
        let fraction = self.t%SECOND;
        let years = |y: i64| self.year(y);
        Some(match f.key {
            "HH" | "HH12" => self.number(f,if h%12 == 0 { 12 } else { h%12 },2,h),
            "HH24" => self.number(f,h,2,h),
            "MI" => self.number(f,self.t/MINUTE%60,2,self.t/MINUTE%60),
            "SS" => self.number(f,self.t/SECOND%60,2,self.t/SECOND%60),
            "FF1" => zeros(fraction/100_000,1),
            "FF2" => zeros(fraction/10_000,2),
            "FF3" | "MS" => zeros(fraction/1000,3),
            "FF4" => zeros(fraction/100,4),
            "FF5" => zeros(fraction/10,5),
            "FF6" | "US" => zeros(fraction,6),
            "SSSS" | "SSSSS" => zeros(self.t/SECOND,0),
            "MM" => self.number(f,self.m,2,self.m),
            "DDD" => self.number(f,self.yearday,3,0),
            "IDDD" => self.number(f,iso_date(self.y,self.m,self.d).2,3,0),
            "DD" => self.number(f,self.d,2,0),
            "D" => zeros(self.weekday+1,0),
            "ID" => zeros(if self.weekday == 0 { 7 } else { self.weekday },0),
            "WW" => self.number(f,(self.yearday-1)/7+1,2,0),
            "IW" => self.number(f,iso_date(self.y,self.m,self.d).1,2,0),
            "Q" => zeros((self.m-1)/3+1,0),
            "CC" => {
                let c = if self.interval { self.y/100 } else if self.y > 0 { (self.y-1)/100+1 } else { self.y/100-1 };
                self.number(f,c,2,c)
            }
            "Y,YYY" => {
                let y = years(self.y);
                format!("{},{}",y/1000,zeros(y%1000,3))
            }
            "YYYY" => self.number(f,years(self.y),4,years(self.y)),
            "YYY" => self.number(f,years(self.y)%1000,3,years(self.y)),
            "YY" => self.number(f,years(self.y)%100,2,years(self.y)),
            "Y" => zeros(years(self.y)%10,0),
            "IYYY" | "IYY" | "IY" | "I" => {
                let y = years(iso_date(self.y,self.m,self.d).0);
                match f.key {
                    "IYYY" => self.number(f,y,4,y),
                    "IYY" => self.number(f,y%1000,3,y),
                    "IY" => self.number(f,y%100,2,y),
                    _ => zeros(y%10,0),
                }
            }
            "W" => zeros((self.d-1)/7+1,0),
            "J" => zeros(julian(self.y,self.m,self.d),0),
            _ => return None,
        })
    }

    fn name(&self, f: &Field) -> String {
        let sign = if self.east < 0 { '-' } else { '+' };
        let (hours,minutes) = (self.east.abs()/3600,self.east.abs()%3600/60);
        let list: &[&str] = if matches!(f.key,"MON" | "MONTH") { &MONTHS } else { &DAYS };
        let at = if matches!(f.key,"MON" | "MONTH") { self.m-1 } else { self.weekday };
        let name = list.get(at.max(0) as usize).copied().unwrap_or("");
        let pm = self.hour()%24 >= 12;
        match f.key {
            "A.M." | "P.M." => cased(if pm { "P.M." } else { "A.M." },f.word),
            "AM" | "PM" => cased(if pm { "PM" } else { "AM" },f.word),
            "A.D." | "B.C." => cased(if self.y <= 0 { "B.C." } else { "A.D." },f.word),
            "AD" | "BC" => cased(if self.y <= 0 { "BC" } else { "AD" },f.word),
            "MONTH" | "DAY" => spaced(cased(name,f.word),if f.fill || f.local { 0 } else { 9 }),
            "MON" | "DY" => cased(name.get(..3).unwrap_or(name),f.word),
            "RM" => {
                // Months before the first count back from December.
                if self.m == 0 && self.y == 0 { return String::new(); }
                let at = if self.m > 0 { self.m-1 } else if self.m < 0 { self.m+12 } else if self.y >= 0 { 11 } else { 0 };
                spaced(cased(ROMAN.get(at.max(0) as usize).copied().unwrap_or(""),f.word),if f.fill { 0 } else { 4 })
            }
            "TZ" => if f.word == "tz" { self.zone.to_ascii_lowercase() } else { self.zone.clone() },
            "TZH" => format!("{}{:02}",sign,hours),
            "TZM" => format!("{:02}",minutes),
            "OF" => {
                let mut s = format!("{}{}",sign,zeros(hours,if f.fill { 0 } else { 2 }));
                if self.east%3600 != 0 { s.push_str(&format!(":{:02}",minutes)); }
                s
            }
            _ => String::new(),
        }
    }
}

impl Temporal {
    /// The value as the template writes it; NULL for an infinite value and
    /// for an empty template.
    pub fn to_char(self, fmt: &str, zone: Zone) -> Res<Option<String>> {
        if fmt.is_empty() || !self.isfinite() { return Ok(None); }
        let moment = match self.0 {
            I(..) | T(_) => {
                let (months,d,t) = match self.0 { I(months,d,t) => (months as i64,d as i64,t), T(t) => (0,0,t), _ => (0,0,0) };
                Moment { y: months/12, m: months%12, d, t, weekday: 0, yearday: months*30+d, east: 0,
                    zone: String::new(), interval: true }
            }
            _ => {
                let (n,t) = self.local(zone);
                let (y,m,d) = civil(n);
                let (east,name) = match self.0 {
                    Ts(_) => (0,String::new()),
                    Tz(us) => (zone.at(us).seconds() as i64,zone.abbrev_at(us)),
                    _ => (0,zone.abbrev_at(0)),
                };
                Moment { y,m,d,t, weekday: (n+6).rem_euclid(7), yearday: n-days(y,1,1)+1, east, zone: name, interval: false }
            }
        };
        let mut out = String::new();
        for node in nodes(fmt)? {
            let f = match node {
                Node::Field(f) => f,
                Node::Text(c) | Node::Space(c) | Node::Separator(c) => { out.push(c); continue; }
            };
            if moment.interval && matches!(f.key,"A.D." | "AD" | "B.C." | "BC" | "MONTH" | "MON" | "DAY" | "DY" | "D" | "ID"
                | "TZ" | "TZH" | "TZM" | "OF") {
                return Err(err("22007","invalid format specification for an interval value")
                    .with_hint("Intervals are not tied to specific calendar dates.".to_string()));
            }
            if f.key == "Q" && moment.m == 0 { continue; }
            match moment.numeric(&f) {
                Some(s) => out.push_str(&match f.ordinal { Some(upper) => ordinal(s,upper), None => s }),
                None => out.push_str(&moment.name(&f)),
            }
        }
        Ok(Some(out))
    }
}
