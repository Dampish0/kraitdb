//! The PostgreSQL frontend/backend protocol, version 3: the messages that rattleDB handles so far.
//!
//! Every decoder here takes untrusted bytes from the network, so none of them may panic.

pub mod auth;
mod extended;
pub use extended::*;
pub mod binary;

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
    /// An `SSLRequest`, answered according to server policy.
    SslRequest,
    /// A `GSSENCRequest`, answered with `N`.
    GssEncRequest,
    /// A `CancelRequest`.
    Cancel,
    /// Any other version, such as protocol 2.0.
    Unsupported(u32),
}

/// Reads a big-endian `u32` at the start of `bytes`, or `None` if there are fewer than four.
pub fn read_u32(bytes: &[u8]) -> Option<u32> {
    Some(u32::from_be_bytes([*bytes.first()?, *bytes.get(1)?, *bytes.get(2)?, *bytes.get(3)?]))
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

// ---------------------------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------------------------

/// SQLSTATE `08P01`, protocol_violation.
const PROTOCOL_VIOLATION: &str = "08P01";
/// SQLSTATE `22021`, character_not_in_repertoire.
const CHARACTER_NOT_IN_REPERTOIRE: &str = "22021";
/// SQLSTATE `28000`, invalid_authorization_specification.
const INVALID_AUTHORIZATION_SPECIFICATION: &str = "28000";
/// `syntax_error`, for a malformed `options` startup parameter.
const SYNTAX_ERROR: &str = "42601";

/// PostgreSQL's message for bytes that aren't valid UTF-8.
const INVALID_UTF8: &str = "invalid byte sequence for encoding \"UTF8\"";

/// Why a client's bytes can't be decoded: a SQLSTATE (normally `08P01`) and a message.
#[derive(Debug, Clone, PartialEq)]
pub struct WireError {
    pub code: &'static str,
    pub message: String,
}

impl WireError {
    fn new(code: &'static str, message: &str) -> WireError {
        WireError { code, message: message.to_string() }
    }

    fn protocol(message: &str) -> WireError {
        WireError::new(PROTOCOL_VIOLATION, message)
    }
}

// ---------------------------------------------------------------------------------------------
// Decoding
// ---------------------------------------------------------------------------------------------

/// The longest regular message accepted, in bytes, counting its length field: 1 GiB, as in PostgreSQL.
pub const MAX_MESSAGE_LENGTH: u32 = 1 << 30;

/// Splits a regular frontend message header: a tag byte and a big-endian length that counts itself.
///
/// Gives the tag and the number of body bytes that follow, or an error if the length is below 4
/// or above `MAX_MESSAGE_LENGTH`.
pub fn message_header(header: [u8; 5]) -> Result<(u8, usize), WireError> {
    let [tag, b0, b1, b2, b3] = header;
    let length = u32::from_be_bytes([b0, b1, b2, b3]);
    if length < 4 || length > MAX_MESSAGE_LENGTH {
        return Err(WireError::protocol("invalid message length"));
    }
    match length.checked_sub(4) {
        Some(body_length) => Ok((tag, body_length as usize)),
        None => Err(WireError::protocol("invalid message length")),
    }
}

/// Splits `bytes` at its first zero byte into the string before it and the bytes after it.
fn split_cstring(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
    let nul = bytes.iter().position(|b| *b == 0)?;
    let string = bytes.get(..nul)?;
    let rest = bytes.get(nul.checked_add(1)?..)?;
    Some((string, rest))
}

/// The bytes as a `String`, or `None` if they aren't valid UTF-8.
fn utf8(bytes: &[u8]) -> Option<String> {
    String::from_utf8(bytes.to_vec()).ok()
}

/// The parameters of a `StartupMessage`: (name, value) pairs in the order the client sent them.
///
/// `body` is the packet after its length field, starting with the 4-byte protocol version, as
/// `classify` takes it. The parameters are pairs of zero-terminated strings, ended by an empty name.
/// A `user` parameter with a non-empty value is required.
pub fn startup_params(body: &[u8]) -> Result<Vec<(String, String)>, WireError> {
    let mut rest = match body.get(4..) {
        Some(rest) => rest,
        None => return Err(WireError::protocol("invalid startup packet layout")),
    };
    let missing_terminator = "invalid startup packet layout: expected terminator as last byte";
    let mut params: Vec<(String, String)> = Vec::new();
    loop {
        let (name, after_name) = match split_cstring(rest) {
            Some(split) => split,
            None => return Err(WireError::protocol(missing_terminator)),
        };
        if name.is_empty() {
            if !after_name.is_empty() {
                return Err(WireError::protocol(missing_terminator));
            }
            break;
        }
        let (value, after_value) = match split_cstring(after_name) {
            Some(split) => split,
            None => return Err(WireError::protocol(missing_terminator)),
        };
        let (name, value) = match (utf8(name), utf8(value)) {
            (Some(name), Some(value)) => (name, value),
            _ => return Err(WireError::new(CHARACTER_NOT_IN_REPERTOIRE, INVALID_UTF8)),
        };
        params.push((name, value));
        rest = after_value;
    }
    // The last occurrence wins in the session, including for a repeated user parameter.
    let has_user = params.iter().rev().find(|(name, _)| name == "user")
        .map(|(_, value)| !value.is_empty()).unwrap_or(false);
    if !has_user {
        return Err(WireError::new(INVALID_AUTHORIZATION_SPECIFICATION, "no user name specified in startup packet"));
    }
    Ok(params)
}

/// Reads the `options` startup parameter, which libpq fills from PGOPTIONS, as setting names and
/// values in order. Words end at white space unless a backslash precedes it. PostgreSQL's
/// `-c name=value` and `--name=value` are accepted; its other server switches are refused.
pub fn startup_options(text: &str) -> Result<Vec<(String, String)>, WireError> {
    let mut words: Vec<String> = Vec::new();
    let mut word: Option<String> = None;
    let mut escaped = false;
    for c in text.chars() {
        if !escaped && c == '\\' {
            escaped = true;
        } else if !escaped && matches!(c, ' ' | '\t' | '\n' | '\r' | '\u{b}' | '\u{c}') {
            words.extend(word.take());
        } else {
            word.get_or_insert_with(String::new).push(c);
            escaped = false;
        }
    }
    words.extend(word);
    let mut settings = Vec::new();
    let mut words = words.into_iter();
    while let Some(word) = words.next() {
        let refused = || WireError::new(SYNTAX_ERROR, &format!("invalid command-line argument for server process: {}", word));
        let (switch, setting) = if let Some(long) = word.strip_prefix("--") {
            ("--", long.to_string())
        } else if let Some(short) = word.strip_prefix("-c") {
            ("-c ", if short.is_empty() { words.next().ok_or_else(refused)? } else { short.to_string() })
        } else {
            return Err(refused());
        };
        match setting.split_once('=') {
            Some((name, value)) => settings.push((name.replace('-', "_"), value.to_string())),
            None if setting.is_empty() => return Err(refused()),
            None => return Err(WireError::new(SYNTAX_ERROR, &format!("{}{} requires a value", switch, setting))),
        }
    }
    Ok(settings)
}

/// A frontend message after startup.
#[derive(Debug, Clone, PartialEq)]
pub enum Frontend {
    /// `Q`: a simple query, one or more statements.
    Query(String),
    /// `X`: the client is closing the connection.
    Terminate,
    /// `S`: the end of an extended-protocol batch.
    Sync,
    /// `H`: a request to flush output.
    Flush,
    Parse(String, String, Vec<u32>),
    Bind(Binding),
    Describe(bool, String),
    Execute(String, i32),
    Close(bool, String),
    CopyData(Vec<u8>),
    CopyDone,
    CopyFail(String),
    FunctionCall(FunctionCall),
    /// Any other tag.
    Unknown(u8),
}

/// Decodes the body of a frontend message with the given tag.
///
/// A query that isn't valid UTF-8 gives `22021`. A malformed body gives `08P01`.
pub fn decode(tag: u8, body: &[u8]) -> Result<Frontend, WireError> {
    match tag {
        b'Q' => {
            let (text, rest) = match split_cstring(body) {
                Some(split) => split,
                None => return Err(WireError::protocol("invalid string in message")),
            };
            if !rest.is_empty() {
                return Err(WireError::protocol("invalid message format"));
            }
            match utf8(text) {
                Some(query) => Ok(Frontend::Query(query)),
                None => Err(WireError::new(CHARACTER_NOT_IN_REPERTOIRE, INVALID_UTF8)),
            }
        }
        // PostgreSQL doesn't look at the body of a Terminate.
        b'X' => Ok(Frontend::Terminate),
        b'S' | b'H' => {
            if !body.is_empty() {
                return Err(WireError::protocol("invalid message format"));
            }
            Ok(if tag == b'S' { Frontend::Sync } else { Frontend::Flush })
        }
        b'P' | b'B' | b'E' | b'D' | b'C' | b'd' | b'c' | b'f' | b'F' => extended::parse(tag, body),
        other => Ok(Frontend::Unknown(other)),
    }
}

// ---------------------------------------------------------------------------------------------
// Encoding
// ---------------------------------------------------------------------------------------------

/// Starts a backend message: writes its tag and a placeholder length, and gives where the length is.
fn begin(out: &mut Vec<u8>, tag: u8) -> usize {
    out.push(tag);
    let start = out.len();
    out.extend_from_slice(&[0, 0, 0, 0]);
    start
}

/// Ends the message that `begin` started at `start`, filling in its length.
///
/// A message longer than `i32::MAX` can't be framed; its length saturates rather than wrapping.
fn end(out: &mut Vec<u8>, start: usize) {
    let length = out.len().saturating_sub(start);
    let length = length.min(i32::MAX as usize) as u32;
    let bytes = length.to_be_bytes();
    for (slot, byte) in out.iter_mut().skip(start).zip(bytes.iter()) {
        *slot = *byte;
    }
}

/// Appends a zero-terminated string, leaving out any zero byte inside it.
fn put_cstr(out: &mut Vec<u8>, value: &str) {
    let bytes = value.as_bytes();
    if bytes.contains(&0) {
        for byte in bytes {
            if *byte != 0 {
                out.push(*byte);
            }
        }
    } else {
        out.extend_from_slice(bytes);
    }
    out.push(0);
}

/// A count as an `int16`, saturating.
fn count_i16(count: usize) -> i16 {
    count.min(i16::MAX as usize) as i16
}

/// A length as an `int32`, saturating.
fn length_i32(length: usize) -> i32 {
    length.min(i32::MAX as usize) as i32
}

/// Appends `AuthenticationOk`.
pub fn put_authentication_ok(out: &mut Vec<u8>) {
    let start = begin(out, b'R');
    out.extend_from_slice(&0i32.to_be_bytes());
    end(out, start);
}

/// Appends a `ParameterStatus` that reports a run-time parameter's value.
pub fn put_parameter_status(out: &mut Vec<u8>, name: &str, value: &str) {
    let start = begin(out, b'S');
    put_cstr(out, name);
    put_cstr(out, value);
    end(out, start);
}

/// Appends `NotificationResponse`: what a `NOTIFY` of backend `process_id` sent.
pub fn put_notification(out: &mut Vec<u8>, process_id: u32, channel: &str, payload: &str) {
    let start = begin(out, b'A');
    out.extend_from_slice(&process_id.to_be_bytes());
    put_cstr(out, channel);
    put_cstr(out, payload);
    end(out, start);
}

/// Appends `BackendKeyData`, the key that a `CancelRequest` must quote.
pub fn put_backend_key_data(out: &mut Vec<u8>, process_id: u32, secret: u32) {
    let start = begin(out, b'K');
    out.extend_from_slice(&process_id.to_be_bytes());
    out.extend_from_slice(&secret.to_be_bytes());
    end(out, start);
}

/// Appends `ReadyForQuery` with a transaction status: `b'I'` idle, `b'T'` in a transaction or
/// `b'E'` in a failed transaction.
pub fn put_ready_for_query(out: &mut Vec<u8>, status: u8) {
    let start = begin(out, b'Z');
    out.push(status);
    end(out, start);
}

/// A column of a result, as a `RowDescription` describes it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Field<'a> {
    pub name: &'a str,
    /// The OID of the table the column comes from, or 0.
    pub table_oid: u32,
    /// The column's number in that table, or 0.
    pub column: i16,
    pub type_oid: u32,
    /// `pg_type.typlen`: -1 for variable length.
    pub type_size: i16,
    /// `pg_attribute.atttypmod`: -1 for none.
    pub type_modifier: i32,
}

