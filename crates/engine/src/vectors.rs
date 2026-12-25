//! `oidvector` and `int2vector`, which the catalogs' argument and key lists
//! have, as cast targets. A value is an array with a lower bound of 0, shown as
//! its elements with spaces between them; there are no columns of these types.
use super::*;
use bind::{Binder, Bound, Kind};
use sql::{Expr, ExprKind};
use types::{codes, parse_text};

/// The wire OID of the vector type that `name` names.
pub(crate) fn wire_of(name: &str) -> Option<u32> {
    match name { "int2vector" => Some(22), "oidvector" => Some(30), _ => None }
}

pub(crate) fn label(wire: u32) -> Option<&'static str> {
    match wire { 22 => Some("int2vector"), 30 => Some("oidvector"), _ => None }
}

fn element(wire: u32) -> Type { if wire == 22 { Type::Int2 } else { Type::Int8 } }

/// `b` as a vector of the type `wire`, to be converted when it is evaluated.
fn converted(b: Bound,wire: u32) -> Bound {
    let pos = b.pos;
    let name = format!("cast_{}",label(wire).unwrap_or_default());
    Bound::new(Kind::Call(name,vec![b]),element(wire).array(),pos)
}

impl Engine {
    /// The vector that text or an array gives.
    pub(crate) fn vector_value(&self,wire: u32,v: &Value) -> Result<Value,SqlError> {
        let one = |x: &Value| -> Result<Value,SqlError> {
            if wire == 30 { return self.builtin_value(26,false,x); }
            match x {
                Value::Int2(_) => Ok(x.clone()),
                other => parse_text(Type::Int2,&types::format_text(other).unwrap_or_default()),
            }
        };
        let mut items = Vec::new();
        match v {
            Value::Null => return Ok(Value::Null),
            Value::Array(_,a) => for x in a.unnest() {
                let Some(x) = x.as_ref().filter(|x| !x.is_null()) else {
                    return Err(SqlError::new("42804",format!("array is not a valid {}",label(wire).unwrap_or_default())));
                };
                items.push(Some(one(x)?));
            },
            other => for word in types::format_text(other).unwrap_or_default().split_whitespace() {
                items.push(Some(one(&Value::Text(word.to_string()))?));
            },
        }
        let n = i32::try_from(items.len()).map_err(|_| SqlError::new("54000","array size exceeds the maximum allowed".to_string()))?;
        let array = types::Array::new(if n == 0 { Vec::new() } else { vec![(n,0)] },items)?;
        Ok(Value::Array(element(wire),Box::new(array)))
    }
}

impl Binder<'_> {
    /// `operand::oidvector`. An `ARRAY[...]` converts element by element, but
    /// PostgreSQL has no cast from a value that is an array already.
    pub(crate) fn vector_cast(&mut self,operand: &Expr,wire: u32,at: usize,pos: usize) -> Result<Bound,SqlError> {
        let b = match &operand.kind {
            ExprKind::Function { name,args,.. } if name == "array" => self.array_expr(args,Some(element(wire)),pos)?,
            _ => {
                let b = self.bind(operand)?;
                if b.wire().or_else(|| crate::builtin::wire(&b).map(|w| w.0)) == Some(wire) { return Ok(b); }
                if b.ty != Type::Unknown && !b.ty.is_text() {
                    let from = match b.wire().or_else(|| crate::builtin::wire(&b).map(|w| w.0)).and_then(crate::builtin_domains::of_wire) {
                        Some((id,true)) => format!("{}[]",crate::builtin_domains::label(id).unwrap_or_default()),
                        _ => b.ty.name().to_string(),
                    };
                    return Err(SqlError::at(codes::CANNOT_COERCE,
                        format!("cannot cast type {} to {}",from,label(wire).unwrap_or_default()),at));
                }
                b
            }
        };
        if let (Some(db),Kind::Param(n)) = (self.engine,&b.kind) {
            if b.ty == Type::Unknown {
                db.infer(*n,wire,pos)?;
                return Ok(converted(Bound::new(Kind::Param(*n),Type::Text,pos),wire));
            }
        }
        if let (Some(db),Kind::Const(v)) = (self.engine,&b.kind) {
            db.vector_value(wire,v).map_err(|e| e.or_at(b.pos))?;
        }
        Ok(converted(b,wire))
    }

    /// The literal `b` beside a vector is read as one.
    pub(crate) fn beside_vector(&mut self,other: &Bound,b: Bound) -> Bound {
        match other.wire().or_else(|| crate::builtin::wire(other).map(|w| w.0)) {
            Some(wire) if label(wire).is_some() && matches!(b.kind,Kind::Const(_)) => converted(b,wire),
            _ => b,
        }
    }
}
