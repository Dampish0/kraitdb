//! Negotiate only implemented code points. Unknown offers are ignorable,
//! duplicate extensions and unadvertised selections are not.
use super::*;

pub const ED: u16 = 0x0807;
pub const EC: u16 = 0x0403;
pub const RETRY: [u8;32] = [
    0xcf,0x21,0xad,0x74,0xe5,0x9a,0x61,0x11,0xbe,0x1d,0x8c,0x02,0x1e,0x65,0xb8,0x91,
    0xc2,0xa2,0x11,0x16,0x7a,0xbb,0x8c,0x5e,0x07,0x9e,0x09,0xe2,0xc8,0xa8,0x33,0x9c,
];
const PG: &[u8] = b"\x00\x0b\x0apostgresql";

pub struct Share {
    group: u16,
    private: Secret,
    public: Vec<u8>,
}

impl Share {
    pub fn new(group: u16) -> T<Self> {
        for _ in 0..8 {
            let private = Secret::generate().map_err(|_| INTERNAL)?;
            let p = match group {
                29 => crypto::x25519_public(private.bytes()).map(|x| x.to_vec()),
                23 => crypto::p256_public(private.bytes()),
                _ => return Err(INVALID),
            };
            if let Some(public) = p { return Ok(Self { group,private,public }); }
        }
        Err(INTERNAL)
    }

    fn encode(&self, out: &mut Vec<u8>) -> T<()> {
        put(out,self.group);
        wrap(out,2,&self.public)
    }

    pub fn shared(&self, peer: &[u8]) -> T<Secret> {
        match self.group {
            29 => crypto::x25519(self.private.bytes(),peer),
            23 => crypto::p256_ecdh(self.private.bytes(),peer),
            _ => None,
        }.ok_or(INVALID)
    }
}

pub struct Offer<'a> {
    pub suite: u16,
    pub group: u16,
    pub key: Option<&'a [u8]>,
    pub sid: &'a [u8],
    pub name: Option<String>,
    pub pg: bool,
    stable: Vec<u8>,
    shares: usize,
}

fn codes(s: &[u8]) -> T<Vec<u16>> {
    if s.is_empty() || s.len() % 2 != 0 { return Err(DECODE); }
    Ok(s.chunks_exact(2).filter_map(|pair| pair.try_into().ok().map(u16::from_be_bytes)).collect())
}

fn required<'a>(ext: &Extensions<'a>, id: u16) -> T<&'a [u8]> {
    ext.get(&id).copied().ok_or(MISSING)
}

fn name(s: &[u8]) -> T<String> {
    let mut list = only(s,2)?;
    if byte(&mut list)? != 0 { return Err(INVALID); }
    let bytes = only(list,2)?;
    let host = std::str::from_utf8(bytes).map_err(|_| INVALID)?;
    if !cert::dns(host) || host.parse::<IpAddr>().is_ok() { return Err(INVALID); }
    Ok(host.to_string())
}

fn protocol(s: &[u8]) -> T<()> {
    let mut list = only(s,2)?;
    let mut found = false;
    while !list.is_empty() {
        let v = vector(&mut list,1)?;
        if v.is_empty() { return Err(DECODE); }
        found |= v == b"postgresql";
    }
    if found { Ok(()) } else { Err(ALPN) }
}

/// Even though resumption is disabled, enforce the two parallel vectors
/// and the minimum binder length before ignoring an offered PSK.
fn check_psks(mut s: &[u8]) -> T<()> {
    let mut identities = vector(&mut s,2)?;
    let mut binders = only(s,2)?;
    if identities.is_empty() { return Err(DECODE); }
    while !identities.is_empty() {
        if vector(&mut identities,2)?.is_empty() { return Err(DECODE); }
        take(&mut identities,4)?;
        if vector(&mut binders,1)?.len() < 32 { return Err(DECODE); }
    }
    end(binders)
}

pub fn parse<'a>(input: &'a [u8], suites: &[u16], sig: u16, direct: bool) -> T<Offer<'a>> {
    let mut s = input;
    if word(&mut s)? != 0x0303 { return Err(VERSION); }
    take(&mut s,32)?;
    let sid = vector(&mut s,1)?;
    if sid.len() > 32 { return Err(DECODE); }
    let offered = codes(vector(&mut s,2)?)?;
    let compression = vector(&mut s,1)?;
    if s.is_empty() { return Err(VERSION); }
    let ext = extensions(s)?;
    let versions = ext.get(&43).ok_or(VERSION)?;
    if !codes(only(versions,1)?)?.contains(&0x0304) { return Err(VERSION); }
    if compression != [0] { return Err(INVALID); }
    if ext.contains_key(&42) || ext.contains_key(&44) { return Err(UNSUPPORTED); }
    if let Some(modes) = ext.get(&45) {
        if only(modes,1)?.is_empty() { return Err(DECODE); }
    }
    if let Some(psk) = ext.get(&41) {
        if !ext.contains_key(&45) { return Err(MISSING); }
        check_psks(psk)?;
    }
    let pg = ext.contains_key(&16);
    if let Some(list) = ext.get(&16) { protocol(list)?; }
    if direct && !pg { return Err(ALPN); }
    let name = match ext.get(&0) { Some(v) => Some(name(v)?), None => None };
    let suite = if offered.first() == Some(&0x1303) && suites.contains(&0x1303) { 0x1303 }
        else { suites.iter().find(|v| offered.contains(v)).copied().ok_or(FAILURE)? };
    if !codes(only(required(&ext,13)?,2)?)?.contains(&sig) { return Err(FAILURE); }
    let groups = codes(only(required(&ext,10)?,2)?)?;
    let mut shares = only(required(&ext,51)?,2)?;
    let mut remaining = groups.as_slice();
    let mut keys = std::collections::BTreeMap::new();
    while !shares.is_empty() {
        let group = word(&mut shares)?;
        let key = vector(&mut shares,2)?;
        let at = remaining.iter().position(|g| *g == group).ok_or(INVALID)?;
        remaining = remaining.get(at.saturating_add(1)..).ok_or(INVALID)?;
        if key.is_empty() || keys.insert(group,key).is_some() { return Err(INVALID); }
        if (group == 29 && key.len() != 32) || (group == 23 && key.len() != 65) { return Err(INVALID); }
    }
    let group = [29,23].into_iter().find(|g| keys.contains_key(g))
        .or_else(|| [29,23].into_iter().find(|g| groups.contains(g))).ok_or(FAILURE)?;
    let mut stable = input.get(..input.len().saturating_sub(s.len())).ok_or(DECODE)?.to_vec();
    for (&id,data) in &ext {
        if !matches!(id,21 | 41 | 51) { extension(&mut stable,id,data)?; }
    }
    Ok(Offer { suite,group,key:keys.get(&group).copied(),sid,name,pg,stable,shares:keys.len() })
}

