//! PostgreSQL 17 multiplexes one tar and a manifest over CopyOut.
//! The second connection takes the very same WAL interval as FETCH.
//! Expose 1 MiB transport segments so rounding never requires a 64 MiB
//! switch or includes another transaction in the last file.
//! A transfer belongs to one BASE_BACKUP. Exactly one matching WAL request
//! claims it, and it ends with that stream or either connection.
use super::*;
use transport::*;

const SIZE: u64 = 1048576;

pub(super) struct Transfer {
    pub pid: u32,
    pub claimed: Option<u32>,
    pub start: u64,
    id: u64,
    stop: Option<u64>,
    timeline: u32,
}

struct Options {
    fetch: bool,
    manifest: bool,
}

fn syntax(message: &str) -> SqlError { SqlError::new("42601", message.to_string()) }

fn unsupported(message: &str) -> SqlError { SqlError::new("0A000", message.to_string()) }

fn boolean(value: &Option<String>) -> Result<bool, SqlError> {
    match value.as_deref().map(|v| v.to_ascii_lowercase()).as_deref() {
        None | Some("true" | "on" | "1" | "yes") => Ok(true),
        Some("false" | "off" | "0" | "no") => Ok(false),
        _ => Err(SqlError::new("22023", "invalid boolean base backup option".to_string())),
    }
}

/// The PostgreSQL 15+ form: BASE_BACKUP ( name [value] [, ...] ). Values are
/// quoted strings ('' escapes a quote) or bare words, never keywords.
fn tokens(text: &str) -> Result<Vec<(String, Option<String>)>, SqlError> {
    let body = text.trim().trim_end_matches(';').trim();
    let body = body.get("BASE_BACKUP".len()..).ok_or_else(|| syntax("invalid BASE_BACKUP"))?.trim();
    let inner = body.strip_prefix('(').and_then(|b| b.strip_suffix(')'))
        .ok_or_else(|| syntax("BASE_BACKUP options must be parenthesized"))?;
    let mut chars = inner.chars().peekable();
    let mut out: Vec<(String, Option<String>)> = Vec::new();
    loop {
        while chars.peek().map_or(false, |c| c.is_whitespace()) { chars.next(); }
        let mut name = String::new();
        while let Some(c) = chars.peek().copied() {
            if !c.is_ascii_alphanumeric() && c != '_' { break; }
            name.push(c.to_ascii_uppercase());
            chars.next();
        }
        if name.is_empty() {
            if out.is_empty() && chars.peek().is_none() { return Ok(out); }
            return Err(syntax("invalid BASE_BACKUP option list"));
        }
        while chars.peek().map_or(false, |c| c.is_whitespace()) { chars.next(); }
        let value = match chars.peek().copied() {
            None | Some(',') => None,
            Some('\'') => {
                chars.next();
                let mut v = String::new();
                loop {
                    match chars.next() {
                        None => return Err(syntax("unterminated quoted string in BASE_BACKUP")),
                        Some('\'') if chars.peek() == Some(&'\'') => { chars.next(); v.push('\''); }
                        Some('\'') => break,
                        Some(c) => v.push(c),
                    }
                }
                Some(v)
            }
            Some(_) => {
                let mut v = String::new();
                while let Some(c) = chars.peek().copied() {
                    if c.is_whitespace() || c == ',' { break; }
                    v.push(c);
                    chars.next();
                }
                Some(v)
            }
        };
        while chars.peek().map_or(false, |c| c.is_whitespace()) { chars.next(); }
        if out.iter().any(|(n, _)| *n == name) { return Err(syntax(&format!("duplicate option \"{}\"", name.to_ascii_lowercase()))); }
        out.push((name, value));
        match chars.next() {
            None => return Ok(out),
            Some(',') => {}
            Some(_) => return Err(syntax("invalid BASE_BACKUP option list")),
        }
    }
}

fn options(text: &str) -> Result<Options, SqlError> {
    let mut opts = Options { fetch: false, manifest: true };
    for (name, value) in tokens(text)? {
        let text = value.as_deref().unwrap_or("").to_ascii_lowercase();
        match name.as_str() {
            "LABEL" | "MAX_RATE" => {}
            "PROGRESS" | "WAIT" | "TABLESPACE_MAP" | "VERIFY_CHECKSUMS" => { boolean(&value)?; }
            "CHECKPOINT" if text == "fast" || text == "spread" => {}
            "WAL" => opts.fetch = boolean(&value)?,
            "MANIFEST" if text == "no" => opts.manifest = false,
            "MANIFEST" if text == "yes" || text == "force-encode" => opts.manifest = true,
            "MANIFEST_CHECKSUMS" if text == "crc32c" => {}
            "MANIFEST_CHECKSUMS" => return Err(unsupported("only CRC32C backup checksums are supported")),
            "TARGET" if text == "client" => {}
            "COMPRESSION" if text == "none" => {}
            "TARGET" | "TARGET_DETAIL" | "COMPRESSION" | "COMPRESSION_DETAIL" | "INCREMENTAL" =>
                return Err(unsupported("unsupported backup option")),
            "CHECKPOINT" | "MANIFEST" => return Err(SqlError::new("22023", format!("invalid value for option \"{}\"", name.to_ascii_lowercase()))),
            _ => return Err(syntax(&format!("unrecognized base backup option \"{}\"", name.to_ascii_lowercase()))),
        }
    }
    Ok(opts)
}

