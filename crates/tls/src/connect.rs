//! Shared connection policy for base backup, WAL streaming and the CLI.
use super::*;

/// Preserve bare HOST:PORT. Reject unknown or duplicate options so a typo
/// cannot disable certificate verification.
pub fn connect(address: &str) -> Result<Stream,String> {
    let mut parts = address.split_whitespace();
    let target = parts.next().ok_or_else(|| "missing host:port".to_string())?;
    let (name,_) = target.rsplit_once(':').ok_or_else(|| "missing port".to_string())?;
    let default = name.strip_prefix('[').and_then(|v| v.strip_suffix(']')).unwrap_or(name);
    let mut options = std::collections::BTreeMap::new();
    for part in parts {
        let (key,value) = part.split_once('=').ok_or_else(|| "invalid connection option".to_string())?;
        if !matches!(key,"sslmode" | "sslrootcert" | "sslpin" | "host") || value.is_empty()
            || options.insert(key.to_string(),value.to_string()).is_some() {
            return Err("invalid connection option".to_string());
        }
    }
    let mode = options.get("sslmode").map_or("disable",|s| s.as_str());
    let root = options.get("sslrootcert").map_or("",|s| s.as_str());
    let pin = options.get("sslpin").map_or("",|s| s.as_str());
    let host = options.get("host").map_or(default,|s| s.as_str());
    let verify = if mode == "disable" && root.is_empty() && pin.is_empty() { None }
        else { Some(Verify::new(mode,root,pin)?) };
    let mut stream = Stream::new(TcpStream::connect(target).map_err(|e| e.to_string())?);
    if let Some(verify) = verify {
        let d = Some(Duration::from_secs(10));
        stream.deadline(d).map_err(|e| e.to_string())?;
        stream.set_read_timeout(d).map_err(|e| e.to_string())?;
        stream.set_write_timeout(d).map_err(|e| e.to_string())?;
        stream.upgrade(host,&verify).map_err(|_| "TLS handshake or certificate verification failed".to_string())?;
        stream.deadline(None).map_err(|e| e.to_string())?;
    }
    Ok(stream)
}
