//! Extended query and COPY messages. A cursor advances only over complete fields.
use super::*;

#[derive(Debug, Clone, PartialEq)]
pub struct Binding {
    pub portal: String,
    pub statement: String,
    pub formats: Vec<i16>,
    pub values: Vec<Option<Vec<u8>>>,
    pub results: Vec<i16>,
}

/// A call of one function by OID, which libpq's large object functions send.
#[derive(Debug, Clone, PartialEq)]
pub struct FunctionCall {
    pub oid: u32,
    pub formats: Vec<i16>,
    pub values: Vec<Option<Vec<u8>>>,
    pub result: i16,
}

pub fn format_at(formats: &[i16], i: usize) -> i16 {
    if formats.len() == 1 { formats.first() } else { formats.get(i) }.copied().unwrap_or(0)
}

pub fn cancel_key(body: &[u8]) -> Option<(u32, u32)> {
    if body.len() != 12 || read_u32(body)? != CANCEL_REQUEST { return None; }
    Some((read_u32(body.get(4..)?)?, read_u32(body.get(8..)?)?))
}

fn bad() -> WireError { WireError::protocol("insufficient data left in message") }

struct Cursor<'a>(&'a [u8]);

impl Cursor<'_> {
    fn take(&mut self, n: usize) -> Result<&[u8], WireError> {
        let field = self.0.get(..n).ok_or_else(bad)?;
        self.0 = self.0.get(n..).ok_or_else(bad)?;
        Ok(field)
    }

    fn word(&mut self) -> Result<u16, WireError> {
        let bytes = self.take(2)?;
        Ok(u16::from_be_bytes([*bytes.first().ok_or_else(bad)?, *bytes.get(1).ok_or_else(bad)?]))
    }

    fn int(&mut self) -> Result<u32, WireError> {
        read_u32(self.take(4)?).ok_or_else(bad)
    }

    fn string(&mut self) -> Result<String, WireError> {
        let (bytes, rest) = split_cstring(self.0).ok_or_else(|| WireError::protocol("invalid string in message"))?;
        self.0 = rest;
        utf8(bytes).ok_or_else(|| WireError::new(CHARACTER_NOT_IN_REPERTOIRE, INVALID_UTF8))
    }

    fn formats(&mut self) -> Result<Vec<i16>, WireError> {
        let mut codes = Vec::new();
        for _ in 0..self.word()? { codes.push(self.word()? as i16); }
        Ok(codes)
    }

    fn bind(&mut self) -> Result<Binding, WireError> {
        let portal = self.string()?;
        let statement = self.string()?;
        let formats = self.formats()?;
        let count = self.word()? as usize;
        if formats.len() > 1 && formats.len() != count {
            return Err(WireError::protocol(&format!("bind message has {} parameter formats but {} parameters", formats.len(), count)));
        }
        let mut values = Vec::new();
        for _ in 0..count {
            let n = self.int()? as i32;
            values.push(match n {
                -1 => None,
                0.. => Some(self.take(n as usize)?.to_vec()),
                _ => return Err(WireError::protocol("invalid message format")),
            });
        }
        Ok(Binding { portal, statement, formats, values, results: self.formats()? })
    }

    fn call(&mut self) -> Result<FunctionCall, WireError> {
        let oid = self.int()?;
        let formats = self.formats()?;
        let count = self.word()? as usize;
        if formats.len() > 1 && formats.len() != count {
            return Err(WireError::protocol(&format!("function call message contains {} argument formats but {} arguments", formats.len(), count)));
        }
        let mut values = Vec::new();
        for _ in 0..count {
            let n = self.int()? as i32;
            values.push(match n {
                -1 => None,
                0.. => Some(self.take(n as usize)?.to_vec()),
                _ => return Err(WireError::protocol(&format!("invalid argument size {} in function call message", n))),
            });
        }
        Ok(FunctionCall { oid, formats, values, result: self.word()? as i16 })
    }
}

pub(super) fn parse(tag: u8, body: &[u8]) -> Result<Frontend, WireError> {
    let mut c = Cursor(body);
    let msg = match tag {
        b'P' => {
            let name = c.string()?;
            let text = c.string()?;
            let mut types = Vec::new();
            for _ in 0..c.word()? { types.push(c.int()?); }
            Frontend::Parse(name, text, types)
        }
        b'B' => Frontend::Bind(c.bind()?),
        b'F' => Frontend::FunctionCall(c.call()?),
        b'D' | b'C' => {
            let statement = match c.take(1)? {
                b"S" => true,
                b"P" => false,
                _ => return Err(WireError::protocol("invalid message subtype")),
            };
            if tag == b'D' { Frontend::Describe(statement, c.string()?) }
            else { Frontend::Close(statement, c.string()?) }
        }
        b'E' => Frontend::Execute(c.string()?, c.int()? as i32),
        b'd' => return Ok(Frontend::CopyData(body.to_vec())),
        b'c' => Frontend::CopyDone,
        b'f' => Frontend::CopyFail(c.string()?),
        _ => return Err(WireError::protocol("invalid frontend message type")),
    };
    if !c.0.is_empty() { return Err(WireError::protocol("invalid message format")); }
    Ok(msg)
}

