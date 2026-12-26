//! Rows are self-describing. Version two adds the writing transaction's id
//! after the version byte; version one rows still decode. Preserve float bits and decimal
//! scale exactly, including values that compare equal as SQL keys.
use crate::corrupt;
use types::{Numeric, SqlError, Value};

fn large() -> SqlError {
    SqlError::new("54000", "row field or column count exceeds format limit".to_string())
}

/// Encode a row independently of the heap tuple size limit.
pub fn encode_row(row: &[Value]) -> Result<Vec<u8>, SqlError> {
    let mut out = vec![1];
    out.extend_from_slice(&u32::try_from(row.len()).map_err(|_| large())?.to_le_bytes());
    encode(out,row)
}

/// A table row, stamped with the transaction that wrote it: its `xmin`.
/// The writer's id takes the place of the value count, so the row is no
/// longer than in version one and the values run to its end.
pub(crate) fn encode_stamped(row: &[Value], xmin: u32) -> Result<Vec<u8>, SqlError> {
    let mut out = vec![2];
    out.extend_from_slice(&xmin.to_le_bytes());
    encode(out,row)
}

/// A row written before version two counts as frozen, PostgreSQL's id 2.
pub(crate) const FROZEN_XID: u32 = 2;

/// Takes a whole row or the first tuple of a long one (crate::spill).
pub(crate) fn stamp(bytes: &[u8]) -> Result<u32, SqlError> {
    let mut input = Input(crate::spill::start(bytes));
    match input.byte()? {
        1 => Ok(FROZEN_XID),
        2 => input.word(),
        _ => Err(corrupt()),
    }
}

