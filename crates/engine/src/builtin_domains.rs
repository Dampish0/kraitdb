//! The built-in types that are held as another type's values: `oid`, `name`
//! and the `reg*` types. A column, argument or variable of one holds Int8 or
//! Text and carries the type's OID as its `domain`, as one of a user domain
//! does, so rows, index keys and stored definitions are those of the base type.
//!
//! What reads a `domain` and must know these: `named` (resolution, the check),
//! `signature` (declared OIDs), `params`, `copy`, `join` (the wire type),
//! `views`, `system` (pg_attribute, information_schema), `parameters`
//! (messages) and the PL/pgSQL assignment.
use super::*;
use bind::Binder;

/// (name, OID, array OID). `regoperator` is a cast only.
const TYPES: [(&str,u32,u32);8] = [
    ("oid",26,1028), ("name",19,1003), ("regproc",24,1008), ("regprocedure",2202,2207),
    ("regclass",2205,2210), ("regtype",2206,2211), ("regrole",4096,4097), ("regnamespace",4089,4090),
];

/// The longest a `name` is, in bytes.
pub(crate) const NAME_BYTES: usize = 63;

/// The type that a name such as `regclass` or `oid[]` gives: its OID, and
/// whether it is an array.
pub(crate) fn lookup(name: &str) -> Option<(u32,bool)> {
    let scalar = name.trim_end_matches("[]");
    let (scalar,array) = match scalar.strip_prefix('_') { Some(s) => (s,true), None => (scalar,scalar != name) };
    TYPES.iter().find(|t| t.0 == scalar).map(|t| (t.1,array))
}

pub(crate) fn is(id: u32) -> bool { TYPES.iter().any(|t| t.1 == id) }

/// Whether `oid` is one of these types or an array of one, on the wire.
pub(crate) fn is_wire(oid: u32) -> bool { TYPES.iter().any(|t| t.1 == oid || t.2 == oid) }

/// Whether the engine reads a parameter of this type from text (`oid`, the
/// `reg*` types and their arrays), and if so whether it is an array.
pub fn converted_parameter(oid: u32) -> Option<bool> {
    of_wire(oid).filter(|&(id,_)| id != 19).map(|(_,array)| array)
}

/// The scalar type behind a wire OID, and whether the OID is its array's.
pub(crate) fn of_wire(oid: u32) -> Option<(u32,bool)> {
    TYPES.iter().find_map(|t| (t.1 == oid).then_some((t.1,false)).or_else(|| (t.2 == oid).then_some((t.1,true))))
}

/// The type of the values.
pub(crate) fn base(id: u32,array: bool) -> Type {
    let ty = if id == 19 { Type::Text } else { Type::Int8 };
    if array { ty.array() } else { ty }
}

/// The wire type of a column or field declared with the type `domain`, which
/// is 0 or a catalog domain for the others.
pub(crate) fn column_wire(domain: u32,ty: types::Type) -> Option<u32> {
    is(domain).then(|| wire_oid(domain,ty.element().is_some()))
}

/// The element's OID, if `oid` is the array of one of these types.
pub fn element_parameter(oid: u32) -> Option<u32> {
    TYPES.iter().find(|t| t.2 == oid).map(|t| t.1)
}

/// The OID that catalogs and clients see.
pub(crate) fn wire_oid(id: u32,array: bool) -> u32 {
    if !array { return id; }
    TYPES.iter().find(|t| t.1 == id).map_or(id,|t| t.2)
}

/// The OID of a domain or of its array: a built-in one has its own, and a
/// user's follows the domain's.
pub(crate) fn wire_oid_or_next(domain: u32,array: bool) -> u32 {
    if is(domain) { wire_oid(domain,array) } else { domain.saturating_add(u32::from(array)) }
}

pub(crate) fn size(oid: u32) -> i16 {
    match of_wire(oid) { Some((19,false)) => 64, Some((_,false)) => 4, _ => -1 }
}

pub(crate) fn label(id: u32) -> Option<&'static str> { TYPES.iter().find(|t| t.1 == id).map(|t| t.0) }

/// `oid` or `oid[]`: the name of a declared type.
pub(crate) fn full_label(id: u32,array: bool) -> Option<String> {
    label(id).map(|n| if array { format!("{}[]",n) } else { n.to_string() })
}

/// The function of the call that converts to the type, which also gives an
/// expression its wire type.
fn call(id: u32,array: bool) -> Option<String> { full_label(id,array).map(|n| format!("cast_{}",n)) }

