//! One reconnecting receiver. Unfinished ranges live only in a staging
//! file. Feedback never counts a staged byte as flushed.
use super::*;
use transport::*;

fn identify(sock: &mut TcpStream) -> Result<(History, u64), SqlError> {
    let values = row(sock, "IDENTIFY_SYSTEM", 4)?;
    let id = values.first().and_then(|v| v.parse().ok()).ok_or_else(bad)?;
    let tli: u32 = values.get(1).and_then(|v| v.parse().ok()).ok_or_else(bad)?;
    let end = parse_lsn(values.get(2).ok_or_else(bad)?)?;
    if tli == 1 { return Ok((History { id, forks: Vec::new() }, end)); }
    let parts = row(sock, &format!("TIMELINE_HISTORY {}", tli), 2)?;
    let hex = parts.get(1).and_then(|s| s.strip_prefix("\\x")).ok_or_else(bad)?;
    let mut bytes = Vec::new();
    for pair in hex.as_bytes().chunks(2) {
        if pair.len() != 2 { return Err(bad()); }
        bytes.push(u8::from_str_radix(utf8(pair)?, 16).map_err(|_| bad())?);
    }
    let history = History::parse(id, utf8(&bytes)?)?;
    if history.timeline() != tli || history.forks.last().map_or(true, |(at, _)| *at > end) { return Err(bad()); }
    Ok((history, end))
}

fn reply(sock: &mut TcpStream, at: u64) -> Result<(), SqlError> {
    let mut body = vec![b'r'];
    for n in [at, at, at, now()] { body.extend_from_slice(&n.to_be_bytes()); }
    body.push(0);
    send(sock, b'd', &body)
}

fn receive(node: &Node, host: &dyn Host, address: &str, slot: Option<&str>, delay: &mut u64)
    -> Result<(), SqlError> {
    let mut sock = connect(address)?;
    let (history, primary) = identify(&mut sock)?;
    let s = node.lock()?;
    let mut at = s.end;
    if !history.follows(&s.meta.history, at) || at > primary {
        return Err(error("timeline or system identifier diverged; refusing upstream"));
    }
    drop(s);
    let prefix = match slot {
        Some(name) if slot_name(name) => format!("SLOT {} ", name),
        Some(_) => return Err(error("invalid slot name")),
        None => String::new(),
    };
    query(&mut sock, &format!("START_REPLICATION {}PHYSICAL {} TIMELINE {}", prefix, lsn(at), history.timeline()))?;
    if frame(&mut sock, 4096)? != (b'W', vec![0,0,0]) { return Err(bad()); }
    let mut pending = OpenOptions::new().read(true).write(true).create(true).truncate(true)
        .open(format!("{}/krait.receive", node.dir)).map_err(io)?;
    host.install(&history, &mut pending, at, at)?;
    eprintln!("streaming from {} at {} timeline {}", address, lsn(at), history.timeline());
    *delay = 50;
    let addr = sock.peer_addr().map_err(io)?;
    node.lock()?.receiver = Some(Receiver { start: at, timeline: history.timeline(), slot: slot.map(str::to_string),
        host: addr.ip().to_string(), port: i32::from(addr.port()), written: at, flushed: at,
        latest: primary, ..Receiver::default() });
    let mut written = at;
    let mut target = at;
    while node.standby() {
        let (tag, bytes) = frame(&mut sock, CHUNK + 25)?;
        if tag != b'd' { return Err(bad()); }
        let (kind, mut body) = bytes.split_first().ok_or_else(bad)?;
        if let Some(r) = node.lock()?.receiver.as_mut() {
            let mut fields = body;
            if *kind == b'w' { long(&mut fields)?; }
            r.latest = long(&mut fields)?;
            r.sent = long(&mut fields)?;
            r.receipt = now();
        }
        match *kind {
            b'k' if body.len() == 17 => {
                if long(&mut body)? < at { return Err(bad()); }
                long(&mut body)?;
                if body == [0] { continue; }
                if body != [1] { return Err(bad()); }
            }
            b'w' => {
                if long(&mut body)? != written { return Err(bad()); }
                let end = long(&mut body)?;
                long(&mut body)?;
                if at == written { target = end; }
                if end != target || body.is_empty() || body.len() > chunk(written, end) { return Err(bad()); }
                pending.write_all(body).map_err(io)?;
                written = written.checked_add(body.len() as u64).ok_or_else(bad)?;
                if written == target {
                    pending.seek(SeekFrom::Start(0)).map_err(io)?;
                    host.install(&history, &mut pending, at, written)?;
                    at = written;
                    pending.set_len(0).map_err(io)?;
                    pending.seek(SeekFrom::Start(0)).map_err(io)?;
                }
            }
            _ => return Err(bad()),
        }
        if let Some(r) = node.lock()?.receiver.as_mut() { r.written = written; r.flushed = at; }
        reply(&mut sock, at)?;
    }
    Ok(())
}

pub fn follow(node: &Node, host: &dyn Host, address: &str, slot: Option<&str>) {
    let mut delay = 50;
    while node.standby() {
        let result = receive(node, host, address, slot, &mut delay);
        if let Ok(mut s) = node.lock() { s.receiver = None; }
        if let Err(e) = result {
            if !node.standby() { break; }
            eprintln!("wal receiver: {} {} (retry in {} ms)", e.code, e.message, delay);
            std::thread::sleep(Duration::from_millis(delay));
            delay = delay.saturating_mul(2).min(5000);
        }
    }
}
