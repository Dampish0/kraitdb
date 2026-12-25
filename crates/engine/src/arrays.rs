//! SQL array overloads, bounds and NULL rules. The array crate owns
//! shape validation and all row-major addressing.
use super::*;
use scalar::bad;
use array::Array;
use types::arrays::item;
type Res<T> = Result<T,SqlError>;

pub fn typmod(t: Type,a: &Array<Value>,n: usize,explicit: bool) -> Res<Value> {
    types::arrays::map(a,t,|x| Ok(match x {
        Value::Number(v) => {
            let (p,s) = bind::precision(n);
            Value::Number(v.coerce(p,s)?)
        }
        Value::Bpchar(v) => types::bpchar(v,n,explicit)?,
        Value::Bit(v) => Value::Bit(types::fit_bits(v,n,false,explicit)?),
        Value::Varbit(v) => Value::Varbit(types::fit_bits(v,n,true,explicit)?),
        Value::Text(v) => {
            if !explicit && v.chars().skip(n).any(|c| c != ' ') {
                return Err(SqlError::new("22001",format!("value too long for type character varying({})",n)));
            }
            Value::Text(v.chars().take(n).collect())
        }
        Value::Timetz(v,z) => Value::Timetz(types::temporal_modify(v, i32::try_from(n).unwrap_or(-1))?,*z),
        Value::Temporal(v) => Value::Temporal(types::temporal_modify(v, i32::try_from(n).unwrap_or(-1))?),
        _ => x.clone(),
    }))
}

pub fn construct(ty: Type, values: &[Value], nested: bool) -> Res<Value> {
    let element = ty.element().ok_or_else(bad)?;
    if !nested { return types::arrays::vector(element,values.to_vec()); }
    let mut agg = array::ArrayAgg::new();
    let mut empty = false;
    let mut nonempty = false;
    for v in values {
        match v {
            Value::Array(_,x) if x.cardinality() > 0 => {
                nonempty = true;
                agg.push_array(Some(x)).map_err(|e| if e.code == "2202E" {
                    SqlError::new("2202E","multidimensional arrays must have array expressions with matching dimensions".to_string())
                } else { e })?;
            }
            _ => empty = true,
        }
    }
    if empty && nonempty {
        return Err(SqlError::new("2202E","multidimensional arrays must have array expressions with matching dimensions".to_string()));
    }
    Ok(Value::Array(element,Box::new(agg.finish().unwrap_or_else(Array::empty))))
}

fn sliced(name: &str) -> bool { name.chars().skip(4).any(|c| c != 'i') }

pub fn signature(name: &str,args: &[Bound]) -> Option<(Vec<Type>,Type)> {
    use Type::*;
    let n = args.len();
    let x = args.first()?.ty;
    let y = args.get(1).map_or(Unknown,|a| a.ty);
    if name == "string_to_array" && matches!(n,2 | 3) { return Some((vec![Text;n],Array(25))); }
    if (name.starts_with("#any") || name.starts_with("#all")) && n == 2 {
        let t = if y == Unknown { x } else { y.element()? };
        let common = if x == Unknown { t } else { bind::unify(x,t)? };
        return Some((vec![common,common.array()],Bool));
    }
    let base = if name == "array_prepend" { y } else if x == Unknown && name == "array_cat" { y } else { x };
    let mut t = base.element()?;
    // anycompatiblearray selects a common element type, including for
    // arguments that widen the original array.
    let other = match name {
        "array_prepend" => x,
        "array_cat" => y.element().unwrap_or(Unknown),
        "array_append" | "array_remove" | "array_replace" | "array_position" | "array_positions" => y,
        _ => Unknown,
    };
    if other != Unknown { t = bind::unify(t,other)?; }
    if name == "array_replace" {
        let new = args.get(2)?.ty;
        if new != Unknown { t = bind::unify(t,new)?; }
    }
    let a = t.array();
    Some(match (name,n) {
        ("array_ndims" | "cardinality",1) => (vec![a],Int4),
        ("array_dims",1) => (vec![a],Text),
        ("array_lower" | "array_upper" | "array_length",2) => (vec![a,Int4],Int4),
        ("array_to_string",2 | 3) => (vec![a,Text,Text].into_iter().take(n).collect(),Text),
        ("array_position",2 | 3) => (vec![a,t,Int4].into_iter().take(n).collect(),Int4),
        ("array_positions",2) => (vec![a,t],Array(23)),
        ("array_remove" | "array_append",2) => (vec![a,t],a),
        ("array_replace",3) => (vec![a,t,t],a),
        ("array_prepend",2) => (vec![t,a],a),
        ("array_cat",2) => (vec![a,a],a),
        ("trim_array",2) => (vec![a,Int4],a),
        _ if name.starts_with("#get") || name.starts_with("#set") => {
            let set = name.starts_with("#set");
            let result = if sliced(name) { a } else { t };
            let mut params = vec![a];
            for c in name.chars().skip(4) {
                if c != 'a' { params.push(Int4); }
                if c == 'b' { params.push(Int4); }
            }
            if set { params.push(result); }
            if n != params.len() { return None; }
            (params,if set { a } else { result })
        }
        _ => return None,
    })
}

