use super::*;
use numeric::Numeric;

fn hex(bytes: &[u8]) -> String {
    let mut out = String::new();
    for b in bytes { out.push_str(&format!("{:02x}", b)); }
    out
}

fn next(seed: &mut u64) -> u64 {
    *seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
    *seed
}

#[test]
fn postgres_17() {
    let mut count = 0;
    let mut failed = 0;
    for line in fixtures::TABLES.iter().flat_map(|s| s.lines()).filter(|s| !s.is_empty()) {
        let mut fields = line.split('\t');
        let t = fields.next().unwrap_or("");
        let op = fields.next().unwrap_or("");
        let a = fields.next().unwrap_or("");
        let b = fields.next().unwrap_or("");
        let expected = fields.next().unwrap_or("");
        let actual = evaluate(t, op, a, b).unwrap_or_else(|e| format!("{} {}", e.code, e.message));
        if expected != actual {
            failed += 1;
            if failed <= 30 { println!("{} got {}", line, actual); }
        }
        count += 1;
    }
    println!("{} cases, {} mismatches", count, failed);
    assert!(count == 9972);
    assert!(failed == 0);
}

fn evaluate(t: &str, op: &str, a: &str, b: &str) -> Res<String> {
    let multi = t.ends_with("multirange");
    match t {
        "int4range" | "int4multirange" => run::<i32>(multi, op, a, b),
        "int8range" | "int8multirange" => run::<i64>(multi, op, a, b),
        "numrange" | "nummultirange" => run::<Numeric>(multi, op, a, b),
        "daterange" | "datemultirange" => run::<Date>(multi, op, a, b),
        "tsrange" | "tsmultirange" => run::<Timestamp>(multi, op, a, b),
        "tstzrange" | "tstzmultirange" => run::<Timestamptz>(multi, op, a, b),
        _ => Err(binary()),
    }
}

fn bound<T: Subtype>(v: Option<&T>) -> String {
    v.map(|x| x.format(Zone::UTC)).unwrap_or_else(|| "NULL".to_string())
}

fn run<T: Subtype>(multi: bool, op: &str, a: &str, b: &str) -> Res<String> {
    let z = Zone::UTC;
    let session = Session::new(z, 0)?;
    if let Some(flags) = op.strip_prefix("ctor") {
        let f = if flags == "NULL" { None } else { Some(flags) };
        let parse = |s: &str| if s.is_empty() { Ok(None) } else { T::parse_in(s, session).map(Some) };
        return Ok(Range::with_bounds(parse(a)?, parse(b)?, f)?.format(z));
    }
    if !multi {
        let x = Range::<T>::parse(a)?;
        match op {
            "parse" => {
                let text = x.format(z);
                assert!(Range::<T>::parse(&text)? == x);
                assert!(Range::<T>::recv(&x.send()?)? == x);
                return Ok(text);
            }
            "send" => return Ok(hex(&x.send()?)),
            "lower" => return Ok(bound(x.lower())),
            "upper" => return Ok(bound(x.upper())),
            "isempty" => return Ok(x.isempty().to_string()),
            "lower_inc" => return Ok(x.lower_inc().to_string()),
            "upper_inc" => return Ok(x.upper_inc().to_string()),
            "lower_inf" => return Ok(x.lower_inf().to_string()),
            "upper_inf" => return Ok(x.upper_inf().to_string()),
            "multirange" => return Ok(x.multirange().format(z)),
            "element" | "contained" => return Ok(x.contains_elem(&T::parse_in(b, session)?).to_string()),
            _ => {}
        }
        if b.starts_with('{') {
            return multi_op(op, &x.multirange(), &Multirange::parse(b)?);
        }
        let y = Range::<T>::parse(b)?;
        assert!(x.key().cmp(&y.key()) == x.cmp(&y));
        return Ok(match op {
            "=" => (x == y).to_string(),
            "<>" => (x != y).to_string(),
            "<" => (x < y).to_string(),
            "<=" => (x <= y).to_string(),
            ">" => (x > y).to_string(),
            ">=" => (x >= y).to_string(),
            "<<" => x.left_of(&y).to_string(),
            ">>" => y.left_of(&x).to_string(),
            "&<" => x.overleft(&y).to_string(),
            "&>" => x.overright(&y).to_string(),
            "&&" => x.overlaps(&y).to_string(),
            "@>" => x.contains(&y).to_string(),
            "<@" => y.contains(&x).to_string(),
            "-|-" => x.adjacent(&y).to_string(),
            "+" => x.union(&y)?.format(z),
            "-" => x.difference(&y)?.format(z),
            "*" => x.intersection(&y).format(z),
            "merge" => x.range_merge(&y).format(z),
            "range_agg" => {
                let mut agg = RangeAgg::new();
                agg.add(&x);
                agg.add(&y);
                agg.finish().ok_or_else(binary)?.format(z)
            }
            "range_intersect_agg" => {
                let mut agg = IntersectAgg::new();
                agg.add(&x);
                agg.add(&y);
                agg.finish().ok_or_else(binary)?.format(z)
            }
            _ => return Err(binary()),
        });
    }
    let x = Multirange::<T>::parse(a)?;
    Ok(match op {
        "parse" => {
            let text = x.format(z);
            assert!(Multirange::<T>::parse(&text)? == x);
            assert!(Multirange::<T>::recv(&x.send()?)? == x);
            text
        }
        "send" => hex(&x.send()?),
        "lower" => bound(x.lower()),
        "upper" => bound(x.upper()),
        "isempty" => x.isempty().to_string(),
        "lower_inc" => x.lower_inc().to_string(),
        "upper_inc" => x.upper_inc().to_string(),
        "lower_inf" => x.lower_inf().to_string(),
        "upper_inf" => x.upper_inf().to_string(),
        "range_merge" => x.range_merge().format(z),
        "element" | "contained" => x.contains_elem(&T::parse_in(b, session)?).to_string(),
        _ => {
            let y = if b.starts_with('{') { Multirange::parse(b)? } else { Range::parse(b)?.multirange() };
            multi_op(op, &x, &y)?
        }
    })
}

