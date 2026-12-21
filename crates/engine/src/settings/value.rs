//! Reading and showing parameter values the way PostgreSQL does: units, ranges, prefixes and hints.
use super::*;
use syscat::settings::{Kind, Setting};

/// The factors of a parameter's unit family, largest first, as a fraction of the family's smallest unit.
const MEMORY: &[(&str, i64)] = &[("TB", 1099511627776), ("GB", 1073741824), ("MB", 1048576), ("kB", 1024), ("B", 1)];
const TIME: &[(&str, i64)] = &[("d", 86400000000), ("h", 3600000000), ("min", 60000000), ("s", 1000000), ("ms", 1000), ("us", 1)];

type Units = &'static [(&'static str, i64)];

/// The family and how many of its smallest units one stored unit is.
fn family(unit: &str) -> Option<(Units, i64)> {
    if unit == "8kB" { return Some((MEMORY, 8192)); }
    let size = |table: Units| table.iter().find(|(u, _)| *u == unit).map(|(_, n)| (table, *n));
    size(MEMORY).or_else(|| size(TIME))
}

fn error(s: &Setting, raw: &str, hint: Option<String>) -> SqlError {
    let mut e = SqlError::new("22023", format!("invalid value for parameter \"{}\": \"{}\"", s.name, raw));
    e.hint = hint;
    e
}

/// Prefixes such as `of` and `t` count, but `o` could be either.
pub fn boolean(raw: &str) -> Option<bool> {
    let v = raw.trim().to_ascii_lowercase();
    if v.is_empty() { return None; }
    if v == "1" || "true".starts_with(&v) || "yes".starts_with(&v) || v == "on" { return Some(true); }
    if v == "0" || "false".starts_with(&v) || "no".starts_with(&v) || v == "off" || v == "of" { return Some(false); }
    None
}

/// The length of a number at the start of the text, and its value.
fn number(text: &str) -> Option<(usize, f64)> {
    let digits = text.trim_start_matches(|c| matches!(c, '+' | '-'));
    let sign = text.len().checked_sub(digits.len())?;
    if sign > 1 { return None; }
    let negate = if text.starts_with('-') { -1.0 } else { 1.0 };
    let lower = digits.to_ascii_lowercase();
    if let Some(hex) = lower.strip_prefix("0x") {
        let n = hex.bytes().take_while(|b| b.is_ascii_hexdigit()).count();
        let v = i64::from_str_radix(hex.get(..n)?, 16).ok()?;
        return Some((sign.checked_add(2)?.checked_add(n)?, negate * v as f64));
    }
    let bytes = digits.as_bytes();
    let run = |from: usize| bytes.iter().skip(from).take_while(|b| b.is_ascii_digit()).count();
    let mut end = run(0);
    let mut found = end;
    let whole = end;
    if bytes.get(end) == Some(&b'.') {
        let part = run(end.saturating_add(1));
        found = found.saturating_add(part);
        end = end.saturating_add(1).saturating_add(part);
    }
    if found == 0 { return None; }
    if matches!(bytes.get(end), Some(b'e' | b'E')) {
        let mut at = end.saturating_add(1);
        if matches!(bytes.get(at), Some(b'+' | b'-')) { at = at.saturating_add(1); }
        let part = run(at);
        if part > 0 { end = at.saturating_add(part); }
    }
    let part = digits.get(..end)?;
    // A leading zero makes a whole number octal, as in C.
    let octal = end == whole && end > 1 && part.starts_with('0');
    let v = if octal { i64::from_str_radix(part, 8).ok()? as f64 } else { part.parse::<f64>().ok()? };
    Some((sign.checked_add(end)?, negate * v))
}

/// The number in the parameter's own unit, before rounding.
fn scaled(s: &Setting, raw: &str) -> Result<f64, SqlError> {
    let text = raw.trim();
    let (n, v) = number(text).ok_or_else(|| error(s, raw, None))?;
    let unit = text.get(n..).ok_or_else(|| error(s, raw, None))?.trim();
    if unit.is_empty() { return Ok(v); }
    let (table, base) = family(s.unit).ok_or_else(|| error(s, raw, None))?;
    match table.iter().find(|(u, _)| *u == unit) {
        Some((_, factor)) => Ok(v * *factor as f64 / base as f64),
        None => {
            let known = if table.first().map_or(false, |(u, _)| *u == "TB") { "\"B\", \"kB\", \"MB\", \"GB\", and \"TB\"" }
                else { "\"us\", \"ms\", \"s\", \"min\", \"h\", and \"d\"" };
            Err(error(s, raw, Some(format!("Valid units for this parameter are {}.", known))))
        }
    }
}