pub fn unnest(args: &[Value]) -> Res<Vec<Row>> {
    let mut rows: Vec<Row> = Vec::new();
    for (col,v) in args.iter().enumerate() {
        let parts;
        let x = match v {
            Value::Range(ty,_) => {
                parts = types::spans::call(*ty,"unnest",std::slice::from_ref(v))?;
                &parts
            }
            _ => v,
        };
        if let Value::Array(_,a) = x {
            for (i,item) in a.unnest().enumerate() {
                if i == rows.len() { rows.push(vec![Value::Null;args.len()]); }
                let slot = rows.get_mut(i).and_then(|r| r.get_mut(col)).ok_or_else(bad)?;
                *slot = item.clone().unwrap_or(Value::Null);
            }
        }
    }
    Ok(rows)
}

fn subscript(name: &str,args: &[Value],ty: Type) -> Res<Value> {
    use Value::*;
    if ty == Type::Hstore { return crate::hstore_ext::assign(args); }
    if ty.geo().is_some() && name.starts_with("#set") { return crate::geometry::assign(name,args); }
    let set = name.starts_with("#set");
    let empty = array::Array::empty();
    let mut iter = args.iter();
    let (t,a) = match iter.next() {
        Some(Array(t,a)) => (*t,a.as_ref()),
        Some(Null) if set => (ty.element().ok_or_else(bad)?,&empty),
        _ => return Ok(Null),
    };
    let mut subs = Vec::new();
    let mut ranges = Vec::new();
    for c in name.chars().skip(4) {
        let mut next = || match iter.next() { Some(Int4(n)) => Some(*n), _ => None };
        let lo = if c == 'i' { Some(1) } else if matches!(c,'l' | 'b') { next() } else { None };
        let hi = if matches!(c,'i' | 'b' | 'r') { next() } else { None };
        if (matches!(c,'l' | 'b') && lo.is_none()) || (matches!(c,'i' | 'b' | 'r') && hi.is_none()) {
            if set { return Err(SqlError::new("22004","array subscript in assignment must not be null".to_string())); }
            return Ok(Null);
        }
        if let Some(i) = hi { subs.push(i); }
        ranges.push((lo,hi));
    }
    let result = match (set,sliced(name)) {
        (false,false) => return Ok(a.get(&subs).cloned().unwrap_or(Null)),
        (false,true) => a.slice(&ranges),
        (true,false) => a.assign(&subs,item(iter.next().ok_or_else(bad)?.clone()))?,
        (true,true) => match iter.next() {
            Some(Array(_,source)) => a.assign_slice(&ranges,source)?,
            _ => return Ok(args.first().cloned().unwrap_or(Null)),
        }
    };
    Ok(Array(t,Box::new(result)))
}

