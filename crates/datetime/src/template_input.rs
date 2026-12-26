//! `to_date` and `to_timestamp`: reading a text with a template. Fields take
//! their characters one after another, and the date is put together from them
//! at the end, as PostgreSQL does it.

use super::*;
use super::template::{nodes, separator, space, week_one, Field, Node, DAYS, MONTHS, ROMAN};

/// Which calendar the template's fields count in.
#[derive(Clone, Copy, PartialEq)]
enum Weeks { Unknown, Gregorian, Iso }

/// What the fields have said. Zero means nothing was said.
struct Fields {
    weeks: Weeks,
    hour: i64, minute: i64, second: i64, day_seconds: i64, millis: i64, micros: i64,
    pm: i64, twelve: bool,
    century: i64, year: i64, year_digits: i64, bc: i64,
    month: i64, week: i64, month_week: i64, day: i64, weekday: i64, yearday: i64, julian: i64,
    precision: i32,
    zone: Option<Zone>, zone_sign: i64, zone_hour: i64, zone_minute: i64,
}

struct Reader<'a> {
    src: &'a str,
    at: usize,
    nodes: Vec<Node<'a>>,
    /// FX: spaces count.
    exact: bool,
    /// Characters skipped beyond those that the template has.
    skipped: i64,
}

fn blank(c: Option<char>) -> bool { c.map_or(false,space) }

/// The number that starts `s`, as C's strtol reads it: `None` if it doesn't
/// fit, and the length read, zero without a number.
fn leading(s: &str) -> (Option<i64>,usize) {
    let digits = s.trim_start_matches(space);
    let mut at = s.len()-digits.len();
    let negative = digits.starts_with('-');
    if negative || digits.starts_with('+') { at = at.saturating_add(1); }
    let mut n = Some(0i64);
    let mut read = 0usize;
    for b in s.as_bytes().get(at..).unwrap_or(&[]) {
        if !b.is_ascii_digit() { break; }
        n = n.and_then(|n| n.checked_mul(10)).and_then(|n| n.checked_add(i64::from(b.saturating_sub(b'0'))));
        read = read.saturating_add(1);
    }
    if read == 0 { return (Some(0),0); }
    (n.map(|n| if negative { n.saturating_neg() } else { n }),at.saturating_add(read))
}

fn invalid(s: &str, word: &str, detail: &str) -> SqlError {
    SqlError::new("22007",format!("invalid value \"{}\" for \"{}\"",s,word)).with_detail(detail.to_string())
}

fn conflict(word: &str) -> SqlError {
    SqlError::new("22007",format!("conflicting values for \"{}\" field in formatting string",word))
        .with_detail("This value contradicts a previous setting for the same field type.".to_string())
}

/// Sets a field that may be given twice, but not with two values.
fn set(field: &mut i64, value: i64, word: &str) -> Res<()> {
    if *field != 0 && *field != value { return Err(conflict(word)); }
    *field = value;
    Ok(())
}

/// A year of one to three digits is the one nearest to 2020.
fn near_2020(y: i64) -> i64 {
    if y < 70 { y+2000 } else if y < 100 { y+1900 } else if y < 520 { y+2000 } else if y < 1000 { y+1000 } else { y }
}

impl<'a> Reader<'a> {
    fn rest(&self) -> &'a str { self.src.get(self.at..).unwrap_or("") }
    fn peek(&self) -> Option<char> { self.rest().chars().next() }
    fn step(&mut self) { self.at = self.at.saturating_add(self.peek().map_or(0,char::len_utf8)); }

    fn skip_spaces(&mut self) {
        while blank(self.peek()) {
            self.step();
            self.skipped = self.skipped.saturating_add(1);
        }
    }

    /// Whether the field at `i` ends where its digits end, because no digit
    /// of another field can follow.
    fn open_ended(&self, i: usize) -> bool {
        if let Some(Node::Field(f)) = self.nodes.get(i) {
            if f.ordinal.is_some() { return true; }
        }
        match self.nodes.get(i.saturating_add(1)) {
            None => true,
            Some(Node::Field(f)) => matches!(f.key,"A.D." | "AD" | "B.C." | "BC" | "A.M." | "AM" | "P.M." | "PM" | "DAY" | "DY"
                | "MONTH" | "MON" | "RM" | "FX" | "OF" | "TZ" | "TZH"),
            Some(Node::Text(c)) => !c.is_ascii_digit(),
            Some(_) => true,
        }
    }

