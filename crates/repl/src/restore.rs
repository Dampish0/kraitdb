//! Select a complete prefix before invoking normal standby installation.
//! A synced target receipt closes the crash window between publishing the
//! receive pointer and finishing redo (including named targets).
use super::*;
use wal::{Kind, DEFAULT_SEGMENT_SIZE as SIZE};

pub struct Recovery {
    pub dir: String,
    pub target: String,
    pub inclusive: bool,
    pub action: String,
}

enum Target { Latest, Position(u64), Name(String), Time(u64), Xid(u64) }

fn parameter() -> SqlError { SqlError::new("22023", "invalid recovery target".to_string()) }

fn early() -> SqlError { error("requested recovery stop point is before consistent recovery point") }

/// Refuse every target that the copy's consistent point (its received
/// position) has already passed: replay starts there and cannot go back.
/// `time` is the last commit timestamp through that point. Transaction
/// IDs are checked by `unreached`: a private write set gets its ID at its
/// first write, so an ID below the copy's next ID may still be decided
/// after the consistent point.
fn reachable(target: &Target, base: u64, inclusive: bool, time: Option<u64>) -> Result<(), SqlError> {
    match target {
        Target::Position(n) if *n < base || *n == base && !inclusive => Err(early()),
        Target::Time(t) => match time {
            None => Err(error("cannot check the recovery target time: the commit time at the backup end is unknown \
                (copy made by an earlier build or ending in legacy commits); use lsn, name, xid or latest, or take a new backup")),
            Some(last) if *t < last || *t == last && !inclusive => Err(early()),
            Some(_) => Ok(()),
        },
        _ => Ok(()),
    }
}

/// The archive ended without the target. An ID allocated before the
/// copy's consistent point (`next` is the copy's next ID) whose decision
/// was not replayed after it was decided before it, or never.
fn unreached(target: &Target, next: u64) -> SqlError {
    match target {
        Target::Xid(xid) if *xid < next => early(),
        _ => error("recovery ended before configured recovery target was reached"),
    }
}

fn parse(text: &str) -> Result<Target, SqlError> {
    if text == "latest" { return Ok(Target::Latest); }
    let (kind, arg) = text.split_once('=').ok_or_else(parameter)?;
    match kind {
        "lsn" => Ok(Target::Position(parse_lsn(arg).map_err(|_| parameter())?)),
        "name" if !arg.is_empty() && arg.len() <= 63 => Ok(Target::Name(arg.to_string())),
        "time" => {
            let Value::Temporal(t) = types::parse_text(types::Type::Timestamptz, arg)? else { return Err(parameter()); };
            let n = i64::from_be_bytes(t.send().as_slice().try_into().map_err(|_| parameter())?);
            Ok(Target::Time(u64::try_from(n).map_err(|_| parameter())?))
        }
        "xid" => Ok(Target::Xid(arg.parse().map_err(|_| parameter())?)),
        _ => Err(parameter()),
    }
}

fn stage(dest: &mut File, dir: &str, name: &str, skip: u64) -> Result<(), SqlError> {
    let mut f = File::open(format!("{}/{}", dir, name)).map_err(io)?;
    if f.metadata().map_err(io)?.len() != SIZE + 4 { return Err(invalid()); }
    let mut crc = crc32c::crc32c(name.as_bytes());
    let mut buf = vec![0; 65536];
    let mut offset = 0u64;
    for _ in 0..SIZE / 65536 {
        f.read_exact(&mut buf).map_err(io)?;
        crc = crc32c::extend(crc, &buf);
        let start = skip.saturating_sub(offset).min(65536) as usize;
        dest.write_all(buf.get(start..).ok_or_else(invalid)?).map_err(io)?;
        offset = offset.saturating_add(65536);
    }
    let mut tail = [0; 4];
    f.read_exact(&mut tail).map_err(io)?;
    if tail != crc.to_le_bytes() { return Err(error("archive checksum mismatch")); }
    Ok(())
}

struct Scan {
    at: u64,
    safe: u64,
    active: Option<u64>,
}

impl Scan {
    /// A physical record can straddle two archive files. Re-read it
    /// after staging the next one. Never expose a partial transaction.
    fn through(&mut self, f: &mut File, base: u64, limit: u64, target: &Target, inclusive: bool)
        -> Result<Option<u64>, SqlError> {
        f.seek(SeekFrom::Start(self.at.checked_sub(base).ok_or_else(invalid)?)).map_err(io)?;
        let mut reader = std::io::BufReader::new(f);
        while limit.saturating_sub(self.at) >= 4 {
            let mut prefix = [0; 4];
            reader.read_exact(&mut prefix).map_err(io)?;
            let n = u32::from_le_bytes(prefix) as usize;
            if n < 26 || n > wal::MAX_RECORD { return Err(invalid()); }
            let end = self.at.checked_add(n as u64).ok_or_else(invalid)?;
            if end > limit { break; }
            let mut bytes = vec![0; n];
            bytes.get_mut(..4).ok_or_else(invalid)?.copy_from_slice(&prefix);
            reader.read_exact(bytes.get_mut(4..).ok_or_else(invalid)?).map_err(io)?;
            let rec = wal::Record::decode(&bytes)?;
            if rec.xid != 0 {
                if self.active.is_some() && self.active != Some(rec.xid) { return Err(invalid()); }
                self.active = Some(rec.xid);
            }
            let previous = self.safe;
            let decision = matches!(&rec.kind, Kind::CommitAt(_) | Kind::Commit | Kind::Abort);
            if decision { self.active = None; }
            if self.active.is_none() && (decision || matches!(&rec.kind,
                Kind::Checkpoint { .. } | Kind::RestorePoint(_) | Kind::Padding(_))) {
                self.safe = end;
            }
            self.at = end;
            let hit = match (target, &rec.kind) {
                (Target::Latest, _) => false,
                (Target::Position(n), _) if end > *n => return Ok(Some(previous)),
                (Target::Position(n), _) => end == *n,
                (Target::Name(label), Kind::RestorePoint(name)) => label == name,
                (Target::Xid(xid), _) => decision && *xid == rec.xid,
                (Target::Time(_), Kind::Commit) => return Err(error("legacy WAL has no commit time")),
                (Target::Time(t), Kind::CommitAt(at)) if at > t => return Ok(Some(previous)),
                (Target::Time(t), Kind::CommitAt(at)) => at == t,
                _ => false,
            };
            if hit { return Ok(Some(if inclusive { self.safe } else { previous })); }
        }
        Ok(None)
    }
}