pub fn apply(name: &str,args: &[Value],ty: Type) -> Res<Value> {
    use Value::*;
    let text = |i: usize| match args.get(i) { Some(Text(s)) => Some(s.as_str()), _ => None };
    if name == "array" || name == "#matrix" { return construct(ty,args,name == "#matrix"); }
    if name.starts_with("#get") || name.starts_with("#set") { return subscript(name,args,ty); }
    if name == "string_to_array" {
        return match text(0) {
            Some(s) => types::arrays::strings(array::string_to_array(s,text(1),text(2))?.unnest().cloned().collect()),
            None => Ok(Null),
        };
    }
    let first = args.first().ok_or_else(bad)?;
    let second = args.get(1).unwrap_or(&Null);
    if name.starts_with("#any") || name.starts_with("#all") {
        use std::cmp::Ordering::*;
        let a = match second { Array(_,a) => a, _ => return Ok(Null) };
        let op = name.get(4..).ok_or_else(bad)?;
        let left = if first.is_null() { None } else { Some(first) };
        return Ok(array::quantify(left,Some(a.as_ref()),name.starts_with("#all"),|l,r| {
            let order = types::compare(l,r).ok().flatten().unwrap_or(Equal);
            match op { "=" => order == Equal, "<>" => order != Equal, ">" => order == Greater,
                "<" => order == Less, "<=" => order != Greater, _ => order != Less }
        }).map(Bool).unwrap_or(Null));
    }
    let empty = array::Array::empty();
    let (base,arg) = if name == "array_prepend" { (second,first) } else { (first,second) };
    let (t,a) = match base {
        Array(t,a) => (*t,a.as_ref()),
        Null if name == "array_cat" => return Ok(arg.clone()),
        Null if matches!(name,"array_append" | "array_prepend") => (ty.element().ok_or_else(bad)?,&empty),
        _ => return Ok(Null),
    };
    let val = if arg.is_null() { None } else { Some(arg) };
    let wrap = |v| Array(t,Box::new(v));
    let int = |i: Option<i32>| i.map(Int4).unwrap_or(Null);
    Ok(match (name,arg) {
        ("array_ndims",_) => int(a.ndims()),
        ("array_dims",_) => a.dims().map(Text).unwrap_or(Null),
        ("cardinality",_) => Int4(a.cardinality()),
        ("array_lower",Int4(d)) => int(a.lower(*d)),
        ("array_upper",Int4(d)) => int(a.upper(*d)),
        ("array_length",Int4(d)) => int(a.length(*d)),
        ("array_to_string",Text(sep)) => Text(a.to_string_sep(sep,text(2))?),
        ("array_position",_) => {
            let start = match args.get(2) {
                Some(Int4(n)) => Some(*n), None => None,
                _ => return Err(SqlError::new("22004","initial position must not be null".to_string())),
            };
            int(a.position(val,start)?)
        }
        ("array_positions",_) => types::arrays::vector(Type::Int4,a.positions(val)?.unnest()
            .map(|x| int(*x)).collect())?,
        ("array_remove",_) => wrap(a.remove(val)?),
        ("array_replace",_) => wrap(a.replace(val,item(args.get(2).ok_or_else(bad)?.clone()))?),
        ("array_append",_) => wrap(a.append(val.cloned())?),
        ("array_prepend",_) => wrap(a.prepend(val.cloned())?),
        ("array_cat",Null) => first.clone(),
        ("array_cat",Array(_,b)) => wrap(a.cat(b)?),
        ("trim_array",Int4(n)) => wrap(a.trim(*n)?),
        ("@>",Array(_,b)) => Bool(a.contains(b)),
        ("<@",Array(_,b)) => Bool(a.contained_by(b)),
        ("&&",Array(_,b)) => Bool(a.overlaps(b)),
        _ => Null,
    })
}
