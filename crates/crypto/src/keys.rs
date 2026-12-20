//! Unencrypted PKCS#8 (v1), SEC1 named-curve keys and opaque certificate chains.
use super::{der::Reader, ed25519_public, p256_public, Secret};

const EC: &[u8] = &[42, 134, 72, 206, 61, 2, 1];
const P256: &[u8] = &[42, 134, 72, 206, 61, 3, 1, 7];
const ED25519: &[u8] = &[43, 101, 112];
const KEY_LIMIT: usize = 4096;
const CHAIN_LIMIT: usize = 1024 * 1024;

pub enum PrivateKey {
    Ed25519(Secret),
    P256(Secret),
}

fn sec1(bytes: &[u8], named: bool) -> Option<PrivateKey> {
    let mut seq = Reader(Reader(bytes).only(48)?);
    seq.expect_value(2, &[1])?;
    let key = seq.take(4)?;
    if !named || seq.next_is(160) {
        if Reader(seq.take(160)?).only(6)? != P256 {
            return None;
        }
    }
    let public = p256_public(key)?;
    if seq.next_is(161) {
        let bits = Reader(seq.take(161)?).only(3)?;
        let (unused, encoded) = bits.split_first()?;
        if *unused != 0 || public.as_slice() != encoded {
            return None;
        }
    }
    seq.end()?;
    Some(PrivateKey::P256(Secret(key.to_vec())))
}

fn pkcs8(bytes: &[u8]) -> Option<PrivateKey> {
    let mut seq = Reader(Reader(bytes).only(48)?);
    seq.expect_value(2, &[0])?;
    let mut algorithm = Reader(seq.take(48)?);
    let oid = algorithm.take(6)?;
    let private = seq.only(4)?;
    if oid == EC {
        if algorithm.only(6)? != P256 {
            return None;
        }
        sec1(private, true)
    } else if oid == ED25519 {
        algorithm.end()?;
        let seed = Reader(private).only(4)?;
        if seed.len() != 32 {
            return None;
        }
        Some(PrivateKey::Ed25519(Secret(seed.to_vec())))
    } else {
        None
    }
}

impl PrivateKey {
    pub fn from_der(bytes: &[u8]) -> Option<PrivateKey> {
        if bytes.len() > KEY_LIMIT {
            return None;
        }
        let mut seq = Reader(Reader(bytes).only(48)?);
        if seq.take(2)? == [0] { pkcs8(bytes) } else { sec1(bytes, false) }
    }

    pub fn from_pem(text: &str) -> Option<PrivateKey> {
        if text.len() > KEY_LIMIT {
            return None;
        }
        let label = if text.starts_with("-----BEGIN EC PRIVATE KEY-----") {
            "EC PRIVATE KEY"
        } else {
            "PRIVATE KEY"
        };
        let (der, tail) = frame(text, label)?;
        if !tail.is_empty() {
            return None;
        }
        if label == "PRIVATE KEY" { pkcs8(der.bytes()) } else { sec1(der.bytes(), false) }
    }

    pub fn public(&self) -> Option<Vec<u8>> {
        match self {
            PrivateKey::Ed25519(seed) => Some(ed25519_public(seed.bytes())?.to_vec()),
            PrivateKey::P256(d) => p256_public(d.bytes()),
        }
    }

    pub fn sign(&self, msg: &[u8]) -> Option<Vec<u8>> {
        match self {
            PrivateKey::Ed25519(seed) => super::ed25519_sign(seed.bytes(), msg),
            PrivateKey::P256(d) => super::ecdsa_sign(d.bytes(), msg),
        }
    }
}

/// A DER file contains one certificate. Only check the outer framing here.
pub fn certificate_der(bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.len() > CHAIN_LIMIT || Reader(bytes).only(48)?.is_empty() {
        return None;
    }
    Some(bytes.to_vec())
}

pub fn certificates_pem(mut text: &str) -> Option<Vec<Vec<u8>>> {
    if text.is_empty() || text.len() > CHAIN_LIMIT {
        return None;
    }
    let mut out = Vec::new();
    while !text.is_empty() {
        if out.len() == 64 {
            return None;
        }
        let (der, rest) = frame(text, "CERTIFICATE")?;
        out.push(certificate_der(der.bytes())?);
        text = rest;
    }
    Some(out)
}

