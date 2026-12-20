//! Strict DER subset for ordered Ed25519 / P-256 chains. Trust anchors
//! come only from the configured PEM, never from the wire.
use super::*;
use hello::{ED,EC};
use std::os::unix::fs::MetadataExt;

pub struct Identity {
    pub(super) chain: Vec<Vec<u8>>,
    pub(super) key: PrivateKey,
    pub(super) endpoint: Vec<u8>,
    pub(super) sig: u16,
    pub(super) suites: Vec<u16>,
}

fn pem(path: &str) -> T<Vec<Vec<u8>>> {
    let mut text = String::new();
    std::fs::File::open(path).map_err(|_| INTERNAL)?.take(1048577)
        .read_to_string(&mut text).map_err(|_| INTERNAL)?;
    crypto::certificates_pem(&text).ok_or(BAD_CERT)
}

fn key_permissions(uid: u32, mode: u32) -> bool {
    let allowed = if uid == 0 { 0o640 } else { 0o600 };
    mode & 0o7777 & !allowed == 0
}

/// Check the descriptor we read, including on reload. Never grow the
/// allocation or create an owned UTF-8 copy of the encoded key.
fn private_file(path: &str) -> Result<PrivateKey,String> {
    let mut file = std::fs::File::open(path).map_err(|_| "cannot open TLS private key".to_string())?;
    let meta = file.metadata().map_err(|_| "cannot inspect TLS private key".to_string())?;
    if !meta.is_file() || !key_permissions(meta.uid(),meta.mode()) {
        return Err("TLS private key must be a regular file with mode 0600 or stricter (0640 if root-owned)".to_string());
    }
    let mut buf = vec![0u8;4097];
    let result = read_key(&mut file,&mut buf);
    crypto::wipe(&mut buf);
    result
}

fn read_key(file: &mut std::fs::File, buf: &mut [u8]) -> Result<PrivateKey,String> {
    let invalid = || "invalid or oversized TLS private key".to_string();
    let mut used = 0usize;
    loop {
        if used >= buf.len() { return Err(invalid()); }
        let n = file.read(buf.get_mut(used..).ok_or_else(invalid)?)
            .map_err(|_| "cannot read TLS private key".to_string())?;
        if n == 0 { break; }
        used = used.checked_add(n).ok_or_else(invalid)?;
    }
    let pem = std::str::from_utf8(buf.get(..used).ok_or_else(invalid)?).map_err(|_| invalid())?;
    PrivateKey::from_pem(pem).ok_or_else(invalid)
}

impl Identity {
    pub fn load(cert: &str, key: &str, ciphers: &str) -> Result<Self,String> {
        Self::read(cert,private_file(key)?,ciphers).map_err(|e| format!("invalid TLS identity or cipher list (alert {})",e))
    }

    fn read(cert: &str, key: PrivateKey, ciphers: &str) -> T<Self> {
        let mut suites = Vec::new();
        for name in ciphers.split(':') {
            let code = SUITES.into_iter().find(|id| cipher(*id) == name).ok_or(FAILURE)?;
            if suites.contains(&code) { return Err(FAILURE); }
            suites.push(code);
        }
        let chain = pem(cert)?;
        for extra in chain.iter().skip(1) { Certificate::parse(extra)?; }
        let der = chain.first().ok_or(BAD_CERT)?;
        let leaf = Certificate::parse(der)?;
        let endpoint = crypto::sha256(der);
        let sig = match &key { PrivateKey::Ed25519(_) => ED, PrivateKey::P256(_) => EC };
        if sig != leaf.scheme || key.public().ok_or(BAD_CERT)? != leaf.public || chain.len() > 16 {
            return Err(BAD_CERT);
        }
        Ok(Self { chain,key,endpoint,sig,suites })
    }
}

/// Parse each trust anchor once. A mixed-algorithm bundle can contain
/// roots outside this implementation's supported X.509 subset.
pub struct Roots(Vec<Certificate>);

impl Roots {
    fn load(path: &str) -> Result<Self,String> {
        let bundle = pem(path).map_err(|_| "invalid or unreadable sslrootcert".to_string())?;
        let mut anchors = Vec::new();
        for der in bundle {
            if let Ok(cert) = Certificate::parse(&der) {
                if cert.ca && cert.sign { anchors.push(cert); }
            }
        }
        if anchors.is_empty() { return Err("sslrootcert contains no supported CA certificates".to_string()); }
        Ok(Self(anchors))
    }
}

