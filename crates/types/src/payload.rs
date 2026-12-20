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
        Value::Text(s) | Value::Bpchar(s) => s.as_bytes().to_vec(),
        Value::Bytea(v) => builtins::bytea::send(v),
        Value::Uuid(v) => v.send().to_vec(),
        Value::Inet(v) => v.send(NetKind::Inet),
        Value::Cidr(v) => v.send(NetKind::Cidr),
        Value::Macaddr(v) => v.send(),
        Value::Macaddr8(v) => v.send(),
        Value::Range(t,v) => v.send(t.multi())?,
        Value::Array(t,a) => a.send_with(t.oid(),send)?,
        _ => return Err(invalid()),
    })
}

fn utf8(bytes: &[u8]) -> Result<&str, SqlError> {
    if bytes.contains(&0) { return Err(invalid()); }
    std::str::from_utf8(bytes).map_err(|_| invalid())
}

pub fn receive(ty: Type, bytes: &[u8]) -> Result<Value, SqlError> {
    match ty {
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
        Type::Bool if bytes.len() == 1 => Ok(Value::Bool(bytes.first() != Some(&0))),
        Type::Int2 => Ok(Value::Int2(i16::from_be_bytes(bytes.try_into().map_err(|_| invalid())?))),
        Type::Int4 => Ok(Value::Int4(i32::from_be_bytes(bytes.try_into().map_err(|_| invalid())?))),
        Type::Int8 => Ok(Value::Int8(i64::from_be_bytes(bytes.try_into().map_err(|_| invalid())?))),
        Type::Float4 => Ok(Value::Float4(f32::from_be_bytes(bytes.try_into().map_err(|_| invalid())?))),
        Type::Float8 => Ok(Value::Float8(f64::from_be_bytes(bytes.try_into().map_err(|_| invalid())?))),
        Type::Text | Type::Varchar | Type::Bpchar => parse_text(ty,utf8(bytes)?),
        Type::Bytea => builtins::bytea::recv(bytes).map(Value::Bytea),
        Type::Uuid => Uuid::recv(bytes).map(Value::Uuid),
        Type::Inet => Inet::recv(NetKind::Inet,bytes).map(Value::Inet),
        Type::Cidr => Inet::recv(NetKind::Cidr,bytes).map(Value::Cidr),
        Type::Macaddr => MacAddr::recv(bytes).map(Value::Macaddr),
        Type::Macaddr8 => MacAddr8::recv(bytes).map(Value::Macaddr8),
        Type::Array(oid) => {
            let t = Type::scalar(oid).ok_or_else(invalid)?;
            let a = Array::recv_with(bytes,oid,|b| receive(t,b))?;
            Ok(Value::Array(t,Box::new(a)))
        }
        t if t.family().is_some() => spans::recv(t,bytes),
        _ => Temporal::recv(ty.temporal().ok_or_else(invalid)?, bytes).map(Value::Temporal),
    }
}