/// Appends a `RowDescription`. Every column is in text format.
pub fn put_row_description(out: &mut Vec<u8>, fields: &[Field]) {
    put_description(out, fields, &[]);
}

/// A single result format applies to every column.
pub fn put_description(out: &mut Vec<u8>, fields: &[Field], formats: &[i16]) {
    let start = begin(out, b'T');
    out.extend_from_slice(&count_i16(fields.len()).to_be_bytes());
    for (i, field) in fields.iter().enumerate() {
        put_cstr(out, field.name);
        out.extend_from_slice(&field.table_oid.to_be_bytes());
        out.extend_from_slice(&field.column.to_be_bytes());
        out.extend_from_slice(&field.type_oid.to_be_bytes());
        out.extend_from_slice(&field.type_size.to_be_bytes());
        out.extend_from_slice(&field.type_modifier.to_be_bytes());
        out.extend_from_slice(&format_at(formats, i).to_be_bytes());
    }
    end(out, start);
}

/// Appends a `DataRow` with the values' text forms. `None` is `NULL`.
pub fn put_data_row(out: &mut Vec<u8>, values: &[Option<&[u8]>]) {
    let start = begin(out, b'D');
    out.extend_from_slice(&count_i16(values.len()).to_be_bytes());
    for value in values {
        match value {
            Some(bytes) => {
                out.extend_from_slice(&length_i32(bytes.len()).to_be_bytes());
                out.extend_from_slice(bytes);
            }
            None => out.extend_from_slice(&(-1i32).to_be_bytes()),
        }
    }
    end(out, start);
}

