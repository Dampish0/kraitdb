//! The `bloom` extension's access method. PostgreSQL keeps a signature per
//! row and tests every one of them; rattleDB keeps a pair per non-NULL column,
//! `[int2 key column, int4 hash]`, and intersects the columns a query compares.
//! Both answer equality only, over any subset of the columns, with the heap
//! rechecked, so `length` and `colN` are kept and reported but size nothing.
use types::{SqlError, Type, Value};

/// The physical key of the B+tree that holds the pairs.
pub fn spec() -> Vec<btree::Column> {
    vec![btree::Column::new(Type::Int2, false),btree::Column::new(Type::Int4, false)]
}

/// The pair for value `v` of key column `n`; none for NULL, which equals nothing.
pub fn key(n: usize, ty: Type, v: &Value) -> Result<Option<Vec<Value>>,SqlError> {
    if v.is_null() { return Ok(None); }
    let n = i16::try_from(n).map_err(|_| SqlError::new("54011","too many index columns".to_string()))?;
    Ok(Some(vec![Value::Int2(n),Value::Int4(super::hash_code(ty,v)?)]))
}