    /// The number of the field at `i`, which has `len` digits, and how much
    /// of the text it took.
    fn number(&mut self, i: usize, f: &Field, len: usize) -> Res<(i64,usize)> {
        let start = self.at;
        let all = self.rest();
        let text = all.trim_start_matches(space);
        let mut end = len.min(text.len());
        while !text.is_char_boundary(end) { end = end.saturating_add(1); }
        let piece = text.get(..end).unwrap_or(text);
        let value;
        if f.fill || self.open_ended(i) {
            let (n,read) = leading(all);
            value = n;
            self.at = start.saturating_add(read);
        } else {
            let hint = "If your source string is not fixed-width, try using the \"FM\" modifier.";
            if text.len() < len {
                return Err(SqlError::new("22007",format!("source string too short for \"{}\" formatting field",f.word))
                    .with_detail(format!("Field requires {} characters, but only {} remain.",len,text.len())).with_hint(hint.to_string()));
            }
            let (n,read) = leading(piece);
            if read > 0 && read < len {
                return Err(invalid(piece,f.word,&format!("Field requires {} characters, but only {} could be parsed.",len,read))
                    .with_hint(hint.to_string()));
            }
            value = n;
            self.at = start.saturating_add(all.len()-text.len()).saturating_add(read);
        }
        if self.at == start { return Err(invalid(piece,f.word,"Value must be an integer.")); }
        match value {
            Some(n) if n >= i64::from(i32::MIN) && n <= i64::from(i32::MAX) => Ok((n,self.at.saturating_sub(start))),
            _ => Err(SqlError::new("22008",format!("value for \"{}\" in source string is out of range",f.word))
                .with_detail(format!("Value must be in the range {} to {}.",i32::MIN,i32::MAX))),
        }
    }

    /// Which of `names` comes next in the text, cut to `cut` letters.
    fn name(&mut self, f: &Field, names: &[&str], cut: usize) -> Res<i64> {
        let text = self.rest();
        let mut index = 0i64;
        for name in names {
            let name = name.get(..cut).unwrap_or(name);
            if text.get(..name.len()).map_or(false,|t| t.eq_ignore_ascii_case(name)) {
                self.at = self.at.saturating_add(name.len());
                return Ok(index);
            }
            index = index.saturating_add(1);
        }
        let word = text.split(space).next().unwrap_or("");
        Err(invalid(word,f.word,"The given value did not match any of the allowed values for this field."))
    }

    /// The sign before a zone's hours. A minus sign may have been skipped as
    /// a separator already.
    fn zone_sign(&mut self) -> i64 {
        match self.peek() {
            Some('-') => { self.step(); -1 }
            Some('+') | Some(' ') => { self.step(); 1 }
            _ => {
                let before = self.at.checked_sub(1).and_then(|i| self.src.as_bytes().get(i));
                if self.skipped > 0 && before == Some(&b'-') { -1 } else { 1 }
            }
        }
    }

    /// Takes a character that is no field.
    fn literal(&mut self, node: Node) {
        if matches!(node,Node::Text(_)) {
            if !self.exact && self.skipped > 0 { self.skipped = self.skipped.saturating_sub(1); } else { self.step(); }
        } else if self.exact {
            self.step();
        } else if self.peek().map_or(false,|c| space(c) || separator(c)) {
            self.step();
        } else {
            self.skipped = self.skipped.saturating_sub(1);
        }
    }

    fn read(&mut self, out: &mut Fields) -> Res<()> {
        let mut i = 0usize;
        while let Some(node) = self.nodes.get(i).copied() {
            if self.rest().is_empty() { break; }
            let f = match node { Node::Field(f) => Some(f), _ => None };
            if !self.exact && f.map_or(i == 0,|f| f.key != "FX") { self.skip_spaces(); }
            match f {
                None => self.literal(node),
                Some(f) => {
                    self.field(i,f,out)?;
                    if !self.exact {
                        self.skipped = 0;
                        self.skip_spaces();
                    }
                }
            }
            i = i.saturating_add(1);
        }
        Ok(())
    }