/// Route a WAL request to the pending transfer only if it asks for
/// exactly that range and no other request has claimed it.
pub(super) fn claim(node: &Node, pid: u32, at: u64, tli: u32) -> Result<Option<u64>, SqlError> {
    let mut s = node.lock()?;
    match s.transfer.as_mut() {
        Some(t) if t.claimed.is_none() && t.start == at && t.timeline == tli => {
            t.claimed = Some(pid);
            Ok(Some(t.id))
        }
        _ => Ok(None),
    }
}

fn filename(tli: u32, at: u64) -> String {
    format!("{:08X}{:08X}{:08X}", tli, at >> 32, (at as u32) >> 20)
}

fn align(at: u64) -> u64 { at.saturating_sub(at % SIZE) }

fn payload(sock: &mut TcpStream, data: &[u8]) -> Result<(), SqlError> {
    for chunk in data.chunks(CHUNK) {
        let mut frame = vec![b'd'];
        frame.extend_from_slice(chunk);
        send(sock, b'd', &frame)?;
    }
    Ok(())
}

fn field(header: &mut [u8], at: usize, bytes: &[u8]) -> Result<(), SqlError> {
    let end = at.checked_add(bytes.len()).ok_or_else(invalid)?;
    header.get_mut(at..end).ok_or_else(invalid)?.copy_from_slice(bytes);
    Ok(())
}

fn header(name: &str, len: u64) -> Result<Vec<u8>, SqlError> {
    let dir = name.ends_with('/');
    if name.len() >= 100 || len >= (1u64 << 33) { return Err(error("file too large for ustar")); }
    let mut h = vec![0; 512];
    field(&mut h, 0, name.as_bytes())?;
    field(&mut h, 100, if dir { b"0000700" } else { b"0000600" })?;
    field(&mut h, 108, b"0000000\00000000")?;
    field(&mut h, 124, format!("{:011o}", len).as_bytes())?;
    let time = (now() / 1000000).saturating_add(946684800);
    field(&mut h, 136, format!("{:011o}", time).as_bytes())?;
    field(&mut h, 148, b"        ")?;
    field(&mut h, 156, if dir { b"5" } else { b"0" })?;
    field(&mut h, 257, b"ustar\000")?;
    let sum = h.iter().fold(0u32, |s, b| s.saturating_add(*b as u32));
    field(&mut h, 148, format!("{:06o}\0 ", sum).as_bytes())?;
    Ok(h)
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::new();
    for b in bytes { out.push_str(&format!("{:02x}", b)); }
    out
}

struct Tar<'a> {
    sock: &'a mut TcpStream,
    manifest: String,
    progress: u64,
}

impl Tar<'_> {
    fn file<R: Read>(&mut self, name: &str, len: u64, mut src: R) -> Result<(), SqlError> {
        payload(self.sock, &header(name, len)?)?;
        let mut buf = vec![0; CHUNK];
        let mut left = len;
        let mut crc = 0;
        while left > 0 {
            let n = left.min(CHUNK as u64) as usize;
            let part = buf.get_mut(..n).ok_or_else(invalid)?;
            src.read_exact(part).map_err(io)?;
            crc = crc32c::extend(crc, part);
            payload(self.sock, part)?;
            self.progress = self.progress.saturating_add(n as u64);
            left = left.saturating_sub(n as u64);
        }
        let pad = (512 - len % 512) % 512;
        if pad != 0 { payload(self.sock, &vec![0; pad as usize])?; }
        if !name.starts_with("pg_wal/") {
            if !self.manifest.is_empty() { self.manifest.push_str(",\n"); }
            self.manifest.push_str(&format!("{{ \"Path\": \"{}\", \"Size\": {}, \"Checksum-Algorithm\": \"CRC32C\", \"Checksum\": \"{}\" }}",
                name, len, hex(&crc.to_le_bytes())));
        }
        let mut frame = vec![b'p'];
        frame.extend_from_slice(&self.progress.to_be_bytes());
        send(self.sock, b'd', &frame)
    }

    fn bytes(&mut self, name: &str, bytes: &[u8]) -> Result<(), SqlError> {
        self.file(name, bytes.len() as u64, bytes)
    }

    fn finish(&mut self, tli: u32, start: u64, stop: u64, manifest: bool) -> Result<(), SqlError> {
        payload(self.sock, &[0; 1024])?;
        if manifest {
            // v1 omits the PostgreSQL-only global/pg_control system ID check.
            let mut body = format!("{{ \"PostgreSQL-Backup-Manifest-Version\": 1,\n\"Files\": [\n{}\n],\n\"WAL-Ranges\": [\n{{ \"Timeline\": {}, \"Start-LSN\": \"{}\", \"End-LSN\": \"{}\" }}\n],\n",
                self.manifest, tli, lsn(start), lsn(stop));
            let digest = hex(&crypto::sha256(body.as_bytes()));
            body.push_str(&format!("\"Manifest-Checksum\": \"{}\"}}\n", digest));
            send(self.sock, b'd', b"m")?;
            payload(self.sock, body.as_bytes())?;
        }
        // libpq expects the stop-position result immediately after CopyDone.
        send(self.sock, b'c', &[])
    }
}

