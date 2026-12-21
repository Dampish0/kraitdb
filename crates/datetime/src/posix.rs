//! POSIX TZ strings such as `EST5EDT,M3.2.0,M11.1.0` or `<+1030>-10:30<+11>-11,M10.1.0,M4.1.0`.
//! They name zones directly and also describe the rule a TZif footer
//! applies after the file's last transition. Offsets in the string are
//! west-positive; everything stored here is seconds east of UTC.

use super::calendar::{days, civil, month_days};

/// Unix seconds per day, and the Unix day number of 2000-01-01.
const DAY_SECONDS: i64 = 86_400;
const EPOCH_2000: i64 = 10_957;

/// The day a rule switches on: `Jn` (1..365, never Feb 29), `n` (0..365)
/// or `Mm.w.d` (weekday d of week w in month m; week 5 means the last).
#[derive(Clone, Copy, Debug, PartialEq)]
enum When {
    Julian(i64),
    Day(i64),
    Month(i64, i64, i64),
}

impl When {
    /// A 12-bit code: kind in the top two bits, never zero.
    fn pack(self) -> u16 {
        let small = |n: i64| (n.clamp(0, 0x1ff)) as u16;
        match self {
            When::Julian(n) => 0x400 | small(n),
            When::Day(n) => 0x800 | small(n),
            When::Month(m, w, d) => 0xc00 | (small(m) & 0xf) << 6 | (small(w) & 7) << 3 | (small(d) & 7),
        }
    }

    fn unpack(code: u16) -> When {
        let v = i64::from(code & 0x3ff);
        match code >> 10 {
            1 => When::Julian(v & 0x1ff),
            2 => When::Day(v & 0x1ff),
            _ => When::Month((v >> 6) & 0xf, (v >> 3) & 7, v & 7),
        }
    }
}

/// The numeric part of a rule: offsets east and switch times in seconds,
/// switch days as packed `When` codes, `start == 0` when there is no
/// daylight time. Small and `Copy`, so a zone carries it by value and
/// distinct POSIX strings need no cache.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Spec {
    offset: i32,
    dst_offset: i32,
    start_at: i32,
    end_at: i32,
    start: u16,
    end: u16,
}

/// A `Spec` in 15 bytes: four 24-bit signed second counts and two 12-bit
/// day codes. A zone carries it inline without growing `Zone`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Packed([u8; 15]);

const SECONDS_24: i32 = 1 << 23;

impl Spec {
    fn pack(&self) -> Option<Packed> {
        let mut b = [0u8; 15];
        for (i, v) in [self.offset, self.dst_offset, self.start_at, self.end_at].into_iter().enumerate() {
            if v <= -SECONDS_24 || v >= SECONDS_24 { return None; }
            let raw = (v as u32).to_le_bytes();
            for (j, byte) in raw.into_iter().take(3).enumerate() {
                if let Some(slot) = b.get_mut(i * 3 + j) { *slot = byte; }
            }
        }
        let codes = u32::from(self.start & 0xfff) | u32::from(self.end & 0xfff) << 12;
        for (j, byte) in codes.to_le_bytes().into_iter().take(3).enumerate() {
            if let Some(slot) = b.get_mut(12 + j) { *slot = byte; }
        }
        Some(Packed(b))
    }
}

impl Packed {
    pub(crate) fn spec(self) -> Spec {
        let word = |i: usize| {
            let at = |k: usize| u32::from(self.0.get(i * 3 + k).copied().unwrap_or(0));
            let raw = at(0) | at(1) << 8 | at(2) << 16;
            ((raw << 8) as i32) >> 8
        };
        let at = |k: usize| u32::from(self.0.get(12 + k).copied().unwrap_or(0));
        let codes = at(0) | at(1) << 8 | at(2) << 16;
        Spec { offset: word(0), dst_offset: word(1), start_at: word(2), end_at: word(3),
            start: (codes & 0xfff) as u16, end: (codes >> 12 & 0xfff) as u16 }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Posix {
    name: String,
    dst_name: String,
    spec: Spec,
}

struct Cursor<'a> {
    s: &'a [u8],
    at: usize,
}

impl<'a> Cursor<'a> {
    fn peek(&self) -> Option<u8> { self.s.get(self.at).copied() }

