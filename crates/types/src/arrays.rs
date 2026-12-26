//! Array elements use the scalar SQL codecs. Rank belongs to the value,
//! never to the type, and elements cannot themselves be arrays.
use super::*;
use std::cmp::Ordering;

fn invalid() -> SqlError { SqlError::new("42804","invalid array element type".to_string()) }

impl array::Element for Value {
    // Engine calls send_with/recv_with because OIDs are dynamic.
    const OID: u32 = 0;
    fn input(s: &str) -> array::Result<Self> { Ok(Value::Text(s.to_string())) }
    fn output(&self) -> String { format_text(self).unwrap_or_default() }
    fn send(&self) -> Vec<u8> { crate::send(self).unwrap_or_default() }
    fn recv(_: &[u8]) -> array::Result<Self> { Err(invalid()) }
    fn compare(&self, rhs: &Self) -> Ordering {
        compare(self,rhs).ok().flatten().unwrap_or_else(|| self.output().cmp(&rhs.output()))
    }
    fn extra(&self) -> usize {
        match self {
            Value::Text(s) | Value::Bpchar(s) | Value::Citext(s) | Value::Xml(s) => s.len(),
            Value::Bytea(b) => b.len(),
            Value::Bit(b) | Value::Varbit(b) => b.bytes().len(),
            Value::Hstore(h) => h.size(),
            Value::Ltree(p) => p.as_str().len(),
            Value::Lquery(_) | Value::Ltxtquery(_) => self.output().len(),
            Value::Geo(g) => g.size(),
            Value::Number(_) | Value::Json(_) | Value::Jsonb(_) | Value::JsonPath(_) | Value::Range(..) =>
                self.output().len(),
            _ => 0,
        }
    }
}

pub fn item(v: Value) -> Option<Value> { if v.is_null() { None } else { Some(v) } }

pub fn vector(element: Type, items: Vec<Value>) -> array::Result<Value> {
    let n = i32::try_from(items.len()).map_err(|_| invalid())?;
    let a = Array::new(vec![(n,1)],items.into_iter().map(item).collect())?;
    Ok(Value::Array(element,Box::new(a)))
}

pub fn strings(items: Vec<Option<String>>) -> array::Result<Value> {
    vector(Type::Text,items.into_iter().map(|s| s.map(Value::Text).unwrap_or(Value::Null)).collect())
}

pub fn parse(ty: Type, s: &str, clock: Clock) -> array::Result<Value> {
    let element = ty.element().ok_or_else(invalid)?;
    // Boxes hold commas, so their arrays separate with semicolons.
    let (shape,raw): (Vec<_>,Vec<Option<String>>) = if element == Type::Rect {
        let a = Array::<array::Semicolon>::input(s)?;
        (a.shape().to_vec(),a.unnest().map(|x| x.as_ref().map(|t| t.0.clone())).collect())
    } else {
        let a = Array::<String>::input(s)?;
        (a.shape().to_vec(),a.unnest().cloned().collect())
    };
    let mut items = Vec::new();
    for x in raw {
        items.push(match x { Some(t) => Some(parse_in(element,&t,clock)?), None => None });
    }
    Ok(Value::Array(element,Box::new(Array::new(shape,items)?)))
}

pub fn map(a: &Array<Value>, target: Type, f: impl Fn(&Value) -> array::Result<Value>) -> array::Result<Value> {
    let mut values = Vec::new();
    for x in a.unnest() {
        values.push(match x { Some(v) => item(f(v)?), None => None });
    }
    Ok(Value::Array(target,Box::new(Array::new(a.shape().to_vec(),values)?)))
}

pub fn output(element: Type, a: &Array<Value>, zone: Zone) -> String {
    let values: Vec<Option<String>> = a.unnest().map(|x| x.as_ref().and_then(|v| format_in(v,zone))).collect();
    if element == Type::Rect {
        let values = values.into_iter().map(|x| x.map(array::Semicolon)).collect();
        return Array::<array::Semicolon>::new(a.shape().to_vec(),values).map(|a| a.output()).unwrap_or_default();
    }
    Array::<String>::new(a.shape().to_vec(),values).map(|a| a.output()).unwrap_or_default()
}

/// `hstore(text[])`: keys and values in turn, or a row for each pair.
pub fn hstore_from_array(a: &array::Array<Value>) -> Result<crate::Hstore,SqlError> {
    match a.shape() {
        [] => return Ok(crate::Hstore::default()),
        [(n,_)] if n % 2 != 0 => return Err(SqlError::new("2202E","array must have even number of elements".to_string())),
        [_] => {}
        [_,(2,_)] => {}
        [_,_] => return Err(SqlError::new("2202E","array must have two columns".to_string())),
        _ => return Err(SqlError::new("2202E","wrong number of array subscripts".to_string())),
    }
    let mut pairs = Vec::new();
    let mut key = None;
    for item in a.unnest() {
        let text = item.as_ref().and_then(format_text);
        match key.take() {
            None => key = Some(text.ok_or_else(|| SqlError::new("22004","null value not allowed for hstore key".to_string()))?),
            Some(k) => pairs.push((k,text)),
        }
    }
    Ok(crate::Hstore::new(pairs))
}