fn multi_op<T: Subtype>(op: &str, x: &Multirange<T>, y: &Multirange<T>) -> Res<String> {
    let z = Zone::UTC;
    assert!(x.key().cmp(&y.key()) == x.cmp(y));
    Ok(match op {
        "=" => (x == y).to_string(),
        "<>" => (x != y).to_string(),
        "<" => (x < y).to_string(),
        "<=" => (x <= y).to_string(),
        ">" => (x > y).to_string(),
        ">=" => (x >= y).to_string(),
        "<<" => x.left_of(y).to_string(),
        ">>" => y.left_of(x).to_string(),
        "&<" => x.overleft(y).to_string(),
        "&>" => x.overright(y).to_string(),
        "&&" => x.overlaps(y).to_string(),
        "@>" => x.contains(y).to_string(),
        "<@" => y.contains(x).to_string(),
        "-|-" => x.adjacent(y).to_string(),
        "+" => x.union(y).format(z),
        "-" => x.difference(y)?.format(z),
        "*" => x.intersection(y).format(z),
        "range_agg" => {
            let mut agg = RangeAgg::new();
            agg.add_multi(x);
            agg.add_multi(y);
            agg.finish().ok_or_else(binary)?.format(z)
        }
        "range_intersect_agg" => {
            let mut agg = IntersectAgg::new();
            agg.add_multi(x);
            agg.add_multi(y);
            agg.finish().ok_or_else(binary)?.format(z)
        }
        _ => return Err(binary()),
    })
}

#[test]
fn normalization_and_keys() -> Res<()> {
    let mut seed = 907;
    let mut last = Int4Range::empty();
    let mut prev = last.multirange();
    for _ in 0..500 {
        let mut parts = Vec::new();
        for _ in 0..8 {
            let n = (next(&mut seed) >> 32) as i32 % 100;
            let size = (next(&mut seed) >> 32) as i32 % 16;
            let a = Int4Range::new(Some(n), Some(n + size.abs()))?;
            assert!(a.key().cmp(&last.key()) == a.cmp(&last));
            assert!(Int4Range::recv(&a.send()?)? == a);
            assert!(Int4Range::parse(&a.format(Zone::UTC))? == a);
            parts.push(a.clone());
            last = a;
        }
        let m = Int4Multirange::new(parts);
        assert!(Int4Multirange::new(m.unnest().cloned().collect()) == m);
        assert!(m.key().cmp(&prev.key()) == m.cmp(&prev));
        assert!(Int4Multirange::parse(&m.format(Zone::UTC))? == m);
        assert!(Int4Multirange::recv(&m.send()?)? == m);
        prev = m;
    }
    assert!(NumRange::parse("[1.0,2.00]")?.key() == NumRange::parse("[1,2]")?.key());
    assert!(RangeAgg::<i32>::new().finish().is_none());
    assert!(IntersectAgg::<Int4Range>::new().finish().is_none());
    Ok(())
}

#[test]
fn malformed() {
    let mut seed = 113;
    for i in 0..2048 {
        let bytes: Vec<u8> = (0..i % 80).map(|_| (next(&mut seed) >> 32) as u8).collect();
        let _ = Int4Range::recv(&bytes);
        let _ = Int4Multirange::recv(&bytes);
        let _ = NumRange::recv(&bytes);
        let _ = TstzMultirange::recv(&bytes);
        let mut framed = vec![16];
        framed.extend_from_slice(&(bytes.len() as i32).to_be_bytes());
        framed.extend(bytes);
        let _ = NumRange::recv(&framed);
        let _ = DateRange::recv(&framed);
    }
    assert!(Int4Range::recv(&[1, 0]).is_err());
    assert!(Int4Range::recv(&[10]).is_err());
    assert!(Int4Range::recv(&[16, 255, 255, 255, 255]).is_err());
    assert!(Int4Multirange::recv(&[127, 255, 255, 255]).is_err());
}
