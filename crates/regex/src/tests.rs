use super::*;

#[test]
fn required_iteration() {
    let re = Regex::compile("(a+)+", "").unwrap();
    let mut m = re.on("aaaa", || false).unwrap();
    assert!(m.search(0).unwrap() == Some(vec![Some((0, 4)), Some((3, 4))]));
}

#[test]
fn pathological() {
    for (pattern, c) in [("(a*)*b", "a"), ("(a|aa)*c", "a"), ("(x+x+)+y", "x")] {
        let subject = c.repeat(10000);
        let start = std::time::Instant::now();
        let re = Regex::compile(pattern, "").unwrap();
        let matched = re.on(&subject, || false).unwrap().regexp_like().unwrap();
        let us = start.elapsed().as_micros();
        println!("{}: {} us", pattern, us);
        assert!(!matched);
        assert!(us < 50000);
    }
    let re = Regex::compile("(a|aa)+\\1b", "").unwrap();
    let mut m = re.on(&"a".repeat(100), || false).unwrap();
    assert!(matches!(m.regexp_like(), Err(e) if e.code == "54001"));
}

#[test]
fn limits() {
    let re = Regex::compile("a+", "").unwrap();
    let mut calls = 0;
    let answer = re.on(&"a".repeat(800), || { calls += 1; calls > 1 }).unwrap().regexp_like();
    assert!(matches!(answer, Err(e) if e.code == "57014"));
    assert!(Regex::compile(&"(".repeat(80), "").is_err());
    assert!(Regex::compile("(a{255}){255}", "").is_err());
}

fn render(row: Vec<Option<String>>) -> String {
    let mut cells = Vec::new();
    for x in row { cells.push(x.unwrap_or_else(|| String::from("@"))); }
    cells.join("|")
}

fn nullable(x: Option<String>) -> String {
    x.unwrap_or_else(|| String::from("~"))
}

fn number(args: &[&str], i: usize) -> i32 {
    args.get(i).unwrap().parse::<i32>().unwrap()
}

fn run_case(op: &str, s: &str, p: &str, f: &str, arg: &str, cache: &mut Cache) -> Result<String> {
    let escape = Some(f);
    match op {
        "like" | "ilike" => return Ok(like(s, p, escape, op == "ilike", || false)?.to_string()),
        "similar" => return Ok(similar_to(s, p, escape, || false)?.to_string()),
        "similar_escape" => return similar_to_escape(p, escape),
        "similar_sub" => return Ok(nullable(substring_similar(s, p, escape, || false)?)),
        _ => {}
    }
    let re = cache.compile(p, f)?;
    let mut m = re.on(s, || false)?;
    let args: Vec<&str> = arg.split(',').collect();
    Ok(match op {
        "match" => nullable(m.regexp_match()?.map(render)),
        "matches" => {
            let rows = m.regexp_matches()?;
            if rows.is_empty() { String::from("~") }
            else { rows.into_iter().map(render).collect::<Vec<String>>().join(";") }
        }
        "test" => m.regexp_like()?.to_string(),
        "substring" => nullable(m.substring()?),
        "replace" => {
            if args.len() > 1 {
                m.regexp_replace(args.first().unwrap(), number(&args, 1), Some(number(&args, 2)))?
            } else { m.regexp_replace(arg, 1, None)? }
        }
        "split_table" => m.regexp_split_to_table()?.join("|"),
        "split_array" => m.regexp_split_to_array()?.join("|"),
        "count" => m.regexp_count(number(&args, 0))?.to_string(),
        "substr" => nullable(m.regexp_substr(number(&args, 0), number(&args, 1), number(&args, 2))?),
        "instr" => m.regexp_instr(number(&args, 0), number(&args, 1), number(&args, 2),
            number(&args, 3))?.to_string(),
        _ => String::from("unknown function"),
    })
}

