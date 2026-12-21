//! TZif zone files (RFC 8536, versions 1 to 4) and the rules they describe.
//! Parsing is total: a truncated, oversized or inconsistent file is an
//! error, never a panic. Files with leap seconds are refused, as in
//! PostgreSQL, because SQL timestamps have no leap seconds.

use super::posix::Posix;

/// Larger files are certainly not zone files; tzdata's largest is about 4 KiB.
pub(crate) const MAX_FILE: usize = 1 << 20;
const MAX_TIMES: usize = 1 << 16;
/// tzcode's bounds for a UT offset, in seconds.
const MIN_OFFSET: i64 = -89_999;
const MAX_OFFSET: i64 = 93_599;
/// Instants handed to the rules stay far inside the calendar code's range.
const LIMIT: i64 = 1 << 44;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LocalType {
    pub offset: i32,
    pub dst: bool,
    pub abbrev: String,
}

/// A loaded zone: transitions, their local time types and the POSIX rule
/// for instants after the last transition. Times are Unix seconds.
#[derive(PartialEq)]
pub struct Rules {
    pub(crate) name: String,
    times: Vec<i64>,
    index: Vec<usize>,
    types: Vec<LocalType>,
    footer: Option<Posix>,
}

impl std::fmt::Debug for Rules {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Rules({})", self.name)
    }
}

struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], &'static str> {
        let end = self.at.checked_add(n).ok_or("truncated")?;
        let out = self.data.get(self.at..end).ok_or("truncated")?;
        self.at = end;
        Ok(out)
    }

    fn u32(&mut self) -> Result<usize, &'static str> {
        let b = self.take(4)?;
        let mut a = [0u8; 4];
        a.copy_from_slice(b);
        usize::try_from(u32::from_be_bytes(a)).map_err(|_| "count too large")
    }

    fn time(&mut self, wide: bool) -> Result<i64, &'static str> {
        if wide {
            let mut a = [0u8; 8];
            a.copy_from_slice(self.take(8)?);
            Ok(i64::from_be_bytes(a))
        } else {
            let mut a = [0u8; 4];
            a.copy_from_slice(self.take(4)?);
            Ok(i64::from(i32::from_be_bytes(a)))
        }
    }

    fn byte(&mut self) -> Result<u8, &'static str> {
        self.take(1)?.first().copied().ok_or("truncated")
    }
}

struct Header {
    version: u8,
    isut: usize,
    isstd: usize,
    leap: usize,
    times: usize,
    types: usize,
    chars: usize,
}

fn header(r: &mut Reader) -> Result<Header, &'static str> {
    if r.take(4)? != b"TZif" { return Err("not a TZif file"); }
    let version = r.byte()?;
    if !matches!(version, 0 | b'2' | b'3' | b'4') { return Err("unknown TZif version"); }
    r.take(15)?;
    let h = Header { version, isut: r.u32()?, isstd: r.u32()?, leap: r.u32()?,
        times: r.u32()?, types: r.u32()?, chars: r.u32()? };
    if h.types == 0 || h.types > 256 || h.chars == 0 || h.chars > 65_536 || h.times > MAX_TIMES
        || h.leap > MAX_TIMES || (h.isut != 0 && h.isut != h.types) || (h.isstd != 0 && h.isstd != h.types) {
        return Err("invalid TZif header counts");
    }
    Ok(h)
}

/// Byte length of a data block, for skipping the version 1 block.
fn block_len(h: &Header, wide: bool) -> Option<usize> {
    let t = if wide { 8usize } else { 4 };
    h.times.checked_mul(t.checked_add(1)?)?
        .checked_add(h.types.checked_mul(6)?)?
        .checked_add(h.chars)?
        .checked_add(h.leap.checked_mul(t.checked_add(4)?)?)?
        .checked_add(h.isstd)?
        .checked_add(h.isut)
}

