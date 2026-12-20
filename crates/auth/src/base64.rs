//! RFC 4648, standard alphabet with mandatory padding and zero pad bits.

fn symbol(value: u8) -> char {
    let byte = match value {
        0..=25 => b'A' + value,
        26..=51 => b'a' + (value - 26),
        52..=61 => b'0' + (value - 52),
        62 => b'+',
        _ => b'/',
    };
    byte as char
}

pub fn encode(input: &[u8]) -> String {
    let mut out = String::new();
    for bytes in input.chunks(3) {
        let a = bytes.first().copied().unwrap_or(0);
        let b = bytes.get(1).copied().unwrap_or(0);
        let c = bytes.get(2).copied().unwrap_or(0);
        out.push(symbol(a >> 2));
        out.push(symbol((a << 4 & 63) | (b >> 4)));
        out.push(if bytes.len() < 2 { '=' } else { symbol((b << 2 & 63) | (c >> 6)) });
        out.push(if bytes.len() < 3 { '=' } else { symbol(c & 63) });
    }
    out
}

fn value(byte: u8) -> Option<u8> {
    match byte {
        b'A'..=b'Z' => Some(byte - b'A'),
        b'a'..=b'z' => Some(byte - b'a' + 26),
        b'0'..=b'9' => Some(byte - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

pub fn decode(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut bytes = text.bytes();
    while let Some(first) = bytes.next() {
        let a = value(first)?;
        let b = value(bytes.next()?)?;
        let third = bytes.next()?;
        let fourth = bytes.next()?;
        out.push((a << 2) | (b >> 4));
        if third == b'=' {
            if fourth != b'=' || b & 15 != 0 || bytes.next().is_some() {
                return None;
            }
            break;
        }
        let c = value(third)?;
        out.push((b << 4) | (c >> 2));
        if fourth == b'=' {
            if c & 3 != 0 || bytes.next().is_some() {
                return None;
            }
            break;
        }
        out.push((c << 6) | value(fourth)?);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc4648() {
        for (raw, encoded) in [
            ("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="), ("fooba", "Zm9vYmE="), ("foobar", "Zm9vYmFy"),
        ] {
            assert!(encode(raw.as_bytes()) == encoded);
            assert!(decode(encoded) == Some(raw.as_bytes().to_vec()));
        }
        assert!(decode("+///") == Some(vec![251, 255, 255]));
    }

    #[test]
    fn rejects_noncanonical_input() {
        for bad in ["Z", "Zg", "Zg=", "Zg===", "Zh==", "Zm9=", "Zg=A", "AA==AA==", "====", " AA=", "_-//"] {
            assert!(decode(bad).is_none());
        }
    }
}
