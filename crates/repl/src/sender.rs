//! WAL senders pin a restart position from registration through disconnect.
//! They sample the published end once per range, even if writes continue.
use super::*;
use transport::*;

fn timeline(value: Option<&&str>) -> Result<u32, SqlError> {
    value.and_then(|v| v.parse().ok()).filter(|n| *n > 0).ok_or_else(bad)
}

fn start(args: &[&str], current: u32) -> Result<(Option<String>, u64, u32), SqlError> {
    let mut fields = args.iter().peekable();
    let mut slot = None;
    if fields.peek().map_or(false, |s| s.eq_ignore_ascii_case("slot")) {
        fields.next();
        let name = *fields.next().ok_or_else(bad)?;
        if !slot_name(name) { return Err(bad()); }
        slot = Some(name.to_string());
    }
    if fields.peek().map_or(false, |s| s.eq_ignore_ascii_case("physical")) { fields.next(); }
    let at = parse_lsn(fields.next().ok_or_else(bad)?)?;
    let tli = match fields.next() {
        Some(s) if s.eq_ignore_ascii_case("timeline") => timeline(fields.next())?,
        None => current,
        _ => return Err(bad()),
    };
    if fields.next().is_some() { return Err(bad()); }
    Ok((slot, at, tli))
}

fn keepalive(sock: &mut TcpStream, end: u64, reply: bool) -> Result<(), SqlError> {
    let mut body = vec![b'k'];
    body.extend_from_slice(&end.to_be_bytes());
    body.extend_from_slice(&now().to_be_bytes());
    body.push(reply as u8);
    send(sock, b'd', &body)
}

fn status(node: &Node, pid: u32, sock: &mut TcpStream) -> Result<bool, SqlError> {
    loop {
        let (tag, bytes) = frame(sock, 64)?;
        if tag == b'c' || tag == b'X' { return Ok(false); }
        if tag != b'd' { return Err(bad()); }
        let (kind, mut body) = bytes.split_first().ok_or_else(bad)?;
        if *kind == b'h' && body.len() == 24 { continue; }
        if *kind != b'r' || body.len() != 33 { return Err(bad()); }
        let write = long(&mut body)?;
        let flush = long(&mut body)?;
        let apply = long(&mut body)?;
        long(&mut body)?;
        if apply > flush || flush > write || !matches!(body.first(), Some(0 | 1)) { return Err(bad()); }
        let mut s = node.lock()?;
        let p = s.peers.get_mut(&pid).ok_or_else(bad)?;
        if write > p.sent || flush < p.flush || apply < p.apply { return Err(bad()); }
        p.write = write;
        p.flush = flush;
        p.apply = apply;
        p.keep = p.keep.max(flush);
        if let Some(name) = p.slot.clone() {
            let pos = s.meta.slots.get_mut(&name).ok_or_else(bad)?;
            if *pos == u64::MAX { return Err(error("replication slot has been invalidated")); }
            if flush > *pos {
                *pos = flush;
                s.meta.write(&node.dir)?;
            }
        }
        let end = s.end;
        drop(s);
        if body == [1] { keepalive(sock, end, false)?; }
        return Ok(true);
    }
}

fn stream(node: &Node, sock: &mut TcpStream, pid: u32, app: &str, args: &[&str]) -> Result<(), SqlError> {
    let addr = sock.peer_addr().map_err(io)?.ip().to_string();
    let mut s = node.lock()?;
    let history = &s.meta.history;
    let (slot, mut at, tli) = start(args, history.timeline())?;
    if tli > history.timeline() || history.forks.get(tli.saturating_sub(1) as usize).map_or(false, |(fork, _)| at > *fork) {
        return Err(error("requested timeline diverged from primary history"));
    }
    if let Some(name) = &slot {
        match s.meta.slots.get(name) {
            None => return Err(error("replication slot does not exist")),
            Some(&u64::MAX) => return Err(error("replication slot has been invalidated; rebuild standby")),
            _ => {}
        }
        if s.peers.values().any(|p| p.slot == slot) { return Err(error("replication slot is active")); }
    }
    if at > s.end { return Err(error("requested WAL position is ahead of primary")); }
    if at < s.end && File::open(segment(&node.dir, at)).is_err() { return Err(removed(at)); }
    s.peers.insert(pid, Peer { application: app.replace('\t', " ").replace('\n', " "), addr,
        slot, sent: at, write: 0, flush: 0, apply: 0, keep: at });
    drop(s);
    send(sock, b'W', &[0,0,0])?;
    sock.set_read_timeout(Some(Duration::from_secs(30))).map_err(io)?;
    let mut last = Instant::now();
    let mut initial = true;
    loop {
        let end = node.lock()?.end;
        if at == end {
            if !initial && last.elapsed() < Duration::from_millis(250) {
                std::thread::sleep(Duration::from_micros(500));
                continue;
            }
            keepalive(sock, end, true)?;
            if !status(node, pid, sock)? { break; }
        }
        while at < end {
            at = data(sock, &node.dir, at, end)?;
            node.lock()?.peers.get_mut(&pid).ok_or_else(bad)?.sent = at;
            if !status(node, pid, sock)? { return send(sock, b'c', &[]); }
        }
        initial = false;
        last = Instant::now();
    }
    send(sock, b'c', &[])
}