/// Appends a `CommandComplete` with a command tag such as `SELECT 1` or `INSERT 0 1`.
pub fn put_command_complete(out: &mut Vec<u8>, tag: &str) {
    let start = begin(out, b'C');
    put_cstr(out, tag);
    end(out, start);
}

/// Appends an `EmptyQueryResponse`, the answer to a query with no statements.
pub fn put_empty_query_response(out: &mut Vec<u8>) {
    let start = begin(out, b'I');
    end(out, start);
}

/// The fields of an `ErrorResponse` or a `NoticeResponse`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Notice<'a> {
    /// `ERROR`, `FATAL`, `WARNING`, `NOTICE`...: written to both `S` and `V`.
    pub severity: &'a str,
    /// The SQLSTATE, `C`.
    pub code: &'a str,
    /// `M`.
    pub message: &'a str,
    /// `D`.
    pub detail: Option<&'a str>,
    /// `H`.
    pub hint: Option<&'a str>,
    /// `P`: a 1-based position in the query, in characters.
    pub position: Option<u32>,
    /// `s`, `t`, `c`, `d` and `n`.
    pub object: Objects<'a>,
}

/// The database objects that an error names. An empty one is not sent.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Objects<'a> {
    pub schema: &'a str,
    pub table: &'a str,
    pub column: &'a str,
    pub datatype: &'a str,
    pub constraint: &'a str,
    /// The server function that reports the error.
    pub routine: &'a str,
}