    fn eat(&mut self, c: u8) -> bool {
        if self.peek() == Some(c) { self.at = self.at.saturating_add(1); true } else { false }
    }

    fn number(&mut self, max: i64) -> Option<i64> {
        let mut n: i64 = 0;
        let mut seen = 0usize;
        while let Some(c) = self.peek() {
            if !c.is_ascii_digit() || seen >= 4 { break; }
            n = n.checked_mul(10)?.checked_add(i64::from(c - b'0'))?;
            seen = seen.saturating_add(1);
            self.at = self.at.saturating_add(1);
        }
        if seen == 0 || n > max { None } else { Some(n) }
    }

    /// `std` or `dst` designation: three or more letters, or `<...>`.
    fn name(&mut self) -> Option<String> {
        let start = self.at;
        if self.eat(b'<') {
            let body = self.at;
            while let Some(c) = self.peek() {
                if c == b'>' { break; }
                if !(c.is_ascii_alphanumeric() || c == b'+' || c == b'-') { return None; }
                self.at = self.at.saturating_add(1);
            }
            let text = self.s.get(body..self.at)?;
            if !self.eat(b'>') || text.len() < 3 { return None; }
            return String::from_utf8(text.to_vec()).ok();
        }
        while self.peek().map_or(false, |c| c.is_ascii_alphabetic()) {
            self.at = self.at.saturating_add(1);
        }
        let text = self.s.get(start..self.at)?;
        if text.len() < 3 { return None; }
        String::from_utf8(text.to_vec()).ok()
    }

    /// `[+-]hh[:mm[:ss]]` as signed seconds; hours up to `max`.
    fn clock(&mut self, max: i64) -> Option<i64> {
        let negative = if self.eat(b'-') { true } else { self.eat(b'+'); false };
        let mut v = self.number(max)?.checked_mul(3600)?;
        if self.eat(b':') {
            v = v.checked_add(self.number(59)?.checked_mul(60)?)?;
            if self.eat(b':') { v = v.checked_add(self.number(59)?)?; }
        }
        Some(if negative { -v } else { v })
    }

    fn when(&mut self) -> Option<(When, i64)> {
        let day = if self.eat(b'J') {
            let n = self.number(365)?;
            if n < 1 { return None; }
            When::Julian(n)
        } else if self.eat(b'M') {
            let m = self.number(12)?;
            if !self.eat(b'.') { return None; }
            let w = self.number(5)?;
            if !self.eat(b'.') { return None; }
            let d = self.number(6)?;
            if m < 1 || w < 1 { return None; }
            When::Month(m, w, d)
        } else {
            When::Day(self.number(365)?)
        };
        let time = if self.eat(b'/') { self.clock(167)? } else { 7200 };
        Some((day, time))
    }
}

impl Posix {
    /// None unless the whole string is a valid TZ rule.
    pub(crate) fn parse(text: &str) -> Option<Posix> {
        let mut c = Cursor { s: text.as_bytes(), at: 0 };
        let name = c.name()?;
        let offset = -c.clock(167)?;
        let offset = i32::try_from(offset).ok()?;
        let mut spec = Spec { offset, dst_offset: offset, start_at: 0, end_at: 0, start: 0, end: 0 };
        let mut dst_name = String::new();
        if c.peek().is_some() {
            let dst = c.name()?;
            let dst_offset = match c.peek() {
                Some(b',') | None => i64::from(offset).checked_add(3600)?,
                _ => -c.clock(167)?,
            };
            let (start, end) = if c.eat(b',') {
                let start = c.when()?;
                if !c.eat(b',') { return None; }
                (start, c.when()?)
            } else {
                // tzcode's default when the string names no rule.
                ((When::Month(3, 2, 0), 7200), (When::Month(11, 1, 0), 7200))
            };
            spec.dst_offset = i32::try_from(dst_offset).ok()?;
            spec.start_at = i32::try_from(start.1).ok()?;
            spec.end_at = i32::try_from(end.1).ok()?;
            spec.start = start.0.pack();
            spec.end = end.0.pack();
            dst_name = dst;
        }
        if c.at != text.len() { return None; }
        Some(Posix { name, dst_name, spec })
    }

