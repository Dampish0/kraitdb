//! When two keys of an exclusion constraint conflict.
use crate::methods::Access;
use types::{SqlError, Value};

/// The lock key of a session's registry token.
pub fn token_key(token: u64) -> Vec<u8> {
    let mut k = b"exclusion ".to_vec();
    k.extend_from_slice(&token.to_be_bytes());
    k
}

pub fn bad() -> SqlError { SqlError::new("XX000","exclusion constraint key does not match its index".to_string()) }

/// Whether two logical keys conflict. NULL never conflicts.
pub fn conflicts(access: &Access, a: &[Value], b: &[Value]) -> Result<bool,SqlError> {
    if a.len() != b.len() || access.operators.len() != a.len() { return Err(bad()); }
    for ((op,x),y) in access.operators.iter().zip(a).zip(b) {
        if x.is_null() || y.is_null() { return Ok(false); }
        let hit = match (op.as_str(),x) {
            ("=",_) => types::compare(x,y)? == Some(std::cmp::Ordering::Equal),
            ("<>",_) => types::compare(x,y)? != Some(std::cmp::Ordering::Equal),
            (_,Value::Range(ty,_)) => types::spans::call(*ty,op,&[x.clone(),y.clone()])? == Value::Bool(true),
            (_,Value::Geo(_)) => types::geometry::call(op,&[x.clone(),y.clone()])? == Value::Bool(true),
            ("&&",Value::Inet(x)) => match y { Value::Inet(y) => x.subnet(*y,true) || y.subnet(*x,true), _ => return Err(bad()) },
            _ => return Err(bad()),
        };
        if !hit { return Ok(false); }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use types::Type;

    #[test]
    fn operators() {
        let access = Access { method: am::Method::Gist, classes: vec![15009,10078],
            operators: vec!["=".to_string(),"&&".to_string()], options: Vec::new() };
        let clock = types::Clock::new(types::Zone::UTC,0).unwrap();
        let r = |s: &str| types::spans::parse(Type::Int4Range,s,clock.clone()).unwrap();
        assert!(conflicts(&access,&[Value::Int4(1),r("[1,5)")],&[Value::Int4(1),r("[4,9)")]).unwrap());
        assert!(!conflicts(&access,&[Value::Int4(1),r("[1,5)")],&[Value::Int4(2),r("[4,9)")]).unwrap());
        assert!(!conflicts(&access,&[Value::Int4(1),r("[1,5)")],&[Value::Int4(1),r("[5,9)")]).unwrap());
        assert!(!conflicts(&access,&[Value::Null,r("[1,5)")],&[Value::Null,r("[1,5)")]).unwrap());
        assert!(token_key(1) != token_key(2));
    }
}