    fn field(&mut self, i: usize, f: Field<'a>, out: &mut Fields) -> Res<()> {
        let word = f.word;
        let weeks = match f.key {
            "DDD" | "DD" | "D" | "MM" | "MONTH" | "MON" | "RM" | "WW" | "W" | "Y,YYY" | "YYYY" | "YYY" | "YY" | "Y" => Weeks::Gregorian,
            "IDDD" | "ID" | "IW" | "IYYY" | "IYY" | "IY" | "I" => Weeks::Iso,
            _ => Weeks::Unknown,
        };
        if weeks != Weeks::Unknown {
            if out.weeks != Weeks::Unknown && out.weeks != weeks {
                return Err(err("22007","invalid combination of date conventions")
                    .with_hint("Do not mix Gregorian and ISO week date conventions in a formatting template.".to_string()));
            }
            out.weeks = weeks;
        }
        match f.key {
            "FX" => { self.exact = true; return Ok(()); }
            "A.M." | "P.M." | "AM" | "PM" => {
                let n = self.name(&f,if f.key.contains('.') { &["A.M.","P.M."] } else { &["AM","PM"] },4)?;
                set(&mut out.pm,n,word)?;
                out.twelve = true;
                return Ok(());
            }
            "A.D." | "B.C." | "AD" | "BC" => {
                let n = self.name(&f,if f.key.contains('.') { &["A.D.","B.C."] } else { &["AD","BC"] },4)?;
                return set(&mut out.bc,n,word);
            }
            "MONTH" | "MON" => {
                let n = self.name(&f,&MONTHS,if f.key == "MON" { 3 } else { 9 })?;
                return set(&mut out.month,n+1,word);
            }
            "DAY" | "DY" => {
                let n = self.name(&f,&DAYS,if f.key == "DY" { 3 } else { 9 })?;
                if out.weekday != 0 && out.weekday != n { return Err(conflict(word)); }
                out.weekday = n+1;
                return Ok(());
            }
            "RM" => {
                // The longest numeral that fits, so VIII before VII.
                let mut names = ROMAN;
                names.reverse();
                let n = self.name(&f,&names,4)?;
                return set(&mut out.month,12-n,word);
            }
            "TZ" => {
                if let Some((zone,len)) = zones::abbrev_prefix(self.rest()) {
                    out.zone = Some(zone);
                    out.zone_sign = 0;
                    self.at = self.at.saturating_add(len);
                    return Ok(());
                }
                if self.peek().map_or(false,|c| c.is_ascii_alphabetic()) {
                    return Err(invalid(self.rest(),word,"Time zone abbreviation is not recognized."));
                }
                return self.offset(i,&f,out);
            }
            "OF" => return self.offset(i,&f,out),
            "TZH" => {
                out.zone_sign = self.zone_sign();
                let n = self.number(i,&f,2)?.0;
                return set(&mut out.zone_hour,n,word);
            }
            "TZM" => {
                if out.zone_sign == 0 { out.zone_sign = 1; }
                let n = self.number(i,&f,2)?.0;
                return set(&mut out.zone_minute,n,word);
            }
            "Y,YYY" => {
                let bad = || err("22007","invalid input string for \"Y,YYY\"");
                let (thousands,read) = leading(self.rest());
                let rest = self.rest().get(read..).and_then(|s| s.strip_prefix(',')).ok_or_else(bad)?;
                let digits = rest.trim_start_matches(space);
                let (years,len) = leading(digits.get(..3).unwrap_or(digits));
                if read == 0 || len == 0 { return Err(bad()); }
                self.at = self.at.saturating_add(read).saturating_add(1).saturating_add(rest.len()-digits.len()).saturating_add(len);
                let year = thousands.and_then(|n| n.checked_mul(1000)).and_then(|n| n.checked_add(years.unwrap_or(0)))
                    .filter(|n| i32::try_from(*n).is_ok())
                    .ok_or_else(|| err("22008","value for \"Y,YYY\" in source string is out of range"))?;
                set(&mut out.year,year,word)?;
                out.year_digits = 4;
            }
            _ => self.numeric(i,&f,out)?,
        }
        self.ordinal(&f);
        Ok(())
    }

    /// Skips the suffix of an ordinal number.
    fn ordinal(&mut self, f: &Field) {
        if f.ordinal.is_some() { self.step(); self.step(); }
    }