/// ParseComplete, BindComplete, CloseComplete, NoData, PortalSuspended and CopyDone.
pub fn put_empty(out: &mut Vec<u8>, tag: u8) {
    let start = begin(out, tag);
    end(out, start);
}

pub fn put_parameters(out: &mut Vec<u8>, types: &[u32]) {
    let start = begin(out, b't');
    out.extend_from_slice(&(types.len() as u16).to_be_bytes());
    for oid in types { out.extend_from_slice(&oid.to_be_bytes()); }
    end(out, start);
}

/// Text and CSV both use format zero for the stream and every column.
pub fn put_copy_response(out: &mut Vec<u8>, input: bool, columns: usize, binary: bool) {
    let start = begin(out, if input { b'G' } else { b'H' });
    let format = u8::from(binary);
    out.push(format);
    out.extend_from_slice(&count_i16(columns).to_be_bytes());
    for _ in 0..columns { out.extend_from_slice(&[0, format]); }
    end(out, start);
}

/// FunctionCallResponse: the result's bytes, or null.
pub fn put_function_response(out: &mut Vec<u8>, value: Option<&[u8]>) {
    let start = begin(out, b'V');
    match value {
        Some(bytes) => {
            out.extend_from_slice(&length_i32(bytes.len()).to_be_bytes());
            out.extend_from_slice(bytes);
        }
        None => out.extend_from_slice(&(-1i32).to_be_bytes()),
    }
    end(out, start);
}

pub fn put_copy_data(out: &mut Vec<u8>, data: &[u8]) {
    let start = begin(out, b'd');
    out.extend_from_slice(data);
    end(out, start);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_bodies() {
        let cases: &[(u8, &[u8])] = &[
            (b'P', b"q\0select $1\0\0\x01\0\0\0\x17"),
            (b'B', b"p\0q\0\0\x01\0\x01\0\x02\xff\xff\xff\xff\0\0\0\x01x\0\0"),
            (b'D', b"Sq\0"), (b'C', b"Pp\0"), (b'E', b"p\0\0\0\0\x02"), (b'f', b"fail\0"), (b'c', b""),
        ];
        for &(tag, body) in cases {
            assert!(decode(tag, body).is_ok());
            for n in 0..body.len() {
                assert!(decode(tag, body.get(..n).unwrap_or_default()).is_err());
            }
            let mut long = body.to_vec();
            long.push(1);
            assert!(decode(tag, &long).is_err());
            assert!(decode(tag, &[255; 20]).is_err());
        }
        assert!(decode(b'd', &[0,255]) == Ok(Frontend::CopyData(vec![0,255])));
        assert!(decode(b'B', b"\0\0\0\0\0\x01\xff\xff\xff\xfe\0\0").is_err());
        assert!(decode(b'D', b"X\0").is_err());
        assert!(decode(b'P', b"\0\0\0\x01\0\0\0\x17") == Ok(Frontend::Parse(String::new(), String::new(), vec![23])));
    }

    #[test]
    fn cancellation() {
        let bytes = b"\x04\xd2\x16\x2e\0\0\0\x01\0\0\0\x02";
        assert!(cancel_key(bytes) == Some((1,2)));
        for i in 0..12 { assert!(cancel_key(bytes.get(..i).unwrap_or_default()).is_none()); }
        assert!(cancel_key(&[255;12]).is_none());
    }

    #[test]
    fn responses() {
        for tag in b"123nsc" {
            let mut v = Vec::new();
            put_empty(&mut v, *tag);
            assert!(v == vec![*tag,0,0,0,4]);
        }
        let mut v = Vec::new();
        put_parameters(&mut v, &[23]);
        assert!(v == b"t\0\0\0\x0a\0\x01\0\0\0\x17");
        v.clear();
        put_copy_response(&mut v, true, 1, true);
        put_copy_response(&mut v, false, 0, false);
        put_copy_data(&mut v, b"x");
        assert!(v == b"G\0\0\0\x09\x01\0\x01\0\x01H\0\0\0\x07\0\0\0d\0\0\0\x05x");
    }
}
