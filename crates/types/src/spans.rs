//! A range is a normalized multirange of zero or one component. Keep
//! the declared type separately for empty values and single-range errors.
use super::*;
use range::{Range, Multirange, Subtype};
type Res<T> = Result<T, SqlError>;

#[derive(Debug,Clone,PartialEq)]
pub enum Span {
    Int4(Multirange<i32>),
    Int8(Multirange<i64>),
    Num(Multirange<Numeric>),
    Date(Multirange<range::Date>),
    Ts(Multirange<range::Timestamp>),
    Tstz(Multirange<range::Timestamptz>),
    /// A range type made by `CREATE TYPE`: its family, and whether this
    /// value is of the multirange.
    User(Family,bool,Multirange<Elem>),
}

/// The range, multirange and subtype of a range type.
pub type Family = (Type,Type,Type);

/// A bound of a user's range type, ordered as its subtype orders it.
#[derive(Debug,Clone)]
pub struct Elem(pub Value);

impl Ord for Elem {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        crate::compare(&self.0,&other.0).ok().flatten().unwrap_or(std::cmp::Ordering::Equal)
    }
}
impl PartialOrd for Elem {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> { Some(self.cmp(other)) }
}
impl PartialEq for Elem {
    fn eq(&self, other: &Self) -> bool { self.cmp(other) == std::cmp::Ordering::Equal }
}
impl Eq for Elem {}

fn detached() -> SqlError { SqlError::new("0A000","this range type needs its database".to_string()) }

impl Subtype for Elem {
    fn parse_in(_s: &str, _session: datetime::Session) -> Res<Self> { Err(detached()) }
    fn format(&self, zone: Zone) -> String { crate::format_in(&self.0,zone).unwrap_or_default() }
    fn send(&self) -> Vec<u8> { crate::send(&self.0).unwrap_or_default() }
    fn recv(_bytes: &[u8]) -> Res<Self> { Err(detached()) }
    /// Equal values have equal keys.
    fn key(&self) -> Vec<u8> {
        match &self.0 {
            Value::Number(n) => n.key(),
            Value::Temporal(t) => t.key().to_vec(),
            Value::Float8(f) => {
                let f = if *f == 0.0 { 0.0 } else if f.is_nan() { f64::NAN } else { *f };
                f.to_bits().to_be_bytes().to_vec()
            }
            other => crate::format_text(other).unwrap_or_default().into_bytes(),
        }
    }
}

impl Type {
    /// Single, multi and scalar types in this range family.
    pub fn family(self) -> Option<(Type,Type,Type)> {
        use Type::*;
        Some(match self {
            Int4Range | Int4Multi => (Int4Range,Int4Multi,Int4),
            Int8Range | Int8Multi => (Int8Range,Int8Multi,Int8),
            NumRange | NumMulti => (NumRange,NumMulti,Numeric),
            DateRange | DateMulti => (DateRange,DateMulti,Date),
            TsRange | TsMulti => (TsRange,TsMulti,Timestamp),
            TstzRange | TstzMulti => (TstzRange,TstzMulti,Timestamptz),
            _ => return None,
        })
    }

    pub fn multi(self) -> bool { self.family().map_or(false, |f| self == f.1) }
}

fn wrong() -> SqlError { SqlError::new("42804","wrong range subtype".to_string()) }

/// Bridge SQL values to the six statically typed range implementations.
trait Endpoint: Subtype {
    fn wrap(v: Multirange<Self>) -> Span;
    /// A wrapped value of the family `f`; `multi` says which of its types.
    fn wrap_in(v: Multirange<Self>, _f: Family, _multi: bool) -> Span { Self::wrap(v) }
    fn from_value(v: &Value) -> Res<Self> { Self::recv(&send(v)?) }
    fn to_value(&self, base: Type) -> Res<Value> { receive(base,&self.send()) }
    fn unpack(v: &Span) -> Option<&Multirange<Self>>;
}

impl Endpoint for Elem {
    // A user range is only wrapped with its family.
    fn wrap(v: Multirange<Self>) -> Span { Span::User((Type::Unknown,Type::Unknown,Type::Unknown),true,v) }
    fn wrap_in(v: Multirange<Self>, f: Family, multi: bool) -> Span { Span::User(f,multi,v) }
    fn unpack(v: &Span) -> Option<&Multirange<Self>> {
        match v { Span::User(_,_,x) => Some(x), _ => None }
    }
    fn from_value(v: &Value) -> Res<Self> { Ok(Elem(v.clone())) }
    fn to_value(&self, _base: Type) -> Res<Value> { Ok(self.0.clone()) }
}

impl Endpoint for i32 {
    fn wrap(v: Multirange<Self>) -> Span { Span::Int4(v) }
    fn unpack(v: &Span) -> Option<&Multirange<Self>> {
        match v { Span::Int4(x) => Some(x), _ => None }
    }
}

