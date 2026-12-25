//! PostgreSQL 17 temporal values. Bind operands to compatible kinds before comparing.
//! All civil calculations use the proleptic Gregorian calendar. A zone is a
//! fixed UTC offset or a named zone whose offset depends on the instant.

use std::cmp::Ordering;
use std::hash::{Hash, Hasher};
use sqlbase::SqlError;

mod calendar;
mod fields;
mod template;
mod template_input;
pub use template_input::to_date;
mod construct;
mod arithmetic;
mod interval;
mod interval_modifier;
pub use interval_modifier::{interval_fields, temporal_modify, INTERVAL_ALL_FIELDS, INTERVAL_ANY_PRECISION};
mod parse;
mod posix;
mod tzif;
mod zones;
pub use zones::{set_zone_directory, zone_abbrevs, zone_names};
pub use construct::{make_date, make_time, make_timestamp, make_timestamptz, to_timestamp, from_unix_micros};
pub use interval::{make_interval, parse_interval};
use construct::local_stamp;
use interval::{interval, unit};
use parse::syntax;
use calendar::*;

#[cfg(test)]
mod tests;

const SECOND: i64 = 1_000_000;
const MINUTE: i64 = SECOND * 60;
const HOUR: i64 = MINUTE * 60;
const DAY: i64 = HOUR * 24;
const UNIX: i64 = 946_684_800 * SECOND;
const JULIAN: i64 = 2451545;
const END_DATE: i64 = 2145031949;
const END_TS: i64 = 9223371331200000000;

type Res<T> = Result<T, SqlError>;

/// The five SQL types understood by the codecs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Date,
    Time,
    Timestamp,
    Timestamptz,
    Interval,
}

use Kind::*;

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Date => "date",
            Time => "time without time zone",
            Timestamp => "timestamp without time zone",
            Timestamptz => "timestamp with time zone",
            Interval => "interval",
        }
    }
}

/// The output half of DateStyle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dates { Iso, Sql, Postgres, German }

/// The input half of DateStyle: which field of 02/03/04 is which. It also
/// orders day and month in the SQL and Postgres output styles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order { Mdy, Dmy, Ymd }

/// IntervalStyle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Intervals { Postgres, Verbose, Standard, Iso }

/// How a session writes values as text and reads dates. It travels with the
/// session's zone, which every text conversion already receives. Zones that
/// belong to a value keep the default.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Style {
    pub dates: Dates,
    pub order: Order,
    pub intervals: Intervals,
    /// bytea_output = escape.
    pub escape: bool,
    /// extra_float_digits: above 0 the shortest text that reads back exactly.
    pub digits: i8,
    /// xmloption = document: text read as xml has to be one.
    pub xml_document: bool,
    /// xmlbinary = hex.
    pub xml_hex: bool,
}

/// A `Style` in four bytes, so that it doesn't grow `Zone`, which every
/// value has room for. The last byte holds the digits, -15 to 3, in its low
/// five bits and the escape, document and hex flags above them.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Packed(Dates, Order, Intervals, u8);

impl Style {
    pub const DEFAULT: Style = Style { dates: Dates::Iso, order: Order::Mdy, intervals: Intervals::Postgres, escape: false, digits: 1,
        xml_document: false, xml_hex: false };

    const fn packed(self) -> Packed {
        let flags = (if self.escape { 32 } else { 0 }) | (if self.xml_document { 64 } else { 0 })
            | (if self.xml_hex { 128 } else { 0 });
        Packed(self.dates,self.order,self.intervals,(self.digits.wrapping_add(15) as u8 & 31) | flags)
    }
}

/// Seconds east of UTC and an abbreviation, or rules for a named zone.
/// With zone-file rules the abbreviation, when present, is a dynamic one
/// such as MSK; with POSIX rules it holds the standard and daylight
/// abbreviations separated by NUL. Numeric offsets in timestamp literals
/// use the east-positive sign.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Zone(i32, &'static str, Option<zones::Rule>, Packed);

impl Eq for Zone {}

impl Zone {
    pub const UTC: Zone = Zone(0,"UTC",None,Style::DEFAULT.packed());

    fn of(seconds: i32, name: &'static str, rule: Option<zones::Rule>) -> Self {
        Zone(seconds,name,rule,Style::DEFAULT.packed())
    }

    pub fn style(self) -> Style {
        let Packed(dates,order,intervals,byte) = self.3;
        Style { dates,order,intervals,escape: byte & 32 != 0,digits: ((byte & 31) as i8).wrapping_sub(15),
            xml_document: byte & 64 != 0,xml_hex: byte & 128 != 0 }
    }

    /// The same zone for a session that writes and reads values this way.
    pub fn styled(self, style: Style) -> Self { Zone(self.0,self.1,self.2,style.packed()) }

    /// Construct a fixed displacement without the POSIX sign reversal.
    pub fn east(seconds: i32) -> Res<Self> {
        if seconds <= -57600 || seconds >= 57600 {
            return Err(err("22023", "time zone displacement out of range"));
        }
        Ok(Zone::of(seconds,"",None))
    }

    fn micros(self) -> i64 {
        self.0 as i64 * SECOND
    }
}

/// A transaction clock snapshot and the session TimeZone, both supplied by the caller.
#[derive(Clone, Copy, Debug)]
pub struct Session {
    pub zone: Zone,
    now: i64,
}

