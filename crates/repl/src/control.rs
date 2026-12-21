//! Atomic companion to krait.control. A received position is a promise
//! to recover through that byte, even if replay has not touched a page yet.
use super::*;

pub(super) fn random() -> Result<u64, SqlError> {
    let mut bytes = [0; 8];
    File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut bytes)).map_err(io)?;
    Ok(u64::from_be_bytes(bytes).max(1))
}

pub(super) fn slot_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 63 &&
        name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

pub(super) fn invalid() -> SqlError {
    SqlError::new("XX001", "invalid replication control data".to_string())
}

#[derive(Clone, PartialEq)]
pub struct History {
    pub id: u64,
    // Parent fork position and random child identifier. Sibling promotions
    // can choose the same timeline number and even the same fork LSN.
    pub forks: Vec<(u64, u64)>,
}

impl History {
    pub fn timeline(&self) -> u32 { (self.forks.len() as u32).saturating_add(1) }

    pub fn text(&self, timeline: u32) -> Result<String, SqlError> {
        if timeline == 0 || timeline > self.timeline() { return Err(invalid()); }
        let mut out = String::new();
        for (i, (at, nonce)) in self.forks.iter().take(timeline.saturating_sub(1) as usize).enumerate() {
            // "Krait" is the historical on-disk/wire marker; it never changes.
            out.push_str(&format!("{}\t{}\tKrait {}\n", i.saturating_add(1), lsn(*at), nonce));
        }
        Ok(out)
    }

    pub fn parse(id: u64, text: &str) -> Result<History, SqlError> {
        let mut forks = Vec::new();
        let mut last = 0;
        for line in text.lines() {
            let mut fields = line.split_whitespace();
            let parent = number(fields.next())?;
            let at = parse_lsn(fields.next().ok_or_else(invalid)?)?;
            if fields.next() != Some("Krait") || at < last || parent != (forks.len() as u64).saturating_add(1)
                || forks.len() >= 4096 { return Err(invalid()); }
            forks.push((at, number(fields.next())?));
            if fields.next().is_some() { return Err(invalid()); }
            last = at;
        }
        Ok(History { id, forks })
    }

    pub fn follows(&self, old: &History, at: u64) -> bool {
        self.id == old.id && self.forks.starts_with(&old.forks)
            && self.forks.get(old.forks.len()).map_or(true, |(fork, _)| at <= *fork)
    }
}

fn number(s: Option<&str>) -> Result<u64, SqlError> {
    s.and_then(|v| v.parse().ok()).ok_or_else(invalid)
}

#[derive(Clone)]
pub(super) struct Meta {
    pub history: History,
    pub received: Option<u64>,
    pub timestamp: u64,
    pub slots: BTreeMap<String, u64>,
}

impl Meta {
    pub fn read(dir: &str) -> Result<Meta, SqlError> {
        let mut file = match File::open(format!("{}/krait.replication", dir)) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound =>
                return Ok(Meta { history: History { id: random()?, forks: Vec::new() },
                    received: None, timestamp: 0, slots: BTreeMap::new() }),
            Err(e) => return Err(io(e)),
        };
        let mut text = String::new();
        (&mut file).take(1048577).read_to_string(&mut text).map_err(io)?;
        let (crc, body) = text.split_once('\n').ok_or_else(invalid)?;
        if text.len() > 1048576 || number(Some(crc))? != crc32c::crc32c(body.as_bytes()) as u64 {
            return Err(invalid());
        }
        let (head, history) = body.split_once("\n--\n").ok_or_else(invalid)?;
        let mut lines = head.lines();
        let mut fields = lines.next().ok_or_else(invalid)?.split_whitespace();
        if fields.next() != Some("K1") { return Err(invalid()); }
        let history = History::parse(number(fields.next())?, history)?;
        let received = match fields.next() { Some("-") => None, other => Some(number(other)?) };
        let timestamp = number(fields.next())?;
        if fields.next().is_some() { return Err(invalid()); }
        let mut slots = BTreeMap::new();
        for line in lines {
            let (name, pos) = line.split_once(' ').ok_or_else(invalid)?;
            if !slot_name(name) || slots.insert(name.to_string(), number(Some(pos))?).is_some() {
                return Err(invalid());
            }
        }
        Ok(Meta { history, received, timestamp, slots })
    }

    pub fn encode(&self) -> Result<String, SqlError> {
        let at = self.received.map(|n| n.to_string()).unwrap_or_else(|| "-".to_string());
        let mut body = format!("K1 {} {} {}", self.history.id, at, self.timestamp);
        for (name, pos) in &self.slots { body.push_str(&format!("\n{} {}", name, pos)); }
        body.push_str("\n--\n");
        body.push_str(&self.history.text(self.history.timeline())?);
        let text = format!("{}\n{}", crc32c::crc32c(body.as_bytes()), body);
        if text.len() > 1048576 { return Err(invalid()); }
        Ok(text)
    }

    pub fn write(&self, dir: &str) -> Result<(), SqlError> {
        let text = self.encode()?;
        let path = format!("{}/krait.replication", dir);
        let tmp = format!("{}.tmp", path);
        let mut f = File::create(&tmp).map_err(io)?;
        f.write_all(text.as_bytes()).map_err(io)?;
        f.sync_all().map_err(io)?;
        fs::rename(tmp, path).map_err(io)?;
        File::open(dir).and_then(|d| d.sync_all()).map_err(io)
    }
}