fn encode(mut out: Vec<u8>, row: &[Value]) -> Result<Vec<u8>, SqlError> {
    for v in row {
        match v {
            Value::Null => out.push(0),
            Value::Bool(b) => out.push(if *b { 2 } else { 1 }),
            Value::Int4(n) => {
                out.push(3);
                out.extend_from_slice(&n.to_le_bytes());
            }
            Value::Int8(n) => {
                out.push(4);
                out.extend_from_slice(&n.to_le_bytes());
            }
            Value::Float8(n) => {
                out.push(5);
                out.extend_from_slice(&n.to_bits().to_le_bytes());
            }
            Value::Xid(x) => {
                out.push(33);
                out.extend_from_slice(&x.to_le_bytes());
            }
            Value::Tid(block,line) => {
                out.push(34);
                out.extend_from_slice(&block.to_le_bytes());
                out.extend_from_slice(&u32::from(*line).to_le_bytes());
            }
            Value::Enum(id,rank,label) => {
                out.push(30);
                out.extend_from_slice(&id.to_le_bytes());
                out.extend_from_slice(&rank.to_le_bytes());
                out.extend_from_slice(&u32::try_from(label.len()).map_err(|_| large())?.to_le_bytes());
                out.extend_from_slice(label.as_bytes());
            }
            // A field of a user type needs the field's type beside it.
            Value::Record(id,fields,_) if fields.iter().any(|(t,_)| matches!(t.element().unwrap_or(*t),types::Type::Named(_))) => {
                out.push(36);
                out.extend_from_slice(&id.to_le_bytes());
                out.extend_from_slice(&u32::try_from(fields.len()).map_err(|_| large())?.to_le_bytes());
                for (t,_) in fields {
                    out.push(u8::from(t.element().is_some()));
                    out.extend_from_slice(&t.element().unwrap_or(*t).oid().to_le_bytes());
                }
                let values: Vec<Value> = fields.iter().map(|f| f.1.clone()).collect();
                let bytes = encode_row(&values)?;
                out.extend_from_slice(&u32::try_from(bytes.len()).map_err(|_| large())?.to_le_bytes());
                out.extend_from_slice(&bytes);
            }
            Value::Record(id,..) => {
                let bytes = types::send(v)?;
                out.push(31);
                out.extend_from_slice(&id.to_le_bytes());
                out.extend_from_slice(&u32::try_from(bytes.len()).map_err(|_| large())?.to_le_bytes());
                out.extend_from_slice(&bytes);
            }
            Value::Array(types::Type::Named(id),a) => {
                let bytes = a.send_with(*id,|x| encode_row(std::slice::from_ref(x)))?;
                out.push(32);
                out.extend_from_slice(&id.to_le_bytes());
                out.extend_from_slice(&u32::try_from(bytes.len()).map_err(|_| large())?.to_le_bytes());
                out.extend_from_slice(&bytes);
            }
            Value::Text(s) | Value::Bpchar(s) => {
                out.push(if matches!(v, Value::Bpchar(_)) { 8 } else { 6 });
                out.extend_from_slice(&u32::try_from(s.len()).map_err(|_| large())?.to_le_bytes());
                out.extend_from_slice(s.as_bytes());
            }
            Value::TsVector(_) | Value::TsQuery(_) => {
                let bytes = types::send(v)?;
                out.push(if matches!(v, Value::TsVector(_)) { 37 } else { 38 });
                out.extend_from_slice(&u32::try_from(bytes.len()).map_err(|_| large())?.to_le_bytes());
                out.extend_from_slice(&bytes);
            }
            Value::Citext(s) => {
                out.push(35);
                out.extend_from_slice(&u32::try_from(s.len()).map_err(|_| large())?.to_le_bytes());
                out.extend_from_slice(s.as_bytes());
            }
            Value::Bit(b) | Value::Varbit(b) => {
                let bytes = b.send();
                out.push(if matches!(v, Value::Bit(_)) { 39 } else { 40 });
                out.extend_from_slice(&u32::try_from(bytes.len()).map_err(|_| large())?.to_le_bytes());
                out.extend_from_slice(&bytes);
            }
            Value::Hstore(h) => {
                let bytes = h.send();
                out.push(41);
                out.extend_from_slice(&u32::try_from(bytes.len()).map_err(|_| large())?.to_le_bytes());
                out.extend_from_slice(&bytes);
            }
            Value::Ltree(_) | Value::Lquery(_) | Value::Ltxtquery(_) => {
                let bytes = types::send(v)?;
                out.push(match v { Value::Ltree(_) => 54, Value::Lquery(_) => 55, _ => 56 });
                out.extend_from_slice(&u32::try_from(bytes.len()).map_err(|_| large())?.to_le_bytes());
                out.extend_from_slice(&bytes);
            }
            Value::Xml(s) => {
                out.push(53);
                out.extend_from_slice(&u32::try_from(s.len()).map_err(|_| large())?.to_le_bytes());
                out.extend_from_slice(s.as_bytes());
            }
            Value::Money(n) => {
                out.push(42);
                out.extend_from_slice(&n.to_le_bytes());
            }
            Value::Geo(g) => {
                use types::Type::*;
                let bytes = g.send();
                out.push(match types::Type::of_geo(g.kind()) {
                    Point => 43, Lseg => 44, Path => 45, Rect => 46, Polygon => 47, Line => 48, _ => 49,
                });
                out.extend_from_slice(&u32::try_from(bytes.len()).map_err(|_| large())?.to_le_bytes());
                out.extend_from_slice(&bytes);
            }
            // A user's range: the family's OIDs, then each range's flags and
            // bounds as a row.
            Value::Range(t,s) if matches!(t,types::Type::Named(_)) => {
                let types::spans::Span::User(family,multi,_) = s.as_ref() else { return Err(corrupt()); };
                let parts = types::spans::user_parts(s).ok_or_else(corrupt)?;
                out.push(if *multi { 51 } else { 50 });
                for x in [family.0,family.1,family.2] { out.extend_from_slice(&x.oid().to_le_bytes()); }
                out.extend_from_slice(&u32::try_from(parts.len()).map_err(|_| large())?.to_le_bytes());
                for (lo,hi,flags) in parts {
                    out.push(match flags { None => 0, Some("[]") => 3, Some("[)") => 1, Some("(]") => 2, Some(_) => 4 });
                    let bytes = encode_row(&[lo.cloned().unwrap_or(Value::Null),hi.cloned().unwrap_or(Value::Null)])?;
                    out.extend_from_slice(&u32::try_from(bytes.len()).map_err(|_| large())?.to_le_bytes());
                    out.extend_from_slice(&bytes);
                }
            }
            // New tags share a length prefix. Tag 7 remains the legacy decimal.
            other => {
                let tag = match types::type_of(other) {
                    types::Type::Numeric => 9,
                    types::Type::Date => 10,
                    types::Type::Time => 11,
                    types::Type::Timestamp => 12,
                    types::Type::Timestamptz => 13,
                    types::Type::Interval => 14,
                    types::Type::Json => 15,
                    types::Type::Jsonb => 16,
                    types::Type::JsonPath => 17,
                    types::Type::Array(25) => 18,
                    types::Type::Timetz => 19,
                    types::Type::Int2 => 20,
                    types::Type::Float4 => 21,
                    types::Type::Bytea => 22,
                    types::Type::Uuid => 23,
                    types::Type::Inet => 24,
                    types::Type::Cidr => 25,
                    types::Type::Macaddr => 26,
                    types::Type::Macaddr8 => 27,
                    types::Type::Array(_) => 28,
                    t if t.family().is_some() => 29,
                    _ => return Err(corrupt()),
                };
                let bytes = match other {
                    Value::Jsonb(j) => j.encode()?,
                    Value::Range(t,_) => {
                        let mut b = t.oid().to_le_bytes().to_vec();
                        b.extend_from_slice(&types::send(other)?);
                        b
                    }
                    _ => types::send(other)?,
                };
                out.push(tag);
                out.extend_from_slice(&u32::try_from(bytes.len()).map_err(|_| large())?.to_le_bytes());
                out.extend_from_slice(&bytes);
            }
        }
    }
    Ok(out)
}

