//! Answers recorded from PostgreSQL 17's ltree 1.3.
use super::*;

fn path(s: &str) -> Ltree { Ltree::parse(s).unwrap_or_default() }

fn failure<T>(r: Result<T>) -> (String, String) {
    match r {
        Ok(_) => (String::new(), String::new()),
        Err(e) => (e.state().to_string(), e.message.clone()),
    }
}

fn like(p: &str, q: &str) -> bool { Lquery::parse(q).map_or(false, |q| q.matches(&path(p))) }

fn found(p: &str, q: &str) -> bool { Ltxtquery::parse(q).map_or(false, |q| q.matches(&path(p))) }

#[test]
fn reads_paths() {
    assert!(path("a.b-c_d.9").as_str() == "a.b-c_d.9");
    assert!(path("").nlevel() == 0);
    for (input, at) in [(".", 1), (".a", 1), ("a..b", 3), ("ab cd", 3), (" a", 1), ("a.b!", 4)] {
        assert!(failure(Ltree::parse(input)) == ("42601".to_string(), format!("ltree syntax error at character {}", at)));
    }
    assert!(failure(Ltree::parse("a.")) == ("42601".to_string(), "ltree syntax error".to_string()));
    assert!(failure(Ltree::parse(&"x".repeat(1001))).0 == "42622");
    assert!(Ltree::parse(&"x".repeat(1000)).is_ok());
    assert!(failure(Ltree::parse(&"a.".repeat(65535))).0 == "54000");
}

#[test]
fn orders_and_cuts_paths() {
    let mut all: Vec<Ltree> = ["b", "a.b", "a", "a-b", "a_b", "A", "aa", "1", "a.a", "", "a.B", "ab"]
        .iter().map(|s| path(s)).collect();
    let mut keys = all.clone();
    all.sort_by(|a, b| a.compare(b));
    keys.sort_by_key(|a| a.sort_key());
    assert!(all == keys);
    let shown: Vec<&str> = all.iter().map(|p| p.as_str()).collect();
    assert!(shown.join(" ") == " 1 A a a.B a.a a.b a-b a_b aa ab b");
    let p = path("a.b.c.d");
    let sub = |o, l| p.subpath(o, l).map_or("error".to_string(), |x| x.as_str().to_string());
    assert!(sub(1, Some(2)) == "b.c");
    assert!(sub(-2, None) == "c.d");
    assert!(sub(1, Some(-1)) == "b.c");
    assert!(sub(1, Some(0)) == "");
    assert!(sub(-5, None) == "d");
    assert!(sub(-6, None) == "c.d");
    assert!(sub(-9, None) == "error");
    assert!(sub(0, Some(-4)) == "");
    assert!(sub(4, None) == "error");
    assert!(sub(1, Some(i32::MAX)) == "error");
    assert!(sub(i32::MIN, None) == "error");
    let long = path("0.1.2.3.5.4.5.6.8.5.6.8");
    assert!(long.index(&path("5.6"), 0) == 6);
    assert!(long.index(&path("5.6"), -4) == 9);
    assert!(path("a.b.a").index(&path("a"), -10) == 0);
    assert!(path("a").index(&path("a.b"), 0) == -1);
    assert!(path("a.b").is_ancestor_of(&path("a.b.c")));
    assert!(!path("a.b.c").is_ancestor_of(&path("a.b")));
    let common = |a: &str, b: &str| lca(&[&path(a), &path(b)]).map(|x| x.as_str().to_string());
    assert!(common("1.2.3", "1.2.3.4.5.6") == Some("1.2".to_string()));
    assert!(common("a", "b") == Some(String::new()));
    assert!(common("a.b", "") == None);
}

#[test]
fn hashes_as_postgresql() {
    assert!(path("").hash32() == 1);
    assert!(path("a").hash32() == 1075015888);
    assert!(path("a.b").hash32() == -1103066928);
    assert!(path("Top.Child1.x-y_z").hash32() == 618627810);
    assert!(path("a.b").hash64(0) == -961955203756554032);
    assert!(path("a.b").hash64(42) == 2295324228900264871);
    assert!(path(&"abcdefghijklmnop".repeat(3)).hash32() == 2015676158);
}

#[test]
fn prints_patterns() {
    for (input, output) in [("*", "*"), ("*{1}", "*{1}"), ("*{1,}", "*{1,}"), ("*{,2}", "*{,2}"),
        ("*{1,2}", "*{1,2}"), ("*{0,}", "*"), ("*{,}", "*"), ("a{,}", "a{,}"), ("a{0,}", "a{,}"), ("a{1,1}", "a{1}"),
        ("a@*%", "a%@*"), ("a%%**", "a%*"), ("!a@|b*{2}", "!a@|b*{2}"), ("a{1}.!b|c{,3}.*{2}", "a{1}.!b|c{,3}.*{2}"),
        ("*{65535}", "*{65535}"), ("a@{1}", "a@{1}")] {
        assert!(Lquery::parse(input).map(|q| q.format()) == Ok(output.to_string()));
    }
}