pub enum Verify {
    Require,
    Ca(Roots,bool),
    Pin(Vec<u8>),
}

impl Verify {
    pub(super) fn mode(&self) -> Verification {
        match self {
            Self::Require => Verification::Require,
            Self::Ca(_,false) => Verification::Ca,
            Self::Ca(_,true) => Verification::Full,
            Self::Pin(_) => Verification::Pin,
        }
    }

    pub fn new(mode: &str, root: &str, pin: &str) -> Result<Self,String> {
        match mode {
            "require" if root.is_empty() && pin.is_empty() => Ok(Self::Require),
            // A supplied root is a request for verification. A misspelled
            // or unreadable path must not silently become encryption only.
            "require" | "verify-ca" | "verify-full" if pin.is_empty() => {
                Ok(Self::Ca(Roots::load(root)?,mode == "verify-full"))
            }
            "pin" if !root.is_empty() => Err("sslmode=pin cannot be combined with sslrootcert".to_string()),
            "pin" if pin.len() == 64 && pin.bytes().all(|c| c.is_ascii_hexdigit()) => {
                let mut bytes = Vec::new();
                for pair in pin.as_bytes().chunks_exact(2) {
                    bytes.push(std::str::from_utf8(pair).ok().and_then(|s| u8::from_str_radix(s,16).ok())
                        .ok_or_else(|| "invalid SHA-256 pin".to_string())?);
                }
                Ok(Self::Pin(bytes))
            }
            _ => Err("invalid sslmode or SHA-256 pin".to_string()),
        }
    }

    pub(super) fn check(&self, host: &str, chain: &[Vec<u8>]) -> T<Certificate> {
        let der = chain.first().ok_or(BAD_CERT)?;
        let leaf = Certificate::parse(der)?;
        match self {
            Self::Require => return Ok(leaf),
            Self::Pin(pin) => {
                if !crypto::equal(pin,&crypto::sha256(der)) { return Err(BAD_CERT); }
                return Ok(leaf);
            }
            Self::Ca(roots,full) => {
                let now = now()?;
                leaf.valid(now)?;
                if leaf.ca || !leaf.digital || (*full && !leaf.matches(host)) { return Err(BAD_CERT); }
                let mut current = &leaf;
                let mut parent;
                for depth in 0..16 {
                    for anchor in &roots.0 {
                        if current.issuer == anchor.subject && anchor.issues(current,depth,now) == Ok(true) {
                            return Ok(leaf);
                        }
                    }
                    let next = chain.get(depth + 1).ok_or(UNKNOWN_CA)?;
                    let issuer = Certificate::parse(next)?;
                    if !issuer.issues(current,depth,now)? { return Err(BAD_CERT); }
                    parent = issuer;
                    current = &parent;
                }
                Err(UNKNOWN_CA)
            }
        }
    }
}

fn der<'a>(s: &mut &'a [u8], tag: u8) -> T<&'a [u8]> {
    if byte(s)? != tag { return Err(BAD_CERT); }
    let len = match byte(s)? {
        n @ 0..=127 => n as usize,
        n @ 129..=131 => {
            let mut size = 0usize;
            for _ in 128..n { size = (size << 8) | byte(s)? as usize; }
            if size < 128 || size < (1usize << (8 * (n - 129))) { return Err(BAD_CERT); }
            size
        }
        _ => return Err(BAD_CERT),
    };
    take(s,len)
}

fn seq(mut s: &[u8]) -> T<&[u8]> {
    let v = der(&mut s,48)?;
    end(s)?;
    Ok(v)
}

fn bits<'a>(s: &mut &'a [u8]) -> T<&'a [u8]> {
    let mut b = der(s,3)?;
    if byte(&mut b)? != 0 { return Err(BAD_CERT); }
    Ok(b)
}

fn algorithm(s: &[u8], key: bool) -> T<u16> {
    if s == [6,3,43,101,112] { return Ok(ED); }
    if key && s == [6,7,42,134,72,206,61,2,1,6,8,42,134,72,206,61,3,1,7] { return Ok(EC); }
    if !key && s == [6,8,42,134,72,206,61,4,3,2] { return Ok(EC); }
    Err(43)
}

fn number(s: &mut &[u8], len: usize) -> T<u64> {
    let part = take(s,len)?;
    if !part.iter().all(|b| b.is_ascii_digit()) { return Err(BAD_CERT); }
    std::str::from_utf8(part).ok().and_then(|v| v.parse().ok()).ok_or(BAD_CERT)
}