fn range(x: u8, low: u8, high: u8) -> u8 {
    let outside = (x as u16).wrapping_sub(low as u16) | (high as u16).wrapping_sub(x as u16);
    ((outside >> 15) as u8).wrapping_sub(1)
}

/// Decode with masks. Only syntax, length, padding and final validity are public.
fn digit(x: u8) -> u8 {
    let a = range(x, b'A', b'Z');
    let b = range(x, b'a', b'z');
    let c = range(x, b'0', b'9');
    let d = range(x, b'+', b'+');
    let e = range(x, b'/', b'/');
    (a & x.wrapping_sub(b'A')) | (b & x.wrapping_sub(b'a').wrapping_add(26))
        | (c & x.wrapping_sub(b'0').wrapping_add(52)) | (d & 62) | (e & 63)
        | !(a | b | c | d | e)
}

fn line(text: &str) -> (&str, &str) {
    let (head, rest) = text.split_once('\n').unwrap_or((text, ""));
    (head.strip_suffix('\r').unwrap_or(head), rest)
}

fn frame<'a>(text: &'a str, label: &str) -> Option<(Secret, &'a str)> {
    let (header, mut rest) = line(text);
    if header != format!("-----BEGIN {}-----", label) {
        return None;
    }
    let end = format!("-----END {}-----", label);
    let mut data = Secret(Vec::with_capacity(text.len().min(4096)));
    let mut acc = 0u32;
    let mut bits = 0;
    let mut padding = 0;
    let mut invalid = 0;
    loop {
        let (body, next) = line(rest);
        rest = next;
        if body == end {
            break;
        }
        if body.is_empty() {
            return None;
        }
        for x in body.bytes() {
            if x == b'=' {
                padding += 1;
                if padding > 2 {
                    return None;
                }
            } else {
                if padding != 0 {
                    return None;
                }
                let value = digit(x);
                invalid |= value >> 6;
                acc = (acc << 6) | value as u32;
                bits += 6;
                if bits >= 8 {
                    bits -= 8;
                    data.0.push((acc >> bits) as u8);
                    acc &= (1u32 << bits) - 1;
                }
            }
        }
    }
    if invalid != 0 || acc != 0 || data.0.is_empty() || bits != padding * 2 {
        return None;
    }
    Some((data, rest))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn framing() {
        let cert = "-----BEGIN CERTIFICATE-----\r\nMAEA\r\n-----END CERTIFICATE-----\r\n";
        assert!(certificates_pem(&format!("{}{}", cert, cert)) == Some(vec![vec![48,1,0],vec![48,1,0]]));
        assert!(certificates_pem(&format!("{}x", cert)).is_none());
        for bad in ["MAEA=", "MAE!", "MAB=", "MB==", "MAEAA"] {
            assert!(certificates_pem(&cert.replace("MAEA", bad)).is_none());
        }
        for bad in [vec![48,128,0,0], vec![48,129,1,0], vec![48,130,0,1,0], vec![48,1,0,0], vec![48,2,0]] {
            assert!(certificate_der(&bad).is_none());
        }
    }

    #[test]
    fn key_formats() {
        let mut ed = vec![48,46,2,1,0,48,5,6,3,43,101,112,4,34,4,32];
        ed.extend_from_slice(&[0; 32]);
        assert!(PrivateKey::from_der(&ed).is_some());
        for i in 0..ed.len() {
            assert!(PrivateKey::from_der(ed.get(..i).unwrap_or_default()).is_none());
        }
        if let Some(oid) = ed.get_mut(11) { *oid = 110; }
        assert!(PrivateKey::from_der(&ed).is_none());
        let mut ec = vec![48,49,2,1,1,4,32];
        ec.extend_from_slice(&[1; 32]);
        ec.extend_from_slice(&[160,10,6,8]);
        ec.extend_from_slice(P256);
        assert!(PrivateKey::from_der(&ec).is_some());
        if let Some(oid) = ec.last_mut() { *oid = 8; }
        assert!(PrivateKey::from_der(&ec).is_none());
    }
}
