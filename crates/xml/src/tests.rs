use crate::*;

fn content(text: &str) -> bool { parse(text, Mode::Content).is_ok() }
fn document(text: &str) -> bool { parse(text, Mode::Document).is_ok() }

fn nested(n: usize) -> String { format!("{}{}", "<a>".repeat(n), "</a>".repeat(n)) }

#[test]
fn depth_is_limited() {
    assert!(document(&nested(257)));
    assert!(!document(&nested(258)));
    assert!(content(&nested(256)));
    assert!(!content(&nested(257)));
    assert!(!content(&"<a>".repeat(100000)));
}

#[test]
fn unclosed_is_refused() {
    let bad = ["<", "<a", "<a ", "<a b", "<a b=", "<a b=\"", "<a>", "<!--", "<![CDATA[", "<?p", "<!DOCTYPE", "<!DOCTYPE a [",
        "<!DOCTYPE a [<!ENTITY", "<!DOCTYPE a [<!ELEMENT \"", "<?xml", "<?xml version=\"", "&", "&#", "&#x", "&a", "</a>", "]]>"];
    for text in bad {
        assert!(!content(text));
        assert!(!document(text));
    }
}

#[test]
fn every_prefix_ends() {
    let text = "<?xml version=\"1.0\"?><!DOCTYPE é [<!ENTITY € \"x\">]><é b=\"&€;\">€&#x41;<![CDATA[ü]]><!--ß--><?π ß?></é>";
    for (at, _) in text.char_indices() {
        let cut = text.get(..at).unwrap_or("");
        let _ = content(cut);
        assert!(!document(cut));
    }
    assert!(document(text));
}

#[test]
fn huge_attributes() {
    let many: String = (0..20000).map(|i| format!(" a{i}=\"v\"")).collect();
    assert!(document(&format!("<a{many}/>")));
    assert!(!document(&format!("<a{many} a7=\"v\"/>")));
    assert!(document(&format!("<a b=\"{}\"/>", "x".repeat(1000000))));
}

#[test]
fn rules() {
    assert!(content(""));
    assert!(!document(""));
    assert!(content("abc<b/>c<!--d--><?e?>"));
    assert!(!content("<a b=\"1\" b=\"2\"/>"));
    assert!(!content("<a><!-- -- --></a>"));
    assert!(!content("<a>&nbsp;</a>"));
    assert!(content("<!DOCTYPE a [<!ENTITY x \"y\">]><a>&x;</a>"));
    assert!(!content("<!DOCTYPE a><a/><b/>"));
    assert!(!content("<a/><?xml version=\"1.0\"?>"));
    assert!(!content("<a>\u{1}</a>"));
}

#[test]
fn declarations_and_output() {
    assert!(output("<?xml version=\"1.0\" encoding=\"x\"?>\n<a/>") == "<a/>");
    assert!(output("<?xml version=\"1.1\"?><a/>") == "<?xml version=\"1.1\"?><a/>");
    assert!(concat(&["<?xml version=\"1.1\"?><a/>", "<b/>"]) == "<a/><b/>");
    assert!(root("<a/>", Some("1.2"), Standalone::Yes) == "<?xml version=\"1.2\" standalone=\"yes\"?><a/>");
    assert!(name_from_sql("xml:a b", true) == "_x0078_ml_x003A_a_x0020_b");
}

#[test]
fn tree_order() {
    let tree = parse("<a x=\"1\r\n&#10;\"><b>t</b><c/></a>", Mode::Document).ok();
    let shape: Vec<(usize, usize)> = tree.iter().flat_map(|t| t.nodes.iter().map(|n| (n.parent, n.end))).collect();
    assert!(shape == vec![(0, 5), (0, 5), (1, 4), (2, 4), (1, 5)]);
    assert!(tree.is_some_and(|t| t.nodes.get(1).is_some_and(|n| n.attributes.iter().all(|a| a.value == "1 \n"))));
}

fn run(text: &str, path: &str) -> Vec<String> {
    let Ok(tree) = parse(text, Mode::Document) else { return vec!["no tree".to_string()]; };
    match compile(path, &[]).and_then(|p| evaluate(&tree, &p)) {
        Ok(Outcome::Nodes(nodes)) => render(&tree, &nodes, 1 << 20).unwrap_or_default(),
        other => vec![format!("{other:?}")],
    }
}

#[test]
fn paths() {
    let doc = "<r a=\"1\"><b id=\"x\">t&amp;1<c/></b><b id=\"y\">2</b></r>";
    assert!(run(doc, "/r/b/@id") == vec!["x", "y"]);
    assert!(run(doc, "//b[last()]") == vec!["<b id=\"y\">2</b>"]);
    assert!(run(doc, "/r/b[1]") == vec!["<b id=\"x\">t&amp;1<c/></b>"]);
    assert!(run(doc, "//c/..//text()") == vec!["t&amp;1"]);
    assert!(run(doc, "count(//b) * 2") == vec!["Ok(Number(4.0))"]);
    assert!(run(doc, "//b[. > 1 and not(c)]/@id") == vec!["y"]);
    assert!(run("<p:a xmlns:p=\"u\"><p:b/></p:a>", "//*[local-name()='b']") == vec!["<p:b xmlns:p=\"u\"/>"]);
}

#[test]
fn refused() {
    let fail = |text: &str| compile(text, &[]).err();
    assert!(fail("") == Some(XPathError::Empty));
    assert!(fail("//[") == Some(XPathError::Syntax));
    assert!(fail("foo()") == Some(XPathError::UnknownFunction));
    assert!(fail("/a/zz:b") == Some(XPathError::UnknownPrefix));
    assert!(fail("sum(a)").is_some_and(|e| matches!(e, XPathError::Unsupported(_))));
    assert!(fail(&"(".repeat(100)) == Some(XPathError::TooComplex));
    assert!(fail(&"a/".repeat(1000)) == Some(XPathError::TooComplex));
    let deep = format!("<a>{}</a>", "<b/>".repeat(3000));
    assert!(run(&deep, "//*[count(//*[count(//*) > 0]) > 0]") == vec!["Err(TooComplex)"]);
}
