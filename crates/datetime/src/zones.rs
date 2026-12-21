//! Named time zones: the IANA database read at run time from a TZif
//! directory, PostgreSQL 17's Default abbreviation set, and the rule
//! PostgreSQL applies when a local time is skipped or repeated by a
//! transition. Parsed zone files live as long as the process; POSIX TZ
//! strings are held by value in each `Zone`.

use super::*;
use std::collections::BTreeMap;
use std::sync::Mutex;
use tzif::Rules;

/// PostgreSQL 17 `timezonesets/Default`: name, seconds east, daylight flag,
/// and for a dynamic abbreviation the zone that defines it. Sorted by
/// lowercase name, the order pg_timezone_abbrevs reports.
const ABBREVS: [(&str, i32, bool, &str); 195] = [
    ("ACDT",37800,true,""), ("ACSST",37800,true,""), ("ACST",34200,false,""),
    ("ACT",-18000,false,""), ("ACWST",31500,false,""), ("ADT",-10800,true,""),
    ("AEDT",39600,true,""), ("AESST",39600,true,""), ("AEST",36000,false,""),
    ("AFT",16200,false,""), ("AKDT",-28800,true,""), ("AKST",-32400,false,""),
    ("ALMST",25200,true,""), ("ALMT",21600,false,""), ("AMST",0,false,"Asia/Yerevan"),
    ("AMT",-14400,false,""), ("ANAST",0,false,"Asia/Anadyr"), ("ANAT",0,false,"Asia/Anadyr"),
    ("ARST",0,false,"America/Argentina/Buenos_Aires"),
    ("ART",0,false,"America/Argentina/Buenos_Aires"), ("AST",-14400,false,""),
    ("AWSST",32400,true,""), ("AWST",28800,false,""), ("AZOST",0,true,""), ("AZOT",-3600,false,""),
    ("AZST",0,false,"Asia/Baku"), ("AZT",0,false,"Asia/Baku"), ("BDST",7200,true,""),
    ("BDT",21600,false,""), ("BNT",28800,false,""), ("BORT",28800,false,""),
    ("BOT",-14400,false,""), ("BRA",-10800,false,""), ("BRST",-7200,true,""),
    ("BRT",-10800,false,""), ("BST",3600,true,""), ("BTT",21600,false,""), ("CADT",37800,true,""),
    ("CAST",34200,false,""), ("CCT",28800,false,""), ("CDT",-18000,true,""), ("CEST",7200,true,""),
    ("CET",3600,false,""), ("CETDST",7200,true,""), ("CHADT",49500,true,""),
    ("CHAST",45900,false,""), ("CHUT",36000,false,""), ("CKT",0,false,"Pacific/Rarotonga"),
    ("CLST",-10800,true,""), ("CLT",0,false,"America/Santiago"), ("COT",-18000,false,""),
    ("CST",-21600,false,""), ("CXT",25200,false,""), ("DAVT",0,false,"Antarctica/Davis"),
    ("DDUT",36000,false,""), ("EASST",0,false,"Pacific/Easter"), ("EAST",0,false,"Pacific/Easter"),
    ("EAT",10800,false,""), ("EDT",-14400,true,""), ("EEST",10800,true,""), ("EET",7200,false,""),
    ("EETDST",10800,true,""), ("EGST",0,true,""), ("EGT",-3600,false,""), ("EST",-18000,false,""),
    ("FET",10800,false,""), ("FJST",46800,true,""), ("FJT",43200,false,""),
    ("FKST",0,false,"Atlantic/Stanley"), ("FKT",0,false,"Atlantic/Stanley"), ("FNST",-3600,true,""),
    ("FNT",-7200,false,""), ("GALT",-21600,false,""), ("GAMT",-32400,false,""),
    ("GEST",0,false,"Asia/Tbilisi"), ("GET",0,false,"Asia/Tbilisi"), ("GFT",-10800,false,""),
    ("GILT",43200,false,""), ("GMT",0,false,""), ("GYT",0,false,"America/Guyana"),
    ("HKT",28800,false,""), ("HST",-36000,false,""), ("ICT",25200,false,""), ("IDT",10800,true,""),
    ("IOT",0,false,"Indian/Chagos"), ("IRKST",0,false,"Asia/Irkutsk"),
    ("IRKT",0,false,"Asia/Irkutsk"), ("IRT",12600,false,""), ("IST",7200,false,""),
    ("JAYT",32400,false,""), ("JST",32400,false,""), ("KDT",36000,true,""), ("KGST",21600,true,""),
    ("KGT",0,false,"Asia/Bishkek"), ("KOST",0,false,"Pacific/Kosrae"),
    ("KRAST",0,false,"Asia/Krasnoyarsk"), ("KRAT",0,false,"Asia/Krasnoyarsk"),
    ("KST",32400,false,""), ("LHDT",0,false,"Australia/Lord_Howe"), ("LHST",37800,false,""),
    ("LIGT",36000,false,""), ("LINT",0,false,"Pacific/Kiritimati"), ("LKT",0,false,"Asia/Colombo"),
    ("MAGST",0,false,"Asia/Magadan"), ("MAGT",0,false,"Asia/Magadan"), ("MART",-34200,false,""),
    ("MAWT",0,false,"Antarctica/Mawson"), ("MDT",-21600,true,""), ("MEST",7200,true,""),
    ("MESZ",7200,true,""), ("MET",3600,false,""), ("METDST",7200,true,""), ("MEZ",3600,false,""),
    ("MHT",43200,false,""), ("MMT",23400,false,""), ("MPT",36000,false,""), ("MSD",14400,true,""),
    ("MSK",0,false,"Europe/Moscow"), ("MST",-25200,false,""), ("MUST",18000,true,""),
    ("MUT",14400,false,""), ("MVT",18000,false,""), ("MYT",28800,false,""), ("NDT",-9000,true,""),
    ("NFT",-12600,false,""), ("NOVST",0,false,"Asia/Novosibirsk"),
    ("NOVT",0,false,"Asia/Novosibirsk"), ("NPT",20700,false,""), ("NST",-12600,false,""),
    ("NUT",0,false,"Pacific/Niue"), ("NZDT",46800,true,""), ("NZST",43200,false,""),
    ("NZT",43200,false,""), ("OMSST",0,false,"Asia/Omsk"), ("OMST",0,false,"Asia/Omsk"),
    ("PDT",-25200,true,""), ("PET",-18000,false,""), ("PETST",0,false,"Asia/Kamchatka"),
    ("PETT",0,false,"Asia/Kamchatka"), ("PGT",36000,false,""), ("PHT",28800,false,""),
    ("PKST",21600,true,""), ("PKT",18000,false,""), ("PMDT",-7200,true,""),
    ("PMST",-10800,false,""), ("PONT",39600,false,""), ("PST",-28800,false,""),
    ("PWT",32400,false,""), ("PYST",-10800,true,""), ("PYT",0,false,"America/Asuncion"),
    ("RET",14400,false,""), ("SADT",37800,true,""), ("SAST",7200,false,""), ("SCT",14400,false,""),
    ("SGT",0,false,"Asia/Singapore"), ("TAHT",-36000,false,""), ("TFT",18000,false,""),
    ("TJT",18000,false,""), ("TKT",0,false,"Pacific/Fakaofo"), ("TMT",0,false,"Asia/Ashgabat"),
    ("TOT",46800,false,""), ("TRUT",36000,false,""), ("TVT",43200,false,""), ("UCT",0,false,""),
    ("ULAST",32400,true,""), ("ULAT",0,false,"Asia/Ulaanbaatar"), ("UT",0,false,""),
    ("UTC",0,false,""), ("UYST",-7200,true,""), ("UYT",-10800,false,""), ("UZST",21600,true,""),
    ("UZT",18000,false,""), ("VET",0,false,"America/Caracas"), ("VLAST",0,false,"Asia/Vladivostok"),
    ("VLAT",0,false,"Asia/Vladivostok"), ("VOLT",0,false,"Europe/Volgograd"),
    ("VUT",39600,false,""), ("WADT",28800,true,""), ("WAKT",43200,false,""),
    ("WAST",25200,false,""), ("WAT",3600,false,""), ("WDT",32400,true,""), ("WET",0,false,""),
    ("WETDST",3600,true,""), ("WFT",43200,false,""), ("WGST",-7200,true,""),
    ("WGT",-10800,false,""), ("XJT",21600,false,""), ("YAKST",0,false,"Asia/Yakutsk"),
    ("YAKT",0,false,"Asia/Yakutsk"), ("YAPT",36000,false,""), ("YEKST",21600,true,""),
    ("YEKT",0,false,"Asia/Yekaterinburg"), ("Z",0,false,""), ("ZULU",0,false,""),
];