    fn offset(&mut self, i: usize, f: &Field, out: &mut Fields) -> Res<()> {
        out.zone_sign = self.zone_sign();
        let hours = self.number(i,f,2)?.0;
        set(&mut out.zone_hour,hours,f.word)?;
        if self.peek() == Some(':') {
            self.step();
            let minutes = self.number(i,f,2)?.0;
            set(&mut out.zone_minute,minutes,f.word)?;
        }
        Ok(())
    }

    fn numeric(&mut self, i: usize, f: &Field, out: &mut Fields) -> Res<()> {
        let word = f.word;
        let len = match f.key { "HH24" | "HH12" => 2, "MS" => 3, "IDDD" => 3, "ID" => 1, "US" => 6,
            "FF1" => 1, "FF2" => 2, "FF3" => 3, "FF4" => 4, "FF5" => 5, "FF6" => 6, key => key.len() };
        let (n,read) = self.number(i,f,len)?;
        // A fraction: 5 is 0.5, 05 is 0.05.
        let scaled = |digits: usize| {
            let mut v = n;
            for _ in read..digits { v = v.saturating_mul(10); }
            v
        };
        match f.key {
            "HH" | "HH12" => { set(&mut out.hour,n,word)?; out.twelve = true; }
            "HH24" => set(&mut out.hour,n,word)?,
            "MI" => set(&mut out.minute,n,word)?,
            "SS" => set(&mut out.second,n,word)?,
            "SSSS" | "SSSSS" => set(&mut out.day_seconds,n,word)?,
            "MS" => { set(&mut out.millis,n,word)?; out.millis = scaled(3); }
            "US" | "FF1" | "FF2" | "FF3" | "FF4" | "FF5" | "FF6" => {
                if f.key != "US" { out.precision = len as i32; }
                set(&mut out.micros,n,word)?;
                out.micros = scaled(6);
            }
            "MM" => set(&mut out.month,n,word)?,
            "DDD" | "IDDD" => set(&mut out.yearday,n,word)?,
            "DD" => set(&mut out.day,n,word)?,
            "D" => set(&mut out.weekday,n,word)?,
            // Monday is 1 here, and Sunday is 1 in D.
            "ID" => { set(&mut out.weekday,n,word)?; out.weekday = if n+1 > 7 { 1 } else { n+1 }; }
            "WW" | "IW" => set(&mut out.week,n,word)?,
            "W" => set(&mut out.month_week,n,word)?,
            "CC" => set(&mut out.century,n,word)?,
            "J" => set(&mut out.julian,n,word)?,
            "YYYY" | "IYYY" => { set(&mut out.year,n,word)?; out.year_digits = 4; }
            "YYY" | "IYY" | "YY" | "IY" | "Y" | "I" => {
                set(&mut out.year,n,word)?;
                if read < 4 { out.year = near_2020(n); }
                out.year_digits = f.key.len() as i64;
            }
            // Q says nothing about the date.
            _ => {}
        }
        Ok(())
    }
}

/// A date and time as the fields give it, not checked for its range.
struct Read { day: i64, time: i64, fields: Fields }

/// The day of a year's day `n`, as month and day; month 13 is after the end.
fn month_of(y: i64, n: i64) -> (i64,i64) {
    let mut left = n;
    for m in 1..=12 {
        let days = month_days(y,m);
        if left <= days { return (m,left); }
        left -= days;
    }
    (13,left)
}

