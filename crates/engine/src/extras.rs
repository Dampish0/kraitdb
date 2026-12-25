//! Scalar overloads whose result depends on an element, family or width.
use super::*;
use scalar::bad;
use builtins::{bytea,hash,math,numbers,text};
type Signature = (Vec<Type>,Type);
type Res<T> = Result<T,SqlError>;

fn integer(t: Type) -> bool { matches!(t,Type::Int2 | Type::Int4 | Type::Int8) }

/// The range, multirange and subtype of a range type: `Engine::range_family`.
pub type Families<'a> = dyn Fn(Type) -> Option<(Type,Type,Type)> + 'a;

pub fn operator(op: &str,x: Type,y: Type,family: &Families) -> Option<Signature> {
    use Type::*;
    let a = if x == Unknown { y } else { x };
    let b = if y == Unknown { x } else { y };
    let same = |t,r| (vec![t,t],r);
    let (of_a,of_b) = (family(a),family(b));
    if let Some((single,multi,base)) = of_a.or(of_b) {
        if of_a.is_some() && of_b.is_some() && of_a != of_b { return None; }
        let t = if a == multi || b == multi { multi } else { single };
        return Some(match op {
            "@>" if of_b.is_none() => (vec![a,base],Bool),
            "<@" if of_a.is_none() => (vec![base,b],Bool),
            "@>" | "<@" | "&&" | "<<" | ">>" | "&<" | "&>" | "-|-" => (vec![a,b],Bool),
            "+" | "-" | "*" if a == b => same(t,t),
            _ => return None,
        });
    }
    if a.element().is_some() || b.element().is_some() {
        let t = a.element().or(b.element())?;
        return Some(match op {
            "||" if a.element().is_none() => {
                let u = bind::unify(a,t)?;
                (vec![u,u.array()],u.array())
            }
            "||" if b.element().is_none() => {
                let u = bind::unify(b,t)?;
                (vec![u.array(),u],u.array())
            }
            "||" => { let u = bind::unify(a,b)?; same(u,u) }
            "@>" | "<@" | "&&" if a == b => same(a,Bool),
            _ => return None,
        });
    }
    if matches!(a,Inet | Cidr) || matches!(b,Inet | Cidr) {
        return Some(match op {
            "<<" | "<<=" | ">>" | ">>=" | "&&" => same(Inet,Bool),
            "&" | "|" => same(Inet,Inet),
            "+" if y == Unknown => (vec![Inet,Int8],Inet),
            "+" | "-" if integer(b) => (vec![Inet,Int8],Inet),
            "+" if integer(a) => (vec![Int8,Inet],Inet),
            "-" => same(Inet,Int8),
            _ => return None,
        });
    }
    if a.is_bits() || b.is_bits() {
        return Some(match op {
            "||" if a.is_bits() && b.is_bits() => same(Varbit,Varbit),
            "&" | "|" | "#" if a.is_bits() && b.is_bits() => same(Bit,Bit),
            "<<" | ">>" if x.is_bits() && matches!(y,Int4 | Int2 | Unknown) => (vec![Bit,Int4],Bit),
            _ => return None,
        });
    }
    Some(match op {
        "||" if a == Bytea && b == Bytea => same(Bytea,Bytea),
        "&" | "|" if matches!(a,Macaddr | Macaddr8) && a == b => same(a,a),
        "&" | "|" | "#" if integer(a) && integer(b) => { let t = bind::unify(a,b)?; same(t,t) }
        "<<" | ">>" if integer(a) => (vec![a,Int4],a),
        _ => return None,
    })
}

