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

use super::numbers::*;
use super::uuid::Uuid;

const MIN_CASES: usize = 2000;

fn optional(s: &str) -> Option<&str> {
    if s == "None" { None } else { Some(s) }
}

fn evaluate(op: &str, args: &[String]) -> Result<Option<String>> {
    let a = arg(args, 0);
    let b = arg(args, 1);
    let c = arg(args, 2);
    let d = arg(args, 3);
    let i = |s: &str| s.parse::<i32>().unwrap_or(0);
    let long = |s: &str| s.parse::<i64>().unwrap_or(0);
    let res = match op {
        "integer" => integer(b, i(a) as u8)?.to_string(),
        "small" => int2_out(int2(a, smallint(b)?, smallint(c)?)?),
        "bits" => bitwise(i(a) as u8, b, long(c), long(d))?.to_string(),
        "radix" => text::radix(long(c), a == "32", i(b) as u8)?,
        "real" => real_out(float4(a)?, i(b)),
        "double" => double_out(float8(a)?, 1),
        "widen" => double_out(widen(float4(a)?), 1),
        "narrow" => real_out(narrow(float8(a)?)?, 1),
        "calc" => real_out(real(c, float4(a)?, float4(b)?)?, 1),
        "math" => double_out(math::unary(a, float8(b)?)?, 1),
        "atan2" | "atan2d" => double_out(math::atan2(float8(a)?, float8(b)?, op == "atan2d"), 1),
        "uuid" => Uuid::input(a)?.output(),
        "version" => return Ok(Uuid::input(a)?.extract_version().map(|n| n.to_string())),
        "time" => return Ok(Uuid::input(a)?.extract_timestamp().map(|n| n.to_string())),
        "ident" => text::quote_ident(a),
        "quote_literal" => text::quote_literal(a),
        "quote_nullable" => text::quote_nullable(Some(a)),
        "ascii" => text::ascii(a).to_string(),
        "chr" => text::chr(i(a))?.to_string(),
        "translate" => text::translate(a, "aéab", "xy")?,
        "starts" => text::starts_with(a, "a").to_string(),
        "overlay" => text::overlay(a, "é", i(b), Some(i(c)))?,
        "char_length" | "octet_length" | "bit_length" => {
            let bp = b == "bpchar";
            let mut s = a.to_string();
            if bp { s.push_str(&" ".repeat(10usize.saturating_sub(a.chars().count()))); }
            match op {
                "char_length" => text::char_length(&s, bp),
                "octet_length" => text::octet_length(&s),
                _ => text::bit_length(&s, bp)?,
            }.to_string()
        }
        "parse" => text::parse_ident(a, b == "true")?.join("|"),
        "table" => {
            let parts: Vec<&str> = text::string_to_table(a, optional(b), Some("b")).map(|x| x.unwrap_or("!")).collect();
            if parts.is_empty() { return Ok(None); }
            parts.join("|")
        }
        "format" => text::format(a, &[optional(b), Some("é x"), None])?,
        "unistr" => escape::unistr(a)?,
        "unicode" => escape::unicode(a, '\\')?,
        "uescape" => escape::unicode(a, '!')?,
        "estring" => escape::escape_string(a)?,
        "byteain" => bytea::output(&bytea::input(a)?, true),
        "decode" => bytea::output(&bytea::decode(a, b)?, true),
        "to" => bytea::output(&bytea::convert_to(a, b)?, true),
        _ => binary(op, &bytea::decode(a, "hex")?, b, c)?,
    };
    Ok(Some(res))
}