impl Session {
    /// Pass microseconds since 2000-01-01 UTC. The snapshot must be finite.
    pub fn new(zone: Zone, now: i64) -> Res<Self> {
        stamp(Timestamptz, now as i128)?;
        Ok(Session { zone, now })
    }
}

/// Raw storage. Only checked constructors create dates, times and timestamps.
#[derive(Clone, Copy, Debug)]
enum Repr {
    D(i32),
    T(i64),
    Ts(i64),
    Tz(i64),
    I(i32, i32, i64),
}

use Repr::*;

/// A validated SQL value. Interval equality, hashing and ordering use 30 days per month.
/// Ordering across distinct kinds is by type tag and does not perform implicit SQL casts.
#[derive(Clone, Copy, Debug)]
pub struct Temporal(Repr);

fn err(code: &'static str, msg: &str) -> SqlError {
    SqlError::new(code, msg.to_string())
}

fn range(kind: Kind) -> SqlError {
    let name = match kind {
        Time => "time",
        Timestamptz | Timestamp => "timestamp",
        _ => kind.name(),
    };
    SqlError::new("22008", format!("{} out of range", name))
}

fn date(days: i64) -> Res<Temporal> {
    if days < -JULIAN || days >= END_DATE {
        return Err(range(Date));
    }
    Ok(Temporal(D(days as i32)))
}

fn stamp(kind: Kind, us: i128) -> Res<Temporal> {
    if us < (-JULIAN * DAY) as i128 || us >= END_TS as i128 {
        return Err(range(Timestamp));
    }
    Ok(Temporal(if kind == Timestamp { Ts(us as i64) } else { Tz(us as i64) }))
}

fn infinite(kind: Kind, negative: bool) -> Res<Temporal> {
    let a = if negative { i32::MIN } else { i32::MAX };
    let b = if negative { i64::MIN } else { i64::MAX };
    Ok(Temporal(match kind {
        Date => D(a),
        Timestamp => Ts(b),
        Timestamptz => Tz(b),
        Interval => I(a, a, b),
        Time => return Err(range(Time)),
    }))
}

impl Temporal {
    /// Type tag to use for SQL dispatch.
    pub fn kind(self) -> Kind {
        match self.0 {
            D(_) => Date,
            T(_) => Time,
            Ts(_) => Timestamp,
            Tz(_) => Timestamptz,
            I(..) => Interval,
        }
    }

    fn infinity(self) -> i32 {
        match self.0 {
            D(i32::MIN) | Ts(i64::MIN) | Tz(i64::MIN) | I(i32::MIN, i32::MIN, i64::MIN) => -1,
            D(i32::MAX) | Ts(i64::MAX) | Tz(i64::MAX) | I(i32::MAX, i32::MAX, i64::MAX) => 1,
            _ => 0,
        }
    }

    /// SQL isfinite. Time has no infinities.
    pub fn isfinite(self) -> bool {
        self.infinity() == 0
    }

    fn span(self) -> i128 {
        match self.0 {
            D(n) => n as i128,
            T(n) | Ts(n) | Tz(n) => n as i128,
            I(m,d,t) => (m as i128 * 30 + d as i128) * DAY as i128 + t as i128,
        }
    }

    /// Ascending, bytewise comparable key for a column of one kind. Not a wire value.
    pub fn key(self) -> [u8; 16] {
        (self.span() ^ i128::MIN).to_be_bytes()
    }

    /// PostgreSQL binary payload, without a length word. Intervals send time first.
    pub fn send(self) -> Vec<u8> {
        match self.0 {
            D(n) => n.to_be_bytes().to_vec(),
            T(n) | Ts(n) | Tz(n) => n.to_be_bytes().to_vec(),
            I(m,d,t) => {
                let mut out = t.to_be_bytes().to_vec();
                out.extend_from_slice(&d.to_be_bytes());
                out.extend_from_slice(&m.to_be_bytes());
                out
            }
        }
    }

    /// Decode exactly one binary parameter, checking bounds and special sentinels.
    pub fn recv(kind: Kind, bytes: &[u8]) -> Res<Self> {
        let size = match kind { Date => 4, Interval => 16, _ => 8 };
        if bytes.len() < size {
            return Err(err("08P01", "insufficient data left in message"));
        }
        if bytes.len() > size {
            return Err(err("22P03", "incorrect binary data format"));
        }
        let mut n = 0u128;
        for b in bytes {
            n = (n << 8) | *b as u128;
        }
        let v = n as i64;
        match kind {
            Date => match v as i32 {
                i32::MIN | i32::MAX => Ok(Temporal(D(v as i32))),
                d => date(d as i64),
            },
            Time if v < 0 || v > DAY => Err(range(Time)),
            Time => Ok(Temporal(T(v))),
            Interval => Ok(Temporal(I(n as i32, (n >> 32) as i32, (n >> 64) as i64))),
            _ if v == i64::MIN || v == i64::MAX => infinite(kind, v < 0),
            _ => stamp(kind, v as i128),
        }
    }
}

impl PartialEq for Temporal {
    fn eq(&self, other: &Self) -> bool {
        self.kind() == other.kind() && self.span() == other.span()
    }
}
impl Eq for Temporal {}
impl Ord for Temporal {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.kind(), self.span()).cmp(&(other.kind(), other.span()))
    }
}
impl PartialOrd for Temporal {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Hash for Temporal {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.span().hash(state);
    }
}