    /// The offset east, daylight flag and abbreviation in force at Unix second `t`.
    pub(crate) fn at(&self, t: i64) -> (i32, bool, &str) {
        let (o, d) = self.spec.at(t);
        (o, d, if d { &self.dst_name } else { &self.name })
    }

    /// First switch strictly after `t`, and the offset it brings in.
    pub(crate) fn next(&self, t: i64) -> Option<(i64, i32)> {
        self.spec.next(t)
    }

    pub(crate) fn spec(&self) -> Spec { self.spec }

    /// The rule in a zone's inline form; `None` only for offsets or switch
    /// times beyond 97 days, which parsing already rejects.
    pub(crate) fn packed(&self) -> Option<Packed> { self.spec.pack() }

    /// Standard and daylight abbreviations; the second is empty without daylight time.
    pub(crate) fn names(&self) -> (&str, &str) { (&self.name, &self.dst_name) }
}

impl Spec {
    /// The offset east and daylight flag in force at Unix second `t`.
    pub(crate) fn at(&self, t: i64) -> (i32, bool) {
        let mut dst = false;
        for (when, flag) in self.switches(t) {
            if when <= t { dst = flag; }
        }
        if dst { (self.dst_offset, true) } else { (self.offset, false) }
    }

    /// First switch strictly after `t`, and the offset it brings in.
    pub(crate) fn next(&self, t: i64) -> Option<(i64, i32)> {
        self.switches(t).into_iter().find(|(when, _)| *when > t)
            .map(|(when, flag)| (when, if flag { self.dst_offset } else { self.offset }))
    }

    /// The single offset of a rule without daylight time.
    pub(crate) fn fixed(&self) -> Option<i32> {
        if self.start == 0 { Some(self.offset) } else { None }
    }

    /// Switches of the years around `t`, ordered by instant. A switch back to
    /// standard time sorts before a simultaneous switch to daylight time, so a
    /// rule that covers the whole year stays in daylight time.
    fn switches(&self, t: i64) -> Vec<(i64, bool)> {
        let mut out = Vec::new();
        if self.start == 0 { return out; }
        let year = civil(t.div_euclid(DAY_SECONDS).saturating_sub(EPOCH_2000)).0;
        for y in [year.saturating_sub(1), year, year.saturating_add(1)] {
            let on = day(When::unpack(self.start), y).saturating_add(EPOCH_2000).saturating_mul(DAY_SECONDS)
                .saturating_add(i64::from(self.start_at)).saturating_sub(i64::from(self.offset));
            let off = day(When::unpack(self.end), y).saturating_add(EPOCH_2000).saturating_mul(DAY_SECONDS)
                .saturating_add(i64::from(self.end_at)).saturating_sub(i64::from(self.dst_offset));
            out.push((on, true));
            out.push((off, false));
        }
        out.sort();
        out
    }
}

fn leap(y: i64) -> bool { y % 4 == 0 && (y % 100 != 0 || y % 400 == 0) }

/// Days since 2000-01-01 of the rule's day in year `y`.
fn day(when: When, y: i64) -> i64 {
    match when {
        When::Julian(n) => days(y, 1, 1) + n - 1 + if leap(y) && n >= 60 { 1 } else { 0 },
        When::Day(n) => days(y, 1, 1) + n,
        When::Month(m, w, wd) => {
            let first = days(y, m, 1);
            let weekday = (first + 6).rem_euclid(7);
            let mut d = first + (wd - weekday).rem_euclid(7) + (w - 1) * 7;
            while d >= first + month_days(y, m) { d -= 7; }
            d
        }
    }
}