fn position(sock: &mut TcpStream, at: u64, tli: u32) -> Result<(), SqlError> {
    result(sock, "SELECT", &[("recptr",25),("tli",23)],
        &[Some(lsn(at).as_bytes()), Some(tli.to_string().as_bytes())])
}

fn block(dir: &str, at: u64, stop: u64) -> Result<Vec<u8>, SqlError> {
    let mut f = File::open(segment(dir, at)).map_err(io)?;
    f.seek(SeekFrom::Start(at % wal::DEFAULT_SEGMENT_SIZE)).map_err(io)?;
    let mut bytes = vec![0; SIZE as usize];
    let len = stop.checked_sub(at).ok_or_else(invalid)?.min(SIZE);
    f.read_exact(bytes.get_mut(..len as usize).ok_or_else(invalid)?).map_err(io)?;
    Ok(bytes)
}

pub(super) fn backup(host: &dyn Host, node: &Node, pid: u32, sock: &mut TcpStream, text: &str)
    -> Result<(), SqlError> {
    let opts = options(text)?;
    let fetch = opts.fetch;
    let busy = |s: &State| s.transfer.as_ref().map_or(false, |t| t.pid != pid);
    if !fetch && busy(&*node.lock()?) { return Err(error("another streaming backup is active")); }
    let snapshot = host.snapshot(pid)?;
    let start = snapshot.start;
    let tli = snapshot.history.timeline();
    if !fetch {
        let mut s = node.lock()?;
        if busy(&s) { return Err(error("another streaming backup is active")); }
        s.serial = s.serial.wrapping_add(1);
        let id = s.serial;
        s.transfer = Some(Transfer { pid, claimed: None, id, start: align(start), stop: None, timeline: tli });
    }
    position(sock, start, tli)?;
    let kb = snapshot.files.iter().fold(0u64, |sum, (_, _, n)| sum.saturating_add(*n / 1024));
    result(sock, "SELECT", &[("spcoid",26),("spclocation",25),("size",20)],
        &[None, None, Some(kb.to_string().as_bytes())])?;
    send(sock, b'H', &[0,0,0])?;
    send(sock, b'd', b"nbase.tar\0\0")?;
    let mut tar = Tar { sock, manifest: String::new(), progress: 0 };
    for dir in ["base/", "pg_tblspc/", "pg_wal/", "pg_wal/archive_status/"] { payload(tar.sock, &header(dir, 0)?)?; }
    for (rel, f, len) in snapshot.files { tar.file(&format!("base/{}", rel), len, f)?; }
    let (stop, commit_time) = host.stop_backup()?;
    {
        let mut s = node.lock()?;
        if snapshot.history != s.meta.history || stop <= start { return Err(invalid()); }
        if let Some(t) = s.transfer.as_mut() { if t.pid == pid { t.stop = Some(stop); } }
    }
    if fetch {
        let mut at = align(start);
        while at < stop {
            tar.bytes(&format!("pg_wal/{}", filename(tli, at)), &block(&node.dir, at, stop)?)?;
            at = at.checked_add(SIZE).ok_or_else(invalid)?;
        }
    }
    let meta = Meta { history: snapshot.history, received: Some(stop), timestamp: 0, slots: BTreeMap::new() };
    tar.bytes("krait.replication", meta.encode()?.as_bytes())?;
    tar.bytes("krait.pgbackup", b"KB1\n")?;
    tar.bytes("krait.control", &wal::Control { checkpoint_lsn: start, redo_lsn: start, clean_shutdown: false, commit_time }.encode()?)?;
    tar.finish(tli, start, stop, opts.manifest)?;
    position(sock, stop, tli)?;
    send(sock, b'C', b"BASE_BACKUP\0")
}