impl Recovery {
    fn select(&self, h: &History, base: u64, file: &mut File, consistent: (Option<u64>, u64)) -> Result<u64, SqlError> {
        let target = parse(&self.target)?;
        reachable(&target, base, self.inclusive, consistent.0)?;
        if let Target::Position(n) = &target {
            if *n == base { return Ok(base); }
        }
        let prefix = archive::prefix(h);
        let mut last = None;
        for entry in fs::read_dir(&self.dir).map_err(io)? {
            // Names that are not UTF-8 cannot be archive files; ignore them.
            let Ok(name) = entry.map_err(io)?.file_name().into_string() else { continue };
            if let Some(tail) = name.strip_prefix(prefix.as_str()) {
                if tail.ends_with(".tmp") { continue; }
                let n = u64::from_str_radix(tail, 16).map_err(|_| invalid())?;
                if tail != format!("{:016X}", n) || n % SIZE != 0 { return Err(invalid()); }
                last = Some(last.map_or(n, |v: u64| v.max(n)));
            }
        }
        let mut scan = Scan { at: base, safe: base, active: None };
        let mut at = base.saturating_sub(base % SIZE);
        while last.map_or(false, |n| at <= n) {
            let name = format!("{}{:016X}", prefix, at);
            file.seek(SeekFrom::End(0)).map_err(io)?;
            stage(file, &self.dir, &name, base.saturating_sub(at))?;
            at = at.checked_add(SIZE).ok_or_else(invalid)?;
            if let Some(end) = scan.through(file, base, at, &target, self.inclusive)? { return Ok(end); }
        }
        if matches!(target, Target::Latest) && at > base { return Ok(scan.safe); }
        Err(unreached(&target, consistent.1))
    }

    fn receipt(&self, h: &History, end: u64) -> String {
        format!("KR1 {} {} {} {} {}\n{}", archive::prefix(h), end, self.inclusive, self.dir.len(), self.dir, self.target)
    }
}

impl Node {
    pub fn recover(&self, store: &Store, request: &Recovery) -> Result<(), SqlError> {
        let consistent = store.consistent()?;
        let s = self.lock()?;
        let base = s.meta.received.ok_or_else(invalid)?;
        let h = s.meta.history.clone();
        drop(s);
        let receipt = format!("{}/krait.target", self.dir);
        let mut prior = String::new();
        match File::open(receipt) {
            Ok(f) => { f.take(65537).read_to_string(&mut prior).map_err(io)?; }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(io(e)),
        }
        if request.dir.len().saturating_add(request.target.len()) > 64000 { return Err(parameter()); }
        if prior != request.receipt(&h, base) {
            let path = format!("{}/krait.restore", self.dir);
            let mut file = OpenOptions::new().read(true).write(true).create(true).truncate(true).open(&path).map_err(io)?;
            let end = request.select(&h, base, &mut file, consistent)?;
            let next = request.receipt(&h, end);
            if !prior.is_empty() && prior != next { return Err(error("different recovery target already selected")); }
            archive::atomic(&self.dir, "krait.target", next.as_bytes())?;
            file.seek(SeekFrom::Start(0)).map_err(io)?;
            eprintln!("archive recovery installing {} to {}", lsn(base), lsn(end));
            self.install(store, &h, &mut file, base, end)?;
        }
        match fs::remove_file(format!("{}/krait.restore", self.dir)) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(io(e)),
        }
        eprintln!("archive recovery reached {} action {}", lsn(store.position()?), request.action);
        if request.action == "promote" { self.promote(store)?; }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_before_the_consistent_point() {
        let ok = |t: &Target, inclusive, time| reachable(t, 1000, inclusive, time).is_ok();
        assert!(!ok(&Target::Position(999), true, Some(5)));
        assert!(ok(&Target::Position(1000), true, Some(5)));
        assert!(!ok(&Target::Position(1000), false, Some(5)));
        assert!(ok(&Target::Position(1001), false, Some(5)));
        assert!(!ok(&Target::Time(4), true, Some(5)));
        assert!(ok(&Target::Time(5), true, Some(5)));
        assert!(!ok(&Target::Time(5), false, Some(5)));
        assert!(ok(&Target::Time(6), false, Some(5)));
        assert!(!ok(&Target::Time(u64::MAX), true, None));
        // An ID below the copy's next ID can still be decided after it.
        assert!(ok(&Target::Xid(39), true, None));
        assert!(ok(&Target::Xid(40), false, None));
        assert!(unreached(&Target::Xid(39), 40).message == early().message);
        assert!(unreached(&Target::Xid(40), 40).message != early().message);
        assert!(unreached(&Target::Name("x".to_string()), 40).message != early().message);
        assert!(ok(&Target::Name("x".to_string()), true, None));
        assert!(ok(&Target::Latest, true, None));
    }
}