fn read(src: &str, fmt: &str) -> Res<Read> {
    let mut f = Fields { weeks: Weeks::Unknown, hour: 0, minute: 0, second: 0, day_seconds: 0, millis: 0, micros: 0,
        pm: 0, twelve: false, century: 0, year: 0, year_digits: 0, bc: 0, month: 0, week: 0, month_week: 0, day: 0,
        weekday: 0, yearday: 0, julian: 0, precision: 0, zone: None, zone_sign: 0, zone_hour: 0, zone_minute: 0 };
    Reader { src, at: 0, nodes: nodes(fmt)?, exact: false, skipped: 0 }.read(&mut f)?;
    let bad = || SqlError::new("22008",format!("date/time field value out of range: \"{}\"",src));

    let s = f.day_seconds;
    let mut hour = if f.hour != 0 { f.hour } else { s/3600 };
    let minute = if f.minute != 0 { f.minute } else { s%3600/60 };
    let second = if f.second != 0 { f.second } else { s%60 };
    if f.twelve {
        if hour < 1 || hour > 12 {
            return Err(SqlError::new("22007",format!("hour \"{}\" is invalid for the 12-hour clock",hour))
                .with_hint("Use the 24-hour clock, or give an hour between 1 and 12.".to_string()));
        }
        hour = hour%12 + if f.pm != 0 { 12 } else { 0 };
    }

    // Year zero is 1 BC. A month or day that nothing gave is 1.
    let (mut y,mut m,mut d) = (0i64,1i64,1i64);
    let (mut has_year,mut has_month,mut has_day) = (false,false,false);
    let century = if f.bc != 0 { -f.century } else { f.century };
    if f.year != 0 {
        has_year = true;
        if century != 0 && f.year_digits <= 2 {
            let low = f.year%100;
            y = if low == 0 { century*100 + if century >= 0 { 0 } else { 1 } }
                else if century >= 0 { low + (century-1)*100 } else { (century+1)*100 - low + 1 };
        } else {
            y = if f.bc != 0 { -f.year } else { f.year };
            if y < 0 { y += 1; }
        }
    } else if century != 0 {
        has_year = true;
        y = if century >= 0 { (century-1)*100+1 } else { century*100+1 };
    }
    if f.julian != 0 {
        (y,m,d) = civil(f.julian-JULIAN);
        (has_year,has_month,has_day) = (true,true,true);
    }
    let mut yearday = f.yearday;
    if f.week != 0 {
        if f.weeks == Weeks::Iso {
            let monday = week_one(y) + (f.week-1)*7;
            let day = match f.weekday { 0 => monday, n if n > 1 => monday+n-2, _ => monday+6 };
            (y,m,d) = civil(day-JULIAN);
            (has_year,has_month,has_day) = (true,true,true);
        } else { yearday = (f.week-1)*7+1; }
    }
    let day = if f.month_week != 0 { (f.month_week-1)*7+1 } else { f.day };
    if day != 0 { d = day; has_day = true; }
    if f.month != 0 { m = f.month; has_month = true; }
    if yearday != 0 && (m <= 1 || d <= 1) {
        if y == 0 && f.bc == 0 { return Err(err("22007","cannot calculate day of year without year information")); }
        if f.weeks == Weeks::Iso {
            (y,m,d) = civil(week_one(y)-1+yearday-JULIAN);
            has_year = true;
        } else {
            let (month,day) = month_of(y,yearday);
            if m <= 1 { m = month; }
            if d <= 1 { d = day; }
        }
        has_month = true;
        has_day = true;
    }
    if has_month && (m < 1 || m > 12) || has_day && (d < 1 || d > 31)
        || has_year && has_month && has_day && d > month_days(y,m) { return Err(bad()); }
    let fraction = f.millis.saturating_mul(1000).saturating_add(f.micros);
    if hour < 0 || hour > 23 || minute < 0 || minute > 59 || second < 0 || second > 59 || fraction < 0 || fraction >= SECOND {
        return Err(bad());
    }
    if f.zone_sign != 0 && (f.zone_hour < 0 || f.zone_hour > 15 || f.zone_minute < 0 || f.zone_minute > 59) {
        return Err(SqlError::new("22009",format!("time zone displacement out of range: \"{}\"",src)));
    }
    Ok(Read { day: days(y,m,d), time: hour*HOUR + minute*MINUTE + second*SECOND + fraction, fields: f })
}

/// SQL `to_date(text, format)`.
pub fn to_date(text: &str, fmt: &str) -> Res<Temporal> {
    let read = read(text,fmt)?;
    date(read.day).map_err(|_| SqlError::new("22008",format!("date out of range: \"{}\"",text)))
}

impl Session {
    /// SQL `to_timestamp(text, format)`, a timestamptz.
    pub fn to_timestamp(self, text: &str, fmt: &str) -> Res<Temporal> {
        let Read { day,time,fields: f } = read(text,fmt)?;
        let zone = if f.zone_sign != 0 {
            Zone::east(i32::try_from(f.zone_sign*(f.zone_hour*3600 + f.zone_minute*60)).unwrap_or(0))?
        } else { f.zone.unwrap_or(self.zone) };
        let value = local_stamp(Timestamptz,day,time,zone)?;
        if f.precision == 0 { return Ok(value); }
        temporal_modify(&value,f.precision)
    }
}
