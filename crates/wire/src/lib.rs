//! The PostgreSQL frontend/backend protocol, version 3: the messages that Krait handles so far.
//!
//! Every decoder here takes untrusted bytes from the network, so none of them may panic.

/// The protocol version that a `StartupMessage` asks for, 3.0.
pub const PROTOCOL_3_0: u32 = 196608;
/// The code of an `SSLRequest`, which takes the place of a version.
pub const SSL_REQUEST: u32 = 80877103;
/// The code of a `GSSENCRequest`.
pub const GSSENC_REQUEST: u32 = 80877104;
/// The code of a `CancelRequest`.
pub const CANCEL_REQUEST: u32 = 80877102;

/// The longest startup packet accepted, in bytes, counting its length field, as in PostgreSQL.
pub const MAX_STARTUP_LENGTH: u32 = 10000;

/// What the first packet of a connection asks for.
#[derive(Debug, PartialEq)]
pub enum Startup {
    /// A `StartupMessage` for protocol 3.0.
    Protocol3,
    /// An `SSLRequest`, answered with `N` while Krait has no TLS.
    SslRequest,
    /// A `GSSENCRequest`, answered with `N` too.
    GssEncRequest,
    /// A `CancelRequest`.
    Cancel,
    /// Any other version, such as protocol 2.0.
    Unsupported(u32),
}

/// Reads a big-endian `u32` at the start of `bytes`, or `None` if there are fewer than four.
pub fn read_u32(bytes: &[u8]) -> Option<u32> {
    if bytes.len() < 4 {
        return None;
    }
    Some(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

/// The length of a startup packet whose first four bytes are `header`, counting those four.
///
/// `None` if it can't hold a version code or is longer than `MAX_STARTUP_LENGTH`.
pub fn startup_length(header: [u8; 4]) -> Option<u32> {
    let length = u32::from_be_bytes(header);
    if length < 8 || length > MAX_STARTUP_LENGTH {
        return None;
    }
    Some(length)
}

/// What a startup packet asks for, given its bytes after the length field.
pub fn classify(body: &[u8]) -> Option<Startup> {
    let code = read_u32(body)?;
    Some(match code {
        PROTOCOL_3_0 => Startup::Protocol3,
        SSL_REQUEST => Startup::SslRequest,
        GSSENC_REQUEST => Startup::GssEncRequest,
        CANCEL_REQUEST => Startup::Cancel,
        other => Startup::Unsupported(other),
    })
}

/// An `ErrorResponse` message with a severity, a SQLSTATE code and a message.
///
/// The fields must not contain a zero byte, which would end them early.
pub fn error_response(severity: &str, code: &str, message: &str) -> Vec<u8> {
    let mut fields: Vec<u8> = Vec::new();
    push_field(&mut fields, b'S', severity);
    push_field(&mut fields, b'V', severity);
    push_field(&mut fields, b'C', code);
    push_field(&mut fields, b'M', message);
    fields.push(0);

    let mut message_bytes: Vec<u8> = Vec::new();
    message_bytes.push(b'E');
    let length = (fields.len() + 4) as u32;
    message_bytes.extend_from_slice(&length.to_be_bytes());
    message_bytes.extend_from_slice(&fields);
    message_bytes
}

fn push_field(out: &mut Vec<u8>, kind: u8, value: &str) {
    out.push(kind);
    out.extend_from_slice(value.as_bytes());
    out.push(0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_big_endian() {
        assert!(read_u32(&[0, 3, 0, 0]) == Some(PROTOCOL_3_0));
        assert!(read_u32(&[1, 2, 3]) == None);
    }

    #[test]
    fn bounds_startup_length() {
        assert!(startup_length([0, 0, 0, 7]) == None);
        assert!(startup_length([0, 0, 0, 8]) == Some(8));
        assert!(startup_length([0, 0, 0x27, 0x10]) == Some(10000));
        assert!(startup_length([0, 0, 0x27, 0x11]) == None);
        assert!(startup_length([0xff, 0xff, 0xff, 0xff]) == None);
    }

    #[test]
    fn classifies_requests() {
        assert!(classify(&[0, 3, 0, 0, b'u', 0]) == Some(Startup::Protocol3));
        assert!(classify(&[0x04, 0xd2, 0x16, 0x2f]) == Some(Startup::SslRequest));
        assert!(classify(&[0x04, 0xd2, 0x16, 0x30]) == Some(Startup::GssEncRequest));
        assert!(classify(&[0x04, 0xd2, 0x16, 0x2e, 0, 0, 0, 1]) == Some(Startup::Cancel));
        assert!(classify(&[0, 2, 0, 0]) == Some(Startup::Unsupported(131072)));
        assert!(classify(&[0, 3]) == None);
    }

    #[test]
    fn encodes_error_response() {
        let bytes = error_response("FATAL", "0A000", "no");
        // 26 bytes of fields and their terminator, plus the 4 of the length itself.
        let expected: &[u8] = b"E\x00\x00\x00\x1eSFATAL\x00VFATAL\x00C0A000\x00Mno\x00\x00";
        assert!(bytes.as_slice() == expected);
    }
}