fn binary(op: &str, data: &[u8], b: &str, c: &str) -> Result<String> {
    let i = b.parse::<i32>().unwrap_or(0);
    let n = c.parse::<i32>().unwrap_or(0);
    let part = || bytea::decode(b, "hex");
    let bytes = match op {
        "encode" => return bytea::encode(data, b),
        "inverse" => bytea::decode(&bytea::encode(data, b)?, b)?,
        "md5" => return Ok(hash::md5(data)),
        "sha224" => hash::sha224(data),
        "sha256" => hash::sha256(data),
        "sha384" => hash::sha384(data),
        "sha512" => hash::sha512(data),
        "get_bit" => return Ok(bytea::get_bit(data, i as i64)?.to_string()),
        "get_byte" => return Ok(bytea::get_byte(data, i)?.to_string()),
        "set_bit" => bytea::set_bit(data, i as i64, n)?,
        "set_byte" => bytea::set_byte(data, i, n)?,
        "blen" => {
            let len = match b {
                "bit_length" => bytea::bit_length(data)?,
                "octet_length" => bytea::octet_length(data),
                _ => bytea::length(data),
            };
            return Ok(len.to_string());
        }
        "sub" => bytea::substring(data, i, Some(n))?,
        "bover" => bytea::overlay(data, b"X", i, Some(n))?,
        "bpos" => return Ok(bytea::position(data, &part()?).to_string()),
        "bcat" => bytea::concat(data, &part()?)?,
        "blt" => return Ok((bytea::compare(data, &part()?) == std::cmp::Ordering::Less).to_string()),
        "btrim" => bytea::trim(data, &part()?, true, true),
        "from" => return bytea::convert_from(data, b),
        _ => return Err(error("XX000", "unknown fixture")),
    };
    Ok(bytea::output(&bytes, true))
}

/// RFC 1321 and FIPS 180 test messages.
#[test]
fn vectors() {
    assert!(hash::md5(b"") == "d41d8cd98f00b204e9800998ecf8427e");
    assert!(hash::md5(b"abc") == "900150983cd24fb0d6963f7d28e17f72");
    assert!(hash::md5("a".repeat(65).as_bytes()) == "c743a45e0d2e6a95cb859adae0248435");
    assert!(bytea::hex(&hash::sha224(b"abc")) == "23097d223405d8228642a477bda255b32aadbce4bda0b3f7e36c9da7");
    assert!(bytea::hex(&hash::sha256(b"abc")) == "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    assert!(bytea::hex(&hash::sha384(b"abc")) == "cb00753f45a35e8bb5a03d699ac65007272c32ab0eded1631a8b605a43ff5bed8086072ba1e7cc2358baeca134c825a7");
    assert!(bytea::hex(&hash::sha512(b"abc")) == "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f");
}

struct Random(u32);

impl uuid::Entropy for Random {
    fn fill(&mut self, b: &mut [u8]) -> Result<()> {
        for x in b {
            self.0 = self.0.wrapping_mul(1664525).wrapping_add(1013904223);
            *x = (self.0 >> 24) as u8;
        }
        Ok(())
    }
}

#[test]
fn roundtrips() { assert!(properties().is_ok()); }

fn properties() -> Result<()> {
    use uuid::Entropy;
    let mut random = Random(23);
    let mut previous = uuid::random_with(&mut random)?;
    for n in 0..512 {
        let v = uuid::random_with(&mut random)?;
        assert!(v.extract_version() == Some(4));
        assert!(Uuid::input(&v.output())? == v);
        assert!(Uuid::recv(&v.send())? == v);
        assert!(previous.compare(&v) == previous.key().iter().cmp(v.key().iter()));
        previous = v;
        let mut bytes = vec![0u8; n % 153];
        random.fill(&mut bytes)?;
        assert!(Uuid::recv(&bytes).is_ok() == (bytes.len() == 16));
        assert!(bytea::recv(&bytea::send(&bytes))? == bytes);
        for hex in [false, true] {
            assert!(bytea::input(&bytea::output(&bytes, hex))? == bytes);
        }
        let _ = bytea::convert_from(&bytes, "UTF8");
        let x = f32::from_bits(random.0);
        if x.is_finite() { assert!(float4(&real_out(x, 1))?.to_bits() == x.to_bits()); }
    }
    Ok(())
}