fn block(r: &mut Reader, h: &Header, wide: bool) -> Result<(Vec<i64>, Vec<usize>, Vec<LocalType>), &'static str> {
    let mut times = Vec::new();
    for _ in 0..h.times {
        let t = r.time(wide)?;
        if times.last().map_or(false, |p| *p >= t) { return Err("transition times out of order"); }
        times.push(t);
    }
    let mut index = Vec::new();
    for _ in 0..h.times {
        let i = usize::from(r.byte()?);
        if i >= h.types { return Err("transition type out of range"); }
        index.push(i);
    }
    let mut raw = Vec::new();
    for _ in 0..h.types {
        let mut a = [0u8; 4];
        a.copy_from_slice(r.take(4)?);
        let offset = i32::from_be_bytes(a);
        let dst = r.byte()?;
        let at = usize::from(r.byte()?);
        if i64::from(offset) < MIN_OFFSET || i64::from(offset) > MAX_OFFSET || dst > 1 || at >= h.chars {
            return Err("invalid local time type");
        }
        raw.push((offset, dst == 1, at));
    }
    let chars = r.take(h.chars)?;
    let mut types = Vec::new();
    for (offset, dst, at) in raw {
        let tail = chars.get(at..).ok_or("designation out of range")?;
        let len = tail.iter().position(|c| *c == 0).ok_or("unterminated designation")?;
        let text = tail.get(..len).ok_or("designation out of range")?;
        if !text.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'+' || *c == b'-') {
            return Err("invalid designation");
        }
        let abbrev = String::from_utf8(text.to_vec()).map_err(|_| "invalid designation")?;
        types.push(LocalType { offset, dst, abbrev });
    }
    if h.leap > 0 { return Err("time zone uses leap seconds"); }
    for _ in 0..h.isstd.saturating_add(h.isut) {
        if r.byte()? > 1 { return Err("invalid indicator"); }
    }
    Ok((times, index, types))
}