pub fn signature(name: &str,args: &[Bound],family: &Families) -> Option<Signature> {
    use Type::*;
    if let Some(sig) = arrays::signature(name,args) { return Some(sig); }
    if let Some(sig) = crate::geometry::signature(name,args) { return Some(sig); }
    let n = args.len();
    let t = args.first().map_or(Unknown,|a| a.ty);
    let optional = |v: Vec<Type>,r| (v.into_iter().take(n).collect(),r);
    if let Ok(Some(out)) = types::lookup_type(name) {
        if let Some((single,multi,base)) = out.family() {
            if out == multi { return Some((vec![single;n],multi)); }
            if matches!(n,2 | 3) { return Some(optional(vec![base,base,Text],single)); }
        }
    }
    if let Some((single,multi,base)) = family(t) {
        match (name,n) {
            ("lower" | "upper",1) => return Some((vec![t],base)),
            ("lower_inf" | "upper_inf" | "lower_inc" | "upper_inc" | "isempty",1) => return Some((vec![t],Bool)),
            ("range_merge",1) if t == multi => return Some((vec![t],single)),
            ("range_merge",2) if t == single => return Some((vec![t,t],single)),
            ("multirange",1) if t == single => return Some((vec![t],multi)),
            _ => {}
        }
    }
    Some(match (name,n) {
        ("cash_words",1) => (vec![Money],Text),
        ("xmlcomment" | "xmltext" | "xml",1) => (vec![Text],Xml),
        ("xml_is_well_formed" | "xml_is_well_formed_document" | "xml_is_well_formed_content",1) => (vec![Text],Bool),
        ("xmlconcat2",2) => (vec![Xml,Xml],Xml),
        ("xpath",2..=3) => optional(vec![Text,Xml,Array(25)],Array(142)),
        ("xpath_exists",2..=3) => optional(vec![Text,Xml,Array(25)],Bool),
        ("cashlarger" | "cashsmaller",2) => (vec![Money,Money],Money),
        ("cash_cmp",2) => (vec![Money,Money],Int4),
        ("host",1) => (vec![Inet],Text),
        ("abbrev",1) => (vec![if t == Cidr { Cidr } else { Inet }],Text),
        ("masklen" | "family",1) => (vec![Inet],Int4),
        ("broadcast" | "netmask" | "hostmask",1) => (vec![Inet],Inet),
        ("network",1) => (vec![Inet],Cidr),
        ("set_masklen",2) => { let ip = if t == Cidr { Cidr } else { Inet }; (vec![ip,Int4],ip) }
        ("inet_merge",2) => (vec![Inet,Inet],Cidr),
        ("inet_same_family",2) => (vec![Inet,Inet],Bool),
        ("macaddr8_set7bit",1) => (vec![Macaddr8],Macaddr8),
        ("trunc",1) if matches!(t,Macaddr | Macaddr8) => (vec![t],t),
        ("gen_random_uuid",0) => (vec![],Uuid),
        ("uuid_extract_version",1) => (vec![Uuid],Int2),
        ("uuid_extract_timestamp",1) => (vec![Uuid],Timestamptz),
        ("length" | "bit_length" | "octet_length" | "bit_count",1) if t.is_bits() =>
            (vec![Bit],if name == "bit_count" { Int8 } else { Int4 }),
        ("bit_count",1) if t == Bytea => (vec![Bytea],Int8),
        ("substring" | "substr",2 | 3) if t.is_bits() => optional(vec![Bit,Int4,Int4],Bit),
        ("position",2) if t.is_bits() => (vec![Bit,Bit],Int4),
        ("overlay",3 | 4) if t.is_bits() => optional(vec![Bit,Bit,Int4,Int4],Bit),
        ("get_bit",2) if t.is_bits() => (vec![Bit,Int4],Int4),
        ("set_bit",3) if t.is_bits() => (vec![Bit,Int4,Int4],Bit),
        ("length" | "bit_length" | "octet_length",1) if t == Bytea => (vec![Bytea],Int4),
        ("encode" | "convert_from",2) => (vec![Bytea,Text],Text),
        ("decode" | "convert_to",2) => (vec![Text,Text],Bytea),
        ("convert",3) => (vec![Bytea,Text,Text],Bytea),
        ("pg_char_to_encoding",1) => (vec![Text],Int4),
        ("get_byte",2) => (vec![Bytea,Int4],Int4),
        ("get_bit",2) => (vec![Bytea,Int8],Int4),
        ("set_byte",3) => (vec![Bytea,Int4,Int4],Bytea),
        ("set_bit",3) => (vec![Bytea,Int8,Int4],Bytea),
        ("sha224" | "sha256" | "sha384" | "sha512",1) => (vec![Bytea],Bytea),
        ("md5",1) if t == Bytea => (vec![Bytea],Text),
        ("hashtext",1) => (vec![Text],Int4),
        ("hashtextextended",2) => (vec![Text,Int8],Int8),
        ("hashint4",1) => (vec![Int4],Int4),
        ("hashint8",1) => (vec![Int8],Int4),
        ("hashint4extended",2) => (vec![Int4,Int8],Int8),
        ("hashint8extended",2) => (vec![Int8,Int8],Int8),
        ("substring" | "substr",2 | 3) if t == Bytea => optional(vec![Bytea,Int4,Int4],Bytea),
        ("position",2) if t == Bytea => (vec![Bytea,Bytea],Int4),
        ("btrim",2) if t == Bytea => (vec![Bytea,Bytea],Bytea),
        ("overlay",3 | 4) => { let x = if t == Bytea { Bytea } else { Text }; optional(vec![x,x,Int4,Int4],x) }
        ("pi",0) => (vec![],Float8),
        ("atan2" | "atan2d",2) => (vec![Float8;2],Float8),
        ("cbrt" | "sin" | "cos" | "tan" | "cot" | "asin" | "acos" | "atan" |
         "sind" | "cosd" | "tand" | "cotd" | "asind" | "acosd" | "atand" |
         "sinh" | "cosh" | "tanh" | "asinh" | "acosh" | "atanh" | "degrees" | "radians",1) => (vec![Float8],Float8),
        ("octet_length" | "bit_length" | "char_length" | "character_length",1) =>
            (vec![if t == Bpchar { t } else { Text }],Int4),
        ("ascii",1) => (vec![Text],Int4),
        ("chr",1) => (vec![Int4],Text),
        ("to_hex" | "to_bin" | "to_oct",1) => (vec![if t == Int8 { Int8 } else { Int4 }],Text),
        ("quote_ident" | "unistr",1) => (vec![Text],Text),
        ("quote_literal" | "quote_nullable",1) => (vec![Unknown],Text),
        ("format",1..) => { let mut v = vec![Text]; v.resize(n,Unknown); (v,Text) }
        ("parse_ident",1 | 2) => optional(vec![Text,Bool],Array(25)),
        ("starts_with",2) => (vec![Text;2],Bool),
        ("translate",3) => (vec![Text;3],Text),
        _ => return None,
    })
}

