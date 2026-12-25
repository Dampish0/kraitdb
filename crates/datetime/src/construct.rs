//! Constructors and casts. Do the final offset subtraction in widened precision
//! so even a local clock just outside the timestamp range can describe a valid instant.

use super::*;

pub(super) fn local_stamp(k: Kind, day: i64, t: i64, zone: Zone) -> Res<Temporal> {
    let local = day as i128 * DAY as i128 + t as i128;
    let off = if k == Timestamptz { zone.local_offset(local) } else { 0 };
    stamp(k, local - off as i128)
}

/// SQL make_date. Negative arguments count backwards from 1 BC (-1).
pub fn make_date(year: i32, month: i32, day: i32) -> Res<Temporal> {
    let y = if year < 0 { year as i64 + 1 } else { year as i64 };
    let m = month as i64;
    let d = day as i64;
    if year == 0 || !valid(y,m,d) {
        return Err(SqlError::new("22008",format!("date field value out of range: {}-{:02}-{:02}",y,m,d)));
    }
    date(days(y,m,d)).map_err(|_| SqlError::new("22008",
        format!("date out of range: {}-{:02}-{:02}",y,m,d)))
}

fn hms(h: i32, m: i32, s: f64) -> String {
    let sec = if s >= 0.0 && s < 10.0 && s.fract() == 0.0 {
        format!("0{}",s as i32)
    } else { sqlbase::format_float8(s) };
    format!("{}:{:02}:{}", h,m,sec)
}

/// SQL make_time, including the end-of-day value 24:00.
pub fn make_time(h: i32, m: i32, s: f64) -> Res<Temporal> {
    if h < 0 || h > 24 || m < 0 || m >= 60 || !(s >= 0.0 && s <= 60.0)
        || (h == 24 && (m != 0 || s != 0.0)) {
        return Err(SqlError::new("22008",format!("time field value out of range: {}",hms(h,m,s))));
    }
    Ok(Temporal(T(h as i64 * HOUR + m as i64 * MINUTE + (s * SECOND as f64).round_ties_even() as i64)))
}

/// SQL make_timestamp in local civil time.
pub fn make_timestamp(y: i32, mon: i32, d: i32, h: i32, m: i32, s: f64) -> Res<Temporal> {
    let date = make_date(y,mon,d)?;
    let time = make_time(h,m,s)?;
    date.add(time,Zone::UTC).map_err(|_| SqlError::new("22008",
        format!("timestamp out of range: {} {}",date.format(Zone::UTC),hms(h,m,s))))
}

/// SQL make_timestamptz. Pass the session zone for the six-argument overload.
/// For a numeric literal use Zone::east (ISO sign), unlike AT TIME ZONE.
pub fn make_timestamptz(y: i32, mon: i32, d: i32, h: i32, m: i32, s: f64, zone: Zone) -> Res<Temporal> {
    make_timestamp(y,mon,d,h,m,s)?.timezone(zone)
}

/// The UTC instant that is `us` microseconds after the Unix epoch.
pub fn from_unix_micros(us: i64) -> Res<Temporal> { stamp(Timestamptz,i128::from(us) - i128::from(UNIX)) }

/// Convert Unix seconds into a UTC instant, with PostgreSQL's float rounding.
pub fn to_timestamp(seconds: f64) -> Res<Temporal> {
    if seconds.is_nan() { return Err(err("22008","timestamp cannot be NaN")); }
    if seconds.is_infinite() { return infinite(Timestamptz,seconds < 0.0); }
    let us = ((seconds - 946684800.0) * SECOND as f64).round_ties_even();
    if us >= (-JULIAN * DAY) as f64 && us < END_TS as f64 {
        return stamp(Timestamptz, us as i128);
    }
    Err(SqlError::new("22008", format!("timestamp out of range: \"{}\"",sqlbase::format_float8(seconds))))
}

impl Temporal {
    /// The fixed offset a time with time zone takes from this value in the
    /// session zone: at an instant its offset then, for a time of day the
    /// offset that clock time has today.
    pub fn timetz_zone(self, session: Session) -> Zone {
        let local = match self.0 {
            Tz(t) => return session.zone.at(t),
            T(t) => Temporal(Tz(session.now)).local(session.zone).0 as i128 * DAY as i128 + t as i128,
            Ts(t) => t as i128,
            D(d) => d as i128 * DAY as i128,
            I(..) => return session.zone.at(session.now),
        };
        let utc = local - session.zone.local_offset(local) as i128;
        session.zone.at(utc.clamp(i64::MIN as i128, i64::MAX as i128) as i64)
    }

    /// The zone that an interval east of UTC stands for.
    pub fn displacement(self) -> Res<Zone> {
        let refuse = |what: &str| err("22023",&format!("interval time zone \"{}\" must {}",self.format(Zone::UTC),what));
        match self.0 {
            _ if !self.isfinite() => Err(refuse("be finite")),
            I(0,0,us) => Zone::east(i32::try_from(us / SECOND).unwrap_or(i32::MAX)),
            _ => Err(refuse("not include months or days")),
        }
    }

    /// AT TIME ZONE. Attach a zone to a local timestamp or render an instant in that zone.
    pub fn timezone(self, zone: Zone) -> Res<Self> {
        let (k,v,off) = match self.0 {
            Ts(t) => (Timestamptz,t,-zone.local_offset(t as i128)),
            Tz(t) => (Timestamp,t,zone.at(t).micros()),
            _ => return Err(err("42883","expected timestamp")),
        };
        if !self.isfinite() { return infinite(k,v < 0); }
        stamp(k,v as i128 + off as i128)
    }

    /// AT TIME ZONE of a time with time zone, in the offset that the zone has now.
    pub fn timetz_in(self, from: Zone, zone: Zone, session: Session) -> Res<(Self, Zone)> {
        let T(t) = self.0 else { return Err(err("42883","expected time")); };
        let zone = zone.at(session.now);
        let moved = t as i128 - from.micros() as i128 + zone.micros() as i128;
        Ok((Temporal(T(moved.rem_euclid(DAY as i128) as i64)),zone))
    }

    /// Explicit temporal casts. None is SQL NULL for an infinite timestamp cast to time.
    pub fn cast(self, k: Kind, zone: Zone) -> Res<Option<Self>> {
        if self.kind() == k { return Ok(Some(self)); }
        let value = match (self.0,k) {
            (D(d),Timestamp | Timestamptz) => {
                if !self.isfinite() { infinite(k,d < 0)? }
                else { local_stamp(k,d as i64,0,zone).map_err(|_| err("22008","date out of range for timestamp"))? }
            }
            (Ts(_),Timestamptz) | (Tz(_),Timestamp) => self.timezone(zone)?,
            (Ts(_) | Tz(_),Date) => {
                if !self.isfinite() { infinite(Date,self.infinity() < 0)? }
                else { date(self.local(zone).0)? }
            }
            (Ts(_) | Tz(_),Time) => {
                if !self.isfinite() { return Ok(None); }
                Temporal(T(self.local(zone).1))
            }
            (T(t),Interval) => Temporal(I(0,0,t)),
            (I(_,_,t),Time) => {
                if !self.isfinite() { return Err(err("22008","cannot convert infinite interval to time")); }
                Temporal(T(t.rem_euclid(DAY)))
            }
            _ => return Err(SqlError::new("42846", format!("cannot cast type {} to {}",self.kind().name(),k.name()))),
        };
        Ok(Some(value))
    }
}
