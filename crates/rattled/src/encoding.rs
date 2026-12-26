//! The `client_encoding` border. The engine only sees UTF8: what a LATIN1
//! client sends is converted as it arrives, and what it is sent as it leaves.
//! SQL_ASCII converts nothing, and UTF8 input is checked where it is decoded.
use crate::SqlError;
use engine::encoding::{self, Encoding};

/// Arrays, records and their members nest at most this deep.
const DEPTH: usize = 8;
/// Types whose binary form is their text, maybe after a version byte.
const TEXTUAL: [u32;9] = [19, 25, 114, 705, 1042, 1043, 2275, 3802, 4072];
/// Arrays of those, and of records.
const ARRAYS: [u32;10] = [143, 199, 1003, 1009, 1014, 1015, 1263, 2287, 3807, 4073];

/// Whether the session's client speaks LATIN1.
pub fn latin1(settings: &engine::Settings) -> bool {
    settings.value("client_encoding") == Some("LATIN1")
}

/// A value bound for the server.
fn decode(bytes: &[u8]) -> Result<Vec<u8>, SqlError> {
    if let Some(at) = bytes.iter().position(|&b| b == 0) {
        return Err(encoding::invalid(Encoding::Latin1, bytes.get(at..).unwrap_or(&[])));
    }
    Ok(encoding::latin1_to_utf8(bytes))
}

/// A value bound for the client. What isn't UTF8 text, such as the bytes that
/// an earlier conversion made, goes as it is.
pub fn encode(bytes: &[u8]) -> Result<Vec<u8>, SqlError> {
    match std::str::from_utf8(bytes) {
        Ok(text) => encoding::utf8_to_latin1(text),
        Err(_) => Ok(bytes.to_vec()),
    }
}

pub fn int(bytes: &[u8], at: usize) -> Option<i32> {
    let field: [u8;4] = bytes.get(at..at.checked_add(4)?)?.try_into().ok()?;
    Some(i32::from_be_bytes(field))
}

/// Appends the member whose length is at `at`, converted; gives where the next
/// one starts, or `None` if the bytes aren't laid out as expected.
fn member(out: &mut Vec<u8>, oid: u32, bytes: &[u8], at: usize, send: bool, depth: usize) -> Result<Option<usize>, SqlError> {
    let Some(length) = int(bytes, at) else { return Ok(None) };
    let start = at.saturating_add(4);
    if length == -1 {
        out.extend_from_slice(&length.to_be_bytes());
        return Ok(Some(start));
    }
    let Some(end) = usize::try_from(length).ok().and_then(|n| start.checked_add(n)) else { return Ok(None) };
    let Some(value) = bytes.get(start..end) else { return Ok(None) };
    // A member of a user type is taken for an enum label.
    let size = if oid >= 16384 { 4 } else { 0 };
    let converted = binary(oid, size, value, send, depth.saturating_add(1))?;
    out.extend_from_slice(&i32::try_from(converted.len()).unwrap_or(i32::MAX).to_be_bytes());
    out.extend_from_slice(&converted);
    Ok(Some(end))
}

/// The array or record `bytes` with its text members converted, or `None` if
/// it isn't laid out as one.
fn container(array: bool, bytes: &[u8], send: bool, depth: usize) -> Result<Option<Vec<u8>>, SqlError> {
    let mut out = Vec::new();
    let mut at;
    let mut count = 0usize;
    let mut element = 0u32;
    if array {
        let (Some(dimensions), Some(oid)) = (int(bytes, 0), int(bytes, 8)) else { return Ok(None) };
        let Some(header) = usize::try_from(dimensions).ok().filter(|&n| n <= 6).map(|n| 12 + n * 8) else { return Ok(None) };
        element = oid as u32;
        if dimensions > 0 { count = 1; }
        for i in 0..usize::try_from(dimensions).unwrap_or(0) {
            let length = int(bytes, 12 + i * 8).and_then(|n| usize::try_from(n).ok());
            let Some(total) = length.and_then(|n| count.checked_mul(n)) else { return Ok(None) };
            count = total;
        }
        let Some(head) = bytes.get(..header) else { return Ok(None) };
        out.extend_from_slice(head);
        at = header;
    } else {
        let Some(fields) = int(bytes, 0).and_then(|n| usize::try_from(n).ok()) else { return Ok(None) };
        count = fields;
        out.extend_from_slice(bytes.get(..4).unwrap_or(&[]));
        at = 4;
    }
    for _ in 0..count {
        let oid = if array { element } else {
            let Some(oid) = int(bytes, at) else { return Ok(None) };
            out.extend_from_slice(&oid.to_be_bytes());
            at = at.saturating_add(4);
            oid as u32
        };
        let Some(next) = member(&mut out, oid, bytes, at, send, depth)? else { return Ok(None) };
        at = next;
    }
    Ok(if at == bytes.len() { Some(out) } else { None })
}