pub fn bits(op: &str,x: &Value,y: &Value) -> Res<Value> {
    use Value::*;
    let rhs = match y { Int2(n) => *n as i64, Int4(n) => *n as i64, Int8(n) => *n, _ => 0 };
    Ok(match x {
        Int2(n) => Int2(numbers::bitwise(16,op,*n as i64,rhs)? as i16),
        Int4(n) => Int4(numbers::bitwise(32,op,*n as i64,rhs)? as i32),
        Int8(n) => Int8(numbers::bitwise(64,op,*n,rhs)?),
        Bit(a) => match y { Bit(b) => Bit(a.combine(op,b)?), _ => return Err(bad()) },
        _ => return Err(bad()),
    })
}

pub fn apply(name: &str,a: &[Value],ty: Type,zone: types::Zone) -> Res<Value> {
    use Value::*;
    let shown = |v: &Value| types::format_in(v,zone);
    if let Some(spec) = name.strip_prefix("#ur ") { return types::spans::construct(spec,a); }
    if let ("array_to_string",Some(Array(_,items))) = (name,a.first()) {
        let mut args = a.to_vec();
        if let Some(first) = args.first_mut() {
            *first = types::arrays::map(items,Type::Text,|v| Ok(shown(v).map_or(Null,Text)))?;
        }
        return arrays::apply(name,&args,ty);
    }
    if name.starts_with("#getj") || name.starts_with("#setj") { return crate::row_compare::json_apply(name.starts_with("#set"),a); }
    if name.starts_with("array_") || name.starts_with('#') && name != "#" ||
        matches!(name,"cardinality" | "trim_array" | "string_to_array") ||
        matches!(a.first(),Some(Array(..))) && matches!(name,"&&" | "@>" | "<@") {
        return arrays::apply(name,a,ty);
    }
    if ty.family().is_some() { return types::spans::call(ty,name,a); }
    if name == "format" {
        let fmt = match a.first() { Some(Text(s)) => s, _ => return Ok(Null) };
        let strings: Vec<_> = a.iter().skip(1).map(shown).collect();
        let refs: Vec<_> = strings.iter().map(|s| s.as_deref()).collect();
        return Ok(Text(text::format(fmt,&refs)?));
    }
    if name == "quote_nullable" {
        return Ok(Text(text::quote_nullable(a.first().and_then(shown).as_deref())));
    }
    // Not strict: NULL is no value to join.
    if name == "xmlconcat2" { return crate::xml_sql::apply("#xmlconcat",a,zone); }
    if a.iter().any(Value::is_null) { return Ok(Null); }
    if let Some(Range(t,_)) = a.iter().find(|x| matches!(x,Range(..))) {
        if matches!(name,"<@" | ">>") {
            let mut args = a.to_vec();
            args.reverse();
            return types::spans::call(*t,if name == "<@" { "@>" } else { "<<" },&args);
        }
        return types::spans::call(*t,name,a);
    }
    let count = |i: usize| match a.get(i) { Some(Int4(n)) => Some(*n), _ => None };
    Ok(match (name,a) {
        ("|/",[Float8(x)]) if *x < 0.0 => return Err(SqlError::new("2201F","cannot take square root of a negative number".to_string())),
        ("xpath",[Text(path),Xml(document),..]) => crate::xml_sql::xpath(path,document,a.get(2),zone)?,
        ("xpath_exists",[Text(path),Xml(document),..]) => Bool(crate::xml_sql::xpath_exists(path,document,a.get(2))?),
        ("xmlcomment",[Text(s)]) => Xml(types::xml::comment(s)
            .ok_or_else(|| SqlError::new("2200S","invalid XML comment".to_string()))?),
        ("xmltext",[Text(s)]) => Xml(types::xml::text_node(s)),
        ("xml",[Text(s)]) => Xml(types::xml_value(s,zone.style().xml_document)?),
        ("xml_is_well_formed",[Text(s)]) => Bool(types::xml_value(s,zone.style().xml_document).is_ok()),
        ("xml_is_well_formed_document",[Text(s)]) => Bool(types::xml_value(s,true).is_ok()),
        ("xml_is_well_formed_content",[Text(s)]) => Bool(types::xml_value(s,false).is_ok()),
        ("|/",[Float8(x)]) => Float8(x.sqrt()),
        ("||/",[Float8(x)]) => Float8(x.cbrt()),
        ("uuid_extract_version",[Uuid(u)]) => u.extract_version().map_or(Null,Int2),
        ("uuid_extract_timestamp",[Uuid(u)]) => match u.extract_timestamp() { Some(t) => Temporal(types::from_unix_micros(t)?),None => Null },
        ("gen_random_uuid",[]) => Uuid(builtins::uuid::gen_random_uuid()?),
        ("~",[x]) if integer(ty) => bits(name,x,&Null)?,
        ("&" | "|" | "#" | "<<" | ">>",[x,y]) if integer(ty) => bits(name,x,y)?,
        ("pi",[]) => Float8(math::PI),
        ("atan2" | "atan2d",[Float8(y),Float8(x)]) => Float8(math::atan2(*y,*x,name == "atan2d")),
        (_, [Float8(f)]) => Float8(math::unary(name,*f)?),
        ("||",[Bytea(x),Bytea(y)]) => Bytea(bytea::concat(x,y)?),
        ("length" | "octet_length",[Bytea(x)]) => Int4(bytea::length(x)),
        ("bit_length",[Bytea(x)]) => Int4(bytea::bit_length(x)?),
        ("encode",[Bytea(x),Text(s)]) => Text(bytea::encode(x,s)?),
        ("decode",[Text(x),Text(s)]) => Bytea(bytea::decode(x,s)?),
        ("convert_from",[Bytea(x),Text(s)]) => Text(bytea::convert_from(x,s)?),
        ("convert_to",[Text(x),Text(s)]) => Bytea(bytea::convert_to(x,s)?),
        ("convert",[Bytea(x),Text(s),Text(d)]) => Bytea(bytea::convert(x,s,d)?),
        ("pg_char_to_encoding",[Text(s)]) => Int4(builtins::encoding::Encoding::parse(s).map_or(-1,|e| e.code())),
        ("get_byte",[Bytea(x),Int4(n)]) => Int4(bytea::get_byte(x,*n)?),
        ("get_bit",[Bytea(x),Int8(n)]) => Int4(bytea::get_bit(x,*n)?),
        ("set_byte",[Bytea(x),Int4(n),Int4(b)]) => Bytea(bytea::set_byte(x,*n,*b)?),
        ("set_bit",[Bytea(x),Int8(n),Int4(b)]) => Bytea(bytea::set_bit(x,*n,*b)?),
        ("md5",[Bytea(x)]) => Text(hash::md5(x)),
        ("sha224",[Bytea(x)]) => Bytea(hash::sha224(x)),
        ("sha256",[Bytea(x)]) => Bytea(hash::sha256(x)),
        ("sha384",[Bytea(x)]) => Bytea(hash::sha384(x)),
        ("sha512",[Bytea(x)]) => Bytea(hash::sha512(x)),
        ("hashtext",[Text(x)]) => Int4(hash::lookup3(x.as_bytes()) as i32),
        ("hashtextextended",[Text(x),Int8(seed)]) => Int8(hash::lookup3_seeded(x.as_bytes(),*seed as u64) as i64),
        ("hashint4",[Int4(n)]) => Int4(hash::lookup3(&n.to_le_bytes()) as i32),
        ("hashint8",[Int8(n)]) => Int4(hash::lookup3(&hash::fold(*n)) as i32),
        ("hashint4extended",[Int4(n),Int8(seed)]) => Int8(hash::lookup3_seeded(&n.to_le_bytes(),*seed as u64) as i64),
        ("hashint8extended",[Int8(n),Int8(seed)]) => Int8(hash::lookup3_seeded(&hash::fold(*n),*seed as u64) as i64),
        ("substring" | "substr",[Bytea(x),Int4(n),..]) => Bytea(bytea::substring(x,*n,count(2))?),
        ("position",[Bytea(x),Bytea(y)]) => Int4(bytea::position(x,y)),
        ("btrim",[Bytea(x),Bytea(y)]) => Bytea(bytea::trim(x,y,true,true)),
        ("overlay",[Bytea(x),Bytea(y),Int4(n),..]) => Bytea(bytea::overlay(x,y,*n,count(3))?),
        ("overlay",[Text(x),Text(y),Int4(n),..]) => Text(text::overlay(x,y,*n,count(3))?),
        ("octet_length",[Text(s) | Bpchar(s)]) => Int4(text::octet_length(s)),
        ("char_length" | "character_length",[Text(s) | Bpchar(s)]) => Int4(text::char_length(s,matches!(a,[Bpchar(_)]))),
        ("bit_length",[Text(s) | Bpchar(s)]) => Int4(text::bit_length(s,matches!(a,[Bpchar(_)]))?),
        ("ascii",[Text(s)]) => Int4(text::ascii(s)),
        ("chr",[Int4(n)]) => Text(text::chr(*n)?.to_string()),
        ("to_hex" | "to_bin" | "to_oct",[x]) => {
            let n = match x { Int4(n) => *n as i64, Int8(n) => *n, _ => return Err(bad()) };
            Text(text::radix(n,matches!(x,Int4(_)),match name { "to_hex" => 16,"to_bin" => 2,_ => 8 })?)
        }
        ("quote_ident",[Text(s)]) => Text(text::quote_ident(s)),
        ("quote_literal",[v]) => Text(text::quote_literal(&shown(v).unwrap_or_default())),
        ("unistr",[Text(s)]) => Text(builtins::escape::unistr(s)?),
        ("starts_with",[Text(s),Text(p)]) => Bool(text::starts_with(s,p)),
        ("translate",[Text(s),Text(x),Text(y)]) => Text(text::translate(s,x,y)?),
        ("parse_ident",[Text(s),..]) => types::arrays::vector(Type::Text,
            text::parse_ident(s,a.get(1) != Some(&Bool(false)))?.into_iter().map(Text).collect())?,
        ("bit_count",[Bytea(x)]) => Int8(x.iter().map(|b| i64::from(b.count_ones())).sum()),
        _ => match bit_strings(name,a)? { Some(v) => v, None => network(name,a)? },
    })
}