const DEFAULT_DIR: &str = "/usr/share/zoneinfo";
/// Lookups by spelling, hits and misses, are memoized; the memo is cleared
/// when full, so it bounds memory without ever failing a lookup.
const MAX_NAMES: usize = 8192;
/// Interned POSIX abbreviations. Past the cap a new POSIX zone still
/// works, but prints its numeric offset instead of its abbreviation.
const MAX_LABELS: usize = 4096;
/// PostgreSQL's TZ_STRLEN_MAX.
const MAX_POSIX: usize = 255;
/// PostgreSQL's limit on zone directory nesting while enumerating.
const MAX_DEPTH: usize = 10;
const UNIX_2000: i64 = 946_684_800;

/// Rules of a named zone: a parsed zone file, or a POSIX TZ string held
/// by value, so arbitrary POSIX strings need no cache.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Rule {
    File(&'static Rules),
    Posix(posix::Packed),
}

impl PartialEq for Rule {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Rule::File(a), Rule::File(b)) => a.name == b.name,
            (Rule::Posix(a), Rule::Posix(b)) => a == b,
            _ => false,
        }
    }
}

impl Rule {
    fn at(self, t: i64) -> (i32, bool) {
        match self {
            Rule::File(r) => { let (o, d, _) = r.at(t); (o, d) }
            Rule::Posix(p) => p.spec().at(t),
        }
    }