#[test]
fn refuses_patterns() {
    for (input, at) in [("a|!b", 3), ("!!a", 2), ("*a", 2), ("**", 2), ("a b", 2), ("a@b", 3), ("@a", 1),
        ("a{1}b", 5), ("a{1}|b", 5), ("*{}", 3), ("*{ 1}", 3), ("*{1,2,3}", 6), ("a!", 2), ("{1}", 1),
        ("a.{1}", 3), ("a||b", 3), ("*|a", 2), ("*{1,}{2}", 6), ("a.!", 4), ("!a..b", 4)] {
        assert!(failure(Lquery::parse(input)) == ("42601".to_string(), format!("lquery syntax error at character {}", at)));
    }
    for input in ["", "a|", "a.", "*{1", "a{", "a{1,", "!a|"] {
        assert!(failure(Lquery::parse(input)) == ("42601".to_string(), "lquery syntax error".to_string()));
    }
    let detail = |q: &str| Lquery::parse(q).err().and_then(|e| e.detail);
    assert!(detail("ab.a{3,2}") == Some("Low limit (3) is greater than high limit (2), at character 8.".to_string()));
    assert!(detail("a{1,65536}") == Some("High limit (65536) exceeds the maximum allowed (65535), at character 5.".to_string()));
    assert!(failure(Lquery::parse("*{65536}")).0 == "54000");
}

#[test]
fn matches_patterns() {
    for (p, q) in [("a.b.c", "a.*"), ("a.b.c", "*.b.*"), ("a.b.c", "*{3}"), ("", "*"), ("", "a{0}"), ("a.a.b", "a{2}.b"),
        ("b", "a{,}.b"), ("x.y", "!a{2}"), ("b.c", "!a.!b"), ("c", "!a|b"), ("a.c", "a.!b{0,}.c"), ("a.c", "a.b{0}.c"),
        ("ab", "a*"), ("AB", "ab@"), ("ABc", "ab@*"), ("b", "a|b|c"), ("x", "!a{,}"), ("x.a.y", "*.!a.*"),
        ("a.b", "!a{0}.a.b"), ("foo_bar_baz", "foo_bar%"), ("foo1_bar2_baz", "foo_bar%*"), ("baz_bar_foo", "foo_bar%"),
        ("a", "_a%"), ("a__", "a%"), ("Foo_x", "foo%@")] {
        assert!(like(p, q));
    }
    for (p, q) in [("a.b.c", "a.b"), ("a.b.c", "*{2}"), ("", "!a"), ("a.a.a.b", "a{,2}.b"), ("x.a", "!a{2}"),
        ("a.b", "!b{,}"), ("b", "!a|b"), ("a.b.c", "a.!b{0,}.c"), ("a.c", "a.!b.c"), ("a", "ab*"), ("AB", "ab"),
        ("a", "*.!a.*"), ("foo_barbaz", "foo_bar%"), ("foo1_br2_baz", "foo_bar%*"), ("abc", "a_%")] {
        assert!(!like(p, q));
    }
    assert!(like(&"a.".repeat(2000).trim_end_matches('.'), &"*.a.".repeat(20).trim_end_matches('.')));
}

#[test]
fn reads_searches() {
    for (input, output) in [("a & b | c", "a & b | c"), ("a&(b|c)&!d", "a & ( b | c ) & !d"), ("(a|b)|c", "( a | b ) | c"),
        ("a|(b|c)", "a | ( b | c )"), ("a|b|c", "( a | b ) | c"), ("a|b&c|d", "( a | b & c ) | d"),
        ("a&(b&c)", "a & b & c"), ("!(a&b)", "!( a & b )"), ("!!a", "!( !a )"), ("((a))", "a"),
        ("!a & !(b | c)", "!a & !( b | c )"), ("a@*%", "a%@*"), ("Ab-c_1", "Ab-c_1")] {
        assert!(Ltxtquery::parse(input).map(|q| q.format()) == Ok(output.to_string()));
    }
    for input in ["", "   ", "a&", "&a", "a|&b", "()", "!", "@a", "*", "!&a", "a|", "a & $"] {
        assert!(failure(Ltxtquery::parse(input)).1 == "operand syntax error");
    }
    for input in ["a b", "a()", "(a", "a)", "a!b", "a.b", "a @", "a@ %", "a(b"] {
        assert!(failure(Ltxtquery::parse(input)).1 == "syntax error");
    }
    assert!(failure(Ltxtquery::parse("a@b")).1 == "modifiers syntax error");
    assert!(Ltxtquery::parse(&format!("{}a", "!".repeat(32))).is_ok());
    assert!(failure(Ltxtquery::parse(&format!("{}a", "!".repeat(33)))).0 == "XX000");
    assert!(Ltxtquery::parse(&"x".repeat(255)).is_ok());
    assert!(failure(Ltxtquery::parse(&"x".repeat(256))).1 == "operand is too long");
    assert!(Ltxtquery::parse(&format!("{}a", "abcdefghij|".repeat(5957))).is_ok());
    assert!(failure(Ltxtquery::parse(&format!("{}a", "abcdefghij|".repeat(5959)))).1 == "value is too big");
}

#[test]
fn searches_labels() {
    for (p, q) in [("a_b", "a%"), ("b_a.c", "a%&c"), ("ab.cd", "a*"), ("ab.cd", "AB@"), ("a.b", "!c"), ("", "!a"),
        ("a", "(x|a)&!(y)")] {
        assert!(found(p, q));
    }
    for (p, q) in [("ab.cd", "a"), ("a.b", "a&!b"), ("", "a")] {
        assert!(!found(p, q));
    }
}

#[test]
fn binary_forms_carry_a_version() {
    assert!(path("a.b").send() == vec![1, b'a', b'.', b'b']);
    assert!(Ltree::recv(&path("a.b").send()) == Ok(path("a.b")));
    assert!(failure(Ltree::recv(&[2, b'a'])).1 == "unsupported ltree version number 2");
    assert!(failure(Lquery::recv(&[])).0 == "08P01");
}