fn days(year: u64) -> u64 {
    let y = year.saturating_sub(1);
    y * 365 + y / 4 - y / 100 + y / 400
}

fn now() -> T<u64> {
    let elapsed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|_| INTERNAL)?;
    elapsed.as_secs().checked_add(days(1970) * 86400).ok_or(INTERNAL)
}

fn date(s: &mut &[u8]) -> T<u64> {
    let (year,mut v) = if s.first() == Some(&23) {
        let mut v = der(s,23)?;
        let y = number(&mut v,2)?;
        (if y < 50 { 2000+y } else { 1900+y },v)
    } else {
        let mut v = der(s,24)?;
        (number(&mut v,4)?,v)
    };
    let m = number(&mut v,2)?;
    let d = number(&mut v,2)?;
    let hour = number(&mut v,2)?;
    let minute = number(&mut v,2)?;
    let second = number(&mut v,2)?;
    let leap = days(year+1) - days(year) == 366;
    let months = [31,if leap {29} else {28},31,30,31,30,31,31,30,31,30,31];
    if year == 0 || m == 0 || m > 12 || d == 0 || d > months.get((m-1) as usize).copied().ok_or(BAD_CERT)?
        || hour >= 24 || minute >= 60 || second >= 60 || v != b"Z" { return Err(BAD_CERT); }
    let mut n = days(year) + d - 1;
    for len in months.iter().take((m-1) as usize) { n += *len; }
    Ok(n * 86400 + hour * 3600 + minute * 60 + second)
}