pub(crate) struct Input<'a>(pub(crate) &'a [u8]);

impl<'a> Input<'a> {
    pub(crate) fn take(&mut self, n: usize) -> Result<&'a [u8], SqlError> {
        let bytes = self.0.get(..n).ok_or_else(corrupt)?;
        self.0 = self.0.get(n..).ok_or_else(corrupt)?;
        Ok(bytes)
    }

    pub(crate) fn byte(&mut self) -> Result<u8, SqlError> {
        self.take(1)?.first().copied().ok_or_else(corrupt)
    }

    pub(crate) fn short(&mut self) -> Result<u16, SqlError> {
        let mut bytes = [0; 2];
        bytes.copy_from_slice(self.take(2)?);
        Ok(u16::from_le_bytes(bytes))
    }

    pub(crate) fn word(&mut self) -> Result<u32, SqlError> {
        let mut bytes = [0; 4];
        bytes.copy_from_slice(self.take(4)?);
        Ok(u32::from_le_bytes(bytes))
    }

    pub(crate) fn long(&mut self) -> Result<u64, SqlError> {
        let mut bytes = [0; 8];
        bytes.copy_from_slice(self.take(8)?);
        Ok(u64::from_le_bytes(bytes))
    }
}

/// Decode exactly one row. Never allocate from an unchecked length.
pub fn decode_row(bytes: &[u8]) -> Result<Vec<Value>, SqlError> {
    decode(bytes,MAX_NESTING)
}

/// How deep composite values and arrays of them may hold one another. The
/// engine allows types 32 levels deep, and each level can also be an array.
const MAX_NESTING: usize = 100;