/// Never register a backup stream as synchronous replication feedback.
/// The caller claimed transfer `id`, so its start and timeline match.
pub(super) fn stream(node: &Node, sock: &mut TcpStream, pid: u32, id: u64, slot: Option<String>, mut at: u64)
    -> Result<(), SqlError> {
    let mut s = node.lock()?;
    if let Some(name) = slot {
        if s.temporary.get(&pid) != Some(&name) && !s.meta.slots.get(&name).map_or(false, |n| *n != u64::MAX) {
            return Err(error("invalid backup slot"));
        }
    }
    s.backups.insert(pid, at);
    drop(s);
    send(sock, b'W', &[0,0,0])?;
    let start = Instant::now();
    let stop = loop {
        let mut s = node.lock()?;
        let t = s.transfer.as_ref().filter(|t| t.id == id)
            .ok_or_else(|| error("streaming backup ended before its stop position"))?;
        if let Some(stop) = t.stop {
            // Fully determined: retire it so no later request can match.
            s.transfer = None;
            break stop;
        }
        if start.elapsed() > Duration::from_secs(3600) { return Err(error("streaming backup timed out")); }
        drop(s);
        std::thread::sleep(Duration::from_millis(5));
    };
    let rounded = align(stop.checked_add(SIZE - 1).ok_or_else(invalid)?);
    while at < stop {
        for bytes in block(&node.dir, at, stop)?.chunks(CHUNK) {
            let mut body = vec![b'w'];
            for n in [at, rounded, now()] { body.extend_from_slice(&n.to_be_bytes()); }
            body.extend_from_slice(bytes);
            send(sock, b'd', &body)?;
            at = at.checked_add(bytes.len() as u64).ok_or_else(invalid)?;
        }
    }
    sock.set_read_timeout(Some(Duration::from_secs(30))).map_err(io)?;
    loop {
        let (tag, _) = frame(sock, 64)?;
        if tag == b'c' { break; }
        if tag != b'd' { return Err(bad()); }
    }
    send(sock, b'c', &[])
}

/// Remove the KB1 marker once the copy no longer needs conversion.
pub(super) fn retire(dir: &str) -> Result<(), SqlError> {
    fs::remove_file(format!("{}/krait.pgbackup", dir)).map_err(io)?;
    archive::sync_dir(dir)
}

/// Called under the cluster lock. Returns whether the caller must promote,
/// in which case it retires the marker only after promotion is durable.
/// A crash before that repeats the (idempotent) conversion; a crash after
/// it finds no received position and only retires the marker. Partial
/// output can never become writable.
pub(super) fn import(dir: &str, meta: &Meta, standby: bool) -> Result<bool, SqlError> {
    let path = format!("{}/krait.pgbackup", dir);
    let mut marker = match File::open(&path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(io(e)),
    };
    let mut tag = [0; 4];
    marker.read_exact(&mut tag).map_err(io)?;
    if &tag != b"KB1\n" { return Err(invalid()); }
    if meta.received.is_none() {
        retire(dir)?;
        return Ok(false);
    }
    let start = wal::Control::read(dir)?.ok_or_else(invalid)?.checkpoint_lsn;
    let stop = meta.received.filter(|n| *n > start).ok_or_else(invalid)?;
    let wal = format!("{}/wal", dir);
    fs::create_dir_all(&wal).map_err(io)?;
    let mut at = align(start);
    while at < stop {
        let mut src = File::open(format!("{}/pg_wal/{}", dir, filename(meta.history.timeline(), at))).map_err(io)?;
        let mut data = vec![0; SIZE as usize];
        src.read_exact(&mut data).map_err(io)?;
        let mut dst = OpenOptions::new().create(true).write(true).open(segment(dir, at)).map_err(io)?;
        dst.set_len(wal::DEFAULT_SEGMENT_SIZE).map_err(io)?;
        dst.seek(SeekFrom::Start(at % wal::DEFAULT_SEGMENT_SIZE)).map_err(io)?;
        dst.write_all(&data).map_err(io)?;
        dst.sync_all().map_err(io)?;
        at = at.checked_add(SIZE).ok_or_else(invalid)?;
    }
    archive::sync_dir(&wal)?;
    let mut scan = wal::Reader::open(dir, start)?;
    while scan.position() < stop { scan.next_record()?.ok_or_else(invalid)?; }
    if scan.position() != stop { return Err(invalid()); }
    if standby { retire(dir)?; }
    Ok(!standby)
}
