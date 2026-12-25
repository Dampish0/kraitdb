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
const TYPES: [(&str,u32,u32);9] = [
    ("oid",26,1028), ("name",19,1003), ("regproc",24,1008), ("regprocedure",2202,2207),
    ("regclass",2205,2210), ("regtype",2206,2211), ("regrole",4096,4097), ("regnamespace",4089,4090),
    ("regcollation",4191,4192),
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

/// A branch of `CASE` or the like as PostgreSQL's `select_common_type` sees
/// it: one of these types, or any other.
#[derive(Clone,Copy,PartialEq)]
pub(crate) enum Member { Domain(u32,bool), Plain(Type) }

/// The member for a branch of the type `ty` that clients see as `wire`; a
/// literal of unknown type says nothing.
pub(crate) fn member(wire: Option<u32>,ty: Type) -> Option<Member> {
    match wire.and_then(of_wire) {
        Some((id,array)) => Some(Member::Domain(id,array)),
        None => (ty != Type::Unknown).then_some(Member::Plain(ty)),
    }
}

pub(crate) fn bound_member(b: &Bound) -> Option<Member> {
    member(b.wire().or_else(|| crate::builtin::wire(b).map(|w| w.0)),b.ty)
}

impl Member {
    /// The element type, as one of these types' OID or else itself, and
    /// whether this is an array.
    fn shape(self) -> (Result<u32,Type>,bool) {
        match self {
            Member::Domain(id,array) => (Ok(id),array),
            Member::Plain(t) => match t.element() { Some(e) => (Err(e),true), None => (Err(t),false) },
        }
    }

    /// PostgreSQL's type category, as far as it tells these apart.
    fn category(self) -> u8 {
        match self.shape() {
            (_,true) => b'A',
            (Ok(19),_) => b'S',
            (Ok(_),_) => b'N',
            (Err(t),_) if t.is_numeric() || matches!(t,Type::Money | Type::Regconfig | Type::Regdictionary) => b'N',
            (Err(t),_) if t.is_text() => b'S',
            _ => b'X',
        }
    }

    fn preferred(self) -> bool { matches!(self.shape(),(Ok(26) | Err(Type::Float8 | Type::Text),false)) }

    /// Whether PostgreSQL converts this to `to` without being asked.
    fn implicit(self,to: Member) -> bool {
        let ((from,a),(to,b)) = (self.shape(),to.shape());
        if a != b { return false; }
        let number = |t: Type| matches!(t,Type::Int2 | Type::Int4 | Type::Int8);
        let search = |t: Type| matches!(t,Type::Regconfig | Type::Regdictionary);
        match (from,to) {
            (Ok(f),Ok(t)) => f == t || f != 19 && t != 19 && (f == 26 || t == 26 || matches!((f,t),(24,2202) | (2202,24))),
            (Ok(19),Err(t)) => t == Type::Text,
            (Err(f),Ok(19)) => f.is_text(),
            (Err(f),Ok(t)) => number(f) || search(f) && t == 26,
            (Ok(f),Err(t)) => f == 26 && search(t),
            (Err(f),Err(t)) => f == t || bind::unify(f,t) == Some(t),
        }
    }

    fn name(self) -> String {
        match self {
            Member::Domain(id,array) => format!("{}{}",TYPES.iter().find(|t| t.1 == id).map_or("oid",|t| t.0),if array { "[]" } else { "" }),
            Member::Plain(t) => t.name().to_string(),
        }
    }
}

/// The type that branches share when one of them is of these types: the first
/// one's, replaced by a later one that it converts to but not from, unless it
/// is the preferred type of its category. `None` if none of them is, or if the
/// shared type is another. Each member comes with its place.
pub(crate) fn select(members: &[(Option<Member>,usize)],context: &str) -> Result<Option<(u32,bool)>,SqlError> {
    if !members.iter().any(|m| matches!(m.0,Some(Member::Domain(..)))) { return Ok(None); }
    let mut known = members.iter().filter_map(|&(m,pos)| m.map(|m| (m,pos)));
    let Some((mut chosen,_)) = known.next() else { return Ok(None); };
    for (m,pos) in known {
        if m == chosen { continue; }
        if m.category() != chosen.category() {
            return Err(SqlError::at(codes::DATATYPE_MISMATCH,format!("{} types {} and {} cannot be matched",context,chosen.name(),m.name()),pos));
        }
        if !chosen.preferred() && chosen.implicit(m) && !m.implicit(chosen) { chosen = m; }
    }
    for &(m,pos) in members {
        let Some(m) = m else { continue; };
        if !m.implicit(chosen) {
            return Err(SqlError::at("42846",format!("{} could not convert type {} to {}",context,m.name(),chosen.name()),pos));
        }
    }
    Ok(match chosen { Member::Domain(id,array) => Some((id,array)), Member::Plain(_) => None })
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

/// The input type of the GIN classes for a column declared with `domain`, and
/// the name of its type. An array of one is indexed by its elements.
pub(crate) fn gin_input(domain: u32,ty: Type) -> Option<(u32,&'static str)> {
    let name = label(domain).filter(|_| ty.element().is_none())?;
    Some((if domain == 19 { 19 } else { 26 },name))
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
                    None if id == 26 => return Err(self.unfound(id,&s)),
                    None if s == "-" => 0,
                    None => self.reg_oid(label(id).unwrap_or_default(),&s).ok_or_else(|| self.unfound(id,&s))?,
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
                match &parsed { Value::Array(_,a) => a, _ => return Err(self.unfound(id,&s)) }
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
        let own = own.or_else(|| self.extension_procedure(n.schema.as_deref(),&n.name,&wanted));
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

/// `pg_typeof` and some catalog columns hold a `reg*` value as its name: its
/// number, for a cast to one.
pub(crate) fn numbered(b: Bound) -> Bound {
    let reg = b.wire().and_then(of_wire).filter(|&(id,array)| !array && id != 26 && id != 19);
    match reg.and_then(|(id,_)| call(id,false)) {
        Some(name) if b.ty == Type::Text => {
            let pos = b.pos;
            Bound::new(Kind::Call(name,vec![b]),Type::Int8,pos)
        }
        _ => b,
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
        let b = self.beside_vector(other,b);
        if matches!(b.kind,Kind::Call(..)) { return Ok(b); }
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

    /// `x = ANY($1)` and `$1 = ANY(a)`: the side of unknown type takes what the
    /// other one's values or elements are.
    pub(crate) fn beside_any(&mut self,args: &mut [Bound]) -> Result<(),SqlError> {
        let (Some(db),[left,array]) = (self.engine,args) else { return Ok(()); };
        let (other,target,many) = if array.ty == Type::Unknown { (left,array,true) } else { (array,left,false) };
        if target.ty != Type::Unknown { return Ok(()); }
        let Some((id,elements)) = other.wire().and_then(of_wire) else { return Ok(()); };
        if elements == many { return Ok(()); }
        let id = if id == 19 { 19 } else { 26 };
        let pos = target.pos;
        if let Kind::Param(n) = target.kind {
            db.infer(n,wire_oid(id,many),pos)?;
            *target = Bound::new(Kind::Param(n),base(id,many),pos);
        } else if let Kind::Const(v) = &target.kind {
            let value = db.builtin_value(id,many,v).map_err(|e| e.or_at(pos))?;
            *target = Bound::new(Kind::Const(value),base(id,many),pos);
        }
        Ok(())
    }

    /// The OID that a `regconfig` or `regdictionary` value stands for.
    pub(crate) fn object_number(&mut self,b: Bound) -> Result<Bound,SqlError> {
        let same = b.clone();
        Ok(self.builtin_coerce(b,26,false,true)?.unwrap_or(same))
    }

    /// Converts the branches of `CASE`, `COALESCE` and the like to the one of
    /// these types that they share, if they do. `order` is the order in which
    /// PostgreSQL looks at them.
    pub(crate) fn common_domain(&mut self,branches: &mut [Bound],order: &[usize],context: &str) -> Result<(),SqlError> {
        let members: Vec<(Option<Member>,usize)> = order.iter().filter_map(|&i| branches.get(i)).map(|b| (bound_member(b),b.pos)).collect();
        let Some((id,array)) = select(&members,context)? else { return Ok(()); };
        for b in branches {
            if bound_member(b) == Some(Member::Domain(id,array)) { continue; }
            if let Some(converted) = self.builtin_coerce(b.clone(),id,array,false)? { *b = converted; }
        }
        Ok(())
    }

    /// PostgreSQL has no `=` for the `reg*` types, so `NULLIF` compares them,
    /// and an integer beside one or an `oid`, as `oid`. Its result has the
    /// left operand's type, which a literal takes from the right one.
    pub(crate) fn nullif_left(&mut self,l: Bound,r: &Bound) -> Result<Bound,SqlError> {
        let (left,right) = (bound_member(&l),bound_member(r));
        let number = |m: Option<Member>| matches!(m,Some(Member::Plain(Type::Int2 | Type::Int4 | Type::Int8)));
        let object = |m: Option<Member>| matches!(m,Some(Member::Domain(id,false)) if id != 19);
        let id = match (left,right) {
            (None,Some(Member::Domain(19,false))) => 19,
            (None,_) if object(right) => 26,
            _ if object(left) && (right.is_none() || number(right) || object(right)) => 26,
            _ if object(right) && number(left) => 26,
            _ => return Ok(l),
        };
        if left == Some(Member::Domain(id,false)) { return Ok(l); }
        Ok(self.builtin_coerce(l.clone(),id,false,false)?.unwrap_or(l))
    }

    /// `b` as a value of the built-in type `id`; `None` if there is no such
    /// cast. A literal is converted now, so that its error has its place, and
    /// a parameter of unknown type takes this one.
    pub(crate) fn builtin_coerce(&mut self,mut b: Bound,id: u32,array: bool,explicit: bool) -> Result<Option<Bound>,SqlError> {
        let Some(name) = call(id,array) else { return Ok(Some(b)); };
        if b.wire() == Some(wire_oid(id,array)) { return Ok(Some(b)); }
        if id == 19 { b = bind::named(b); }
        if id == 26 { b = numbered(b); }
        // A `char(n)` loses its padding on the way to a `name`.
        if id == 19 && b.ty == Type::Bpchar { b = self.coerce_implicit(b,Type::Text)?; }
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
