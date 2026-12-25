//! The character set encodings that rattleDB converts: the server is UTF8, and
//! a client may also speak LATIN1 or SQL_ASCII, whose bytes pass unconverted.
use sqlbase::SqlError;

/// A supported encoding.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Encoding { SqlAscii, Utf8, Latin1 }

impl Encoding {
    /// PostgreSQL's spellings: case and punctuation don't matter.
    pub fn parse(name: &str) -> Option<Encoding> {
        let clean: String = name.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_lowercase()).collect();
        match clean.as_str() {
            "utf8" | "unicode" => Some(Encoding::Utf8),
            "latin1" | "iso88591" => Some(Encoding::Latin1),
            "sqlascii" => Some(Encoding::SqlAscii),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self { Encoding::SqlAscii => "SQL_ASCII", Encoding::Utf8 => "UTF8", Encoding::Latin1 => "LATIN1" }
    }

    /// `pg_char_to_encoding`'s number.
    pub fn code(self) -> i32 {
        match self { Encoding::SqlAscii => 0, Encoding::Utf8 => 6, Encoding::Latin1 => 8 }
    }
}

/// PostgreSQL's 22021 for the character that starts `bytes`.
pub fn invalid(encoding: Encoding, bytes: &[u8]) -> SqlError {
    let n = match (encoding, bytes.first().copied()) {
        (Encoding::Utf8, Some(0xc0..=0xdf)) => 2,
        (Encoding::Utf8, Some(0xe0..=0xef)) => 3,
        (Encoding::Utf8, Some(0xf0..=0xf7)) => 4,
        _ => 1,
    };
    let mut message = format!("invalid byte sequence for encoding \"{}\":", encoding.name());
    for &byte in bytes.iter().take(n) {
        if byte == 0 && !message.ends_with(':') { break; }
        message.push_str(&format!(" 0x{:02x}", byte));
    }
    SqlError::new("22021", message)
}

/// `bytes` as UTF8 text without zero bytes.
pub fn utf8(bytes: &[u8]) -> Result<&str, SqlError> {
    let nul = bytes.iter().position(|&b| b == 0);
    let at = match std::str::from_utf8(bytes) {
        Ok(text) => match nul { None => return Ok(text), Some(at) => at },
        Err(e) => nul.map_or(e.valid_up_to(), |at| at.min(e.valid_up_to())),
    };
    Err(invalid(Encoding::Utf8, bytes.get(at..).unwrap_or(&[])))
}

/// LATIN1 is the first 256 code points, so every byte has a character. Zero
/// bytes are kept: the protocol uses them to end strings.
pub fn latin1_to_utf8(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    for &byte in bytes {
        if byte < 0x80 {
            out.push(byte);
        } else {
            out.push(0xc0 | (byte >> 6));
            out.push(0x80 | (byte & 0x3f));
        }
    }
    out
}

/// UTF8 text in LATIN1, or 22P05 for the first character that has no place there.
pub fn utf8_to_latin1(text: &str) -> Result<Vec<u8>, SqlError> {
    let mut out = Vec::with_capacity(text.len());
    for c in text.chars() {
        match u8::try_from(u32::from(c)) {
            Ok(byte) => out.push(byte),
            Err(_) => {
                let mut buffer = [0u8; 4];
                let mut sequence = String::new();
                for &byte in c.encode_utf8(&mut buffer).as_bytes() { sequence.push_str(&format!(" 0x{:02x}", byte)); }
                return Err(SqlError::new("22P05", format!(
                    "character with byte sequence{} in encoding \"UTF8\" has no equivalent in encoding \"LATIN1\"", sequence)));
            }
        }
    }
    Ok(out)
}

/// `bytes`, which are in `from`, rewritten in `to`, as `convert` does.
pub fn convert(bytes: &[u8], from: Encoding, to: Encoding) -> Result<Vec<u8>, SqlError> {
    if from == Encoding::Latin1 {
        if let Some(at) = bytes.iter().position(|&b| b == 0) {
            return Err(invalid(from, bytes.get(at..).unwrap_or(&[])));
        }
        return Ok(if to == Encoding::Utf8 { latin1_to_utf8(bytes) } else { bytes.to_vec() });
    }
    // SQL_ASCII declares nothing, so the other side says what the bytes must be.
    if from == Encoding::SqlAscii {
        if let Some(at) = bytes.iter().position(|&b| b == 0) {
            return Err(invalid(from, bytes.get(at..).unwrap_or(&[])));
        }
        if to == Encoding::Utf8 { utf8(bytes)?; }
        return Ok(bytes.to_vec());
    }
    let text = utf8(bytes)?;
    if to == Encoding::Latin1 { utf8_to_latin1(text) } else { Ok(bytes.to_vec()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_latin1_both_ways() {
        assert!(Encoding::parse("ISO_8859-1") == Some(Encoding::Latin1));
        assert!(Encoding::parse("latin2").is_none());
        assert!(latin1_to_utf8(b"a\xe9\xff") == "a\u{e9}\u{ff}".as_bytes());
        assert!(utf8_to_latin1("a\u{e9}").is_ok_and(|b| b == b"a\xe9"));
        assert!(utf8_to_latin1("\u{20ac}").is_err_and(|e| e.code == "22P05"));
        assert!(utf8(b"a\x00").is_err());
    }
}
