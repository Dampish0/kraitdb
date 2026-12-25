//! Access-method logic for hash, GIN and GiST indexes stored as ordinary
//! WAL-logged B+trees. This crate owns how a logical key becomes physical
//! B+tree keys and which physical key ranges a qualifying operator can
//! match. It knows no SQL, catalogs, transactions or pages: the engine
//! binds operators, scans the trees and always rechecks the heap row, so
//! every scan here only has to return a superset of the true matches.
//!
//! Physical layouts (one B+tree per index, pairs are (key, TID)):
//! - hash: `[int4 code]`, code = FNV-1a of the canonical B+tree encoding
//!   of the value, so values equal under the type's `=` share a code.
//! - GIN: `[int2 key column, bytea entry]`, one pair per distinct entry.
//! - bloom: see [`bloom`].
//! - GiST: `[leading scalar columns..., int2 class, lower bound]` of the
//!   first range or multirange column; see [`gist`].
//! - BRIN, and GiST and SP-GiST classes over other types: GIN's layout.
//!
//! [`registry`] is the process-wide table where concurrent writers
//! announce exclusion constraint keys before checking them.
use types::{SqlError, Type, Value};

pub mod bloom;
pub mod gin;
pub mod gist;
pub mod registry;

type Res<T> = Result<T, SqlError>;

/// An index access method other than the B+tree itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method { Hash, Gin, Gist, Bloom,
    /// BRIN is kept as a tree of every value's entry, so it has GIN's layout.
    Brin,
    /// SP-GiST: the GiST layout over ranges, GIN's over everything else.
    Spgist }

impl Method {
    pub fn name(self) -> &'static str {
        match self { Method::Hash => "hash", Method::Gin => "gin", Method::Gist => "gist", Method::Bloom => "bloom",
            Method::Brin => "brin", Method::Spgist => "spgist" }
    }

    pub fn oid(self) -> u32 {
        match self { Method::Hash => 405, Method::Gin => 2742, Method::Gist => 783, Method::Bloom => 15520,
            Method::Brin => 3580, Method::Spgist => 4000 }
    }

    /// The durable code in a table definition.
    pub fn code(self) -> u8 {
        match self { Method::Hash => 1, Method::Gin => 2, Method::Gist => 3, Method::Bloom => 4,
            Method::Brin => 5, Method::Spgist => 6 }
    }

    pub fn from_code(code: u8) -> Option<Method> {
        match code { 1 => Some(Method::Hash), 2 => Some(Method::Gin), 3 => Some(Method::Gist), 4 => Some(Method::Bloom),
            5 => Some(Method::Brin), 6 => Some(Method::Spgist), _ => None }
    }
}

/// FNV-1a, 64 bits, with a separator after each part.
pub fn fnv64(parts: &[&[u8]]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for p in parts {
        for b in p.iter() {
            h ^= u64::from(*b);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        h ^= 0xff;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// Canonical bytes of one non-NULL value: equal under `=` iff equal bytes.
pub fn canonical(ty: Type, v: &Value) -> Res<Vec<u8>> {
    btree::encode(&[btree::Column::new(ty, false)], std::slice::from_ref(v))
}

/// Hash index code. rattleDB exposes no hash support functions, so the code
/// only has to be stable, not equal to PostgreSQL's hashint4/hashtext.
pub fn hash_code(ty: Type, v: &Value) -> Res<i32> {
    let h = fnv64(&[&canonical(ty, v)?]);
    Ok(((h >> 32) ^ (h & 0xffff_ffff)) as u32 as i32)
}

pub fn hash_key(ty: Type, v: &Value) -> Res<Option<Vec<Value>>> {
    if v.is_null() { return Ok(None); }
    Ok(Some(vec![Value::Int4(hash_code(ty, v)?)]))
}

pub fn hash_spec() -> Vec<btree::Column> { vec![btree::Column::new(Type::Int4, false)] }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_follows_equality() {
        let a = hash_code(Type::Bpchar, &Value::Bpchar("ab  ".to_string())).unwrap();
        let b = hash_code(Type::Bpchar, &Value::Bpchar("ab".to_string())).unwrap();
        assert!(a == b);
        let z = hash_code(Type::Float8, &Value::Float8(0.0)).unwrap();
        let n = hash_code(Type::Float8, &Value::Float8(-0.0)).unwrap();
        assert!(z == n);
        assert!(hash_code(Type::Int4, &Value::Int4(1)).unwrap() != hash_code(Type::Int4, &Value::Int4(2)).unwrap());
        assert!(hash_key(Type::Int4, &Value::Null).unwrap().is_none());
        for m in [Method::Hash, Method::Gin, Method::Gist, Method::Bloom, Method::Brin, Method::Spgist] { assert!(Method::from_code(m.code()) == Some(m)); }
    }
}