fn outside(s: &Setting, value: String) -> SqlError {
    let unit = if s.unit.is_empty() { String::new() } else { format!(" {}", s.unit) };
    SqlError::new("22023", format!("{}{} is outside the valid range for parameter \"{}\" ({}{} .. {}{})",
        value, unit, s.name, s.low, unit, s.high, unit))
}

/// Six significant digits, as C's %g prints them.
pub fn general(v: f64) -> String {
    if v == 0.0 { return "0".to_string(); }
    let science = format!("{:.5e}", v);
    let Some((digits, power)) = science.split_once('e') else { return science; };
    let power: i32 = power.parse().unwrap_or(0);
    let trim = |t: &str| if t.contains('.') { t.trim_end_matches('0').trim_end_matches('.').to_string() } else { t.to_string() };
    if power < -4 || power >= 6 {
        return format!("{}e{}{:02}", trim(digits), if power < 0 { '-' } else { '+' }, power.unsigned_abs());
    }
    let places = usize::try_from(5i32.saturating_sub(power)).unwrap_or(0);
    trim(&format!("{:.*}", places, v))
}

/// A stored number with the largest unit that shows it whole.
fn whole(s: &Setting, n: i64) -> String {
    let Some((table, base)) = family(s.unit) else { return n.to_string(); };
    if n <= 0 { return n.to_string(); }
    let small = i128::from(n).saturating_mul(i128::from(base));
    for (unit, factor) in table {
        let factor = i128::from(*factor).max(1);
        if small % factor == 0 { return format!("{}{}", small / factor, unit); }
    }
    n.to_string()
}

fn fraction(s: &Setting, v: f64) -> String {
    let Some((table, base)) = family(s.unit) else { return general(v); };
    if v <= 0.0 { return general(v); }
    for (unit, factor) in table {
        let shown = v * base as f64 / *factor as f64;
        if *factor == 1 || shown >= 1.0 && (shown.round() / shown - 1.0).abs() <= 1e-8 { return format!("{}{}", general(shown), unit); }
    }
    general(v)
}

/// The value SHOW prints for this input.
pub fn normal(s: &Setting, raw: &str) -> Result<String, SqlError> {
    match s.kind {
        Kind::Bool => match boolean(raw) {
            Some(v) => Ok(if v { "on" } else { "off" }.to_string()),
            None => Err(SqlError::new("22023", format!("parameter \"{}\" requires a Boolean value", s.name))),
        },
        Kind::Enum => {
            if let Some(c) = s.choices.split(',').find(|c| c.eq_ignore_ascii_case(raw)) { return Ok(c.to_string()); }
            // PostgreSQL takes Boolean spellings for on and off without listing them.
            if s.choices.split(',').any(|c| c == "off") && !raw.eq_ignore_ascii_case("t") && !raw.eq_ignore_ascii_case("f") {
                match raw.to_ascii_lowercase().as_str() {
                    "true" | "yes" | "1" => return Ok("on".to_string()),
                    "false" | "no" | "0" => return Ok("off".to_string()),
                    _ => {}
                }
            }
            if s.choices.starts_with("debug5") && raw.eq_ignore_ascii_case("debug") { return Ok("debug2".to_string()); }
            Err(error(s, raw, Some(format!("Available values: {}.", s.choices.replace(',', ", ")))))
        }
        Kind::Int => {
            let v = scaled(s, raw)?.round_ties_even();
            if !(v >= -2147483648.0 && v <= 2147483647.0) {
                return Err(error(s, raw, Some("Value exceeds integer range.".to_string())));
            }
            let n = v as i64;
            let limit = |t: &str| t.parse::<i64>().ok();
            if limit(s.low).map_or(false, |x| n < x) || limit(s.high).map_or(false, |x| n > x) { return Err(outside(s, n.to_string())); }
            Ok(whole(s, n))
        }
        Kind::Real => {
            let v = scaled(s, raw)?;
            let limit = |t: &str| t.parse::<f64>().ok();
            // The listed maximum of an unlimited parameter is rounded down.
            let top = if s.high == "1.79769e+308" { None } else { limit(s.high) };
            if v.is_infinite() { return Err(error(s, raw, None)); }
            if limit(s.low).map_or(false, |x| v < x) || top.map_or(false, |x| v > x) { return Err(outside(s, general(v))); }
            Ok(fraction(s, v))
        }
        Kind::Text => Ok(raw.to_string()),
    }
}