impl Rules {
    /// Parse a TZif file. `name` is the canonical spelling reported by SHOW.
    pub(crate) fn parse(name: &str, data: &[u8]) -> Result<Rules, &'static str> {
        if data.len() > MAX_FILE { return Err("file too large"); }
        let mut r = Reader { data, at: 0 };
        let first = header(&mut r)?;
        let (h, wide) = if first.version == 0 { (first, false) } else {
            r.take(block_len(&first, false).ok_or("truncated")?)?;
            let second = header(&mut r)?;
            (second, true)
        };
        let (times, index, types) = block(&mut r, &h, wide)?;
        let mut footer = None;
        if wide {
            if r.byte()? != b'\n' { return Err("missing footer"); }
            let rest = data.get(r.at..).ok_or("truncated")?;
            let len = rest.iter().position(|c| *c == b'\n').ok_or("unterminated footer")?;
            let text = std::str::from_utf8(rest.get(..len).ok_or("truncated")?).map_err(|_| "invalid footer")?;
            if !text.is_empty() {
                footer = Some(Posix::parse(text).ok_or("invalid footer")?);
            }
        }
        Ok(Rules { name: name.to_string(), times, index, types, footer })
    }

    /// The single UT offset of a zone that never changes it, as in
    /// PostgreSQL's pg_get_timezone_offset: every local time type, and the
    /// footer rule if any, share one offset.
    pub(crate) fn fixed_offset(&self) -> Option<i32> {
        let footer = match &self.footer {
            Some(f) => Some(f.spec().fixed()?),
            None => None,
        };
        let first = self.types.first().map(|t| t.offset).or(footer)?;
        if self.types.iter().any(|t| t.offset != first) || footer.map_or(false, |o| o != first) { return None; }
        Some(first)
    }

    fn local(&self, i: usize) -> (i32, bool, &str) {
        match self.types.get(i) {
            Some(t) => (t.offset, t.dst, &t.abbrev),
            None => (0, false, "UTC"),
        }
    }

    /// Index of the last transition at or before `t`.
    fn before(&self, t: i64) -> Option<usize> {
        let (mut lo, mut hi) = (0usize, self.times.len());
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if self.times.get(mid).map_or(false, |x| *x <= t) { lo = mid + 1; } else { hi = mid; }
        }
        lo.checked_sub(1)
    }

    /// Offset east, daylight flag and abbreviation in force at Unix second `t`.
    pub(crate) fn at(&self, t: i64) -> (i32, bool, &str) {
        let t = t.clamp(-LIMIT, LIMIT);
        match self.before(t) {
            None if self.times.is_empty() => match &self.footer {
                Some(f) => f.at(t),
                None => self.local(0),
            },
            None => self.local(0),
            Some(i) if i + 1 == self.times.len() && self.footer.is_some() => match &self.footer {
                Some(f) => f.at(t),
                None => self.local(0),
            },
            Some(i) => self.local(self.index.get(i).copied().unwrap_or(0)),
        }
    }

    /// First transition strictly after `t`, and the offset it brings in.
    pub(crate) fn next(&self, t: i64) -> Option<(i64, i32)> {
        let t = t.clamp(-LIMIT, LIMIT);
        let i = self.before(t).map_or(0, |i| i + 1);
        if let Some(when) = self.times.get(i) {
            let ty = self.index.get(i).copied().unwrap_or(0);
            return Some((*when, self.local(ty).0));
        }
        self.footer.as_ref().and_then(|f| f.next(t))
    }

    /// The meaning of an abbreviation in this zone around `t`: the most
    /// recent use at or before `t`, else the earliest later one, as in
    /// PostgreSQL's pg_interpret_timezone_abbrev. None if never used.
    pub(crate) fn abbrev(&self, abbrev: &str, t: i64) -> Option<(i32, bool)> {
        let (o, d, a) = self.at(t);
        if a.eq_ignore_ascii_case(abbrev) { return Some((o, d)); }
        let mut found = None;
        for (when, ty) in self.times.iter().zip(&self.index) {
            let (o, d, a) = self.local(*ty);
            if !a.eq_ignore_ascii_case(abbrev) { continue; }
            if *when <= t || found.is_none() { found = Some((o, d)); }
            if *when > t { break; }
        }
        found
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Build a TZif image: version byte, transitions (time, type), types
    /// (offset, dst, abbreviation) and an optional footer.
    pub(crate) fn image(version: u8, times: &[(i64, u8)], types: &[(i32, bool, &str)], footer: &str) -> Vec<u8> {
        let mut chars = Vec::new();
        let mut at = Vec::new();
        for (_, _, a) in types {
            at.push(chars.len() as u8);
            chars.extend_from_slice(a.as_bytes());
            chars.push(0);
        }
        let block = |wide: bool| {
            let mut out = Vec::new();
            out.extend_from_slice(b"TZif");
            out.push(version);
            out.extend_from_slice(&[0u8; 15]);
            for n in [0usize, 0, 0, times.len(), types.len(), chars.len()] {
                out.extend_from_slice(&(n as u32).to_be_bytes());
            }
            for (t, _) in times {
                if wide { out.extend_from_slice(&t.to_be_bytes()); }
                else { out.extend_from_slice(&(*t as i32).to_be_bytes()); }
            }
            for (_, i) in times { out.push(*i); }
            for (n, (o, d, _)) in types.iter().enumerate() {
                out.extend_from_slice(&o.to_be_bytes());
                out.push(if *d { 1 } else { 0 });
                out.push(at[n]);
            }
            out.extend_from_slice(&chars);
            out
        };
        let mut out = block(false);
        if version != 0 {
            out.extend(block(true));
            out.push(b'\n');
            out.extend_from_slice(footer.as_bytes());
            out.push(b'\n');
        }
        out
    }

    // 2024-03-10 08:00 UTC and 2024-11-03 07:00 UTC, the Chicago switches.
    const SPRING: i64 = 1_710_057_600;
    const FALL: i64 = 1_730_617_200;

    pub(crate) fn chicago(version: u8, footer: &str) -> Vec<u8> {
        image(version, &[(SPRING, 1), (FALL, 0)],
            &[(-21600, false, "CST"), (-18000, true, "CDT")], footer)
    }

    #[test]
    fn version_one() {
        let r = Rules::parse("v1", &chicago(0, "")).unwrap();
        assert!(r.at(SPRING - 1) == (-21600, false, "CST"));
        assert!(r.at(SPRING) == (-18000, true, "CDT"));
        assert!(r.at(FALL) == (-21600, false, "CST"));
        assert!(r.next(SPRING - 10) == Some((SPRING, -18000)));
        assert!(r.next(FALL) == None);
    }

    #[test]
    fn versions_two_and_three_use_the_footer() {
        for v in [b'2', b'3', b'4'] {
            let r = Rules::parse("v", &chicago(v, "CST6CDT,M3.2.0,M11.1.0")).unwrap();
            // 2038-07-01 and 2038-12-01, past the last stored transition.
            assert!(r.at(2_161_555_200) == (-18000, true, "CDT"));
            assert!(r.at(2_174_774_400) == (-21600, false, "CST"));
            // 2038-03-14 08:00 UTC is the second Sunday of March at 02:00 CST.
            assert!(r.next(2_150_000_000) == Some((2_152_166_400, -18000)));
        }
        // Version 3 allows rule times outside 0..24 hours.
        let r = Rules::parse("v3", &image(b'3', &[], &[(-10800, false, "-03")],
            "<-03>3<-02>,M3.5.0/-2,M10.5.0/-1")).unwrap();
        assert!(r.at(1_719_792_000) == (-7200, true, "-02"));
    }

    #[test]
    fn southern_hemisphere_footer() {
        let r = Rules::parse("syd", &image(b'2', &[], &[(36000, false, "AEST")],
            "AEST-10AEDT,M10.1.0,M4.1.0/3")).unwrap();
        // 2040-01-15 is summer (AEDT), 2040-07-15 winter (AEST).
        assert!(r.at(2_210_198_400) == (39600, true, "AEDT"));
        assert!(r.at(2_225_923_200) == (36000, false, "AEST"));
        // DST ends 2040-04-01 03:00 AEDT = 2040-03-31 16:00 UTC.
        assert!(r.next(2_216_000_000) == Some((2_216_822_400, 36000)));
        let nz = Rules::parse("nz", &image(b'2', &[], &[(43200, false, "NZST")],
            "NZST-12NZDT,M9.5.0,M4.1.0/3")).unwrap();
        assert!(nz.at(2_210_198_400) == (46800, true, "NZDT"));
        assert!(nz.at(2_225_923_200) == (43200, false, "NZST"));
    }

    #[test]
    fn corrupt_files_are_rejected() {
        let good = chicago(b'2', "CST6CDT,M3.2.0,M11.1.0");
        for n in 0..good.len() {
            assert!(Rules::parse("cut", good.get(..n).unwrap()).is_err());
        }
        let mut bad = good.clone();
        bad[0] = b'X';
        assert!(Rules::parse("magic", &bad).is_err());
        let mut bad = good.clone();
        bad[4] = b'9';
        assert!(Rules::parse("version", &bad).is_err());
        // A transition index past the type table.
        assert!(Rules::parse("index", &image(0, &[(0, 5)], &[(0, false, "UTC")], "")).is_err());
        // Out-of-order transitions.
        assert!(Rules::parse("order", &image(0, &[(10, 0), (5, 0)], &[(0, false, "UTC")], "")).is_err());
        // Offsets beyond tzcode's limits.
        assert!(Rules::parse("offset", &image(0, &[], &[(100_000, false, "BIG")], "")).is_err());
        // A footer that is not a TZ string.
        assert!(Rules::parse("footer", &chicago(b'2', "CST6CDT,M13.2.0,M11.1.0")).is_err());
        assert!(Rules::parse("footer", &chicago(b'2', "C6")).is_err());
        // Huge counts must not allocate or overflow.
        let mut big = good.clone();
        for b in big.iter_mut().skip(20).take(24) { *b = 0xff; }
        assert!(Rules::parse("counts", &big).is_err());
        assert!(Rules::parse("empty", &[]).is_err());
    }

    #[test]
    fn posix_strings() {
        let at = |s: &str, t: i64| Posix::parse(s).map(|p| { let (o, d, a) = p.at(t); (o, d, a.to_string()) });
        assert!(at("UTC+3", 0) == Some((-10800, false, "UTC".to_string())));
        assert!(at("<+0530>-5:30", 0) == Some((19800, false, "+0530".to_string())));
        assert!(at("EST5EDT", 1_719_792_000) == Some((-14400, true, "EDT".to_string())));
        assert!(Posix::parse("XXX3").map(|p| p.spec().fixed()) == Some(Some(-10800)));
        assert!(Posix::parse("EST5EDT").map(|p| p.spec().fixed()) == Some(None));
        for rule in ["EST5EDT", "<-0330>3:30<-0230>,J60/-167,300/167:59:59", "AAA-167:59:59BBB167,M12.5.6,M1.1.0"] {
            let p = Posix::parse(rule).unwrap();
            assert!(p.packed().map(|k| k.spec()) == Some(p.spec()), "{}", rule);
        }
        let fixed = Rules::parse("gmt5", &image(b'2', &[], &[(-18000, false, "-05")], "<-05>5")).unwrap();
        assert!(fixed.fixed_offset() == Some(-18000));
        assert!(Rules::parse("c", &chicago(b'2', "CST6CDT,M3.2.0,M11.1.0")).unwrap().fixed_offset() == None);
        for bad in ["", "U", "UTC", "UTC+", "UTC+3,", "EST5EDT,M3.2.0", "EST5EDT,J0,J365", "EST5EDT,M3.6.0,M11.1.0", "<+03-3"] {
            assert!(Posix::parse(bad).is_none());
        }
    }
}
