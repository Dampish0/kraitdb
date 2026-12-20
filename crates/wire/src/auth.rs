//! Authentication frames. The frontend uses the same tag for three different bodies.

use super::{begin, end, read_u32, split_cstring, utf8, WireError};

/// Limit the body before allocating it, including for the two SASL responses.
pub const MAX_PASSWORD_LENGTH: usize = 1000;

pub fn response_length(header: [u8; 5]) -> Result<usize, WireError> {
    let (tag, len) = super::message_header(header)?;
    if tag != b'p' {
        return Err(WireError::protocol("expected password response"));
    }
    if len > MAX_PASSWORD_LENGTH {
        return Err(WireError::protocol("invalid message length"));
    }
    Ok(len)
}

/// A PasswordMessage contains exactly one C string. Preserve raw password bytes.
pub fn password(body: &[u8]) -> Result<&[u8], WireError> {
    match split_cstring(body) {
        Some((password, rest)) if rest.is_empty() => Ok(password),
        _ => Err(WireError::protocol("invalid password packet size")),
    }
}

/// A signed length of -1 means the initial response was omitted.
pub fn sasl_initial(body: &[u8]) -> Result<Option<String>, WireError> {
    initial(body,false).map(|(_,text)| text)
}

pub fn initial(body: &[u8], allow_plus: bool) -> Result<(bool,Option<String>), WireError> {
    let invalid = || WireError::protocol("invalid SASLInitialResponse message");
    let (mechanism, rest) = split_cstring(body).ok_or_else(invalid)?;
    let plus = allow_plus && mechanism == b"SCRAM-SHA-256-PLUS";
    if !plus && mechanism != b"SCRAM-SHA-256" {
        return Err(WireError::protocol("client selected an invalid SASL authentication mechanism"));
    }
    let size = read_u32(rest).ok_or_else(invalid)?;
    let data = rest.get(4..).ok_or_else(invalid)?;
    if size == u32::MAX && data.is_empty() {
        return Ok((plus,None));
    }
    if size as usize != data.len() {
        return Err(invalid());
    }
    Ok((plus,Some(sasl_response(data)?)))
}

/// SASLResponse has no NUL terminator and no inner length.
pub fn sasl_response(body: &[u8]) -> Result<String, WireError> {
    if !body.is_empty() && !body.contains(&0) {
        if let Some(text) = utf8(body) {
            return Ok(text);
        }
    }
    Err(WireError::protocol("malformed SCRAM message"))
}

pub enum Request<'a> {
    Cleartext,
    Md5([u8; 4]),
    Sasl,
    SaslPlus,
    Continue(&'a str),
    Final(&'a str),
}

pub fn request(message: Request<'_>) -> Vec<u8> {
    let mut out = Vec::new();
    let start = begin(&mut out, b'R');
    let (code, payload): (u32, &[u8]) = match &message {
        Request::Cleartext => (3, b""),
        Request::Md5(salt) => (5, salt),
        Request::SaslPlus => (10, b"SCRAM-SHA-256-PLUS\0SCRAM-SHA-256\0\0"),
        Request::Sasl => (10, b"SCRAM-SHA-256\0\0"),
        Request::Continue(text) => (11, text.as_bytes()),
        Request::Final(text) => (12, text.as_bytes()),
    };
    out.extend_from_slice(&code.to_be_bytes());
    out.extend_from_slice(payload);
    end(&mut out, start);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_password_frames() {
        assert!(response_length([b'p', 0, 0, 3, 236]) == Ok(1000));
        for bad in [[b'p', 0, 0, 3, 237], [b'Q', 0, 0, 0, 4], [b'p', 0, 0, 0, 3], [b'p', 128, 0, 0, 0]] {
            assert!(response_length(bad).is_err());
        }
        assert!(password(b"pass\0").ok() == Some("pass".as_bytes()));
        assert!(password(b"").is_err());
        assert!(password(b"pass").is_err());
        assert!(password(b"pass\0x").is_err());
    }

    #[test]
    fn initial_and_final_responses() {
        let good = b"SCRAM-SHA-256\0\0\0\0\x03abc";
        assert!(sasl_initial(good) == Ok(Some("abc".to_string())));
        for n in 0..good.len() {
            if let Some(prefix) = good.get(..n) {
                assert!(sasl_initial(prefix).is_err());
            }
        }
        assert!(sasl_initial(b"SCRAM-SHA-256\0\xff\xff\xff\xff") == Ok(None));
        assert!(sasl_initial(b"SCRAM-SHA-256\0\xff\xff\xff\xffx").is_err());
        assert!(sasl_initial(b"SCRAM-SHA-256-PLUS\0\0\0\0\x01x").is_err());
        assert!(sasl_initial(b"SCRAM-SHA-256\0\0\0\0\x01xy").is_err());
        assert!(sasl_response(b"x\0").is_err());
        assert!(sasl_response(b"\xff").is_err());
        assert!(sasl_response(b"").is_err());
    }

    #[test]
    fn backend_requests() {
        assert!(request(Request::Cleartext) == b"R\0\0\0\x08\0\0\0\x03".to_vec());
        assert!(request(Request::Md5([1, 2, 3, 4])) == b"R\0\0\0\x0c\0\0\0\x05\x01\x02\x03\x04".to_vec());
        assert!(request(Request::Sasl) == b"R\0\0\0\x17\0\0\0\x0aSCRAM-SHA-256\0\0".to_vec());
        assert!(request(Request::Continue("x")) == b"R\0\0\0\x09\0\0\0\x0bx".to_vec());
        assert!(request(Request::Final("v=")) == b"R\0\0\0\x0a\0\0\0\x0cv=".to_vec());
    }
}