/// `pg_settings.setting` has the plain number of the parameter's unit.
pub fn plain(s: &Setting, shown: &str) -> String {
    match s.kind {
        Kind::Int => scaled(s, shown).map_or_else(|_| shown.to_string(), |v| (v.round_ties_even() as i64).to_string()),
        Kind::Real => scaled(s, shown).map_or_else(|_| shown.to_string(), general),
        _ => shown.to_string(),
    }
}

/// Milliseconds, for the timeouts.
pub fn millis(s: &Setting, shown: &str) -> u64 { scaled(s, shown).map_or(0, |v| v.max(0.0) as u64) }

/// The names in a comma-separated list of identifiers, folded to lower case
/// unless quoted, or `None` if PostgreSQL calls its syntax invalid.
pub fn names(raw: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut rest = raw.trim_start();
    if rest.is_empty() { return Some(out); }
    loop {
        if let Some(mut quoted) = rest.strip_prefix('"') {
            let mut name = String::new();
            loop {
                let (part,after) = quoted.split_once('"')?;
                name.push_str(part);
                match after.strip_prefix('"') {
                    Some(more) => { name.push('"'); quoted = more; }
                    None => { rest = after; break; }
                }
            }
            out.push(name);
        } else {
            let end = rest.find(|c: char| c == ',' || c.is_ascii_whitespace()).unwrap_or(rest.len());
            let (word,after) = rest.split_at_checked(end)?;
            if word.is_empty() { return None; }
            out.push(word.to_ascii_lowercase());
            rest = after;
        }
        rest = rest.trim_start();
        if rest.is_empty() { return Some(out); }
        rest = rest.strip_prefix(',')?.trim_start();
    }
}

/// Two or more plain identifiers separated by dots.
pub fn custom(name: &str) -> bool {
    name.contains('.') && name.split('.').all(|part| {
        let mut bytes = part.bytes();
        bytes.next().map_or(false, |b| b.is_ascii_alphabetic() || b == b'_' || b >= 128)
            && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$') || b >= 128)
    })
}

/// Both halves of a DateStyle, which may each be left out and then stay as
/// they are. `reset` is what the word DEFAULT stands for. The error is the
/// DETAIL PostgreSQL gives.
pub(super) fn date_style(input: &str, now: types::Style, reset: &str) -> Result<(types::Dates,types::Order),String> {
    use types::{Dates,Order};
    let mut dates = None;
    let mut order = None;
    let mut european = false;
    let conflict = || "Conflicting \"datestyle\" specifications.".to_string();
    if input.trim().is_empty() { return Ok((now.dates,now.order)); }
    for part in input.split(',') {
        let word = part.trim().trim_matches('"').to_ascii_lowercase();
        if word.is_empty() { return Err("List syntax is invalid.".to_string()); }
        if word == "default" {
            // A stored default never says DEFAULT itself.
            if reset.to_ascii_lowercase().contains("default") { return Err(conflict()); }
            let (d,o) = date_style(reset,now,"")?;
            dates.get_or_insert(d);
            order.get_or_insert(o);
            continue;
        }
        let d = match word.as_str() {
            "iso" => Some(Dates::Iso),
            "sql" => Some(Dates::Sql),
            "german" => Some(Dates::German),
            w if w.starts_with("postgres") => Some(Dates::Postgres),
            _ => None,
        };
        let o = match word.as_str() {
            "ymd" => Some(Order::Ymd),
            "dmy" => Some(Order::Dmy),
            "us" | "mdy" => Some(Order::Mdy),
            w if w.starts_with("euro") => Some(Order::Dmy),
            w if w.starts_with("noneuro") => Some(Order::Mdy),
            _ => None,
        };
        if d.is_none() && o.is_none() { return Err(format!("Unrecognized key word: \"{}\".",word)); }
        if (d.is_some() && dates.is_some() && d != dates) || (o.is_some() && order.is_some() && o != order) { return Err(conflict()); }
        dates = d.or(dates);
        order = o.or(order);
        european = european || d == Some(Dates::German);
    }
    Ok((dates.unwrap_or(now.dates),order.unwrap_or(if european { Order::Dmy } else { now.order })))
}

