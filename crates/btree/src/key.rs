//! Prefix-free columns. The NULL marker is independent of payload inversion.

use types::{SqlError, Type, Value};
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
            Value::Hstore(h) => h.size().saturating_mul(2).saturating_add(h.len().saturating_mul(8)).saturating_add(12),
            Value::Bit(b) | Value::Varbit(b) => b.bytes().len().saturating_mul(2).saturating_add(7),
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
            (Type::Money, Value::Money(v)) =>
                out.extend_from_slice(&((*v as u64) ^ (1u64 << 63)).to_be_bytes()),
            (Type::Float8, Value::Float8(v)) => {
                let sign = 1u64 << 63;
                let bits = if v.is_nan() { u64::MAX } else if *v == 0.0 { sign }
                    else if *v < 0.0 { !v.to_bits() } else { v.to_bits() ^ sign };
                out.extend_from_slice(&bits.to_be_bytes());
            }
            (Type::Text | Type::Varchar, Value::Text(s)) | (Type::Bpchar, Value::Bpchar(s)) => {
                let text = if col.ty == Type::Bpchar { s.trim_end_matches(' ') } else { s.as_str() };
                bytes_key(&mut out, text.as_bytes());
            }
            // Folded, so that a unique index ignores case as `=` does.
            (Type::Citext, Value::Citext(s)) => bytes_key(&mut out, s.to_ascii_lowercase().as_bytes()),
            (Type::Named(id),Value::Enum(oid,rank,_)) if id == *oid => out.extend_from_slice(&rank.to_be_bytes()),
            (Type::Regconfig | Type::Regdictionary, Value::Enum(_,oid,_)) => out.extend_from_slice(&oid.to_be_bytes()),
            (Type::TsVector, Value::TsVector(v)) => v.key(&mut out),
            (Type::TsQuery, Value::TsQuery(v)) => v.key(&mut out),
            (Type::Numeric, Value::Number(n)) => out.extend_from_slice(&n.key()),
            (ty, Value::Temporal(t)) if ty == types::type_of(value) => out.extend_from_slice(&t.key()),
            (Type::Timetz, Value::Timetz(t, zone)) => {
                let (utc, west) = types::timetz_key(t, zone);
                out.extend_from_slice(&(utc ^ i128::MIN).to_be_bytes());
                out.extend_from_slice(&(west ^ i32::MIN).to_be_bytes());
            }
            (Type::Jsonb, Value::Jsonb(j)) => out.extend_from_slice(&j.key()),
            (Type::Int2,Value::Int2(x)) => out.extend_from_slice(&(*x ^ i16::MIN).to_be_bytes()),
            (Type::Float4,Value::Float4(v)) => {
                let sign = 1u32 << 31;
                let bits = if v.is_nan() { u32::MAX } else if *v == 0.0 { sign }
                    else if *v < 0.0 { !v.to_bits() } else { v.to_bits() ^ sign };
                out.extend_from_slice(&bits.to_be_bytes());
            }
            (Type::Bytea,Value::Bytea(b)) => bytes_key(&mut out,b),
            (Type::Uuid,Value::Uuid(v)) => out.extend_from_slice(&v.key()),
            (Type::Inet,Value::Inet(v)) | (Type::Cidr,Value::Cidr(v)) => out.extend_from_slice(&v.key()),
            (Type::Macaddr,Value::Macaddr(v)) => out.extend_from_slice(&v.key()),
            (Type::Macaddr8,Value::Macaddr8(v)) => out.extend_from_slice(&v.key()),
            // PostgreSQL's order: the bytes, then the shorter string first.
            (Type::Bit | Type::Varbit,Value::Bit(b) | Value::Varbit(b)) => {
                bytes_key(&mut out,b.bytes());
                out.extend_from_slice(&(b.len() as u32).to_be_bytes());
            }
            (Type::Hstore,Value::Hstore(h)) => out.extend_from_slice(&h.sort_key()),
            (Type::Tid,Value::Tid(block,line)) => {
                out.extend_from_slice(&block.to_be_bytes());
                out.extend_from_slice(&line.to_be_bytes());
            }
            (ty,Value::Range(t,v)) if ty == *t => match types::spans::user_parts(v) {
                // Bound by bound, in the order of the subtype's own keys: the
                // order of `range::Range`.
                Some(parts) => {
                    for (lo,hi,flags) in parts {
                        let Some(flags) = flags else { out.push(1); continue; };
                        out.push(2);
                        for (bound,lower,inclusive) in [(lo,true,flags.starts_with('[')),(hi,false,flags.ends_with(']'))] {
                            let Some(x) = bound else { out.push(if lower { 0 } else { 2 }); continue; };
                            out.push(1);
                            let column = Column { ty: types::type_of(x), desc: false, nulls_first: false };
                            let key = encode(std::slice::from_ref(&column),std::slice::from_ref(x))?;
                            out.extend_from_slice(&key);
                            out.push(u8::from(inclusive != lower));
                        }
                    }
                    out.push(0);
                }
                None => out.extend_from_slice(&v.key(t.multi())),
            },
            (ty,Value::Array(t,a)) if ty.element() == Some(*t) => {
                // Scalar keys are prefix-free. The end marker sorts before
                // either scalar marker, then rank, lengths and lower bounds.
                let col = Column::new(*t,false);
                for v in a.unnest() {
                    if let Some(x) = v {
                        out.extend_from_slice(&encode(&[col],std::slice::from_ref(x))?);
                    } else { out.push(2); }
                }
                out.push(0);
                out.push(a.shape().len() as u8);
                for (n,_) in a.shape() { out.extend_from_slice(&n.to_be_bytes()); }
                for (_,lo) in a.shape() { out.extend_from_slice(&(*lo ^ i32::MIN).to_be_bytes()); }
            }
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

/// Escape embedded zeros so a terminator sorts before any continuation.
fn bytes_key(out: &mut Vec<u8>, text: &[u8]) {
    for &b in text {
        out.push(b);
        if b == 0 { out.push(255); }
    }
    out.extend_from_slice(&[0, 0]);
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