/// The operators and functions of `bit` and `bit varying`.
fn bit_strings(name: &str,a: &[Value]) -> Res<Option<Value>> {
    use Value::{Bit,Varbit,Int4,Int8};
    Ok(Some(match (name,a) {
        ("int_bit",[Int4(v),Int4(n)]) => Bit(types::Bits::from_int(i64::from(*v),*n as usize)?),
        ("int_bit",[Int8(v),Int4(n)]) => Bit(types::Bits::from_int(*v,*n as usize)?),
        ("||",[Bit(x) | Varbit(x),Bit(y) | Varbit(y)]) => Varbit(x.concat(y)?),
        ("&" | "|" | "#",[Bit(x),Bit(y)]) => Bit(x.combine(name,y)?),
        ("~",[Bit(x)]) => Bit(x.not()),
        ("<<",[Bit(x),Int4(n)]) => Bit(x.shift(i64::from(*n))?),
        (">>",[Bit(x),Int4(n)]) => Bit(x.shift(-i64::from(*n))?),
        ("length",[Bit(x)]) => Int4(x.len() as i32),
        ("octet_length",[Bit(x)]) => Int4(x.bytes().len() as i32),
        ("bit_length",[Bit(x)]) => Int4(x.len() as i32),
        ("bit_count",[Bit(x)]) => Int8(x.count()),
        ("substring" | "substr",[Bit(x),Int4(n)]) => Bit(x.substring(*n,None)?),
        ("substring" | "substr",[Bit(x),Int4(n),Int4(c)]) => Bit(x.substring(*n,Some(*c))?),
        ("position",[Bit(x),Bit(y)]) => Int4(x.position(y)),
        ("overlay",[Bit(x),Bit(y),Int4(n)]) => Bit(x.overlay(y,*n,None)?),
        ("overlay",[Bit(x),Bit(y),Int4(n),Int4(c)]) => Bit(x.overlay(y,*n,Some(*c))?),
        ("get_bit",[Bit(x),Int4(n)]) => Int4(x.get(*n)?),
        ("set_bit",[Bit(x),Int4(n),Int4(v)]) => Bit(x.set(*n,*v)?),
        _ => return Ok(None),
    }))
}