    fn next(self, t: i64) -> Option<(i64, i32)> {
        match self { Rule::File(r) => r.next(t), Rule::Posix(p) => p.spec().next(t) }
    }
}

struct Registry {
    dir: String,
    /// Bumped when the directory changes, so a lookup that read the old
    /// directory outside the lock does not store its result.
    generation: u64,
    /// One parse per real file, bounded by the directory's contents.
    files: BTreeMap<std::path::PathBuf, &'static Rules>,
    /// Lower-cased spelling to canonical spelling and rules, or a miss.
    names: BTreeMap<String, Option<(String, &'static Rules)>>,
    labels: BTreeMap<String, &'static str>,
}

static REGISTRY: Mutex<Option<Registry>> = Mutex::new(None);

/// Run `f` on the registry. Only file I/O happens outside it, and a
/// poisoned lock is recovered: every update leaves the maps consistent.
fn with<T>(f: impl FnOnce(&mut Registry) -> T) -> T {
    let mut guard = REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
    let r = guard.get_or_insert_with(|| Registry { dir: DEFAULT_DIR.to_string(), generation: 0,
        files: BTreeMap::new(), names: BTreeMap::new(), labels: BTreeMap::new() });
    f(r)
}

/// Directory of TZif files, `/usr/share/zoneinfo` unless rattled's
/// `--timezone-dir` names another one at startup.
pub fn set_zone_directory(dir: &str) {
    with(|r| {
        r.dir = dir.trim_end_matches('/').to_string();
        r.generation = r.generation.wrapping_add(1);
        r.files.clear();
        r.names.clear();
    });
}

fn zone_directory() -> String {
    with(|r| r.dir.clone())
}

/// Zone names stay inside the directory: no empty, hidden or parent parts.
fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 255 && name.split('/').all(|p| !p.is_empty() && !p.starts_with('.')
        && p.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-' || c == b'+'))
}

/// Find a zone file with PostgreSQL's case-insensitive matching and
/// return its canonical spelling and path.
fn find_file(dir: &str, name: &str) -> Option<(String, String)> {
    let mut path = dir.to_string();
    let mut parts = Vec::new();
    for part in name.split('/') {
        let exact = format!("{}/{}", path, part);
        let pick = if std::fs::metadata(&exact).is_ok() { part.to_string() } else {
            let mut found = None;
            for entry in std::fs::read_dir(&path).ok()?.flatten() {
                if let Ok(n) = entry.file_name().into_string() {
                    if n.eq_ignore_ascii_case(part) { found = Some(n); break; }
                }
            }
            found?
        };
        path = format!("{}/{}", path, pick);
        parts.push(pick);
    }
    let meta = std::fs::metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > tzif::MAX_FILE as u64 { return None; }
    Some((parts.join("/"), path))
}

/// Read and parse a zone file outside the lock, sharing rules between
/// spellings and links of one real file.
fn load(dir: &str, name: &str, generation: u64) -> Option<(String, &'static Rules)> {
    let (canonical, path) = find_file(dir, name)?;
    let real = std::fs::canonicalize(&path).ok()?;
    if let Some(r) = with(|r| r.files.get(&real).copied()) { return Some((canonical, r)); }
    let data = std::fs::read(&real).ok()?;
    let rules = Rules::parse(&canonical, &data).ok()?;
    let shared = with(|r| {
        if r.generation != generation { return None; }
        if let Some(found) = r.files.get(&real) { return Some(*found); }
        let leaked: &'static Rules = Box::leak(Box::new(rules));
        r.files.insert(real, leaked);
        Some(leaked)
    });
    // A directory change mid-lookup: answer from the old directory once
    // without keeping it.
    Some((canonical, shared?))
}

/// A zone file from the directory, by case-insensitive name: its
/// canonical spelling and rules. Misses are remembered too.
fn file_zone(name: &str) -> Option<(String, &'static Rules)> {
    if !valid_name(name) { return None; }
    let key = name.to_ascii_lowercase();
    let (dir, generation, hit) = with(|r| (r.dir.clone(), r.generation, r.names.get(&key).cloned()));
    if let Some(hit) = hit { return hit; }
    let found = load(&dir, name, generation);
    with(|r| {
        if r.generation != generation { return; }
        if r.names.len() >= MAX_NAMES { r.names.clear(); }
        r.names.insert(key, found.clone());
    });
    found
}

/// A process-lifetime copy of a POSIX abbreviation, or "" once the table
/// is full (the zone then prints numeric offsets).
fn label(text: &str) -> &'static str {
    with(|r| {
        if let Some(l) = r.labels.get(text) { return *l; }
        if r.labels.len() >= MAX_LABELS { return ""; }
        let leaked: &'static str = Box::leak(Box::new(text.to_string())).as_str();
        r.labels.insert(text.to_string(), leaked);
        leaked
    })
}

