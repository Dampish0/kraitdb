//! The geometric types, whose values and operators `builtins::geo` holds.
use crate::{Type, Value, SqlError};
use builtins::geo::{self, Kind};

impl Type {
    /// Which geometric type this is.
    pub fn geo(self) -> Option<Kind> {
        Some(match self {
            Type::Point => Kind::Point,
            Type::Lseg => Kind::Lseg,
            Type::Path => Kind::Path,
            Type::Rect => Kind::Box,
            Type::Polygon => Kind::Polygon,
            Type::Line => Kind::Line,
            Type::Circle => Kind::Circle,
            _ => return None,
        })
    }

    pub fn of_geo(kind: Kind) -> Type {
        match kind {
            Kind::Point => Type::Point,
            Kind::Lseg => Type::Lseg,
            Kind::Path => Type::Path,
            Kind::Box => Type::Rect,
            Kind::Polygon => Type::Polygon,
            Kind::Line => Type::Line,
            Kind::Circle => Type::Circle,
        }
    }
}

/// The value a geometric operator or function gives.
pub fn value(out: geo::Out) -> Value {
    match out {
        geo::Out::Null => Value::Null,
        geo::Out::Bool(b) => Value::Bool(b),
        geo::Out::Float(x) => Value::Float8(x),
        geo::Out::Int(n) => Value::Int4(i32::try_from(n).unwrap_or(i32::MAX)),
        geo::Out::Shape(g) => Value::Geo(Box::new(g)),
    }
}

/// An operator, by its symbol, or a function, by its name. A NULL argument
/// gives NULL.
pub fn call(name: &str, args: &[Value]) -> Result<Value, SqlError> {
    let mut given = Vec::new();
    for a in args {
        given.push(match a {
            Value::Null => return Ok(Value::Null),
            Value::Geo(g) => geo::Arg::Shape(g),
            Value::Float8(x) => geo::Arg::Float(*x),
            Value::Int4(n) => geo::Arg::Int(i64::from(*n)),
            _ => return Err(SqlError::new("42883", "no matching function signature".to_string())),
        });
    }
    geo::call(name, &given).map(value)
}

/// A cast between two geometric types, which the target's function makes.
pub fn cast(g: &geo::Geo, to: Kind) -> Result<Value, SqlError> {
    geo::call(to.name(), &[geo::Arg::Shape(g)]).map(value)
}