impl Endpoint for i64 {
    fn wrap(v: Multirange<Self>) -> Span { Span::Int8(v) }
    fn unpack(v: &Span) -> Option<&Multirange<Self>> {
        match v { Span::Int8(x) => Some(x), _ => None }
    }
}

impl Endpoint for Numeric {
    fn wrap(v: Multirange<Self>) -> Span { Span::Num(v) }
    fn unpack(v: &Span) -> Option<&Multirange<Self>> {
        match v { Span::Num(x) => Some(x), _ => None }
    }
}

impl Endpoint for range::Date {
    fn wrap(v: Multirange<Self>) -> Span { Span::Date(v) }
    fn unpack(v: &Span) -> Option<&Multirange<Self>> {
        match v { Span::Date(x) => Some(x), _ => None }
    }
}

impl Endpoint for range::Timestamp {
    fn wrap(v: Multirange<Self>) -> Span { Span::Ts(v) }
    fn unpack(v: &Span) -> Option<&Multirange<Self>> {
        match v { Span::Ts(x) => Some(x), _ => None }
    }
}

impl Endpoint for range::Timestamptz {
    fn wrap(v: Multirange<Self>) -> Span { Span::Tstz(v) }
    fn unpack(v: &Span) -> Option<&Multirange<Self>> {
        match v { Span::Tstz(x) => Some(x), _ => None }
    }
}

impl Span {
    pub fn format(&self, multi: bool, zone: Zone) -> String {
        match self {
            Span::Int4(x) => if multi { x.format(zone) } else { x.range_merge().format(zone) },
            Span::Int8(x) => if multi { x.format(zone) } else { x.range_merge().format(zone) },
            Span::Num(x) => if multi { x.format(zone) } else { x.range_merge().format(zone) },
            Span::Date(x) => if multi { x.format(zone) } else { x.range_merge().format(zone) },
            Span::Ts(x) => if multi { x.format(zone) } else { x.range_merge().format(zone) },
            Span::Tstz(x) => if multi { x.format(zone) } else { x.range_merge().format(zone) },
            // A named type says for itself which of the two it is.
            Span::User(_,multi,x) => if *multi { x.format(zone) } else { x.range_merge().format(zone) },
        }
    }

    pub fn send(&self, multi: bool) -> Res<Vec<u8>> {
        match self {
            Span::Int4(x) => if multi { x.send() } else { x.range_merge().send() },
            Span::Int8(x) => if multi { x.send() } else { x.range_merge().send() },
            Span::Num(x) => if multi { x.send() } else { x.range_merge().send() },
            Span::Date(x) => if multi { x.send() } else { x.range_merge().send() },
            Span::Ts(x) => if multi { x.send() } else { x.range_merge().send() },
            Span::Tstz(x) => if multi { x.send() } else { x.range_merge().send() },
            Span::User(_,multi,x) => if *multi { x.send() } else { x.range_merge().send() },
        }
    }

    pub fn key(&self, multi: bool) -> Vec<u8> {
        match self {
            Span::Int4(x) => if multi { x.key() } else { x.range_merge().key() },
            Span::Int8(x) => if multi { x.key() } else { x.range_merge().key() },
            Span::Num(x) => if multi { x.key() } else { x.range_merge().key() },
            Span::Date(x) => if multi { x.key() } else { x.range_merge().key() },
            Span::Ts(x) => if multi { x.key() } else { x.range_merge().key() },
            Span::Tstz(x) => if multi { x.key() } else { x.range_merge().key() },
            Span::User(_,multi,x) => if *multi { x.key() } else { x.range_merge().key() },
        }
    }
}