/// A zone spelled as a POSIX TZ string, and its upper-cased spelling,
/// which PostgreSQL reports. Nothing is cached but the abbreviations.
fn posix_zone(name: &str) -> Option<(Zone, String)> {
    if name.len() > MAX_POSIX { return None; }
    let upper = name.to_ascii_uppercase();
    let rule = posix::Posix::parse(&upper)?;
    let (standard, daylight) = rule.names();
    let names = if daylight.is_empty() { label(standard) } else { label(&format!("{}\0{}", standard, daylight)) };
    Some((Zone::of(0, names, Some(Rule::Posix(rule.packed()?))), upper))
}

/// PostgreSQL's pg_tzset: a zone file, else a POSIX TZ string.
fn named(name: &str) -> Option<(Zone, String)> {
    match file_zone(name) {
        Some((canonical, r)) => Some((Zone::of(0, "", Some(Rule::File(r))), canonical)),
        None => posix_zone(name),
    }
}

/// The longest abbreviation that starts `s`, ignoring case, and its
/// length, as PostgreSQL's DecodeTimezoneAbbrevPrefix.
pub(crate) fn abbrev_prefix(s: &str) -> Option<(Zone, usize)> {
    let mut best: Option<(&'static str, i32, bool, &'static str)> = None;
    for e in ABBREVS {
        let fits = s.get(..e.0.len()).map_or(false, |p| p.eq_ignore_ascii_case(e.0));
        if fits && best.map_or(true, |b| e.0.len() > b.0.len()) { best = Some(e); }
    }
    let (a, o, _, z) = best?;
    if z.is_empty() { return Some((Zone::of(o, a, None), a.len())); }
    file_zone(z).map(|(_, r)| (Zone::of(0, a, Some(Rule::File(r))), a.len()))
}