fn command(node: &Node, host: &dyn Host, sock: &mut TcpStream, pid: u32, app: &str, db: Option<&str>, text: &str)
    -> Result<(), SqlError> {
    let words: Vec<_> = text.trim().trim_end_matches(';').split_whitespace().collect();
    let (first, args) = words.split_first().ok_or_else(bad)?;
    let cmd = first.to_ascii_uppercase();
    let s = node.lock()?;
    if s.meta.received.is_some() { return Err(error("cascading replication is not supported")); }
    let h = s.meta.history.clone();
    let end = s.end;
    drop(s);
    match cmd.as_str() {
        "IDENTIFY_SYSTEM" if args.is_empty() => result(sock, &cmd,
            &[("systemid",25), ("timeline",23), ("xlogpos",25), ("dbname",25)],
            &[Some(h.id.to_string().as_bytes()), Some(h.timeline().to_string().as_bytes()),
              Some(lsn(end).as_bytes()), db.map(|v| v.as_bytes())]),
        "TIMELINE_HISTORY" if args.len() == 1 => {
            let tli = timeline(args.first())?;
            let file = format!("{:08X}.history", tli);
            let mut hex = "\\x".to_string();
            for byte in h.text(tli)?.bytes() { hex.push_str(&format!("{:02x}", byte)); }
            result(sock, &cmd, &[("filename",25), ("content",17)], &[Some(file.as_bytes()), Some(hex.as_bytes())])
        }
        "CREATE_REPLICATION_SLOT" if args.len() == 2 && args.get(1).map_or(false, |v| v.eq_ignore_ascii_case("physical")) => {
            let name = *args.first().ok_or_else(bad)?;
            let pos = node.slot(name, true)?;
            result(sock, &cmd, &[("slot_name",25), ("consistent_point",25), ("snapshot_name",25), ("output_plugin",25)],
                &[Some(name.as_bytes()), Some(lsn(pos).as_bytes()), None, None])
        }
        "DROP_REPLICATION_SLOT" if args.len() == 1 => {
            node.slot(args.first().ok_or_else(bad)?, false)?;
            send(sock, b'C', b"DROP_REPLICATION_SLOT\0")
        }
        "START_REPLICATION" => {
            stream(node, sock, pid, app, args)?;
            send(sock, b'C', b"START_REPLICATION\0")
        }
        "BASE_BACKUP" => backup::send_backup(host, node, pid, sock),
        _ => Err(SqlError::new("42601", "invalid replication command".to_string())),
    }
}

pub fn serve(node: &Node, host: &dyn Host, sock: &mut TcpStream, pid: u32, app: &str, db: Option<&str>)
    -> Result<(), SqlError> {
    sock.set_write_timeout(Some(Duration::from_secs(30))).map_err(io)?;
    loop {
        let (tag, bytes) = frame(sock, 8192)?;
        if tag == b'X' { return Ok(()); }
        let text = match wire::decode(tag, &bytes) {
            Ok(wire::Frontend::Query(text)) => text,
            _ => return Err(bad()),
        };
        let res = command(node, host, sock, pid, app, db, &text);
        let mut s = node.lock()?;
        s.peers.remove(&pid);
        s.backups.remove(&pid);
        drop(s);
        res?;
        send(sock, b'Z', b"I")?;
    }
}