pub(super) fn date_style_name(dates: types::Dates, order: types::Order) -> String {
    use types::{Dates,Order};
    let first = match dates { Dates::Iso => "ISO", Dates::Sql => "SQL", Dates::Postgres => "Postgres", Dates::German => "German" };
    let second = match order { Order::Mdy => "MDY", Order::Dmy => "DMY", Order::Ymd => "YMD" };
    format!("{}, {}",first,second)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn show(name: &str, raw: &str) -> Result<String, String> {
        let s = syscat::settings::find(name).ok_or_else(|| "missing".to_string())?;
        normal(s, raw).map_err(|e| e.message)
    }

    #[test]
    fn units_follow_postgres() {
        for (name, raw, want) in [("work_mem", "64MB", "64MB"), ("work_mem", "1.5GB", "1536MB"), ("work_mem", "70000kB", "70000kB"),
            ("work_mem", "1 GB", "1GB"), ("work_mem", "0x100", "256kB"), ("work_mem", "100.5", "100kB"), ("work_mem", " 5 MB ", "5MB"),
            ("work_mem", "1e3", "1000kB"), ("temp_buffers", "100", "800kB"), ("temp_buffers", "1MB", "1MB"),
            ("effective_cache_size", "1TB", "1TB"), ("statement_timeout", "90min", "90min"), ("statement_timeout", "0", "0"),
            ("vacuum_cost_delay", "2.5", "2500us"), ("vacuum_cost_delay", "1500us", "1500us"), ("tcp_keepalives_idle", "2min", "2min"),
            ("random_page_cost", "1e10", "1e+10"), ("seq_page_cost", "1.5", "1.5"), ("geqo_seed", "0.33333333333", "0.333333"),
            ("enable_sort", "tr", "on"), ("enable_hashjoin", "of", "off"), ("plan_cache_mode", "FORCE_generic_plan", "force_generic_plan"),
            ("synchronous_commit", "true", "on")] {
            assert!(show(name, raw) == Ok(want.to_string()), "{} {} {:?}", name, raw, show(name, raw));
        }
    }

    #[test]
    fn bad_values_are_refused() {
        for (name, raw, want) in [
            ("work_mem", "1", "1 kB is outside the valid range for parameter \"work_mem\" (64 kB .. 2147483647 kB)"),
            ("work_mem", "abc", "invalid value for parameter \"work_mem\": \"abc\""),
            ("work_mem", "", "invalid value for parameter \"work_mem\": \"\""),
            ("work_mem", "1gb", "invalid value for parameter \"work_mem\": \"1gb\""),
            ("work_mem", "5000TB", "invalid value for parameter \"work_mem\": \"5000TB\""),
            ("seq_page_cost", "-1", "-1 is outside the valid range for parameter \"seq_page_cost\" (0 .. 1.79769e+308)"),
            ("geqo_seed", "nan", "invalid value for parameter \"geqo_seed\": \"nan\""),
            ("enable_sort", "o", "parameter \"enable_sort\" requires a Boolean value"),
            ("geqo_effort", "11", "11 is outside the valid range for parameter \"geqo_effort\" (1 .. 10)")] {
            assert!(show(name, raw) == Err(want.to_string()), "{} {} {:?}", name, raw, show(name, raw));
        }
    }

    #[test]
    fn every_default_is_valid() {
        for s in syscat::settings::all() {
            let shown = normal(s, s.default);
            assert!(shown.is_ok(), "{} {:?}", s.name, shown);
        }
    }

    #[test]
    fn custom_names() {
        for (name, ok) in [("a.b", true), ("a.b.c", true), ("app.user_id", true), ("nodot", false), ("a b.c", false), ("a.", false), ("a.1", false)] {
            assert!(custom(name) == ok, "{}", name);
        }
    }
}
