use super::*;
use crate::fixtures::cases;

fn decode(s: &str) -> String {
    s.replace("%09", "\t").replace("%0A", "\n").replace("%0D", "\r").replace("%25", "%")
}

fn arg(args: &[String], i: usize) -> &str {
    args.get(i).map_or("", String::as_str)
}

#[test]
fn postgres() {
    let mut failures = 0;
    let mut total = 0;
    for line in cases().lines().filter(|s| !s.is_empty()) {
        let mut fields = line.split('\t');
        let _area = fields.next();
        let sql = fields.next().unwrap_or("");
        let expected = decode(fields.next().unwrap_or(""));
        let op = fields.next().unwrap_or("");
        let args: Vec<String> = fields.map(decode).collect();
        let actual = match evaluate(op, &args) {
            Ok(Some(s)) => format!("V{}", s),
            Ok(None) => String::from("N"),
            Err(e) => format!("E{}:{}", e.code, e.message),
        };
        if actual != expected {
            if failures < 30 { println!("{} expected {:?}, got {:?}", sql, expected, actual); }
            failures += 1;
        }
        total += 1;
    }
    println!("{} cases, {} mismatches", total, failures);
    assert!(failures == 0 && total >= MIN_CASES);
}

const MIN_CASES: usize = 1200;

fn io<T: Element>(s: &str, send: bool) -> Result<String> {
    let a = Array::<T>::input(s)?;
    let bytes = a.send()?;
    assert!(Array::<T>::recv(&bytes)? == a);
    let text = a.output();
    assert!(Array::<T>::input(&text)? == a);
    if !send { return Ok(text); }
    let mut out = String::new();
    for b in bytes { out.push_str(&format!("{:02x}", b)); }
    Ok(out)
}

fn evaluate(op: &str, args: &[String]) -> Result<Option<String>> {
    let s = arg(args, 0);
    let t = arg(args, 1);
    let u = arg(args, 2);
    let wire = op == "send";
    if wire || op == "in" {
        return match s {
            "bool" => io::<bool>(t, wire),
            "int2" => io::<i16>(t, wire),
            "int4" => io::<i32>(t, wire),
            "int8" => io::<i64>(t, wire),
            "float4" => io::<f32>(t, wire),
            "float8" => io::<f64>(t, wire),
            "bpchar" => io::<Bpchar>(t, wire),
            "varchar" => io::<Varchar>(t, wire),
            _ => io::<String>(t, wire),
        }.map(Some);
    }
    let n = t.parse::<i32>().unwrap_or(0);
    if op == "fill" { return Ok(Some(Array::fill(Some(42i32), &[(i32::input(s)?, n)])?.output())); }
    if op == "split" {
        let sep = if t == "None" { None } else { Some(t) };
        return Ok(Some(string_to_array(s, sep, Some("a"))?.output()));
    }
    let a = Array::<i32>::input(s)?;
    let b = || Array::<i32>::input(t);
    let x = t.parse::<i32>().ok();
    let value = match op {
        "<" => (a < b()?).to_string(),
        "=" => (a == b()?).to_string(),
        "@>" => a.contains(&b()?).to_string(),
        "<@" => a.contained_by(&b()?).to_string(),
        "&&" => a.overlaps(&b()?).to_string(),
        "||" => a.cat(&b()?)?.output(),
        "array_length" => return Ok(a.length(n).map(|v| v.to_string())),
        "array_lower" => return Ok(a.lower(n).map(|v| v.to_string())),
        "array_upper" => return Ok(a.upper(n).map(|v| v.to_string())),
        "array_ndims" => return Ok(a.ndims().map(|v| v.to_string())),
        "array_dims" => return Ok(a.dims()),
        "cardinality" => a.cardinality().to_string(),
        "subs" => {
            let mut agg = ArrayAgg::new();
            for v in a.generate_subscripts(n, true) { agg.push(Some(v))?; }
            agg.finish().unwrap_or_else(Array::empty).output()
        }
        "put" => a.assign(&[n], Some(42))?.output(),
        "get" => return Ok(a.get(&[n]).map(|v| v.to_string())),
        "get2" => return Ok(a.get(&[n,1]).map(|v| v.to_string())),
        "slice" => a.slice(&[(x,u.parse().ok())]).output(),
        "array_append" => a.append(x)?.output(),
        "prepend" => a.prepend(x)?.output(),
        "array_positions" => a.positions(x.as_ref())?.output(),
        "array_position" | "start" => {
            let start = if op == "start" { Some(1) } else { None };
            return Ok(a.position(x.as_ref(), start)?.map(|v| v.to_string()));
        }
        "array_remove" => a.remove(x.as_ref())?.output(),
        "replace" => a.replace(x.as_ref(), Some(4))?.output(),
        "= ANY" => return Ok(quantify(x.as_ref(), Some(&a), false, |p,q| p == q).map(|v| v.to_string())),
        "< ALL" => return Ok(quantify(x.as_ref(), Some(&a), true, |p,q| p < q).map(|v| v.to_string())),
        "trim" => a.trim(n)?.output(),
        "join" => a.to_string_sep(".", Some("?"))?,
        "skip" => a.to_string_sep(".", None)?,
        "agg" => {
            let mut agg = ArrayAgg::new();
            agg.push_array(Some(&a))?;
            agg.push_array(Some(&a))?;
            agg.finish().ok_or_else(wrong)?.output()
        }
        _ => return Err(wrong()),
    };
    Ok(Some(value))
}

#[test]
fn assignments_and_keys() { assert!(check_keys().is_ok()); }

fn check_keys() -> Result<()> {
    let a = Array::<i32>::input("{1,2}")?;
    assert!(a.assign(&[-1], Some(7))?.output() == "[-1:2]={7,NULL,1,2}");
    assert!(a.assign(&[4], None)?.output() == "{1,2,NULL,NULL}");
    assert!(a.assign(&[i32::MIN], None).is_err());
    let m = Array::<i32>::input("{{1,2},{3,4}}")?;
    assert!(m.assign(&[2,2], Some(7))?.get(&[2,2]) == Some(&7));
    assert!(m.assign(&[3,1], None).is_err());
    let mut arrays = Vec::new();
    for s in ["{}", "{NULL}", "{a}", "{a,a}", "{a,NULL}", "{aa}", "{{a,a}}",
              "[0:1]={a,a}", "{a,b}", "{b}", "{é}", "{\"\"}", "[-3:-2]={a,a}"] {
        arrays.push(Array::<String>::input(s)?);
    }
    for a in &arrays {
        for b in &arrays {
            assert!(a.compare(b) == a.key(String::send).cmp(&b.key(String::send)));
        }
    }
    Ok(())
}

#[test]
fn malformed_wire() {
    let mut state = 17u32;
    for n in 0..1024 {
        let mut bytes = Vec::new();
        for _ in 0..n % 100 {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            bytes.push((state >> 24) as u8);
        }
        let _ = Array::<String>::recv(&bytes);
        if let Ok(a) = Array::<i32>::input("{{1,2},{NULL,4}}") {
            if let Ok(mut wire) = a.send() {
                if let Some(b) = wire.get_mut(n % 56) { *b ^= state as u8; }
                let _ = Array::<i32>::recv(&wire);
            }
        }
    }
}
