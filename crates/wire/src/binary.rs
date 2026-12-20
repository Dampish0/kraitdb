//! PostgreSQL send/receive formats. The engine's result interface supplies
//! shortest round-trip floats and fixed-point decimal strings.
use super::{utf8, WireError, CHARACTER_NOT_IN_REPERTOIRE, INVALID_UTF8};

fn invalid() -> WireError { WireError::new("22P03", "incorrect binary data format") }

pub fn text(bytes: &[u8]) -> Result<String, WireError> {
    if bytes.contains(&0) {
        return Err(WireError::new(CHARACTER_NOT_IN_REPERTOIRE, "invalid byte sequence for encoding \"UTF8\": 0x00"));
    }
    utf8(bytes).ok_or_else(|| WireError::new(CHARACTER_NOT_IN_REPERTOIRE, INVALID_UTF8))
}

pub fn receive(oid: u32, bytes: &[u8]) -> Result<String, WireError> {
    Ok(match oid {
        16 if bytes.len() == 1 => String::from(if bytes.first() == Some(&0) { "f" } else { "t" }),
        21 => i16::from_be_bytes(bytes.try_into().map_err(|_| invalid())?).to_string(),
        23 => i32::from_be_bytes(bytes.try_into().map_err(|_| invalid())?).to_string(),
        20 => i64::from_be_bytes(bytes.try_into().map_err(|_| invalid())?).to_string(),
        26 => u32::from_be_bytes(bytes.try_into().map_err(|_| invalid())?).to_string(),
        700 => (f32::from_be_bytes(bytes.try_into().map_err(|_| invalid())?) as f64).to_string(),
        701 => f64::from_be_bytes(bytes.try_into().map_err(|_| invalid())?).to_string(),
        19 if bytes.len() >= 64 => return Err(WireError::new("42622", "identifier too long")),
        19 | 25 | 1042 | 1043 => text(bytes)?,
        _ => return Err(invalid()),
    })
}

pub fn send(oid: u32, value: &str) -> Result<Vec<u8>, WireError> {
    Ok(match oid {
        16 => vec![u8::from(value == "t")],
        21 => value.parse::<i16>().map_err(|_| invalid())?.to_be_bytes().to_vec(),
        23 => value.parse::<i32>().map_err(|_| invalid())?.to_be_bytes().to_vec(),
        20 => value.parse::<i64>().map_err(|_| invalid())?.to_be_bytes().to_vec(),
        26 => value.parse::<u32>().map_err(|_| invalid())?.to_be_bytes().to_vec(),
        700 => value.parse::<f32>().map_err(|_| invalid())?.to_be_bytes().to_vec(),
        701 => value.parse::<f64>().map_err(|_| invalid())?.to_be_bytes().to_vec(),
        19 | 25 | 1042 | 1043 => value.as_bytes().to_vec(),
        1700 => numeric(value)?,
        _ => return Err(invalid()),
    })
}

/// The weight locates the first nonzero group relative to the decimal
/// point. Omit zero groups at both ends, preserving the original scale.
fn numeric(value: &str) -> Result<Vec<u8>, WireError> {
    let digits = value.strip_prefix('-').unwrap_or(value);
    let (whole, frac) = digits.split_once('.').unwrap_or((digits, ""));
    let scale = i16::try_from(frac.len()).map_err(|_| invalid())?;
    let mut groups = Vec::new();
    let mut weight = i16::try_from(whole.len().saturating_add(3) / 4).map_err(|_| invalid())? - 1;
    let padding = (4 - whole.len() % 4) % 4;
    let mut part = 0i16;
    let mut n = padding;
    for byte in whole.bytes().chain(frac.bytes()).chain(std::iter::repeat(b'0').take((4 - frac.len() % 4) % 4)) {
        if !byte.is_ascii_digit() { return Err(invalid()); }
        part = part * 10 + (byte - b'0') as i16;
        n += 1;
        if n == 4 {
            if groups.is_empty() && part == 0 { weight = weight.saturating_sub(1); }
            else { groups.push(part); }
            n = 0;
            part = 0;
        }
    }
    while groups.last() == Some(&0) { groups.pop(); }
    let count = i16::try_from(groups.len()).map_err(|_| invalid())?;
    let sign = if count > 0 && value.starts_with('-') { 0x4000 } else { 0 };
    if count == 0 { weight = 0; }
    let mut out = Vec::new();
    for word in [count, weight, sign, scale] { out.extend_from_slice(&word.to_be_bytes()); }
    for group in groups { out.extend_from_slice(&group.to_be_bytes()); }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips() {
        for (oid, s) in [(16,"t"), (21,"-18"), (23,"456"), (20,"-9876543210"), (26,"4294967295"),
                         (700,"1.5"), (701,"-2.25"), (25,"x"), (1042,"x "), (1043,"y"), (19,"col")] {
            let bytes = send(oid, s).unwrap_or_default();
            assert!(receive(oid, &bytes) == Ok(String::from(s)));
            if !matches!(oid, 19 | 25 | 1042 | 1043) {
                for i in 0..bytes.len() { assert!(receive(oid, bytes.get(..i).unwrap_or_default()).is_err()); }
            }
        }
        assert!(receive(25, &[255]).is_err());
        assert!(receive(19, &[0;64]).is_err());
        assert!(send(1700,"-0.00001200") == Ok(vec![0,1,255,254,64,0,0,8,4,176]));
        assert!(send(1700,"0.00") == Ok(vec![0,0,0,0,0,0,0,2]));
    }
}