/// A value in binary format, converted toward the client if `send`. `size` is
/// the type's `typlen`, which tells a user's enum (4) from a composite (-1).
fn binary(oid: u32, size: i16, bytes: &[u8], send: bool, depth: usize) -> Result<Vec<u8>, SqlError> {
    let convert = |b: &[u8]| if send { encode(b) } else { decode(b) };
    // An xml value declares the encoding that it is in.
    if oid == 142 {
        return match std::str::from_utf8(bytes) {
            Ok(text) if send => encode(types::labelled_xml(text, "LATIN1").as_bytes()),
            _ => Ok(bytes.to_vec()),
        };
    }
    if TEXTUAL.contains(&oid) || (oid >= 16384 && size == 4) { return convert(bytes); }
    let array = ARRAYS.contains(&oid);
    if depth < DEPTH && (array || oid == 2249 || (oid >= 16384 && size == -1)) {
        if let Some(converted) = container(array, bytes, send, depth)? { return Ok(converted); }
    }
    Ok(bytes.to_vec())
}

/// A bound parameter of type `oid`, as UTF8.
pub fn parameter(oid: u32, format: i16, bytes: &[u8]) -> Result<Vec<u8>, SqlError> {
    match format {
        0 => decode(bytes),
        1 => binary(oid, 0, bytes, false, 0),
        _ => Ok(bytes.to_vec()),
    }
}

/// A result value of type `oid`, in LATIN1. All text formats are text.
pub fn value(oid: u32, size: i16, format: i16, bytes: &[u8]) -> Result<Vec<u8>, SqlError> {
    if format == 1 { binary(oid, size, bytes, true, 0) } else { encode(bytes) }
}

/// Appends the zero-terminated string at the start of `bytes`, converted, and
/// gives what follows it.
fn string<'a>(out: &mut Vec<u8>, bytes: &'a [u8], send: bool) -> Result<&'a [u8], SqlError> {
    let Some(nul) = bytes.iter().position(|&b| b == 0) else { return Ok(bytes) };
    let text = bytes.get(..nul).unwrap_or(&[]);
    let converted = if send { encode(text)? } else { encoding::latin1_to_utf8(text) };
    out.extend_from_slice(&converted);
    out.push(0);
    Ok(bytes.get(nul.saturating_add(1)..).unwrap_or(&[]))
}

/// A frontend message body with its strings in UTF8. Parameter values wait
/// until their types are known.
pub fn request(tag: u8, body: Vec<u8>) -> Vec<u8> {
    let strings = match tag {
        b'Q' | b'd' | b'f' => return encoding::latin1_to_utf8(&body),
        b'P' | b'B' => 2,
        b'D' | b'C' | b'E' => 1,
        _ => return body,
    };
    let mut out = Vec::with_capacity(body.len());
    let mut rest = body.as_slice();
    if matches!(tag, b'D' | b'C') {
        if let Some((&kind, after)) = rest.split_first() {
            out.push(kind);
            rest = after;
        }
    }
    for _ in 0..strings {
        rest = match string(&mut out, rest, false) {
            Ok(rest) => rest,
            Err(_) => return body,
        };
    }
    out.extend_from_slice(rest);
    out
}