fn put_notice_fields(out: &mut Vec<u8>, tag: u8, notice: &Notice) {
    diagnostic(out, tag, notice, None);
}

pub fn diagnostic(out: &mut Vec<u8>, tag: u8, notice: &Notice, context: Option<&str>) {
    let start = begin(out, tag);
    push_field(out, b'S', notice.severity);
    push_field(out, b'V', notice.severity);
    push_field(out, b'C', notice.code);
    push_field(out, b'M', notice.message);
    if let Some(detail) = notice.detail {
        push_field(out, b'D', detail);
    }
    if let Some(hint) = notice.hint {
        push_field(out, b'H', hint);
    }
    if let Some(position) = notice.position {
        push_field(out, b'P', &position.to_string());
    }
    if let Some(line) = context { push_field(out, b'W', line); }
    let o = notice.object;
    for (tag, value) in [(b's', o.schema), (b't', o.table), (b'c', o.column), (b'd', o.datatype), (b'n', o.constraint), (b'R', o.routine)] {
        if !value.is_empty() { push_field(out, tag, value); }
    }
    out.push(0);
    end(out, start);
}

/// Appends an `ErrorResponse`.
pub fn put_error(out: &mut Vec<u8>, notice: &Notice) {
    put_notice_fields(out, b'E', notice);
}

/// Appends a `NoticeResponse`.
pub fn put_notice(out: &mut Vec<u8>, notice: &Notice) {
    put_notice_fields(out, b'N', notice);
}

/// An `ErrorResponse` message with a severity, a SQLSTATE code and a message.
///
/// A zero byte inside a field is left out.
pub fn error_response(severity: &str, code: &str, message: &str) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    let notice = Notice { severity, code, message, detail: None, hint: None, position: None, object: Objects::default() };
    put_error(&mut out, &notice);
    out
}