enum Action<'a> {
    Parse(&'a str, Clock),
    Receive(&'a [u8]),
    Call(&'a str, &'a [Value]),
}

fn dispatch(ty: Type, action: Action<'_>) -> Res<Value> {
    match ty {
        Type::Int4Range | Type::Int4Multi => builtin::<i32>(ty,action),
        Type::Int8Range | Type::Int8Multi => builtin::<i64>(ty,action),
        Type::NumRange | Type::NumMulti => builtin::<Numeric>(ty,action),
        Type::DateRange | Type::DateMulti => builtin::<range::Date>(ty,action),
        Type::TsRange | Type::TsMulti => builtin::<range::Timestamp>(ty,action),
        Type::TstzRange | Type::TstzMulti => builtin::<range::Timestamptz>(ty,action),
        Type::Named(_) => {
            // The values of a user's range type say which family they are of.
            let Action::Call(_,args) = &action else { return Err(wrong()); };
            let family = args.iter().find_map(|v| match v {
                Value::Range(_,s) => match s.as_ref() { Span::User(f,..) => Some(*f), _ => None },
                _ => None,
            }).ok_or_else(wrong)?;
            run::<Elem>(ty,family,action)
        }
        _ => Err(wrong()),
    }
}

fn builtin<T: Endpoint>(ty: Type, action: Action<'_>) -> Res<Value> {
    run::<T>(ty,ty.family().ok_or_else(wrong)?,action)
}

/// An operation on values of the user's range family `f`; `ty` is the range
/// or the multirange that a result of the operand's type has.
pub fn call_user(f: Family, ty: Type, op: &str, args: &[Value]) -> Res<Value> {
    run::<Elem>(ty,f,Action::Call(op,args))
}

/// A value of the user's family `f` from its ranges' bounds and flags: the
/// lower and upper bound and `[)` and the like, or `None` for `empty`.
pub fn user_value(f: Family, multi: bool, parts: Vec<(Option<Value>,Option<Value>,Option<&str>)>) -> Res<Value> {
    let mut ranges = Vec::new();
    for (lo,hi,flags) in parts {
        ranges.push(match flags {
            Some(_) => Range::<Elem>::with_bounds(lo.map(Elem),hi.map(Elem),flags)?,
            None => Range::<Elem>::empty(),
        });
    }
    Ok(Value::Range(if multi { f.1 } else { f.0 },Box::new(Span::User(f,multi,Multirange::new(ranges)))))
}

/// The bounds and flags of each range of a user's value, as `user_value`
/// takes them.
pub fn user_parts(s: &Span) -> Option<Vec<(Option<&Value>,Option<&Value>,Option<&'static str>)>> {
    let Span::User(_,_,m) = s else { return None; };
    Some(m.unnest().map(|r| {
        let flags = match (r.isempty(),r.lower_inc(),r.upper_inc()) {
            (true,..) => None,
            (_,true,true) => Some("[]"),
            (_,true,false) => Some("[)"),
            (_,false,true) => Some("(]"),
            _ => Some("()"),
        };
        (r.lower().map(|e| &e.0),r.upper().map(|e| &e.0),flags)
    }).collect())
}

/// A constructor of a user's range type. `spec` is the OIDs of the range,
/// multirange and subtype, and 1 for the multirange's constructor.
pub fn construct(spec: &str, args: &[Value]) -> Res<Value> {
    let mut words = spec.split(' ').map(|w| w.parse::<u32>().map_err(|_| wrong()));
    let mut word = || words.next().unwrap_or_else(|| Err(wrong()));
    let (range,multi,sub,which) = (word()?,word()?,word()?,word()?);
    let base = Type::scalar(sub).or_else(|| Type::extended(sub)).unwrap_or(Type::Named(sub));
    let family = (Type::Named(range),Type::Named(multi),base);
    let (ty,op) = if which == 1 { (family.1,"#multirange") } else { (family.0,"#range") };
    run::<Elem>(ty,family,Action::Call(op,args))
}

/// `v` with `f` applied to each bound, if it is a user's range value.
pub fn user_map(v: &Value, f: &dyn Fn(&Value) -> Res<Value>) -> Res<Value> {
    let Value::Range(_,s) = v else { return Ok(v.clone()); };
    let (Span::User(family,multi,_),Some(parts)) = (s.as_ref(),user_parts(s)) else { return Ok(v.clone()); };
    let mut out = Vec::new();
    for (lo,hi,flags) in parts {
        out.push((lo.map(f).transpose()?,hi.map(f).transpose()?,flags));
    }
    user_value(*family,*multi,out)
}

/// Text input of a user's range or multirange, with the subtype's input.
pub fn parse_user(f: Family, multi: bool, s: &str, input: &dyn Fn(&str) -> Res<Value>) -> Res<Value> {
    let bound = |t: &str| input(t).map(Elem);
    let m = if multi { Multirange::<Elem>::parse_with(s,&bound)? }
        else { Range::<Elem>::parse_with(s,&bound)?.multirange() };
    Ok(Value::Range(if multi { f.1 } else { f.0 },Box::new(Span::User(f,multi,m))))
}

/// Binary input, with the subtype's.
pub fn receive_user(f: Family, multi: bool, b: &[u8], input: &dyn Fn(&[u8]) -> Res<Value>) -> Res<Value> {
    let bound = |d: &[u8]| input(d).map(Elem);
    let m = if multi { Multirange::<Elem>::recv_with(b,&bound)? }
        else { Range::<Elem>::recv_with(b,&bound)?.multirange() };
    Ok(Value::Range(if multi { f.1 } else { f.0 },Box::new(Span::User(f,multi,m))))
}

pub fn parse(ty: Type, s: &str, clock: Clock) -> Res<Value> { dispatch(ty,Action::Parse(s,clock)) }
pub fn recv(ty: Type, b: &[u8]) -> Res<Value> { dispatch(ty,Action::Receive(b)) }
pub fn call(ty: Type, op: &str, args: &[Value]) -> Res<Value> { dispatch(ty,Action::Call(op,args)) }

fn part<T: Endpoint>(v: &Value) -> Res<&Multirange<T>> {
    match v { Value::Range(_,s) => T::unpack(s).ok_or_else(wrong), _ => Err(wrong()) }
}

fn run<T: Endpoint>(ty: Type, family: Family, action: Action<'_>) -> Res<Value> {
    let (single,multi,base) = family;
    let wrap = |t,m| Value::Range(t,Box::new(T::wrap_in(m,family,t == multi)));
    let (op,args) = match action {
        Action::Parse(s,c) => return Ok(wrap(ty,if ty == multi { Multirange::<T>::parse_in(s,c)? }
            else { Range::<T>::parse_in(s,c)?.multirange() })),
        Action::Receive(b) => return Ok(wrap(ty,if ty == multi { Multirange::<T>::recv(b)? }
            else { Range::<T>::recv(b)?.multirange() })),
        Action::Call(name,a) => (name,a),
    };
    let endpoint = |v: &Value| -> Res<Option<T>> {
        if v.is_null() { Ok(None) } else { T::from_value(v).map(Some) }
    };
    if op == single.internal_name() || op == "#range" {
        let lo = endpoint(args.first().ok_or_else(wrong)?)?;
        let hi = endpoint(args.get(1).ok_or_else(wrong)?)?;
        let flags = match args.get(2) { Some(Value::Text(s)) => Some(s.as_str()), None => Some("[)"), _ => None };
        return Ok(wrap(single, Range::<T>::with_bounds(lo,hi,flags)?.multirange()));
    }
    if op == multi.internal_name() || op == "#multirange" || op == "multirange" || op == "range_agg" {
        if matches!(args,[Value::Null]) { return Ok(Value::Null); }
        let mut agg = range::RangeAgg::<T>::new();
        for v in args {
            if v.is_null() {
                if op != "range_agg" { return Err(SqlError::new("22004","multirange values cannot contain null members".to_string())); }
            } else { agg.add_multi(part(v)?); }
        }
        return Ok(match agg.finish() {
            Some(m) => wrap(multi,m),
            None if op == "range_agg" => Value::Null,
            None => wrap(multi,Multirange::new(Vec::new())),
        });
    }
    if op == "range_intersect_agg" {
        let mut agg = range::IntersectAgg::<Multirange<T>>::new();
        for v in args { if !v.is_null() { agg.add_multi(part(v)?); } }
        return Ok(agg.finish().map(|m| wrap(ty,m)).unwrap_or(Value::Null));
    }
    if args.iter().any(Value::is_null) { return Ok(Value::Null); }
    let a = part::<T>(args.first().ok_or_else(wrong)?)?;
    let bound = |v: Option<&T>| match v { Some(x) => x.to_value(base), None => Ok(Value::Null) };
    Ok(match op {
        "lower" => bound(a.lower())?,
        "upper" => bound(a.upper())?,
        "isempty" => Value::Bool(a.isempty()),
        "lower_inc" => Value::Bool(a.lower_inc()),
        "upper_inc" => Value::Bool(a.upper_inc()),
        "lower_inf" => Value::Bool(a.lower_inf()),
        "upper_inf" => Value::Bool(a.upper_inf()),
        "range_merge" if args.len() == 1 => wrap(single,a.range_merge().multirange()),
        "unnest" => arrays::vector(single,a.unnest().map(|r| wrap(single,r.multirange())).collect())?,
        _ => {
            let rhs = args.get(1).ok_or_else(wrong)?;
            if op == "@>" && !matches!(rhs,Value::Range(..)) {
                return Ok(Value::Bool(a.contains_elem(&endpoint(rhs)?.ok_or_else(wrong)?)));
            }
            let b = part::<T>(rhs)?;
            match op {
                "@>" => Value::Bool(a.contains(b)),
                "&&" => Value::Bool(a.overlaps(b)),
                "<<" => Value::Bool(a.left_of(b)),
                "&<" => Value::Bool(a.overleft(b)),
                "&>" => Value::Bool(a.overright(b)),
                "-|-" => Value::Bool(a.adjacent(b)),
                "range_merge" => wrap(single,a.range_merge().range_merge(&b.range_merge()).multirange()),
                "+" if ty == multi => wrap(multi,a.union(b)),
                "-" if ty == multi => wrap(multi,a.difference(b)?),
                "+" => wrap(single,a.range_merge().union(&b.range_merge())?.multirange()),
                "-" => wrap(single,a.range_merge().difference(&b.range_merge())?.multirange()),
                "*" => wrap(ty,a.intersection(b)),
                _ => return Err(wrong()),
            }
        }
    })
}
