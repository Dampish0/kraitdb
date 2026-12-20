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
    fn unpack(v: &Span) -> Option<&Multirange<Self>>;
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
        Type::Int4Range | Type::Int4Multi => run::<i32>(ty,action),
        Type::Int8Range | Type::Int8Multi => run::<i64>(ty,action),
        Type::NumRange | Type::NumMulti => run::<Numeric>(ty,action),
        Type::DateRange | Type::DateMulti => run::<range::Date>(ty,action),
        Type::TsRange | Type::TsMulti => run::<range::Timestamp>(ty,action),
        Type::TstzRange | Type::TstzMulti => run::<range::Timestamptz>(ty,action),
        _ => Err(wrong()),
    }
}

pub fn parse(ty: Type, s: &str, clock: Clock) -> Res<Value> { dispatch(ty,Action::Parse(s,clock)) }
pub fn recv(ty: Type, b: &[u8]) -> Res<Value> { dispatch(ty,Action::Receive(b)) }
pub fn call(ty: Type, op: &str, args: &[Value]) -> Res<Value> { dispatch(ty,Action::Call(op,args)) }

fn part<T: Endpoint>(v: &Value) -> Res<&Multirange<T>> {
    match v { Value::Range(_,s) => T::unpack(s).ok_or_else(wrong), _ => Err(wrong()) }
}

fn run<T: Endpoint>(ty: Type, action: Action<'_>) -> Res<Value> {
    let (single,multi,base) = ty.family().ok_or_else(wrong)?;
    let wrap = |t,m| Value::Range(t,Box::new(T::wrap(m)));
    let (op,args) = match action {
        Action::Parse(s,c) => return Ok(wrap(ty,if ty == multi { Multirange::<T>::parse_in(s,c)? }
            else { Range::<T>::parse_in(s,c)?.multirange() })),
        Action::Receive(b) => return Ok(wrap(ty,if ty == multi { Multirange::<T>::recv(b)? }
            else { Range::<T>::recv(b)?.multirange() })),
        Action::Call(name,a) => (name,a),
    };
    let endpoint = |v: &Value| -> Res<Option<T>> {
        if v.is_null() { Ok(None) } else { T::recv(&send(v)?).map(Some) }
    };
    if op == single.internal_name() {
        let lo = endpoint(args.first().ok_or_else(wrong)?)?;
        let hi = endpoint(args.get(1).ok_or_else(wrong)?)?;
        let flags = match args.get(2) { Some(Value::Text(s)) => Some(s.as_str()), None => Some("[)"), _ => None };
        return Ok(wrap(single, Range::<T>::with_bounds(lo,hi,flags)?.multirange()));
    }
    if op == multi.internal_name() || op == "multirange" || op == "range_agg" {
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
    let bound = |v: Option<&T>| match v { Some(x) => receive(base,&x.send()), None => Ok(Value::Null) };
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