fn abbreviation(name: &str) -> Option<(&'static str, i32, bool, &'static str)> {
    ABBREVS.iter().copied().find(|(a, _, _, _)| a.eq_ignore_ascii_case(name))
}

fn unix(us: i64) -> i64 {
    us.div_euclid(SECOND).saturating_add(UNIX_2000)
}

impl Zone {
    /// The fixed offset and abbreviation in force at an instant
    /// (microseconds since 2000-01-01 UTC).
    pub(crate) fn at(self, us: i64) -> Zone {
        let t = unix(us);
        match self.2 {
            None => self.styled(Style::DEFAULT),
            Some(Rule::File(r)) => {
                if !self.1.is_empty() {
                    if let Some((o, _)) = r.abbrev(self.1, t) { return Zone::of(o, self.1, None); }
                }
                let (o, _, a) = r.at(t);
                Zone::of(o, a, None)
            }
            Some(Rule::Posix(p)) => {
                let (o, dst) = p.spec().at(t);
                let mut names = self.1.splitn(2, '\0');
                let standard = names.next().unwrap_or("");
                Zone::of(o, if dst { names.next().unwrap_or("") } else { standard }, None)
            }
        }
    }

    /// A dynamic abbreviation such as MSK, whose offset depends on the date.
    pub(crate) fn dynamic(self) -> bool {
        matches!(self.2, Some(Rule::File(_))) && !self.1.is_empty()
    }

    /// The one offset of a zone that never changes it, as PostgreSQL's
    /// pg_get_timezone_offset.
    pub(crate) fn fixed_offset(self) -> Option<i32> {
        match self.2 {
            None => Some(self.0),
            Some(Rule::File(r)) => r.fixed_offset(),
            Some(Rule::Posix(p)) => p.spec().fixed(),
        }
    }

    /// Microseconds east for a wall-clock time, by PostgreSQL's
    /// DetermineTimeZoneOffset: a time skipped by a forward jump takes the
    /// offset from before it, a repeated time the offset after it.
    pub(crate) fn local_offset(self, local: i128) -> i64 {
        let r = match self.2 { Some(r) => r, None => return self.micros() };
        let limit = 1i128 << 44;
        let l = (local.div_euclid(SECOND as i128) + UNIX_2000 as i128).clamp(-limit, limit) as i64;
        let prev = l - 86_400;
        let before = i64::from(r.at(prev).0);
        let off = match r.next(prev) {
            None => before,
            Some((boundary, after)) => {
                let after = i64::from(after);
                let (b, a) = (l - before, l - after);
                if b < boundary && a < boundary { before }
                else if b > boundary && a >= boundary { after }
                else if b > a { before } else { after }
            }
        };
        if let (true, Rule::File(f)) = (self.dynamic(), r) {
            if let Some((o, _)) = f.abbrev(self.1, l - off) { return i64::from(o) * SECOND; }
        }
        off * SECOND
    }