fn push_field(out: &mut Vec<u8>, kind: u8, value: &str) {
    out.push(kind);
    put_cstr(out, value);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The body of a startup packet: protocol 3.0, then `params`.
    fn startup(params: &[u8]) -> Vec<u8> {
        let mut body: Vec<u8> = vec![0, 3, 0, 0];
        body.extend_from_slice(params);
        body
    }

    fn pair(name: &str, value: &str) -> (String, String) {
        (name.to_string(), value.to_string())
    }

    /// Checks that `bytes` is one or more whole messages, each length counting itself, and gives
    /// their tags.
    fn tags(bytes: &[u8]) -> Vec<u8> {
        let mut found: Vec<u8> = Vec::new();
        let mut rest = bytes;
        while !rest.is_empty() {
            let header = match rest.get(..5) {
                Some(h) => [h[0], h[1], h[2], h[3], h[4]],
                None => panic!("truncated header"),
            };
            let (tag, body_length) = match message_header(header) {
                Ok(split) => split,
                Err(_) => panic!("bad length"),
            };
            found.push(tag);
            rest = match rest.get(5 + body_length..) {
                Some(r) => r,
                None => panic!("truncated body"),
            };
        }
        found
    }

    // --- Startup classification, as before ---------------------------------------------------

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

    #[test]
    fn error_response_strips_nul() {
        let bytes = error_response("FATAL", "0A000", "n\0o");
        let expected: &[u8] = b"E\x00\x00\x00\x1eSFATAL\x00VFATAL\x00C0A000\x00Mno\x00\x00";
        assert!(bytes.as_slice() == expected);
    }

    // --- Message headers ---------------------------------------------------------------------

    #[test]
    fn header_minimum_length() {
        assert!(message_header([b'X', 0, 0, 0, 4]) == Ok((b'X', 0)));
        assert!(message_header([b'Q', 0, 0, 0, 13]) == Ok((b'Q', 9)));
    }

    #[test]
    fn header_rejects_short_lengths() {
        for length in 0u8..4 {
            match message_header([b'Q', 0, 0, 0, length]) {
                Err(e) => {
                    assert!(e.code == "08P01");
                    assert!(e.message == "invalid message length");
                }
                Ok(_) => panic!("accepted a length below 4"),
            }
        }
    }

    #[test]
    fn header_maximum_length() {
        // Exactly 1 GiB is accepted.
        assert!(message_header([b'Q', 0x40, 0, 0, 0]) == Ok((b'Q', (1usize << 30) - 4)));
        // One more is not.
        match message_header([b'Q', 0x40, 0, 0, 1]) {
            Err(e) => assert!(e.code == "08P01"),
            Ok(_) => panic!("accepted more than 1 GiB"),
        }
        // Nor is anything with the high bit set (a negative int32 in PostgreSQL).
        assert!(message_header([b'Q', 0x80, 0, 0, 0]).is_err());
        assert!(message_header([0xff, 0xff, 0xff, 0xff, 0xff]).is_err());
        assert!(message_header([b'Q', 0x7f, 0xff, 0xff, 0xff]).is_err());
    }

    #[test]
    fn header_is_total() {
        // Every tag with a few lengths: nothing panics, and the tag comes back.
        for tag in 0u8..=255 {
            assert!(message_header([tag, 0, 0, 0, 5]) == Ok((tag, 1)));
            assert!(message_header([tag, 0, 0, 0, 3]).is_err());
            assert!(message_header([tag, 0xff, 0, 0, 0]).is_err());
        }
    }

    // --- Startup parameters ------------------------------------------------------------------

    #[test]
    fn parses_startup_params() {
        let body = startup(b"user\0alice\0database\0db\0application_name\0psql\0\0");
        let expected = vec![pair("user", "alice"), pair("database", "db"), pair("application_name", "psql")];
        assert!(startup_params(&body) == Ok(expected));
    }

    #[test]
    fn startup_params_keep_order_and_utf8() {
        let body = startup("application_name\0caf\u{e9}\0user\0\u{e9}lise\0\0".as_bytes());
        let expected = vec![pair("application_name", "caf\u{e9}"), pair("user", "\u{e9}lise")];
        assert!(startup_params(&body) == Ok(expected));
    }

    #[test]
    fn startup_params_allow_empty_values() {
        let body = startup(b"user\0bob\0options\0\0\0");
        assert!(startup_params(&body) == Ok(vec![pair("user", "bob"), pair("options", "")]));
    }

    #[test]
    fn startup_options_follow_postgresql_switches() {
        let text = "-c work_mem=8MB  -csearch_path=a,b\t--time-zone=UTC -c x=a\\ b\\\\c=d -c y=";
        let expected = vec![pair("work_mem", "8MB"), pair("search_path", "a,b"), pair("time_zone", "UTC"),
            pair("x", "a b\\c=d"), pair("y", "")];
        assert!(startup_options(text) == Ok(expected));
        assert!(startup_options("") == Ok(vec![]));
        assert!(startup_options(" \n") == Ok(vec![]));
        for (text, message) in [
            ("-c work_mem", "-c work_mem requires a value"),
            ("--foo", "--foo requires a value"),
            ("-x", "invalid command-line argument for server process: -x"),
            ("foo", "invalid command-line argument for server process: foo"),
            ("-c a=b -c", "invalid command-line argument for server process: -c"),
            ("--", "invalid command-line argument for server process: --"),
        ] {
            match startup_options(text) {
                Err(e) => {
                    assert!(e.code == "42601");
                    assert!(e.message == message);
                }
                Ok(_) => assert!(false),
            }
        }
    }

    #[test]
    fn startup_params_missing_terminator() {
        for params in [
            &b""[..],
            &b"user\0alice\0"[..],
            &b"user\0alice"[..],
            &b"user"[..],
            &b"user\0alice\0database\0db\0"[..],
        ] {
            match startup_params(&startup(params)) {
                Err(e) => {
                    assert!(e.code == "08P01");
                    assert!(e.message == "invalid startup packet layout: expected terminator as last byte");
                }
                Ok(_) => panic!("accepted a packet with no terminator"),
            }
        }
    }

    #[test]
    fn startup_params_odd_number_of_strings() {
        // A name with no value.
        match startup_params(&startup(b"user\0")) {
            Err(e) => assert!(e.code == "08P01"),
            Ok(_) => panic!("accepted a name with no value"),
        }
        // Three strings and a terminator: "x" takes the terminator as its value, and then there's none.
        match startup_params(&startup(b"user\0alice\0x\0\0")) {
            Err(e) => assert!(e.code == "08P01"),
            Ok(_) => panic!("accepted an odd number of strings"),
        }
    }

    #[test]
    fn startup_params_bytes_after_terminator() {
        match startup_params(&startup(b"user\0alice\0\0junk")) {
            Err(e) => assert!(e.code == "08P01"),
            Ok(_) => panic!("accepted bytes after the terminator"),
        }
        match startup_params(&startup(b"user\0alice\0\0\0")) {
            Err(e) => assert!(e.code == "08P01"),
            Ok(_) => panic!("accepted bytes after the terminator"),
        }
    }

    #[test]
    fn startup_params_missing_user() {
        for params in [&b"\0"[..], &b"database\0db\0\0"[..], &b"user\0\0\0"[..], &b"User\0bob\0\0"[..]] {
            match startup_params(&startup(params)) {
                Err(e) => {
                    assert!(e.code == "28000");
                    assert!(e.message == "no user name specified in startup packet");
                }
                Ok(_) => panic!("accepted a packet with no user"),
            }
        }
    }

    #[test]
    fn startup_params_invalid_utf8() {
        for params in [&b"user\0\xff\0\0"[..], &b"\xc3\0bob\0user\0bob\0\0"[..]] {
            match startup_params(&startup(params)) {
                Err(e) => {
                    assert!(e.code == "22021");
                    assert!(e.message == "invalid byte sequence for encoding \"UTF8\"");
                }
                Ok(_) => panic!("accepted invalid UTF-8"),
            }
        }
    }

    #[test]
    fn startup_params_short_body() {
        for body in [&b""[..], &b"\0"[..], &b"\0\x03\0"[..]] {
            match startup_params(body) {
                Err(e) => assert!(e.code == "08P01"),
                Ok(_) => panic!("accepted a body with no version"),
            }
        }
    }

    #[test]
    fn startup_params_every_prefix() {
        // Every truncation of a valid packet is an error, and none panics.
        let body = startup(b"user\0alice\0database\0db\0\0");
        for cut in 0..body.len() {
            let prefix = match body.get(..cut) {
                Some(p) => p,
                None => panic!("bad cut"),
            };
            assert!(startup_params(prefix).is_err());
        }
        assert!(startup_params(&body).is_ok());
    }

    // --- Frontend messages -------------------------------------------------------------------

    #[test]
    fn decodes_query() {
        assert!(decode(b'Q', b"select 1\0") == Ok(Frontend::Query("select 1".to_string())));
        assert!(decode(b'Q', b"\0") == Ok(Frontend::Query(String::new())));
        assert!(decode(b'Q', "select '\u{e9}'\0".as_bytes()) == Ok(Frontend::Query("select '\u{e9}'".to_string())));
    }

    #[test]
    fn query_without_nul() {
        for body in [&b"select 1"[..], &b""[..]] {
            match decode(b'Q', body) {
                Err(e) => {
                    assert!(e.code == "08P01");
                    assert!(e.message == "invalid string in message");
                }
                Ok(_) => panic!("accepted a query with no terminator"),
            }
        }
    }

    #[test]
    fn query_with_bytes_after_nul() {
        // Bytes after the terminator, and a zero byte inside the query, are the same thing.
        for body in [&b"select 1\0x"[..], &b"select\0 1\0"[..], &b"\0\0"[..], &b"select 1\0\0"[..]] {
            match decode(b'Q', body) {
                Err(e) => {
                    assert!(e.code == "08P01");
                    assert!(e.message == "invalid message format");
                }
                Ok(_) => panic!("accepted bytes after the terminator"),
            }
        }
    }

    #[test]
    fn query_invalid_utf8() {
        // A lone continuation byte, a truncated sequence, an overlong encoding and a surrogate.
        for body in [&b"\x80\0"[..], &b"select '\xc3'\0"[..], &b"\xc0\xaf\0"[..], &b"\xed\xa0\x80\0"[..]] {
            match decode(b'Q', body) {
                Err(e) => {
                    assert!(e.code == "22021");
                    assert!(e.message == "invalid byte sequence for encoding \"UTF8\"");
                }
                Ok(_) => panic!("accepted invalid UTF-8"),
            }
        }
    }

    #[test]
    fn decodes_control_messages() {
        assert!(decode(b'X', b"") == Ok(Frontend::Terminate));
        assert!(decode(b'X', b"ignored") == Ok(Frontend::Terminate));
        assert!(decode(b'S', b"") == Ok(Frontend::Sync));
        assert!(decode(b'H', b"") == Ok(Frontend::Flush));
    }

    #[test]
    fn sync_and_flush_reject_a_body() {
        for tag in [b'S', b'H'] {
            match decode(tag, b"x") {
                Err(e) => {
                    assert!(e.code == "08P01");
                    assert!(e.message == "invalid message format");
                }
                Ok(_) => panic!("accepted a body"),
            }
        }
    }

    #[test]
    fn decodes_unknown_messages() {
        for tag in [0u8, b'q', b'p', b'Z', 0xff] {
            assert!(decode(tag, b"") == Ok(Frontend::Unknown(tag)));
        }
    }

    #[test]
    fn decode_is_total() {
        let bodies: [&[u8]; 6] = [b"", b"\0", b"a", b"a\0", b"\xff\xfe\0", b"\0\0\0\0\0"];
        for tag in 0u8..=255 {
            for body in bodies {
                let _ = decode(tag, body);
            }
        }
    }

    // --- Backend messages --------------------------------------------------------------------

    #[test]
    fn encodes_authentication_ok() {
        let mut out = Vec::new();
        put_authentication_ok(&mut out);
        assert!(out.as_slice() == &b"R\x00\x00\x00\x08\x00\x00\x00\x00"[..]);
    }

    #[test]
    fn encodes_parameter_status() {
        let mut out = Vec::new();
        put_parameter_status(&mut out, "server_version", "17.0");
        // 15 + 5 bytes of strings, plus 4.
        assert!(out.as_slice() == &b"S\x00\x00\x00\x18server_version\x0017.0\x00"[..]);
    }

    #[test]
    fn encodes_parameter_status_empty_value() {
        let mut out = Vec::new();
        put_parameter_status(&mut out, "application_name", "");
        assert!(out.as_slice() == &b"S\x00\x00\x00\x16application_name\x00\x00"[..]);
    }

    #[test]
    fn encodes_backend_key_data() {
        let mut out = Vec::new();
        put_backend_key_data(&mut out, 1234, 0xdead_beef);
        assert!(out.as_slice() == &b"K\x00\x00\x00\x0c\x00\x00\x04\xd2\xde\xad\xbe\xef"[..]);
    }

    #[test]
    fn encodes_ready_for_query() {
        for status in [b'I', b'T', b'E'] {
            let mut out = Vec::new();
            put_ready_for_query(&mut out, status);
            assert!(out.as_slice() == &[b'Z', 0, 0, 0, 5, status][..]);
        }
    }

    #[test]
    fn encodes_row_description() {
        let fields = [
            Field { name: "id", table_oid: 16384, column: 1, type_oid: 23, type_size: 4, type_modifier: -1 },
            Field { name: "?column?", table_oid: 0, column: 0, type_oid: 25, type_size: -1, type_modifier: -1 },
        ];
        let mut out = Vec::new();
        put_row_description(&mut out, &fields);
        let mut expected: Vec<u8> = Vec::new();
        // 2 for the count, 3 + 18 for "id", 9 + 18 for "?column?", plus 4: 54.
        expected.extend_from_slice(b"T\x00\x00\x00\x36\x00\x02");
        expected.extend_from_slice(b"id\x00");
        expected.extend_from_slice(b"\x00\x00\x40\x00"); // table OID 16384
        expected.extend_from_slice(b"\x00\x01"); // column 1
        expected.extend_from_slice(b"\x00\x00\x00\x17"); // int4
        expected.extend_from_slice(b"\x00\x04"); // size 4
        expected.extend_from_slice(b"\xff\xff\xff\xff"); // no modifier
        expected.extend_from_slice(b"\x00\x00"); // text format
        expected.extend_from_slice(b"?column?\x00");
        expected.extend_from_slice(b"\x00\x00\x00\x00");
        expected.extend_from_slice(b"\x00\x00");
        expected.extend_from_slice(b"\x00\x00\x00\x19"); // text
        expected.extend_from_slice(b"\xff\xff"); // variable length
        expected.extend_from_slice(b"\xff\xff\xff\xff");
        expected.extend_from_slice(b"\x00\x00");
        assert!(out == expected);
    }

    #[test]
    fn encodes_empty_row_description() {
        let mut out = Vec::new();
        put_row_description(&mut out, &[]);
        assert!(out.as_slice() == &b"T\x00\x00\x00\x06\x00\x00"[..]);
    }

    #[test]
    fn row_description_strips_nul() {
        let fields = [Field { name: "a\0b", table_oid: 0, column: 0, type_oid: 23, type_size: 4, type_modifier: -1 }];
        let mut out = Vec::new();
        put_row_description(&mut out, &fields);
        let expected: &[u8] =
            b"T\x00\x00\x00\x1b\x00\x01ab\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x17\x00\x04\xff\xff\xff\xff\x00\x00";
        assert!(out.as_slice() == expected);
    }

    #[test]
    fn encodes_data_row() {
        let one: &[u8] = b"1";
        let empty: &[u8] = b"";
        let mut out = Vec::new();
        put_data_row(&mut out, &[Some(one), None, Some(empty)]);
        // 2 for the count, 4 + 1, 4, 4, plus 4: 19.
        let expected: &[u8] = b"D\x00\x00\x00\x13\x00\x03\x00\x00\x00\x01\x31\xff\xff\xff\xff\x00\x00\x00\x00";
        assert!(out.as_slice() == expected);
    }

    #[test]
    fn encodes_data_row_binary_safe() {
        // Values are length-prefixed, so a zero byte in one is kept.
        let value: &[u8] = b"a\0b";
        let mut out = Vec::new();
        put_data_row(&mut out, &[Some(value)]);
        assert!(out.as_slice() == &b"D\x00\x00\x00\x0d\x00\x01\x00\x00\x00\x03a\x00b"[..]);
    }

    #[test]
    fn encodes_empty_data_row() {
        let mut out = Vec::new();
        put_data_row(&mut out, &[]);
        assert!(out.as_slice() == &b"D\x00\x00\x00\x06\x00\x00"[..]);
    }

    #[test]
    fn encodes_command_complete() {
        let mut out = Vec::new();
        put_command_complete(&mut out, "SELECT 1");
        assert!(out.as_slice() == &b"C\x00\x00\x00\x0dSELECT 1\x00"[..]);
        let mut out = Vec::new();
        put_command_complete(&mut out, "INSERT 0 3");
        assert!(out.as_slice() == &b"C\x00\x00\x00\x0fINSERT 0 3\x00"[..]);
    }

    #[test]
    fn command_complete_strips_nul() {
        let mut out = Vec::new();
        put_command_complete(&mut out, "A\0B\0");
        assert!(out.as_slice() == &b"C\x00\x00\x00\x07AB\x00"[..]);
    }

    #[test]
    fn encodes_empty_query_response() {
        let mut out = Vec::new();
        put_empty_query_response(&mut out);
        assert!(out.as_slice() == &b"I\x00\x00\x00\x04"[..]);
    }

    #[test]
    fn encodes_error_with_every_field() {
        let notice = Notice {
            severity: "ERROR",
            code: "42601",
            message: "bad",
            detail: Some("d"),
            hint: Some("h"),
            position: Some(15),
            object: Objects::default(),
        };
        let mut out = Vec::new();
        put_error(&mut out, &notice);
        // 7 + 7 + 7 + 5 + 3 + 3 + 4 + 1, plus 4: 41.
        let expected: &[u8] = b"E\x00\x00\x00\x29SERROR\x00VERROR\x00C42601\x00Mbad\x00Dd\x00Hh\x00P15\x00\x00";
        assert!(out.as_slice() == expected);
    }

    #[test]
    fn encodes_error_position_only() {
        let notice = Notice {
            severity: "ERROR",
            code: "42601",
            message: "syntax error at or near \"x\"",
            detail: None,
            hint: None,
            position: Some(4294967295),
            object: Objects::default(),
        };
        let mut out = Vec::new();
        put_error(&mut out, &notice);
        let mut expected: Vec<u8> = Vec::new();
        // 7 + 7 + 7 + 29 + 12 + 1, plus 4: 67.
        expected.extend_from_slice(b"E\x00\x00\x00\x43SERROR\x00VERROR\x00C42601\x00");
        expected.extend_from_slice(b"Msyntax error at or near \"x\"\x00P4294967295\x00\x00");
        assert!(out == expected);
    }

    #[test]
    fn encodes_notice() {
        let notice = Notice {
            severity: "WARNING",
            code: "25P01",
            message: "there is no transaction in progress",
            detail: None,
            hint: None,
            position: None,
            object: Objects::default(),
        };
        let mut out = Vec::new();
        put_notice(&mut out, &notice);
        // 9 + 9 + 7 + 37 + 1, plus 4: 67.
        let expected: &[u8] =
            b"N\x00\x00\x00\x43SWARNING\x00VWARNING\x00C25P01\x00Mthere is no transaction in progress\x00\x00";
        assert!(out.as_slice() == expected);
    }

    #[test]
    fn notice_strips_nul() {
        let notice = Notice {
            severity: "NOTICE",
            code: "00000",
            message: "\0a\0",
            detail: Some("\0"),
            hint: None,
            position: Some(1),
            object: Objects::default(),
        };
        let mut out = Vec::new();
        put_notice(&mut out, &notice);
        // 8 + 8 + 7 + 3 + 2 + 3 + 1, plus 4: 36.
        let expected: &[u8] = b"N\x00\x00\x00\x24SNOTICE\x00VNOTICE\x00C00000\x00Ma\x00D\x00P1\x00\x00";
        assert!(out.as_slice() == expected);
    }

    #[test]
    fn error_response_matches_put_error() {
        let notice = Notice { severity: "FATAL", code: "28000", message: "m", detail: None, hint: None, position: None, object: Objects::default() };
        let mut out = Vec::new();
        put_error(&mut out, &notice);
        assert!(out == error_response("FATAL", "28000", "m"));
    }

    #[test]
    fn encoders_append_and_batch() {
        let one: &[u8] = b"1";
        let mut out: Vec<u8> = Vec::new();
        put_authentication_ok(&mut out);
        put_parameter_status(&mut out, "server_encoding", "UTF8");
        put_backend_key_data(&mut out, 1, 2);
        put_ready_for_query(&mut out, b'I');
        let field = Field { name: "x", table_oid: 0, column: 0, type_oid: 23, type_size: 4, type_modifier: -1 };
        put_row_description(&mut out, &[field]);
        put_data_row(&mut out, &[Some(one)]);
        put_command_complete(&mut out, "SELECT 1");
        put_empty_query_response(&mut out);
        let notice = Notice { severity: "ERROR", code: "XX000", message: "m", detail: None, hint: None, position: None, object: Objects::default() };
        put_notice(&mut out, &notice);
        put_error(&mut out, &notice);
        put_ready_for_query(&mut out, b'E');
        assert!(tags(&out) == b"RSKZTDCINEZ".to_vec());
    }

    #[test]
    fn encoders_keep_existing_bytes() {
        let mut out: Vec<u8> = b"prefix".to_vec();
        put_empty_query_response(&mut out);
        assert!(out.as_slice() == &b"prefixI\x00\x00\x00\x04"[..]);
    }
}