impl Offer<'_> {
    pub fn retry(&self, next: &Offer<'_>) -> T<()> {
        if self.stable != next.stable || self.group != next.group || next.shares != 1 || next.key.is_none() { return Err(INVALID); }
        Ok(())
    }

    pub fn response(&self, share: Option<&Share>) -> T<Vec<u8>> {
        let mut data = vec![3,3];
        let mut key = Vec::new();
        if let Some(value) = share {
            let mut random = [0;32];
            crypto::random(&mut random).map_err(|_| INTERNAL)?;
            data.extend_from_slice(&random);
            value.encode(&mut key)?;
        } else {
            data.extend_from_slice(&RETRY);
            put(&mut key,self.group);
        }
        wrap(&mut data,1,self.sid)?;
        put(&mut data,self.suite);
        data.push(0);
        let mut ext = Vec::new();
        extension(&mut ext,43,&[3,4])?;
        extension(&mut ext,51,&key)?;
        wrap(&mut data,2,&ext)?;
        message(2,&data)
    }

    pub fn encrypted(&self) -> T<Vec<u8>> {
        let mut ext = Vec::new();
        if self.pg { extension(&mut ext,16,PG)?; }
        if self.name.is_some() { extension(&mut ext,0,b"")?; }
        let mut body = Vec::new();
        wrap(&mut body,2,&ext)?;
        message(8,&body)
    }
}

/// Offering both groups eliminates group retries on the client.
pub fn request(host: &str, shares: &[Share]) -> T<Vec<u8>> {
    let mut data = vec![3,3];
    let mut random = [0;32];
    crypto::random(&mut random).map_err(|_| INTERNAL)?;
    data.extend_from_slice(&random);
    data.extend_from_slice(&[0,0,6,19,3,19,1,19,2,1,0]);
    let mut ext = Vec::new();
    if host.parse::<IpAddr>().is_err() {
        if !cert::dns(host) { return Err(INVALID); }
        let mut entry = vec![0];
        wrap(&mut entry,2,host.as_bytes())?;
        let mut list = Vec::new();
        wrap(&mut list,2,&entry)?;
        extension(&mut ext,0,&list)?;
    }
    extension(&mut ext,43,&[2,3,4])?;
    extension(&mut ext,10,&[0,4,0,29,0,23])?;
    extension(&mut ext,13,&[0,4,8,7,4,3])?;
    extension(&mut ext,16,PG)?;
    let mut entries = Vec::new();
    for share in shares { share.encode(&mut entries)?; }
    let mut list = Vec::new();
    wrap(&mut list,2,&entries)?;
    extension(&mut ext,51,&list)?;
    wrap(&mut data,2,&ext)?;
    message(1,&data)
}

pub fn selected(mut s: &[u8], shares: &[Share]) -> T<(u16,Secret)> {
    if word(&mut s)? != 0x0303 || take(&mut s,32)? == RETRY { return Err(VERSION); }
    if !vector(&mut s,1)?.is_empty() { return Err(INVALID); }
    let suite = word(&mut s)?;
    if !SUITES.contains(&suite) || byte(&mut s)? != 0 { return Err(INVALID); }
    let ext = extensions(s)?;
    if required(&ext,43)? != [3,4] { return Err(VERSION); }
    let mut key = required(&ext,51)?;
    if ext.len() != 2 { return Err(UNSUPPORTED); }
    let group = word(&mut key)?;
    let share = shares.iter().find(|k| k.group == group).ok_or(INVALID)?;
    Ok((suite,share.shared(only(key,2)?)?))
}

pub fn encrypted(s: &[u8], dns: bool) -> T<()> {
    for (id,v) in extensions(s)? {
        match id {
            0 if dns && v.is_empty() => {}
            16 if v == PG => {}
            10 => { codes(only(v,2)?)?; }
            _ => return Err(UNSUPPORTED),
        }
    }
    Ok(())
}
