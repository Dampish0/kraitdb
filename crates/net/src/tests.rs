use super::*;
use Kind::{Cidr, Inet};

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
    assert!(count == 3378);
    assert!(failed == 0);
}

fn boolean(b: bool) -> String { if b { "t".to_string() } else { "f".to_string() } }

fn macaddr(op: &str, a: &str, b: &str) -> Res<String> {
    let x = MacAddr::parse(a)?;
    assert!(MacAddr::recv(&x.send())? == x);
    assert!(MacAddr::parse(&x.format())? == x);
    Ok(match op {
        "parse" => x.format(),
        "send" => hex(&x.send()),
        "trunc" => x.trunc().format(),
        "~" => x.complement().format(),
        "&" => x.bitand(MacAddr::parse(b)?).format(),
        "|" => x.bitor(MacAddr::parse(b)?).format(),
        "=" => boolean(x == MacAddr::parse(b)?),
        ">" => boolean(x > MacAddr::parse(b)?),
        "<" => boolean(x < MacAddr::parse(b)?),
        _ => return Err(binary()),
    })
}

fn macaddr8(op: &str, a: &str, b: &str) -> Res<String> {
    let x = MacAddr8::parse(a)?;
    assert!(MacAddr8::recv(&x.send())? == x);
    assert!(MacAddr8::parse(&x.format())? == x);
    Ok(match op {
        "parse" => x.format(),
        "send" => hex(&x.send()),
        "trunc" => x.trunc().format(),
        "~" => x.complement().format(),
        "set7" => x.macaddr8_set7bit().format(),
        "&" => x.bitand(MacAddr8::parse(b)?).format(),
        "|" => x.bitor(MacAddr8::parse(b)?).format(),
        "=" => boolean(x == MacAddr8::parse(b)?),
        ">" => boolean(x > MacAddr8::parse(b)?),
        "<" => boolean(x < MacAddr8::parse(b)?),
        _ => return Err(binary()),
    })
}

fn evaluate(t: &str, op: &str, a: &str, b: &str) -> Res<String> {
    let kind = match t {
        "inet" => Inet,
        "cidr" => Cidr,
        "macaddr" => return macaddr(op, a, b),
        "macaddr8" => return macaddr8(op, a, b),
        _ => return Err(binary()),
    };
    let x = super::Inet::parse(kind, a)?;
    let y = || super::Inet::parse(kind, b);
    Ok(match op {
        "parse" => x.format(kind),
        "send" => hex(&x.send(kind)),
        "abbrev" => x.abbrev(kind),
        "broadcast" => x.broadcast().format(Inet),
        "family" => x.family().to_string(),
        "host" => x.host(),
        "hostmask" => x.hostmask().format(Inet),
        "masklen" => x.masklen().to_string(),
        "netmask" => x.netmask().format(Inet),
        "network" => x.network().format(Cidr),
        "text" => x.text(),
        "cidr" => x.cidr().format(Cidr),
        "set" => x.set_masklen(b.parse().map_err(|_| binary())?, kind)?.format(kind),
        "~" => x.complement().format(Inet),
        "&" => x.bitand(y()?)?.format(Inet),
        "|" => x.bitor(y()?)?.format(Inet),
        "+8" => x.add(b.parse().map_err(|_| binary())?)?.format(Inet),
        "-8" => x.sub(b.parse().map_err(|_| binary())?)?.format(Inet),
        "-" => x.distance(y()?)?.to_string(),
        "inet_merge" => x.inet_merge(y()?)?.format(Cidr),
        "inet_same_family" => boolean(x.inet_same_family(y()?)),
        "<<" | "<<=" => boolean(x.subnet(y()?, op == "<<=")),
        ">>" | ">>=" => boolean(y()?.subnet(x, op == ">>=")),
        "&&" => boolean(x.overlaps(y()?)),
        "=" => boolean(x == y()?),
        "<" => boolean(x < y()?),
        ">" => boolean(x > y()?),
        _ => return Err(binary()),
    })
}

#[test]
fn round_trips_and_keys() -> Res<()> {
    let mut seed = 937;
    let mut prev = super::Inet::parse(Inet, "::")?;
    let mut mac = MacAddr::parse("000000000000")?;
    let mut wide = mac.expand();
    for i in 0..1000 {
        let width = if i % 4 < 2 { 32 } else { 128 };
        let addr = ((next(&mut seed) as u128) << 64) | next(&mut seed) as u128;
        let bits = next(&mut seed) as u8 % (width + 1);
        let x = super::Inet { width, bits, addr: if width == 32 { addr as u32 as u128 } else { addr } };
        for kind in [Inet, Cidr] {
            let v = if kind == Cidr { x.network() } else { x };
            assert!(super::Inet::parse(kind, &v.format(kind))? == v);
            assert!(super::Inet::recv(kind, &v.send(kind))? == v);
            assert!(v.key().cmp(&prev.key()) == v.cmp(&prev));
            prev = v;
        }
        let m = MacAddr::recv(addr.to_be_bytes().get(0..6).ok_or_else(binary)?)?;
        let w = MacAddr8::recv(&next(&mut seed).to_be_bytes())?;
        assert!(m.cmp(&mac) == m.key().cmp(&mac.key()));
        assert!(w.cmp(&wide) == w.key().cmp(&wide.key()));
        assert!(MacAddr::parse(&m.format())? == m && MacAddr8::parse(&w.format())? == w);
        mac = m;
        wide = w;
    }
    Ok(())
}

#[test]
fn malformed() {
    let mut seed = 593;
    for i in 0..2048 {
        let bytes: Vec<u8> = (0..i % 25).map(|_| next(&mut seed) as u8).collect();
        let _ = super::Inet::recv(Inet, &bytes);
        let _ = super::Inet::recv(Cidr, &bytes);
        let _ = MacAddr::recv(&bytes);
        let _ = MacAddr8::recv(&bytes);
    }
    assert!(super::Inet::recv(Cidr, &[2, 8, 1, 4, 10, 0, 0, 1]).is_err());
    assert!(super::Inet::recv(Inet, &[2, 33, 0, 4, 0, 0, 0, 0]).is_err());
}