    /// A zone named in AT TIME ZONE, timezone(), date_trunc() or a literal,
    /// in PostgreSQL's order: abbreviation, displacement, zone file, POSIX string.
    pub fn parse(name: &str) -> Res<Self> {
        let trimmed = name.trim();
        if let Some((a, o, _, z)) = abbreviation(trimmed) {
            if z.is_empty() { return Ok(Zone::of(o, a, None)); }
            if let Some((_, r)) = file_zone(z) { return Ok(Zone::of(0, a, Some(Rule::File(r)))); }
        }
        if let Some(z) = parse::fixed(trimmed) { return Ok(z); }
        named(trimmed).map(|(z, _)| z)
            .ok_or_else(|| SqlError::new("22023", format!("time zone \"{}\" not recognized", name)))
    }

    /// The TimeZone setting and its canonical spelling for SHOW. A plain
    /// number is hours east of UTC; otherwise a zone file or POSIX string.
    /// Abbreviations are not zones here, as in PostgreSQL.
    pub fn setting(name: &str) -> Option<(Self, String)> {
        let s = name.trim();
        if let Some(hours) = parse::hours(s) {
            let seconds = (hours * 3600.0).round();
            if !(seconds > -57600.0 && seconds < 57600.0) { return None; }
            let z = Zone::east(seconds as i32).ok()?;
            let text = z.text();
            let digits = text.get(1..).unwrap_or("");
            let shown = if z.0 < 0 { format!("<-{}>+{}", digits, digits) } else { format!("<+{}>-{}", digits, digits) };
            return Some((z, shown));
        }
        let lower = s.to_ascii_lowercase();
        if let Some((canonical, r)) = file_zone(s) { return Some((Zone::of(0, "", Some(Rule::File(r))), canonical)); }
        if lower == "utc" || lower == "gmt" {
            return Some((if lower == "utc" { Zone::UTC } else { Zone::of(0, "GMT", None) }, s.to_ascii_uppercase()));
        }
        if let Some(z) = parse::fixed(s) {
            if lower.starts_with("utc") || lower.starts_with("gmt") { return Some((z, s.to_ascii_uppercase())); }
        }
        posix_zone(s)
    }

    /// The abbreviation to_char prints for TZ at an instant.
    pub(crate) fn abbrev_at(self, us: i64) -> String {
        let z = self.at(us);
        if z.1.is_empty() { z.text() } else { z.1.to_string() }
    }
}

/// Rows of pg_timezone_names at an instant: name, abbreviation, seconds
/// east, daylight flag. Unreadable files are skipped, as in PostgreSQL.
pub fn zone_names(now: i64) -> Vec<(String, String, i32, bool)> {
    let dir = zone_directory();
    let mut names = Vec::new();
    let mut pending = vec![(String::new(), 0usize)];
    while let Some((prefix, depth)) = pending.pop() {
        let path = if prefix.is_empty() { dir.clone() } else { format!("{}/{}", dir, prefix) };
        let entries = match std::fs::read_dir(&path) { Ok(e) => e, Err(_) => continue };
        for entry in entries.flatten() {
            let n = match entry.file_name().into_string() { Ok(n) => n, Err(_) => continue };
            if n.starts_with('.') { continue; }
            let name = if prefix.is_empty() { n } else { format!("{}/{}", prefix, n) };
            let meta = match std::fs::metadata(format!("{}/{}", dir, name)) { Ok(m) => m, Err(_) => continue };
            if meta.is_dir() {
                if depth + 1 < MAX_DEPTH { pending.push((name, depth + 1)); }
            } else if valid_name(&name) {
                names.push(name);
            }
        }
    }
    names.sort();
    let t = unix(now);
    let mut out = Vec::new();
    for name in names {
        if let Some((canonical, r)) = file_zone(&name) {
            let (o, d, a) = r.at(t);
            out.push((canonical, a.to_string(), o, d));
        }
    }
    out
}

