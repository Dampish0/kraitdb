//! Small, non-interactive simple-query client. Share the receiver's TLS
//! policy and require an explicit password challenge before sending a secret.
use std::io::{self, Read, Write};

fn invalid() -> io::Error { io::Error::from(io::ErrorKind::InvalidData) }

fn send(stream: &mut tls::Stream, tag: u8, data: &[u8]) -> io::Result<()> {
    let len = data.len().checked_add(4).and_then(|v| u32::try_from(v).ok()).ok_or_else(invalid)?;
    let mut packet = Vec::new();
    if tag != 0 { packet.push(tag); }
    packet.extend_from_slice(&len.to_be_bytes());
    packet.extend_from_slice(data);
    stream.write_all(&packet)
}

fn row(mut data: &[u8]) -> io::Result<()> {
    let count = u16::from_be_bytes(data.get(..2).ok_or_else(invalid)?.try_into().map_err(|_| invalid())?);
    data = data.get(2..).ok_or_else(invalid)?;
    let mut fields = Vec::new();
    for _ in 0..count {
        let n = wire::read_u32(data).ok_or_else(invalid)?;
        data = data.get(4..).ok_or_else(invalid)?;
        if n == u32::MAX { fields.push("NULL"); continue; }
        fields.push(std::str::from_utf8(data.get(..n as usize).ok_or_else(invalid)?).map_err(|_| invalid())?);
        data = data.get(n as usize..).ok_or_else(invalid)?;
    }
    if !data.is_empty() { return Err(invalid()); }
    writeln!(io::stdout(),"{}",fields.join("\t"))
}

fn query(stream: &mut tls::Stream, user: &str, db: &str, sql: &str) -> io::Result<()> {
    let mut start = wire::PROTOCOL_3_0.to_be_bytes().to_vec();
    start.extend_from_slice(format!("user\0{}\0database\0{}\0\0",user,db).as_bytes());
    send(stream,0,&start)?;
    let mut sent = false;
    let mut login = auth::Client::new("PGPASSWORD",stream.verified(),stream.endpoint.as_deref());
    loop {
        let mut header = [0;5];
        stream.read_exact(&mut header)?;
        let (tag,n) = wire::message_header(header).map_err(|_| invalid())?;
        if n > 16777216 || (tag == b'R' && n > 8192) { return Err(invalid()); }
        let mut data = vec![0;n];
        stream.read_exact(&mut data)?;
        match tag {
            b'R' => {
                let reply = login.request(&data).map_err(|message| {
                    eprintln!("krait: {}",message);
                    invalid()
                })?;
                if let Some(packet) = reply { stream.write_all(packet.bytes())?; }
            }
            b'Z' if sent => return send(stream,b'X',b""),
            b'Z' if login.authenticated() => { send(stream,b'Q',format!("{}\0",sql).as_bytes())?; sent = true; }
            b'D' if sent => row(&data)?,
            b'N' | b'S' | b'K' | b'T' | b'C' | b'I' => {}
            b'E' => {
                for part in data.split(|b| *b == 0) {
                    if let Some((&b'M',text)) = part.split_first() {
                        eprintln!("{}",std::str::from_utf8(text).unwrap_or("server error"));
                    }
                }
                return Err(invalid());
            }
            _ => return Err(invalid()),
        }
    }
}

fn run() -> Result<(),String> {
    let usage = "usage: krait HOST:PORT [--sslmode MODE] [--sslrootcert FILE] [--sslpin HEX] [--host NAME] [-U USER] [-d DB] -c SQL";
    let mut args = std::env::args().skip(1);
    let mut address = args.next().ok_or_else(|| usage.to_string())?;
    let mut sql = None;
    let mut user = "krait".to_string();
    let mut db = "krait".to_string();
    while let Some(flag) = args.next() {
        let v = args.next().ok_or_else(|| usage.to_string())?;
        match flag.as_str() {
            "-U" => user = v,
            "-d" => db = v,
            "-c" => sql = Some(v),
            "--sslmode" | "--sslrootcert" | "--sslpin" | "--host" if v.split_whitespace().count() == 1 => {
                address.push_str(&format!(" {}={}",flag.get(2..).ok_or_else(|| usage.to_string())?,v));
            }
            _ => return Err(usage.to_string()),
        }
    }
    let text = sql.ok_or_else(|| usage.to_string())?;
    let mut stream = tls::connect(&address)?;
    let result = query(&mut stream,&user,&db,&text);
    stream.close_notify();
    result.map_err(|e| e.to_string())
}

fn main() {
    if let Err(e) = run() {
        eprintln!("krait: {}",e);
        std::process::exit(1);
    }
}
