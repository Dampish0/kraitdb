//! Payloads shared by the wire protocol and the length-delimited row codec.
use super::*;

fn invalid() -> SqlError {
    SqlError::new("22P03", "incorrect binary data format".to_string())
}

pub fn send(v: &Value) -> Result<Vec<u8>, SqlError> {
    Ok(match v {
        Value::Number(x) => x.send(),
        Value::Temporal(x) => x.send(),
        Value::Timetz(x,z) => {
            let mut out = x.send();
            out.extend_from_slice(&(-z.seconds()).to_be_bytes());
            out
        }
        Value::Json(x) => x.as_str().as_bytes().to_vec(),
        Value::Jsonb(x) => x.send(),
        Value::JsonPath(x) => {
            let mut out = vec![1];
            out.extend_from_slice(x.to_string().as_bytes());
            out
        }
        Value::Bool(v) => vec![*v as u8],
        Value::Int2(v) => v.to_be_bytes().to_vec(),
        Value::Int4(v) => v.to_be_bytes().to_vec(),
        Value::Int8(v) => v.to_be_bytes().to_vec(),
        Value::Float4(v) => v.to_be_bytes().to_vec(),
        Value::Float8(v) => v.to_be_bytes().to_vec(),
        Value::Record(_,fields,_) => {
            let mut out = i32::try_from(fields.len()).map_err(|_| invalid())?.to_be_bytes().to_vec();
            for (ty,v) in fields {
                out.extend_from_slice(&ty.oid().to_be_bytes());
                if v.is_null() { out.extend_from_slice(&(-1i32).to_be_bytes()); }
                else {
                    let bytes = send(v)?;
                    out.extend_from_slice(&i32::try_from(bytes.len()).map_err(|_| invalid())?.to_be_bytes());
                    out.extend_from_slice(&bytes);
                }
            }
            out
        }
        Value::TsVector(v) => v.send(),
        Value::TsQuery(v) => v.send(),
        Value::Enum(3734 | 3769, oid, _) => oid.to_be_bytes().to_vec(),
        Value::Enum(_,_,s) | Value::Text(s) | Value::Bpchar(s) | Value::Citext(s) => s.as_bytes().to_vec(),
        Value::Bytea(v) => builtins::bytea::send(v),
        Value::Uuid(v) => v.send().to_vec(),
        Value::Inet(v) => v.send(NetKind::Inet),
        Value::Cidr(v) => v.send(NetKind::Cidr),
        Value::Macaddr(v) => v.send(),
        Value::Macaddr8(v) => v.send(),
        Value::Bit(v) | Value::Varbit(v) => v.send(),
        Value::Hstore(v) => v.send(),
        Value::Ltree(v) => v.send(),
        Value::Lquery(v) => v.send(),
        Value::Ltxtquery(v) => v.send(),
        Value::Money(v) => v.to_be_bytes().to_vec(),
        Value::Xml(s) => xml::output(s).into_bytes(),
        Value::Geo(g) => g.send(),
        Value::Xid(v) => v.to_be_bytes().to_vec(),
        Value::Tid(block,line) => {
            let mut out = block.to_be_bytes().to_vec();
            out.extend_from_slice(&line.to_be_bytes());
            out
        }
        Value::Range(t,v) => v.send(t.multi())?,
        Value::Array(t,a) => a.send_with(t.oid(),send)?,
        _ => return Err(invalid()),
    })
}

/// The error for an xml value with bytes that its encoding doesn't have.
fn bad_xml(bytes: &[u8]) -> SqlError {
    let valid = std::str::from_utf8(bytes).map_or_else(|e| e.valid_up_to(),|s| s.len());
    let text = bytes.get(..valid).and_then(|b| std::str::from_utf8(b).ok()).unwrap_or("");
    let line = text.rsplit('\n').next().unwrap_or("");
    SqlError::new("2200N","invalid XML content".to_string()).with_detail(format!(
        "line {}: Invalid bytes in character encoding\n{}\n{}^",text.split('\n').count(),line," ".repeat(line.chars().count())))
}

/// An xml value declares its own encoding, whatever the client's is: UTF8
/// unless it says otherwise.
fn xml_text(bytes: &[u8]) -> Vec<u8> {
    let end = bytes.windows(2).position(|w| w == b"?>").map_or(0,|at| at.saturating_add(2));
    let head = bytes.get(..end).and_then(|b| std::str::from_utf8(b).ok()).unwrap_or("");
    let latin1 = match xml::declaration(head) {
        Ok(Some(d)) => d.encoding.and_then(builtins::encoding::Encoding::parse) == Some(builtins::encoding::Encoding::Latin1),
        _ => false,
    };
    if latin1 { builtins::encoding::latin1_to_utf8(bytes) } else { bytes.to_vec() }
}

/// An xml value for a client whose encoding isn't UTF8.
pub fn labelled_xml(text: &str, encoding: &str) -> String { xml::labelled(text,encoding) }