/// Rows of pg_timezone_abbrevs at an instant: abbreviation, seconds east,
/// daylight flag. A dynamic abbreviation shows its current meaning.
pub fn zone_abbrevs(now: i64) -> Vec<(String, i32, bool)> {
    let t = unix(now);
    let mut out = Vec::new();
    for (a, o, d, z) in ABBREVS {
        if z.is_empty() { out.push((a.to_string(), o, d)); continue; }
        // PostgreSQL falls back to the zone's own offset when the zone no
        // longer uses the abbreviation.
        if let Some((_, r)) = file_zone(z) {
            let (o, d) = r.abbrev(a, t).unwrap_or_else(|| { let (o, d, _) = r.at(t); (o, d) });
            out.push((a.to_string(), o, d));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tzif::tests::image;

    fn letters(mut i: usize) -> String {
        let mut s = String::new();
        for _ in 0..4 {
            s.push(char::from(b'A' + (i % 26) as u8));
            i /= 26;
        }
        s
    }

    /// One test: the zone directory is process-wide.
    #[test]
    fn full_caches_never_fail_a_lookup() {
        assert!(std::mem::size_of::<Zone>() <= 40, "size_of::<Zone>() = {}", std::mem::size_of::<Zone>());
        let base = std::env::var("TEST_TMPDIR").map(std::path::PathBuf::from).unwrap_or_else(|_| std::env::temp_dir());
        let dir = base.join(format!("rattledb-zones-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Test")).unwrap();
        std::fs::write(dir.join("Test/Fixed"), image(b'2', &[], &[(-18000, false, "-05")], "<-05>5")).unwrap();
        std::fs::write(dir.join("Test/Fresh"), image(b'2', &[], &[(3600, false, "CET")], "CET-1CEST,M3.5.0,M10.5.0/3")).unwrap();
        std::fs::write(dir.join("Test/Broken"), b"not a zone file").unwrap();
        set_zone_directory(dir.to_str().unwrap());

        // Distinct POSIX zones past every cap: each is a file miss first,
        // so the name memo also fills and clears.
        let total = MAX_NAMES + MAX_LABELS + 100;
        for i in 0..total {
            let hours = (i % 24) as i32;
            let name = format!("{}{}", letters(i), hours);
            let z = Zone::parse(&name).unwrap();
            assert!(z.at(0).0 == -hours * 3600, "{}", name);
            assert!(z.fixed_offset() == Some(-hours * 3600));
            let (_, shown) = Zone::setting(&name.to_ascii_lowercase()).unwrap();
            assert!(shown == name);
        }
        // Past the label cap a zone still works and prints its offset.
        let late = Zone::parse(&format!("{}3", letters(total + 1))).unwrap();
        assert!(late.abbrev_at(0) == "-03");
        let early = Zone::parse(&format!("{}1", letters(1))).unwrap();
        assert!(early.abbrev_at(0) == letters(1));
        let dst = Zone::parse("EST5EDT").unwrap();
        assert!(dst.fixed_offset().is_none() && dst.at(1_720_000_000 * SECOND - UNIX_2000 * SECOND).0 == -14400);

        // Misses are remembered; a broken file stays a miss.
        for _ in 0..3 { assert!(Zone::parse("Test/Broken").is_err() && Zone::parse("Test/Missing").is_err()); }

        // A zone file never looked up before still resolves, by any case.
        let (z, shown) = Zone::setting("test/fresh").unwrap();
        assert!(shown == "Test/Fresh" && z.at(0).0 == 3600 && z.fixed_offset().is_none());
        let fixed = Zone::parse("TEST/FIXED").unwrap();
        assert!(fixed.fixed_offset() == Some(-18000) && !fixed.dynamic());
        assert!(fixed == Zone::parse("Test/Fixed").unwrap());

        // to_timestamp's abbreviation prefix: longest match wins.
        assert!(abbrev_prefix("ESTX").map(|(z, n)| (z.0, n)) == Some((-18000, 3)));
        assert!(abbrev_prefix("cestx").map(|(z, n)| (z.0, n)) == Some((7200, 4)));
        assert!(abbrev_prefix("Europe/Stockholm").is_none());

        let names = zone_names(0);
        assert!(names.iter().map(|r| r.0.as_str()).collect::<Vec<_>>() == ["Test/Fixed", "Test/Fresh"]);
        set_zone_directory(DEFAULT_DIR);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