pub fn dns(host: &str) -> bool {
    host.len() <= 253 && host.split('.').all(|label| !label.is_empty() && label.len() <= 63
        && !label.starts_with('-') && !label.ends_with('-')
        && label.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-'))
}

fn matches_dns(host: &str, pattern: &str) -> bool {
    if !dns(host) { return false; }
    if let Some(base) = pattern.strip_prefix("*.") {
        return base.contains('.') && host.split_once('.').map_or(false, |(_,suffix)| suffix.eq_ignore_ascii_case(base));
    }
    host.eq_ignore_ascii_case(pattern)
}

pub(super) struct Certificate {
    scheme: u16,
    public: Vec<u8>,
    signature: Vec<u8>,
    signed: Vec<u8>,
    sig: u16,
    subject: Vec<u8>,
    issuer: Vec<u8>,
    start: u64,
    stop: u64,
    ca: bool,
    digital: bool,
    sign: bool,
    path: usize,
    names: Vec<String>,
    ips: Vec<Vec<u8>>,
}

impl Certificate {
    fn parse(der_bytes: &[u8]) -> T<Self> {
        let mut outer = seq(der_bytes)?;
        let all = outer;
        let mut tbs = der(&mut outer,48)?;
        let signed = all.get(..all.len().saturating_sub(outer.len())).ok_or(BAD_CERT)?.to_vec();
        let sig = algorithm(der(&mut outer,48)?,false)?;
        let signature = bits(&mut outer)?.to_vec();
        end(outer)?;
        if der(&mut tbs,160)? != [2,1,2] { return Err(BAD_CERT); }
        let serial = der(&mut tbs,2)?;
        if serial.is_empty() || serial.len() > 20 || algorithm(der(&mut tbs,48)?,false)? != sig { return Err(BAD_CERT); }
        let issuer = der(&mut tbs,48)?.to_vec();
        let mut times = der(&mut tbs,48)?;
        let start = date(&mut times)?;
        let stop = date(&mut times)?;
        end(times)?;
        let subject = der(&mut tbs,48)?.to_vec();
        let mut spki = der(&mut tbs,48)?;
        let scheme = algorithm(der(&mut spki,48)?,true)?;
        let public = bits(&mut spki)?.to_vec();
        end(spki)?;
        let mut cert = Self { scheme,public,signature,signed,sig,subject,issuer,start,stop,ca:false,
            digital:true,sign:true,path:usize::MAX,names:Vec::new(),ips:Vec::new() };
        if !tbs.is_empty() { cert.extensions(seq(der(&mut tbs,163)?)?)?; }
        end(tbs)?;
        Ok(cert)
    }

    fn extensions(&mut self, mut list: &[u8]) -> T<()> {
        let mut seen = std::collections::BTreeSet::new();
        while !list.is_empty() {
            let mut ext = der(&mut list,48)?;
            let id = der(&mut ext,6)?;
            if !seen.insert(id.to_vec()) { return Err(BAD_CERT); }
            let critical = ext.first() == Some(&1);
            if critical && der(&mut ext,1)? != [255] { return Err(BAD_CERT); }
            let mut data = der(&mut ext,4)?;
            end(ext)?;
            match id {
                [85,29,19] => {
                    let mut bc = seq(data)?;
                    if bc.first() == Some(&1) {
                        if der(&mut bc,1)? != [255] { return Err(BAD_CERT); }
                        self.ca = true;
                    }
                    if self.ca && !bc.is_empty() {
                        self.path = match der(&mut bc,2)? { &[n] if n < 128 => n as usize, _ => return Err(BAD_CERT) };
                    }
                    end(bc)?;
                }
                [85,29,15] => {
                    let mut mask = der(&mut data,3)?;
                    end(data)?;
                    let unused = byte(&mut mask)?;
                    if unused > 7 || mask.len() > 2 || mask.last().copied().ok_or(BAD_CERT)? & ((1u8 << unused)-1) != 0 {
                        return Err(BAD_CERT);
                    }
                    let first = byte(&mut mask)?;
                    self.digital = first & 128 != 0;
                    self.sign = first & 4 != 0;
                }
                [85,29,37] => {
                    let mut eku = seq(data)?;
                    let mut ok = false;
                    while !eku.is_empty() { ok |= der(&mut eku,6)? == [43,6,1,5,5,7,3,1]; }
                    if !ok { return Err(BAD_CERT); }
                }
                [85,29,17] => {
                    let mut san = seq(data)?;
                    while let Some(&tag) = san.first() {
                        let v = der(&mut san,tag)?;
                        match tag {
                            130 => self.names.push(std::str::from_utf8(v).map_err(|_| BAD_CERT)?.to_string()),
                            135 if v.len() == 4 || v.len() == 16 => self.ips.push(v.to_vec()),
                            135 => return Err(BAD_CERT),
                            _ => {}
                        }
                    }
                }
                [85,29,30] => return Err(BAD_CERT),
                _ if critical => return Err(BAD_CERT),
                _ => {}
            }
        }
        Ok(())
    }

    fn matches(&self, host: &str) -> bool {
        match host.parse::<IpAddr>() {
            Ok(IpAddr::V4(ip)) => self.ips.iter().any(|v| *v == ip.octets()),
            Ok(IpAddr::V6(ip)) => self.ips.iter().any(|v| *v == ip.octets()),
            Err(_) => self.names.iter().any(|v| matches_dns(host,v)),
        }
    }

    fn valid(&self, now: u64) -> T<()> {
        if self.start <= now && now <= self.stop { Ok(()) } else { Err(EXPIRED) }
    }

    fn issues(&self, child: &Self, depth: usize, now: u64) -> T<bool> {
        self.valid(now)?;
        Ok(self.ca && self.sign && depth <= self.path && child.issuer == self.subject
            && self.verify(child.sig,&child.signed,&child.signature))
    }

    pub fn verify(&self, sig: u16, data: &[u8], proof: &[u8]) -> bool {
        if self.scheme != sig { return false; }
        match sig {
            ED => crypto::ed25519_verify(&self.public,data,proof),
            EC => crypto::ecdsa_verify(&self.public,data,proof),
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_modes() {
        assert!(key_permissions(1000,0o100600));
        assert!(key_permissions(1000,0o400));
        assert!(key_permissions(0,0o640));
        assert!(!key_permissions(1000,0o640));
        assert!(!key_permissions(0,0o644));
        assert!(!key_permissions(0,0o660));
    }

    #[test]
    fn names_times_and_lengths() {
        assert!(matches_dns("db.EXAMPLE.org","*.example.org"));
        assert!(!matches_dns("a.db.example.org","*.example.org"));
        assert!(!matches_dns("example.org","*.example.org"));
        assert!(date(&mut b"\x17\x0d700101000000Z".as_slice()) == Ok(days(1970)*86400));
        assert!(date(&mut b"\x17\x0d230229000000Z".as_slice()).is_err());
        assert!(seq(&[48,129,1,0]).is_err());
        assert!(Verify::new("verify-full","","").is_err());
        assert!(Verify::new("pin","","01").is_err());
        assert!(Verify::new("pin","ca.pem",&"00".repeat(32)).err().as_deref()
            == Some("sslmode=pin cannot be combined with sslrootcert"));
        assert!(Verify::new("require","","").map(|v| v.mode()) == Ok(Verification::Require));
        assert!(Verify::new("verify-ful","","").is_err());
    }
}
