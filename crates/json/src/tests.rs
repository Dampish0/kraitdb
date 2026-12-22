use super::*;
use std::time::Instant;

#[test]
fn round_trips() {
    let mut previous: Vec<Jsonb> = Vec::new();
    for s in ["[]", "null", "\"\"", "\"ab\"", "\"a\"", "-2", "0.00", "0", "1.1", "1.10",
              "true", "false", "[null]", "[[]]", "{}", "{\"a\":1}", "{\"z\":0,\"a\":[]}",
              "[1.0,2]", "[1,2.0]", "[[1],1]", "{\"a\":[\"x\",false,0.12]}"] {
        let v = Jsonb::parse(s);
        assert!(v.is_ok());
        if let Ok(v) = v {
            assert!(Jsonb::parse(&v.to_string()).ok() == Some(v.clone()));
            assert!(Jsonb::recv(&v.send()).ok() == Some(v.clone()));
            assert!(v.contains(&v));
            let bytes = v.encode().unwrap_or_default();
            assert!(Jsonb::decode(&bytes).ok() == Some(v.clone()));
            for i in 0..bytes.len() {
                assert!(Jsonb::decode(bytes.get(..i).unwrap_or_default()).is_err());
            }
            for other in &previous {
                assert!(v.cmp(other) == v.key().cmp(&other.key()));
                assert!((v == *other) == (v.cmp(other) == Ordering::Equal));
            }
            previous.push(v);
        }
    }
}

#[test]
fn malformed() {
    for tag in 0..=255u8 {
        let bytes = [1, tag, 255, 255, 255, 255, 255];
        assert!(Jsonb::decode(&bytes).is_err());
        assert!(Jsonb::recv(&bytes).is_err());
    }
    let deep = format!("{}0{}", "[".repeat(200), "]".repeat(200));
    assert!(Jsonb::parse(&deep).is_err());
    assert!(Json::parse(&deep).is_err());
}

fn nullable(v: Option<String>) -> String { v.unwrap_or_else(|| "<SQL NULL>".to_string()) }
fn member(v: Option<String>) -> String { v.unwrap_or_else(|| "NULL".to_string()) }

fn rows(v: Vec<String>) -> String {
    if v.is_empty() { nullable(None) } else { v.join("|") }
}

fn constructors(op: &str, binary: bool) -> Res<String> {
    use Input::{Bool as B, Null as N, Number as D, Text as T};
    let scalar = D("1.10");
    let list = [N, scalar, B(true), T("hi"), D("NaN")];
    let obj = [T("a"), D("1"), T("b"), B(true), T("a"), N];
    let args: &[Input<'_>] = match op {
        "odd" => &[T("a")],
        "nullkey" => &[N, D("1")],
        _ => &obj,
    };
    let keys: &[Option<&str>] = match op {
        "object2" => &[Some("a"), Some("c")],
        "badarray" => &[Some("a")],
        _ => &[Some("a"), Some("b"), Some("c"), None],
    };
    let values = [Some("b"), None];
    let vals = if op == "object2" { Some(values.as_slice()) } else { None };
    let mut arr = ArrayAgg::default();
    let mut o = ObjectAgg::default();
    if op != "empty" {
        for (k, v) in [(T("b"), D("1")), (T("a"), D("2")), (T("b"), N)] {
            arr.add(v,false)?;
            if binary { o.add_jsonb(k, v)?; } else { o.add(k, v)?; }
        }
    }
    if binary {
        return Ok(match op {
            "agg" | "empty" => nullable(arr.finish_jsonb()?.map(|v| v.to_string())),
            "object_agg" => nullable(o.finish_jsonb()?.map(|v| v.to_string())),
            "scalar" => scalar.to_jsonb()?.to_string(),
            "build_array" => Jsonb::build_array(&list)?.to_string(),
            "object" | "object2" | "badarray" => Jsonb::object(keys, vals)?.to_string(),
            _ => Jsonb::build_object(args)?.to_string(),
        });
    }
    Ok(match op {
        "agg" | "empty" => nullable(arr.finish()?.map(|v| v.text)),
        "object_agg" => nullable(o.finish()?.map(|v| v.text)),
        "scalar" => scalar.to_json()?.text,
        "build_array" => Json::build_array(&list)?.text,
        "object" | "object2" | "badarray" => Json::object(keys, vals)?.text,
        _ => Json::build_object(args)?.text,
    })
}

fn truth(v: bool) -> String { v.to_string() }