fn truncated(s: &str) -> String {
    let mut end = s.len().min(NAME_BYTES);
    while end > 0 && !s.is_char_boundary(end) { end -= 1; }
    s.get(..end).unwrap_or_default().to_string()
}

fn out_of_range() -> SqlError { SqlError::new("22003","OID out of range".to_string()) }

/// `oidin`: decimal digits with an optional sign, a negative number meaning
/// the bits of a signed 32-bit one. `None` if the text isn't a number.
fn oid_input(s: &str) -> Option<Result<u32,SqlError>> {
    let t = s.trim_matches(|c: char| c.is_ascii_whitespace());
    let digits = t.strip_prefix(|c| c == '-' || c == '+').unwrap_or(t);
    if digits.is_empty() || !digits.bytes().all(|c| c.is_ascii_digit()) { return None; }
    let range = || SqlError::new("22003",format!("value \"{}\" is out of range for type oid",s));
    Some(t.parse::<i64>().ok()
        .and_then(|n| u32::try_from(n).ok().or_else(|| i32::try_from(n).ok().map(|n| n as u32)))
        .ok_or_else(range))
}

fn missing(id: u32,s: &str) -> SqlError {
    let (code,what) = match id {
        4096 => ("42704","role"), 2205 => ("42P01","relation"), 2206 => ("42704","type"),
        4089 => ("3F000","schema"), 24 | 2202 => ("42883","function"),
        _ => return SqlError::new("22P02",format!("invalid input syntax for type oid: \"{}\"",s)),
    };
    SqlError::new(code,format!("{} \"{}\" does not exist",what,s))
}

impl Engine {
    fn builtin_scalar(&self,id: u32,v: &Value) -> Result<Value,SqlError> {
        if v.is_null() { return Ok(Value::Null); }
        if id == 19 {
            let s = match v { Value::Text(s) => s.clone(), other => self.settings.format(other).unwrap_or_default() };
            return Ok(Value::Text(truncated(&s)));
        }
        let oid = match v {
            Value::Int4(n) => *n as u32,
            Value::Int2(n) => i32::from(*n) as u32,
            Value::Int8(n) => u32::try_from(*n).map_err(|_| out_of_range())?,
            Value::Enum(3734 | 3769,n,_) => *n,
            other => {
                let s = types::format_text(other).unwrap_or_default();
                match oid_input(&s) {
                    Some(n) => n?,
                    None if id == 26 => return Err(missing(id,&s)),
                    None if s == "-" => 0,
                    None => self.reg_oid(label(id).unwrap_or_default(),&s).ok_or_else(|| missing(id,&s))?,
                }
            }
        };
        Ok(Value::Int8(i64::from(oid)))
    }

    /// `v` as a value of the type `id`, or of its array: from a number, or
    /// from the text that the type's input function reads.
    pub(crate) fn builtin_value(&self,id: u32,array: bool,v: &Value) -> Result<Value,SqlError> {
        if !array || v.is_null() { return self.builtin_scalar(id,v); }
        let parsed;
        let items = match v {
            Value::Array(_,a) => a,
            other => {
                let s = types::format_text(other).unwrap_or_default();
                parsed = types::parse_text(Type::Array(25),&s)?;
                match &parsed { Value::Array(_,a) => a, _ => return Err(missing(id,&s)) }
            }
        };
        Ok(types::arrays::map(items,base(id,false),|x| self.builtin_scalar(id,x))?)
    }

    /// The names that a `reg*` value or array of them prints as.
    pub(crate) fn builtin_names(&self,oid: u32,v: &Value) -> Result<Value,SqlError> {
        let Some((id,_)) = of_wire(oid) else {
            return Ok(match v { Value::Int8(n) => Value::Text(self.reg_name(oid,*n as u32)), other => other.clone() });
        };
        Ok(match v {
            Value::Int8(n) => Value::Text(self.reg_name(id,*n as u32)),
            Value::Array(_,a) => types::arrays::map(a,Type::Text,|x| Ok::<Value,SqlError>(match x {
                Value::Int8(n) => Value::Text(self.reg_name(id,*n as u32)),
                other => other.clone(),
            }))?,
            other => other.clone(),
        })
    }