#[test]
fn postgres_17() {
    let mut cache = Cache::new(8);
    let mut errors = 0;
    for (i, line) in crate::fixtures::cases().split('\n').enumerate() {
        let mut fields = line.split('\t').map(|s| s.replace("↵", "\n").replace("⇥", "\t"));
        let op = fields.next().unwrap();
        let s = fields.next().unwrap();
        let p = fields.next().unwrap();
        let flags = fields.next().unwrap();
        let arg = fields.next().unwrap();
        let expected = fields.next().unwrap();
        let actual = match run_case(&op, &s, &p, &flags, &arg, &mut cache) {
            Ok(v) => v,
            Err(e) => format!("{} {}", e.code, e.message),
        };
        if actual != expected {
            if errors < 50 { println!("{}: {} => {:?}", i + 1, line, actual); }
            errors += 1;
        }
    }
    println!("{} PostgreSQL differences", errors);
    assert!(errors == 0);
}

fn rand(state: &mut u32, n: usize) -> usize {
    *state = state.wrapping_mul(1664525).wrapping_add(1013904223);
    ((*state >> 8) as usize) % n
}

fn random_text(state: &mut u32, alphabet: &str, limit: usize) -> String {
    let mut s = String::new();
    let letters: Vec<char> = alphabet.chars().collect();
    for _ in 0..rand(state, limit) { s.push(*letters.get(rand(state, letters.len())).unwrap()); }
    s
}

/// Enumerate every distribution of characters over a short sequence of atoms.
/// This oracle deliberately shares neither code nor parsing with the automaton.
fn slow(parts: &[(char, usize, usize)], text: &[char], at: usize, ends: &mut Vec<usize>) {
    if let Some(((c, min, max), tail)) = parts.split_first() {
        for n in 0..=*max {
            if n >= *min { slow(tail, text, at + n, ends); }
            if let Some(x) = text.get(at + n) {
                if *c != '.' && *c != *x { break; }
            } else { break; }
        }
    } else { ends.push(at); }
}

#[test]
fn small_patterns() {
    let mut seed = 59;
    for _ in 0..1000 {
        let mut pattern = String::new();
        let mut parts = Vec::new();
        let mut pref = None;
        for _ in 0..rand(&mut seed, 6) {
            let c = "ab.".chars().nth(rand(&mut seed, 3)).unwrap();
            pattern.push(c);
            let (q, min, max) = match rand(&mut seed, 5) {
                0 => ("*", 0, 7), 1 => ("+", 1, 7), 2 => ("?", 0, 1),
                3 => ("{1,2}", 1, 2), _ => ("", 1, 1),
            };
            parts.push((c, min, max));
            if !q.is_empty() {
                let short = rand(&mut seed, 2) == 1;
                if pref.is_none() { pref = Some(short); }
                pattern.push_str(q);
                if short { pattern.push('?'); }
            }
        }
        let s = random_text(&mut seed, "ab", 8);
        let text: Vec<char> = s.chars().collect();
        let mut expected = None;
        for start in 0..=text.len() {
            let mut ends = Vec::new();
            slow(&parts, &text, start, &mut ends);
            if !ends.is_empty() {
                ends.sort();
                let end = if pref == Some(true) { ends.first() } else { ends.last() };
                expected = Some((start, *end.unwrap()));
                break;
            }
        }
        let re = Regex::compile(&pattern, "").unwrap();
        let actual = re.on(&s, || false).unwrap().search(0).unwrap();
        assert!(actual.and_then(|g| g.first().copied().flatten()) == expected);
    }
}

#[test]
fn like_translation() {
    let mut seed = 17;
    for _ in 0..1000 {
        let s = random_text(&mut seed, "abAé\n", 20);
        let p = random_text(&mut seed, "abé_%", 12);
        let fold = rand(&mut seed, 2) == 1;
        let pat = format!("^{}$", p.replace("%", ".*").replace("_", "."));
        let re = Regex::compile(&pat, if fold { "i" } else { "" }).unwrap();
        let expected = re.on(&s, || false).unwrap().regexp_like().unwrap();
        assert!(like(&s, &p, None, fold, || false).unwrap() == expected);
    }
}

#[test]
fn garbage() {
    let mut seed = 11;
    for _ in 0..5000 {
        let p = random_text(&mut seed, "abé0-912:?{}<>=^$\\*.+|()[!]# \n", 48);
        let f = ["", "b", "e", "x", "i", "q"];
        let flags = f.get(rand(&mut seed, f.len())).unwrap();
        if let Ok(re) = Regex::compile(&p, flags) {
            let _ = re.on("abéa", || false).unwrap().search(0);
        }
        let _ = similar_to_escape(&p, None);
        let _ = like_prefix(&p, None);
    }
}