fn evaluate(op: &str, a: &str, b: &str, c: &str) -> Res<String> {
    if matches!(op, "print" | "query" | "query_first" | "query_array" | "exists" | "match" | "@?" | "@@") {
        let p = JsonPath::parse(b)?;
        let v = Jsonb::parse(a)?;
        let parameters = Jsonb::parse("{\"v\":4}")?;
        let vars = if op.starts_with('@') { None } else { Some(&parameters) };
        let silent = c == "true";
        return Ok(match op {
            "print" => p.to_string(),
            "query" => rows(p.query(&v, vars, silent)?.iter().map(Jsonb::to_string).collect()),
            "query_first" => nullable(p.query_first(&v, vars, silent)?.map(|x| x.to_string())),
            "query_array" => p.query_array(&v, vars, silent)?.to_string(),
            "exists" | "@?" => nullable(p.exists(&v, vars, silent)?.map(truth)),
            _ => nullable(p.matches(&v, vars, silent)?.map(truth)),
        });
    }
    if op == "json" { return Ok(Json::parse(a)?.text); }
    if op == "jsonb" { return Ok(Jsonb::parse(a)?.to_string()); }
    if a.is_empty() { return constructors(op, c == "jsonb"); }
    let parts: Vec<&str> = b.split(',').filter(|s| !s.is_empty()).collect();
    let path: Vec<Option<&str>> = parts.iter().map(|k| Some(*k)).collect();
    let index = b.parse::<i32>().unwrap_or(0);
    if c == "json" {
        let v = Json::parse(a)?;
        return Ok(match op {
            "typeof" => v.kind().to_string(),
            "array_length" => v.array_length()?.to_string(),
            "object_keys" => rows(v.object_keys()?),
            "each" => rows(v.each()?.into_iter().map(|(k, x)| format!("{}={}", k, x.text)).collect()),
            "each_text" => rows(v.each_text()?.into_iter().map(|(k, x)| format!("{}={}", k, member(x))).collect()),
            "array_elements" => rows(v.elements()?.into_iter().map(|x| x.text).collect()),
            "array_elements_text" => rows(v.elements_text()?.into_iter().map(member).collect()),
            _ => {
                let found = match op {
                    "field" | "field>" => v.field(b)?,
                    "element" | "element>" => v.element(index)?,
                    _ => v.path(&parts)?,
                };
                match found {
                    Some(x) if op.ends_with('>') => nullable(x.text()?),
                    Some(x) => x.text,
                    None => nullable(None),
                }
            }
        });
    }
    let v = Jsonb::parse(a)?;
    Ok(match op {
        "typeof" => v.kind().to_string(),
        "array_length" => v.array_length()?.to_string(),
        "object_keys" => rows(v.object_keys()?),
        "each" => rows(v.each()?.iter().map(|(k, x)| format!("{}={}", k, x.to_string())).collect()),
        "each_text" => rows(v.each_text()?.into_iter().map(|(k, x)| format!("{}={}", k, member(x))).collect()),
        "array_elements" => rows(v.elements()?.iter().map(Jsonb::to_string).collect()),
        "array_elements_text" => rows(v.elements_text()?.into_iter().map(member).collect()),
        "pretty" => v.pretty(),
        "strip_nulls" => v.strip_nulls().to_string(),
        "cmp" => match v.cmp(&Jsonb::parse(b)?) {
            Ordering::Less => "-1", Ordering::Equal => "0", Ordering::Greater => "1",
        }.to_string(),
        "@>" => truth(v.contains(&Jsonb::parse(b)?)),
        "<@" => truth(Jsonb::parse(b)?.contains(&v)),
        "?" => truth(v.exists(b)),
        "?|" => truth(v.exists_any(&parts)),
        "?&" => truth(v.exists_all(&parts)),
        "||" => v.concat(&Jsonb::parse(b)?)?.to_string(),
        "-" | "-keys" => v.delete(&parts)?.to_string(),
        "-i" => v.delete_index(index)?.to_string(),
        "#-" => v.delete_path(&path)?.to_string(),
        "settrue" | "setfalse" => v.set(&path, &Jsonb::parse("3")?, op == "settrue")?.to_string(),
        "inserttrue" | "insertfalse" => v.insert(&path, &Jsonb::parse("3")?, op == "inserttrue")?.to_string(),
        "lax" => v.set_lax(&path, None, true, Some(c))?.to_string(),
        _ => {
            let found = match op {
                "field" | "field>" => v.field(b),
                "element" | "element>" => v.element(index),
                _ => v.path(&parts),
            };
            nullable(if op.ends_with('>') { found.and_then(Jsonb::text) } else { found.map(Jsonb::to_string) })
        }
    })
}

pub(super) fn check(cases: &[(&str, &str, &str, &str, &str)]) {
    let mut failed = 0;
    for (op, a, b, c, want) in cases {
        let got = match evaluate(op, a, b, c) {
            Ok(x) => x,
            Err(e) => {
                let mut s = format!("{} {}", e.code, e.message);
                if let Some(d) = e.detail { s.push('\n'); s.push_str(&d); }
                s
            }
        };
        if &got != want {
            println!("{} {} {} {} expected [{}] got [{}]", op, a, b, c, want, got);
            failed += 1;
        }
    }
    assert!(failed == 0);
}

#[test]
fn large_documents() {
    let s = format!("\"{}\"", "x".repeat(10_000_000 - 2));
    let start = Instant::now();
    let parsed = Jsonb::parse(&s);
    println!("10 MB JSON string parse: {} us", start.elapsed().as_micros());
    assert!(parsed.is_ok());
    let keys: Vec<String> = (0..10000).map(|i| format!("k{}", i)).collect();
    let items: Vec<String> = keys.iter().map(|k| format!("\"{}\":1", k)).collect();
    let obj = Jsonb::parse(&format!("{{{}}}", items.join(",")));
    assert!(obj.is_ok());
    if let Ok(o) = obj {
        let start = Instant::now();
        let hits = keys.iter().filter(|k| o.field(k).is_some()).count();
        println!("10000 lookups: {} us", start.elapsed().as_micros());
        assert!(hits == keys.len());
    }
    let array = format!("[{}0]", "0,".repeat(100000));
    let v = Jsonb::parse(&array);
    assert!(v.is_ok());
    if let Ok(a) = v { assert!(a.encode().and_then(|b| Jsonb::decode(&b)).ok() == Some(a)); }
}