fn decode(bytes: &[u8],depth: usize) -> Result<Vec<Value>,SqlError> {
    let mut input = Input(bytes);
    let (count, to_end) = match input.byte()? {
        1 => (input.word()? as usize, false),
        // Each value takes at least a byte, which bounds the count.
        2 => {
            input.word()?;
            (input.0.len(), true)
        }
        _ => return Err(corrupt()),
    };
    if count > input.0.len() {
        return Err(corrupt());
    }
    let mut row = Vec::new();
    for _ in 0..count {
        if to_end && input.0.is_empty() {
            break;
        }
        let value = match input.byte()? {
            0 => Value::Null,
            1 => Value::Bool(false),
            2 => Value::Bool(true),
            3 => Value::Int4(input.word()? as i32),
            4 => Value::Int8(input.long()? as i64),
            5 => Value::Float8(f64::from_bits(input.long()?)),
            tag @ (6 | 8) => {
                let n = input.word()? as usize;
                let text = String::from_utf8(input.take(n)?.to_vec()).map_err(|_| corrupt())?;
                if tag == 8 { Value::Bpchar(text) } else { Value::Text(text) }
            }
            tag @ 54..=56 => {
                let ty = match tag {
                    54 => types::Type::Ltree,
                    55 => types::Type::Lquery,
                    _ => types::Type::Ltxtquery,
                };
                let n = input.word()? as usize;
                types::receive(ty, input.take(n)?).map_err(|_| corrupt())?
            }
            35 => {
                let n = input.word()? as usize;
                Value::Citext(String::from_utf8(input.take(n)?.to_vec()).map_err(|_| corrupt())?)
            }
            7 => {
                let mut raw = [0; 16];
                raw.copy_from_slice(input.take(16)?);
                let scale = input.word()?;
                if scale > 30 { return Err(corrupt()); }
                let s = format!("{}e-{}", i128::from_le_bytes(raw), scale);
                Value::Number(Numeric::parse(&s).map_err(|_| corrupt())?)
            }
            tag @ 9..=27 => {
                use types::Type::*;
                let ty = [Numeric, Date, Time, Timestamp, Timestamptz, Interval, Json, Jsonb, JsonPath, Array(25), Timetz,
                    Int2, Float4, Bytea, Uuid, Inet, Cidr, Macaddr, Macaddr8]
                    .get((tag - 9) as usize).copied().ok_or_else(corrupt)?;
                let n = input.word()? as usize;
                let b = input.take(n)?;
                if ty == Jsonb {
                    Value::Jsonb(types::Jsonb::decode(b).map_err(|_| corrupt())?)
                } else {
                    types::receive(ty, b).map_err(|_| corrupt())?
                }
            }
            tag @ 37..=41 => {
                let ty = match tag {
                    41 => types::Type::Hstore,
                    37 => types::Type::TsVector,
                    38 => types::Type::TsQuery,
                    39 => types::Type::Bit,
                    _ => types::Type::Varbit,
                };
                let n = input.word()? as usize;
                types::receive(ty, input.take(n)?).map_err(|_| corrupt())?
            }
            tag @ 43..=49 => {
                use types::Type::*;
                let ty = [Point, Lseg, Path, Rect, Polygon, Line, Circle].get((tag - 43) as usize).copied().ok_or_else(corrupt)?;
                let n = input.word()? as usize;
                types::receive(ty, input.take(n)?).map_err(|_| corrupt())?
            }
            tag @ (50 | 51) if depth > 0 => {
                let mut oids = [types::Type::Unknown;3];
                for x in &mut oids {
                    let oid = input.word()?;
                    *x = types::Type::scalar(oid).or_else(|| types::Type::extended(oid)).unwrap_or(types::Type::Named(oid));
                }
                let [range,multi,subtype] = oids;
                let count = input.word()? as usize;
                if count > input.0.len() { return Err(corrupt()); }
                let mut parts = Vec::new();
                for _ in 0..count {
                    let flags = match input.byte()? {
                        0 => None, 1 => Some("[)"), 2 => Some("(]"), 3 => Some("[]"), 4 => Some("()"), _ => return Err(corrupt()),
                    };
                    let n = input.word()? as usize;
                    let mut row = decode(input.take(n)?,depth-1)?;
                    let (Some(hi),Some(lo),true) = (row.pop(),row.pop(),row.is_empty()) else { return Err(corrupt()); };
                    parts.push(((!lo.is_null()).then_some(lo),(!hi.is_null()).then_some(hi),flags));
                }
                types::spans::user_value((range,multi,subtype),tag == 51,parts).map_err(|_| corrupt())?
            }
            33 => Value::Xid(input.word()?),
            42 => Value::Money(input.long()? as i64),
            53 => {
                let n = input.word()? as usize;
                Value::Xml(String::from_utf8(input.take(n)?.to_vec()).map_err(|_| corrupt())?)
            }
            34 => {
                let block = input.word()?;
                Value::Tid(block,u16::try_from(input.word()?).map_err(|_| corrupt())?)
            }
            30 => {
                let id = input.word()?;
                let rank = input.word()?;
                let n = input.word()? as usize;
                Value::Enum(id,rank,String::from_utf8(input.take(n)?.to_vec()).map_err(|_| corrupt())?)
            }
            31 => {
                let id = input.word()?;
                let n = input.word()? as usize;
                types::record(id,input.take(n)?).map_err(|_| corrupt())?
            }
            32 if depth > 0 => {
                let id = input.word()?;
                let n = input.word()? as usize;
                let array = types::Array::recv_with(input.take(n)?,id,|bytes| {
                    let mut row = decode(bytes,depth-1)?;
                    match row.pop() {
                        Some(v @ (Value::Enum(oid,..) | Value::Record(oid,..))) if oid == id && row.is_empty() => Ok(v),
                        Some(v @ Value::Range(types::Type::Named(oid),_)) if oid == id && row.is_empty() => Ok(v),
                        _ => Err(corrupt()),
                    }
                })?;
                Value::Array(types::Type::Named(id),Box::new(array))
            }
            36 if depth > 0 => {
                let id = input.word()?;
                let count = input.word()? as usize;
                if count > input.0.len() {
                    return Err(corrupt());
                }
                let mut shape = Vec::new();
                for _ in 0..count {
                    let array = input.byte()? != 0;
                    let oid = input.word()?;
                    let ty = types::Type::scalar(oid).or_else(|| types::Type::extended(oid)).ok_or_else(corrupt)?;
                    shape.push(if array { ty.array() } else { ty });
                }
                let n = input.word()? as usize;
                let values = decode(input.take(n)?,depth-1)?;
                if values.len() != shape.len() {
                    return Err(corrupt());
                }
                Value::Record(id,shape.into_iter().zip(values).collect(),None)
            }
            tag @ (28 | 29) => {
                let n = input.word()? as usize;
                let mut b = Input(input.take(n)?);
                let ty = if tag == 29 {
                    types::Type::scalar(b.word()?).filter(|t| t.family().is_some()).ok_or_else(corrupt)?
                } else {
                    let oid = u32::from_be_bytes(b.0.get(8..12).ok_or_else(corrupt)?.try_into().map_err(|_| corrupt())?);
                    types::Type::scalar(oid).ok_or_else(corrupt)?.array()
                };
                types::receive(ty,b.0).map_err(|_| corrupt())?
            }
            _ => return Err(corrupt()),
        };
        row.push(value);
    }
    if !input.0.is_empty() {
        return Err(corrupt());
    }
    Ok(row)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_one_decimal() {
        let mut b = vec![1,1,0,0,0,7];
        b.extend_from_slice(&(-12340i128).to_le_bytes());
        b.extend_from_slice(&3u32.to_le_bytes());
        let row = decode_row(&b).unwrap_or_default();
        assert!(row.first().and_then(types::format_text).as_deref() == Some("-12.340"));
    }
}