/// One backend message with its strings in LATIN1. Rows and COPY data are
/// converted before they are framed, and other messages have no text.
fn message(tag: u8, body: &[u8]) -> Result<Vec<u8>, SqlError> {
    let mut out = Vec::with_capacity(body.len());
    let mut rest = body;
    match tag {
        b'T' => {
            out.extend_from_slice(rest.get(..2).unwrap_or(&[]));
            rest = rest.get(2..).unwrap_or(&[]);
            while !rest.is_empty() {
                rest = string(&mut out, rest, true)?;
                out.extend_from_slice(rest.get(..18).unwrap_or(&[]));
                rest = rest.get(18..).unwrap_or(&[]);
            }
        }
        b'E' | b'N' => {
            while let Some((&code, after)) = rest.split_first() {
                out.push(code);
                rest = after;
                if code != 0 { rest = string(&mut out, rest, true)?; }
            }
        }
        b'S' => {
            rest = string(&mut out, rest, true)?;
            string(&mut out, rest, true)?;
        }
        b'A' => {
            out.extend_from_slice(rest.get(..4).unwrap_or(&[]));
            rest = string(&mut out, rest.get(4..).unwrap_or(&[]), true)?;
            string(&mut out, rest, true)?;
        }
        _ => out.extend_from_slice(rest),
    }
    Ok(out)
}

/// How much of the output buffer the client can already read.
#[derive(Default)]
pub struct Border {
    sealed: usize,
}

impl Border {
    /// What `out` holds needs no conversion: it was converted as it was built,
    /// or it is what a flush left over.
    pub fn done(&mut self, out: &[u8]) {
        self.sealed = out.len();
    }

    /// Converts the messages appended since the last call. A message with a
    /// character that LATIN1 lacks is dropped with all after it, and the error
    /// is for the client instead.
    pub fn seal(&mut self, out: &mut Vec<u8>, latin1: bool) -> Result<(), SqlError> {
        let from = self.sealed.min(out.len());
        self.sealed = out.len();
        if !latin1 || from >= out.len() { return Ok(()); }
        let tail = out.split_off(from);
        let mut rest = tail.as_slice();
        while let Some((&tag, after)) = rest.split_first() {
            let length = int(after, 0).and_then(|n| usize::try_from(n).ok());
            let Some(body) = length.and_then(|n| after.get(4..n)) else { break };
            let converted = match message(tag, body) {
                Ok(converted) => converted,
                Err(error) => {
                    self.sealed = out.len();
                    return Err(error);
                }
            };
            out.push(tag);
            out.extend_from_slice(&u32::try_from(converted.len().saturating_add(4)).unwrap_or(u32::MAX).to_be_bytes());
            out.extend_from_slice(&converted);
            rest = after.get(body.len().saturating_add(4)..).unwrap_or(&[]);
        }
        out.extend_from_slice(rest);
        self.sealed = out.len();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_request_strings_only() {
        assert!(request(b'P', b"\xe9\0\xe9\0\x00\x01\xe9".to_vec()) == b"\xc3\xa9\0\xc3\xa9\0\x00\x01\xe9");
        assert!(request(b'D', b"S\xe9\0".to_vec()) == b"S\xc3\xa9\0");
    }

    #[test]
    fn seals_messages_and_stops_at_the_untranslatable() {
        let mut out = b"S\x00\x00\x00\x09a\0\xc3\xa9\0".to_vec();
        let mut border = Border::default();
        assert!(border.seal(&mut out, true).is_ok());
        assert!(out == b"S\x00\x00\x00\x08a\0\xe9\0");
        out.extend_from_slice(b"S\x00\x00\x00\x0ab\0\xe2\x82\xac\0");
        assert!(border.seal(&mut out, true).is_err());
        assert!(out == b"S\x00\x00\x00\x08a\0\xe9\0");
    }

    #[test]
    fn converts_text_array_members() {
        let array = b"\0\0\0\x01\0\0\0\0\0\0\0\x19\0\0\0\x01\0\0\0\x01\0\0\0\x01\xe9";
        let decoded = parameter(1009, 1, array);
        assert!(decoded.is_ok_and(|v| v.ends_with(b"\0\0\0\x02\xc3\xa9")));
    }
}
