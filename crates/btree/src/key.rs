//! Prefix-free columns. The NULL marker is independent of payload inversion.

use types::{Decimal, SqlError, Type, Value};
use crate::{invalid, Tid};
use crate::node::MAX_KEY;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Column {
    pub ty: Type,
    pub desc: bool,
    pub nulls_first: bool,
}

impl Column {
    /// PostgreSQL defaults to NULLS LAST in ascending order and FIRST in descending.
    pub fn new(ty: Type, desc: bool) -> Column {
        Column { ty, desc, nulls_first: desc }
    }
}

#[derive(Clone, Debug)]
pub struct Spec {
    pub name: String,
    pub columns: Vec<Column>,
    pub unique: bool,
}

impl Spec {
    /// Persist the ordering contract independently of the index's current name.
    pub(crate) fn signature(&self) -> Result<Vec<u8>, SqlError> {
        if self.columns.is_empty() || self.columns.len() > 32 {
            return Err(invalid("expected 1 to 32 index columns"));
        }
        let mut bytes = vec![self.unique as u8];
        for col in &self.columns {
            if col.ty == Type::Unknown {
                return Err(invalid("unknown index column type"));
            }
            bytes.extend_from_slice(&col.ty.oid().to_le_bytes());
            bytes.push(col.desc as u8 | ((col.nulls_first as u8) << 1));
        }
        Ok(bytes)
    }

    pub fn key(&self, values: &[Value]) -> Result<Vec<u8>, SqlError> {
        if values.len() != self.columns.len() {
            return Err(invalid("wrong number of index columns"));
        }
        let key = encode(&self.columns, values)?;
        let size = key.len().saturating_add(6);
        if size > MAX_KEY {
            return Err(SqlError::new("54000", format!(
                "index row size {} exceeds btree version 4 maximum {} for index \"{}\"",
                size, MAX_KEY, self.name)));
        }
        Ok(key)
    }
}

/// Encode a leading tuple (possibly all columns), without the TID suffix.
pub fn encode(columns: &[Column], values: &[Value]) -> Result<Vec<u8>, SqlError> {
    if values.len() > columns.len() {
        return Err(invalid("too many index columns"));
    }
    let mut out = Vec::new();
    for (col, value) in columns.iter().zip(values.iter()) {
        let room = match value {
            Value::Text(s) => s.len().saturating_mul(2).saturating_add(3),
            _ => 52,
        };
        out.try_reserve(room).map_err(|_| SqlError::new("53200", "out of memory".to_string()))?;
        if value.is_null() {
            out.push(if col.nulls_first { 0 } else { 2 });
            continue;
        }
        out.push(1);
        let start = out.len();
        match (col.ty, value) {
            (Type::Bool, Value::Bool(v)) => out.push(*v as u8),
            (Type::Int4, Value::Int4(v)) =>
                out.extend_from_slice(&((*v as u32) ^ (1u32 << 31)).to_be_bytes()),
            (Type::Int8, Value::Int8(v)) =>
                out.extend_from_slice(&((*v as u64) ^ (1u64 << 63)).to_be_bytes()),
            (Type::Float8, Value::Float8(v)) => {
                let sign = 1u64 << 63;
                let bits = if v.is_nan() { u64::MAX } else if *v == 0.0 { sign }
                    else if *v < 0.0 { !v.to_bits() } else { v.to_bits() ^ sign };
                out.extend_from_slice(&bits.to_be_bytes());
            }
            (Type::Text | Type::Varchar, Value::Text(s)) | (Type::Bpchar, Value::Bpchar(s)) => {
                let text = if col.ty == Type::Bpchar { s.trim_end_matches(' ') } else { s.as_str() };
                for b in text.bytes() {
                    out.push(b);
                    if b == 0 {
                        out.push(255);
                    }
                }
                out.extend_from_slice(&[0, 0]);
            }
            (Type::Numeric, Value::Numeric(n)) => decimal(&mut out, *n),
            _ => return Err(SqlError::new("42804", "wrong index key type".to_string())),
        }
        if col.desc {
            for b in out.iter_mut().skip(start) {
                *b = !*b;
            }
        }
    }
    Ok(out)
}

/// Compare by sign, decimal point position and 39 zero-padded digits.
/// Formatting the signed integer handles even i128::MIN without negation.
fn decimal(out: &mut Vec<u8>, n: Decimal) {
    if n.mantissa == 0 {
        out.push(1);
        return;
    }
    let text = n.mantissa.to_string();
    let digits = text.strip_prefix('-').unwrap_or(text.as_str());
    let mask = if n.mantissa < 0 { 255 } else { 0 };
    out.push(if mask == 0 { 2 } else { 0 });
    let exp = digits.len() as i64 - n.scale as i64;
    for b in ((exp as u64) ^ (1u64 << 63)).to_be_bytes() {
        out.push(b ^ mask);
    }
    for b in digits.bytes() {
        out.push(b ^ mask);
    }
    for _ in digits.len()..39 {
        out.push(b'0' ^ mask);
    }
}

pub(crate) fn physical(mut key: Vec<u8>, tid: Tid) -> Vec<u8> {
    key.extend_from_slice(&tid.0.to_be_bytes());
    key.extend_from_slice(&tid.1.to_be_bytes());
    key
}

pub(crate) fn unpack(key: &[u8]) -> Result<(&[u8], Tid), SqlError> {
    match key {
        [prefix @ .., a, b, c, d, e, f] if !prefix.is_empty() =>
            Ok((prefix, (u32::from_be_bytes([*a, *b, *c, *d]), u16::from_be_bytes([*e, *f])))),
        _ => Err(crate::corrupt()),
    }
}