fn network(name: &str,a: &[Value]) -> Res<Value> {
    use Value::*;
    use types::NetKind;
    Ok(match (name,a) {
        ("host",[Inet(x)]) => Text(x.host()),
        ("abbrev",[Inet(x)]) => Text(x.abbrev(NetKind::Inet)),
        ("abbrev",[Cidr(x)]) => Text(x.abbrev(NetKind::Cidr)),
        ("cash_words",[Money(x)]) => Text(builtins::money::words(*x)),
        ("cashlarger",[Money(x),Money(y)]) => Money(*x.max(y)),
        ("cashsmaller",[Money(x),Money(y)]) => Money(*x.min(y)),
        ("cash_cmp",[Money(x),Money(y)]) => Int4(x.cmp(y) as i32),
        ("family",[Inet(x)]) => Int4(x.family()),
        ("masklen",[Inet(x)]) => Int4(x.masklen()),
        ("netmask",[Inet(x)]) => Inet(x.netmask()),
        ("hostmask",[Inet(x)]) => Inet(x.hostmask()),
        ("network",[Inet(x)]) => Cidr(x.network()),
        ("broadcast",[Inet(x)]) => Inet(x.broadcast()),
        ("set_masklen",[Inet(x),Int4(n)]) => Inet(x.set_masklen(*n,NetKind::Inet)?),
        ("set_masklen",[Cidr(x),Int4(n)]) => Cidr(x.set_masklen(*n,NetKind::Cidr)?),
        ("inet_same_family",[Inet(x),Inet(y)]) => Bool(x.inet_same_family(*y)),
        ("inet_merge",[Inet(x),Inet(y)]) => Cidr(x.inet_merge(*y)?),
        ("<<" | "<<=",[Inet(x),Inet(y)]) => Bool(x.subnet(*y,name == "<<=")),
        (">>" | ">>=",[Inet(x),Inet(y)]) => Bool(y.subnet(*x,name == ">>=")),
        ("&&",[Inet(x),Inet(y)]) => Bool(x.overlaps(*y)),
        ("+",[Inet(x),Int8(n)] | [Int8(n),Inet(x)]) => Inet(x.add(*n)?),
        ("-",[Inet(x),Int8(n)]) => Inet(x.sub(*n)?),
        ("-",[Inet(x),Inet(y)]) => Int8(x.distance(*y)?),
        ("~",[Inet(x)]) => Inet(x.complement()),
        ("&",[Inet(x),Inet(y)]) => Inet(x.bitand(*y)?),
        ("|",[Inet(x),Inet(y)]) => Inet(x.bitor(*y)?),
        ("~",[Macaddr(x)]) => Macaddr(x.complement()),
        ("&",[Macaddr(x),Macaddr(y)]) => Macaddr(x.bitand(*y)),
        ("|",[Macaddr(x),Macaddr(y)]) => Macaddr(x.bitor(*y)),
        ("~",[Macaddr8(x)]) => Macaddr8(x.complement()),
        ("&",[Macaddr8(x),Macaddr8(y)]) => Macaddr8(x.bitand(*y)),
        ("|",[Macaddr8(x),Macaddr8(y)]) => Macaddr8(x.bitor(*y)),
        ("trunc",[Macaddr(x)]) => Macaddr(x.trunc()),
        ("trunc",[Macaddr8(x)]) => Macaddr8(x.trunc()),
        ("macaddr8_set7bit",[Macaddr8(x)]) => Macaddr8(x.macaddr8_set7bit()),
        _ => return Err(bad()),
    })
}
