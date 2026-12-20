//! Only configured TCP peers may assert addresses. Require PROXY STREAM
//! from those peers, never LOCAL, UNKNOWN or a header nested inside TLS.
use super::*;

pub struct Proxy(Vec<(IpAddr,u32)>);

impl Proxy {
    pub fn parse(text: &str) -> Option<Self> {
        let mut nets = Vec::new();
        for part in text.split(',') {
            let (host,width) = part.split_once('/')?;
            let ip = host.parse::<IpAddr>().ok()?;
            let n = width.parse::<u32>().ok()?;
            if !width.bytes().all(|c| c.is_ascii_digit()) || n > if ip.is_ipv4() {32} else {128} { return None; }
            nets.push((ip,n));
        }
        Some(Self(nets))
    }

    fn trusts(&self, ip: IpAddr) -> bool {
        self.0.iter().any(|(net,n)| match (*net,ip) {
            (IpAddr::V4(a),IpAddr::V4(b)) => (a.to_bits() ^ b.to_bits()).leading_zeros() >= *n,
            (IpAddr::V6(a),IpAddr::V6(b)) => (a.to_bits() ^ b.to_bits()).leading_zeros() >= *n,
            _ => false,
        })
    }

    pub fn receive(&self, stream: &mut Stream) -> io::Result<()> {
        if !self.trusts(stream.raw.peer_addr()?.ip()) { return Ok(()); }
        let mut header = [0;16];
        let budget = Some((Instant::try_now()?,Duration::from_secs(5)));
        exact(&mut stream.raw,budget,&mut header).map_err(|_| invalid())?;
        let (family,n) = header_fields(&header).map_err(|_| invalid())?;
        let mut buf = vec![0;n];
        exact(&mut stream.raw,budget,&mut buf).map_err(|_| invalid())?;
        let (peer,ssl) = parse(family,&buf).map_err(|_| invalid())?;
        stream.peer = Some(peer);
        stream.encrypted = ssl;
        Ok(())
    }
}

fn header_fields(mut s: &[u8]) -> T<(u8,usize)> {
    if take(&mut s,13)? != b"\r\n\r\n\0\r\nQUIT\n\x21" { return Err(DECODE); }
    let family = byte(&mut s)?;
    let len = word(&mut s)? as usize;
    if !matches!(family,17 | 33) || len > 4096 { return Err(DECODE); }
    Ok((family,len))
}

fn parse(family: u8, mut s: &[u8]) -> T<(SocketAddr,bool)> {
    let source = if family == 17 {
        let v: [u8;4] = take(&mut s,4)?.try_into().map_err(|_| DECODE)?;
        take(&mut s,4)?;
        IpAddr::from(v)
    } else {
        let v: [u8;16] = take(&mut s,16)?.try_into().map_err(|_| DECODE)?;
        take(&mut s,16)?;
        IpAddr::from(v)
    };
    let port = word(&mut s)?;
    word(&mut s)?;
    let mut tls = None;
    while !s.is_empty() {
        let id = byte(&mut s)?;
        let mut value = vector(&mut s,2)?;
        if id == 32 {
            if tls.is_some() { return Err(DECODE); }
            let flags = byte(&mut value)?;
            if flags & !7 != 0 { return Err(DECODE); }
            tls = Some(flags & 1 != 0);
            take(&mut value,4)?;
            while !value.is_empty() {
                byte(&mut value)?;
                vector(&mut value,2)?;
            }
        }
        if id == 3 { return Err(UNSUPPORTED); }
    }
    Ok((SocketAddr::new(source,port),tls.unwrap_or(false)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn address_and_ssl() {
        let header = [192,0,2,1,127,0,0,1,0,88,0,80,32,0,5,1,0,0,0,0];
        let result = parse(17,&header);
        assert!(result.map(|(addr,ssl)| (addr.to_string(),ssl)) == Ok(("192.0.2.1:88".to_string(),true)));
        for i in 0..header.len() {
            if i != 12 { assert!(parse(17,header.get(..i).unwrap_or_default()).is_err()); }
        }
        assert!(Proxy::parse("10.0.0.1/33").is_none());
        assert!(header_fields(&[0;16]).is_err());
    }
}