    /// `name(type,...)`, as `regprocedure` reads it.
    pub(crate) fn procedure_oid(&self,s: &str) -> Option<u32> {
        let (name,rest) = s.trim().split_once('(')?;
        let list = rest.strip_suffix(')')?.trim();
        let mut wanted = Vec::new();
        if !list.is_empty() {
            for part in list.split(',') { wanted.push(self.reg_oid("regtype",part.trim())?); }
        }
        let n = builtin::object(name.trim())?;
        let raw = n.schema.as_ref().map_or_else(|| n.name.clone(),|s| format!("{}\0{}",s,n.name));
        let own = self.candidates(&raw).unwrap_or_default().into_iter()
            .find(|id| self.objects.functions.get(id).map_or(false,|f| signature::inputs(&f.args) == wanted));
        if own.is_some() || n.schema.as_deref().unwrap_or("pg_catalog") != "pg_catalog" { return own; }
        metadata::PROCS.lines().find_map(|line| {
            let mut f = line.split('|');
            let id = f.next()?.parse().ok()?;
            if f.next() != Some(n.name.as_str()) { return None; }
            let args: Vec<u32> = f.next()?.split_whitespace().filter_map(|a| a.parse().ok()).collect();
            (args == wanted).then_some(id)
        })
    }
}

/// Which types PostgreSQL has a cast from: numbers and text to the OID types,
/// and anything to `name` when asked for.
fn castable(from: Type,id: u32,explicit: bool) -> bool {
    let from = from.element().unwrap_or(from);
    if from == Type::Unknown { return true; }
    match id {
        19 => true,
        26 => matches!(from,Type::Int2 | Type::Int4 | Type::Int8 | Type::Regconfig | Type::Regdictionary) || explicit && from.is_text(),
        _ => matches!(from,Type::Int2 | Type::Int4 | Type::Int8) || from.is_text(),
    }
}

/// `b`, holding a value of the wire type `oid`, so that it shows as one.
pub(crate) fn shown_as(b: Bound,oid: u32) -> Bound {
    let Some(name) = of_wire(oid).and_then(|(id,array)| call(id,array)) else { return b; };
    let (ty,pos) = (b.ty,b.pos);
    Bound::new(Kind::Call(name,vec![b]),ty,pos)
}

impl Binder<'_> {
    /// The literal or parameter `b` as compared with `other`. A `reg*` value
    /// compares by `oid`'s operators, so a literal beside one is a number.
    pub(crate) fn beside(&mut self,other: &Bound,b: Bound) -> Result<Bound,SqlError> {
        let Some((id,array)) = other.wire().and_then(of_wire) else { return Ok(b); };
        let id = if id == 19 { 19 } else { 26 };
        let pos = b.pos;
        // Left as a constant or parameter, which an index can be searched with.
        if let (Some(db),Kind::Const(v)) = (self.engine,&b.kind) {
            let value = db.builtin_value(id,array,v).map_err(|e| e.or_at(pos))?;
            return Ok(Bound::new(Kind::Const(value),base(id,array),pos));
        }
        if let (Some(db),Kind::Param(n)) = (self.engine,&b.kind) {
            db.infer(*n,wire_oid(id,array),pos)?;
            return Ok(Bound::new(Kind::Param(*n),base(id,array),pos));
        }
        Ok(b)
    }

    /// The OID that a `regconfig` or `regdictionary` value stands for.
    pub(crate) fn object_number(&mut self,b: Bound) -> Result<Bound,SqlError> {
        let same = b.clone();
        Ok(self.builtin_coerce(b,26,false,true)?.unwrap_or(same))
    }

    /// `b` as a value of the built-in type `id`; `None` if there is no such
    /// cast. A literal is converted now, so that its error has its place, and
    /// a parameter of unknown type takes this one.
    pub(crate) fn builtin_coerce(&mut self,mut b: Bound,id: u32,array: bool,explicit: bool) -> Result<Option<Bound>,SqlError> {
        let Some(name) = call(id,array) else { return Ok(Some(b)); };
        if b.wire() == Some(wire_oid(id,array)) { return Ok(Some(b)); }
        if id == 19 { b = bind::named(b); }
        if !castable(b.ty,id,explicit) || b.ty != Type::Unknown && b.ty.element().is_some() != array {
            return Ok(None);
        }
        let (ty,pos) = (base(id,array),b.pos);
        if b.ty == Type::Unknown {
            if let Some(db) = self.engine {
                if let Kind::Param(n) = b.kind {
                    db.infer(n,wire_oid(id,array),pos)?;
                    b.ty = ty;
                } else if let Kind::Const(v) = &b.kind {
                    let value = db.builtin_value(id,array,v).map_err(|e| e.or_at(pos))?;
                    b = Bound::new(Kind::Const(value),ty,pos);
                }
            }
        }
        Ok(Some(Bound::new(Kind::Call(name,vec![b]),ty,pos)))
    }
}
