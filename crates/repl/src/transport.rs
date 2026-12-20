//! Bounded protocol v3 frames. Only CopyData can carry WAL or backup bytes.
use super::*;

pub const CHUNK: usize = 65536;

pub fn take<'a>(input: &mut &'a [u8], n: usize) -> Result<&'a [u8], SqlError> {
    let v = input.get(..n).ok_or_else(bad)?;
    *input = input.get(n..).ok_or_else(bad)?;
    Ok(v)
}

pub fn long(input: &mut &[u8]) -> Result<u64, SqlError> {
    Ok(u64::from_be_bytes(take(input, 8)?.try_into().map_err(|_| bad())?))
}

pub fn word(input: &mut &[u8]) -> Result<u32, SqlError> {
    Ok(u32::from_be_bytes(take(input, 4)?.try_into().map_err(|_| bad())?))
}

pub fn utf8(bytes: &[u8]) -> Result<&str, SqlError> {
    std::str::from_utf8(bytes).map_err(|_| bad())
}

pub fn frame(sock: &mut TcpStream, limit: usize) -> Result<(u8, Vec<u8>), SqlError> {
    let mut header = [0; 5];
    sock.read_exact(&mut header).map_err(io)?;
    let (tag, len) = wire::message_header(header).map_err(|_| bad())?;
    if len > limit { return Err(bad()); }
    let mut body = vec![0; len];
    sock.read_exact(&mut body).map_err(io)?;
    if tag == b'E' {
        for field in body.split(|b| *b == 0) {
            if let Some((&b'M', rest)) = field.split_first() { return Err(error(utf8(rest)?)); }
        }
        return Err(bad());
    }
    Ok((tag, body))
}

pub fn send(sock: &mut TcpStream, tag: u8, body: &[u8]) -> Result<(), SqlError> {
    if body.len() > 1048576 { return Err(bad()); }
    let mut msg = Vec::new();
    if tag != 0 { msg.push(tag); }
    msg.extend_from_slice(&(body.len() as u32).saturating_add(4).to_be_bytes());
    msg.extend_from_slice(body);
    sock.write_all(&msg).map_err(io)
}

pub fn query(sock: &mut TcpStream, text: &str) -> Result<(), SqlError> {
    send(sock, b'Q', format!("{}\0", text).as_bytes())
}

pub fn connect(address: &str) -> Result<TcpStream, SqlError> {
    let mut sock = TcpStream::connect(address).map_err(io)?;
    sock.set_read_timeout(Some(Duration::from_secs(5))).map_err(io)?;
    sock.set_write_timeout(Some(Duration::from_secs(5))).map_err(io)?;
    let user = std::env::var("KRAIT_REPL_USER").unwrap_or_else(|_| "postgres".to_string());
    let app = std::env::var("KRAIT_REPL_APPLICATION").unwrap_or_else(|_| "krait".to_string());
    let mut startup = wire::PROTOCOL_3_0.to_be_bytes().to_vec();
    startup.extend_from_slice(format!("user\0{}\0replication\0true\0application_name\0{}\0\0", user, app).as_bytes());
    send(&mut sock, 0, &startup)?;
    let mut authenticated = false;
    for _ in 0..64 {
        let (tag, body) = frame(&mut sock, CHUNK)?;
        match tag {
            b'R' if body == [0,0,0,0] => authenticated = true,
            b'R' if body == [0,0,0,3] => {
                let password = std::env::var("KRAIT_REPL_PASSWORD").map_err(|_| error("missing KRAIT_REPL_PASSWORD"))?;
                send(&mut sock, b'p', format!("{}\0", password).as_bytes())?;
            }
            b'R' => return Err(error("Krait receiver requires trust or password authentication")),
            b'S' | b'K' | b'N' => {}
            b'Z' if authenticated => return Ok(sock),
            _ => return Err(bad()),
        }
    }
    Err(bad())
}

/// Read exactly one result row. The optional fourth IDENTIFY_SYSTEM
/// column is NULL for a physical connection.
pub fn row(sock: &mut TcpStream, text: &str, count: u16) -> Result<Vec<String>, SqlError> {
    query(sock, text)?;
    if frame(sock, CHUNK)?.0 != b'T' { return Err(bad()); }
    let (tag, bytes) = frame(sock, 1048576)?;
    let mut body = bytes.as_slice();
    if tag != b'D' || take(&mut body, 2)? != count.to_be_bytes() { return Err(bad()); }
    let mut values = Vec::new();
    for _ in 0..count {
        let n = word(&mut body)?;
        let value = if n == u32::MAX { "" } else { utf8(take(&mut body, n as usize)?)? };
        values.push(value.to_string());
    }
    if !body.is_empty() || frame(sock, CHUNK)?.0 != b'C' || frame(sock, CHUNK)?.0 != b'Z' { return Err(bad()); }
    Ok(values)
}

pub fn result(sock: &mut TcpStream, command: &str, fields: &[(&str, u32)], values: &[Option<&[u8]>])
    -> Result<(), SqlError> {
    let mut out = Vec::new();
    let cols: Vec<_> = fields.iter().map(|&(name, oid)| wire::Field {
        name, table_oid: 0, column: 0, type_oid: oid, type_size: if oid == 23 { 4 } else { -1 },
        type_modifier: -1,
    }).collect();
    wire::put_row_description(&mut out, &cols);
    wire::put_data_row(&mut out, values);
    wire::put_command_complete(&mut out, command);
    sock.write_all(&out).map_err(io)
}

pub fn segment(dir: &str, pos: u64) -> String {
    format!("{}/wal/{:016X}", dir, pos.saturating_sub(pos % wal::DEFAULT_SEGMENT_SIZE))
}

pub fn removed(pos: u64) -> SqlError {
    SqlError::new("58P01", format!("requested WAL segment {:016X} has already been removed; rebuild standby",
        pos.saturating_sub(pos % wal::DEFAULT_SEGMENT_SIZE)))
}

pub fn chunk(pos: u64, end: u64) -> usize {
    end.saturating_sub(pos).min(wal::DEFAULT_SEGMENT_SIZE.saturating_sub(pos % wal::DEFAULT_SEGMENT_SIZE))
        .min(CHUNK as u64) as usize
}

/// A single XLogData message never crosses a segment boundary.
pub fn data(sock: &mut TcpStream, dir: &str, pos: u64, end: u64) -> Result<u64, SqlError> {
    let mut f = File::open(segment(dir, pos)).map_err(|_| removed(pos))?;
    f.seek(SeekFrom::Start(pos % wal::DEFAULT_SEGMENT_SIZE)).map_err(io)?;
    let mut body = vec![b'w'];
    for n in [pos, end, now()] { body.extend_from_slice(&n.to_be_bytes()); }
    let len = chunk(pos, end);
    body.resize(len.saturating_add(25), 0);
    f.read_exact(body.get_mut(25..).ok_or_else(bad)?).map_err(io)?;
    send(sock, b'd', &body)?;
    pos.checked_add(len as u64).ok_or_else(bad)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn short_headers() {
        for n in 0..8 {
            let bytes = vec![0; n];
            assert!(long(&mut bytes.as_slice()).is_err());
        }
        assert!(chunk(u64::MAX, u64::MAX) == 0);
        assert!(chunk(wal::DEFAULT_SEGMENT_SIZE - 1, u64::MAX) == 1);
    }
}