pub fn receive(ty: Type, bytes: &[u8]) -> Result<Value, SqlError> {
    match ty {
        Type::Xml => {
            let text = xml_text(bytes);
            if std::str::from_utf8(&text).is_err() { return Err(bad_xml(&text)); }
            parse_text(ty,utf8(&text)?)
        }
        Type::Numeric => Numeric::recv(bytes).map(Value::Number),
        Type::Timetz => {
            let t = Temporal::recv(TimeKind::Time,bytes.get(..8).ok_or_else(invalid)?)?;
            let off = i32::from_be_bytes(bytes.get(8..).ok_or_else(invalid)?.try_into().map_err(|_| invalid())?);
            Ok(Value::Timetz(t,Zone::east(off.checked_neg().ok_or_else(invalid)?)?))
        }
        Type::Json => Json::parse(utf8(bytes)?).map(Value::Json),
        Type::Jsonb => Jsonb::recv(bytes).map(Value::Jsonb),
        Type::JsonPath if bytes.first() == Some(&1) =>
            JsonPath::parse(utf8(bytes.get(1..).ok_or_else(invalid)?)?).map(Value::JsonPath),
        Type::TsVector => fts::Vector::receive(bytes).map(|v| Value::TsVector(Box::new(v))),
        Type::TsQuery => fts::Query::receive(bytes).map(|v| Value::TsQuery(Box::new(v))),
        Type::Regconfig | Type::Regdictionary => Ok(crate::search::reg_value(ty,
            u32::from_be_bytes(bytes.try_into().map_err(|_| invalid())?))),
        Type::Bool if bytes.len() == 1 => Ok(Value::Bool(bytes.first() != Some(&0))),
        Type::Xid => Ok(Value::Xid(u32::from_be_bytes(bytes.try_into().map_err(|_| invalid())?))),
        Type::Tid => {
            let (block,line) = (bytes.get(..4).ok_or_else(invalid)?,bytes.get(4..).ok_or_else(invalid)?);
            Ok(Value::Tid(u32::from_be_bytes(block.try_into().map_err(|_| invalid())?),
                u16::from_be_bytes(line.try_into().map_err(|_| invalid())?)))
        }
        Type::Money => Ok(Value::Money(i64::from_be_bytes(bytes.try_into().map_err(|_| invalid())?))),
        Type::Int2 => Ok(Value::Int2(i16::from_be_bytes(bytes.try_into().map_err(|_| invalid())?))),
        Type::Int4 => Ok(Value::Int4(i32::from_be_bytes(bytes.try_into().map_err(|_| invalid())?))),
        Type::Int8 => Ok(Value::Int8(i64::from_be_bytes(bytes.try_into().map_err(|_| invalid())?))),
        Type::Float4 => Ok(Value::Float4(f32::from_be_bytes(bytes.try_into().map_err(|_| invalid())?))),
        Type::Float8 => Ok(Value::Float8(f64::from_be_bytes(bytes.try_into().map_err(|_| invalid())?))),
        Type::Named(_) | Type::Text | Type::Varchar | Type::Bpchar | Type::Citext => parse_text(ty,utf8(bytes)?),
        Type::Bytea => builtins::bytea::recv(bytes).map(Value::Bytea),
        Type::Uuid => Uuid::recv(bytes).map(Value::Uuid),
        Type::Inet => Inet::recv(NetKind::Inet,bytes).map(Value::Inet),
        Type::Cidr => Inet::recv(NetKind::Cidr,bytes).map(Value::Cidr),
        Type::Macaddr => MacAddr::recv(bytes).map(Value::Macaddr),
        Type::Macaddr8 => MacAddr8::recv(bytes).map(Value::Macaddr8),
        Type::Bit => crate::Bits::recv(bytes).map(Value::Bit),
        Type::Varbit => crate::Bits::recv(bytes).map(Value::Varbit),
        Type::Hstore => crate::Hstore::recv(bytes).map(Value::Hstore),
        Type::Ltree => crate::Ltree::recv(bytes).map(Value::Ltree),
        Type::Lquery => crate::Lquery::recv(bytes).map(|q| Value::Lquery(Box::new(q))),
        Type::Ltxtquery => crate::Ltxtquery::recv(bytes).map(|q| Value::Ltxtquery(Box::new(q))),
        Type::Array(oid) => {
            let t = Type::scalar(oid).ok_or_else(invalid)?;
            let a = Array::recv_with(bytes,oid,|b| receive(t,b))?;
            Ok(Value::Array(t,Box::new(a)))
        }
        t if t.geo().is_some() => builtins::geo::receive(t.geo().ok_or_else(invalid)?,bytes).map(|g| Value::Geo(Box::new(g))),
        t if t.family().is_some() => spans::recv(t,bytes),
        _ => Temporal::recv(ty.temporal().ok_or_else(invalid)?, bytes).map(Value::Temporal),
    }
}

/// Flat composite wire values carry an OID and signed length per attribute.
/// Only built-in fields may be decoded without consulting a catalog.
pub fn record(id: u32, mut bytes: &[u8]) -> Result<Value,SqlError> {
    fn word(input: &mut &[u8]) -> Result<u32,SqlError> {
        let n = u32::from_be_bytes(input.get(..4).ok_or_else(invalid)?.try_into().map_err(|_| invalid())?);
        *input = input.get(4..).ok_or_else(invalid)?;
        Ok(n)
    }
    let count = word(&mut bytes)?;
    if count > 1600 { return Err(invalid()); }
    let mut fields = Vec::new();
    for _ in 0..count {
        let oid = word(&mut bytes)?;
        if oid >= 16384 { return Err(invalid()); }
        let ty = Type::scalar(oid).or_else(|| Type::extended(oid)).ok_or_else(invalid)?;
        let n = word(&mut bytes)?;
        let value = if n == u32::MAX { Value::Null } else {
            let v = receive(ty,bytes.get(..n as usize).ok_or_else(invalid)?)?;
            bytes = bytes.get(n as usize..).ok_or_else(invalid)?;
            v
        };
        fields.push((ty,value));
    }
    if !bytes.is_empty() { return Err(invalid()); }
    Ok(Value::Record(id,fields,None))
}
