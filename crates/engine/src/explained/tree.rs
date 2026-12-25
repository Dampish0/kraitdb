//! JSON, XML and YAML plans. A plan says what it does in lines of text; these
//! formats carry the same lines as named fields, in PostgreSQL's order.
use sql::PlanFormat;

pub type Fields = Vec<(String, Item)>;

pub enum Item {
    Text(String),
    /// A number or a Boolean.
    Raw(String),
    List(Vec<String>),
    Group(Fields),
    /// Groups that XML calls by this name.
    Groups(&'static str, Vec<Fields>),
}

pub fn raw(name: &str, value: String) -> (String, Item) { (name.to_string(), Item::Raw(value)) }
fn text(name: &str, value: &str) -> (String, Item) { (name.to_string(), Item::Text(value.to_string())) }

/// A plan reports no trigger times, so the list is empty.
pub fn triggers() -> (String, Item) { ("Triggers".to_string(), Item::Groups("Trigger", Vec::new())) }

/// The lines as a tree. `actual` belongs to the top node.
pub fn plan(lines: &[String], actual: Fields) -> (String, Item) {
    let mut at = 0;
    ("Plan".to_string(), Item::Group(node(lines, &mut at, None, actual)))
}

/// A node's depth and label, or `None` for a line about the node above it.
fn label(line: &str) -> Option<(usize, &str)> {
    let rest = line.trim_start_matches(' ');
    let indent = line.len().saturating_sub(rest.len());
    match rest.strip_prefix("->  ") {
        Some(label) => Some((indent.saturating_add(4), label)),
        None if indent == 0 => Some((0, rest)),
        None => None,
    }
}

/// The node at `at` with everything below it; leaves `at` after them.
fn node(lines: &[String], at: &mut usize, relation: Option<&str>, actual: Fields) -> Fields {
    let Some((depth, name)) = lines.get(*at).and_then(|line| label(line)) else { return Vec::new(); };
    *at = at.saturating_add(1);
    // An arm of a set operation says on its own line what it returned.
    let (name, rows) = match name.split_once(" (actual rows=") {
        Some((name, rest)) => (name, rest.split(' ').next()),
        None => (name, None),
    };
    let (mut fields, joins) = head(name, relation);
    fields.extend(actual);
    if let Some(rows) = rows {
        fields.push(raw("Actual Rows", rows.to_string()));
        fields.push(raw("Actual Loops", "1".to_string()));
    }
    let mut plans = Vec::new();
    while let Some(line) = lines.get(*at) {
        match label(line) {
            Some((inner, _)) if inner > depth => {
                let relation = if name == "Append" { "Member" } else if joins && !plans.is_empty() { "Inner" } else { "Outer" };
                plans.push(node(lines, at, Some(relation), Vec::new()));
            }
            Some(_) => break,
            None => {
                fields.extend(detail(line.trim_start_matches(' ')));
                *at = at.saturating_add(1);
            }
        }
    }
    if name == "Append" { fields.push(raw("Subplans Removed", "0".to_string())); }
    if !plans.is_empty() { fields.push(("Plans".to_string(), Item::Groups("Plan", plans))); }
    fields
}

/// The fields that a node's label stands for, and whether it joins its plans.
fn head(label: &str, relation: Option<&str>) -> (Fields, bool) {
    let (what, target) = match label.split_once(" on ") {
        Some((what, target)) => (what, Some(target)),
        None => (label, None),
    };
    let mut fields = Vec::new();
    let mut scan = Vec::new();
    let mut join = None;
    match what {
        "Insert" | "Update" | "Delete" | "Merge" => {
            fields.push(text("Node Type", "ModifyTable"));
            fields.push(text("Operation", what));
        }
        "Aggregate" | "HashAggregate" => {
            fields.push(text("Node Type", "Aggregate"));
            fields.push(text("Strategy", if what == "Aggregate" { "Plain" } else { "Hashed" }));
            fields.push(text("Partial Mode", "Simple"));
        }
        _ if what.starts_with("HashSetOp ") => {
            fields.push(text("Node Type", "SetOp"));
            fields.push(text("Strategy", "Hashed"));
            fields.push(text("Command", what.trim_start_matches("HashSetOp ")));
        }
        _ => {
            if let Some((kind, index)) = what.split_once(" using ") {
                let backward = kind.ends_with(" Backward");
                fields.push(text("Node Type", "Index Scan"));
                scan.push(text("Scan Direction", if backward { "Backward" } else { "Forward" }));
                scan.push(text("Index Name", index));
            } else if let Some(kind) = what.strip_prefix("Nested Loop") {
                fields.push(text("Node Type", "Nested Loop"));
                join = Some(kind.trim_start_matches(' ').strip_suffix(" Join").unwrap_or("Inner"));
            } else { fields.push(text("Node Type", what)); }
        }
    }
    if let Some(relation) = relation { fields.push(text("Parent Relationship", relation)); }
    fields.push(raw("Parallel Aware", "false".to_string()));
    fields.push(raw("Async Capable", "false".to_string()));
    fields.extend(scan);
    match target {
        Some(index) if what == "Bitmap Index Scan" => fields.push(text("Index Name", index)),
        Some(target) if what == "Values Scan" => fields.push(text("Alias", target.trim_matches('"'))),
        Some(target) => fields.extend(named(target)),
        None => {}
    }
    if let Some(kind) = join {
        fields.push(text("Join Type", kind));
        fields.push(raw("Inner Unique", "false".to_string()));
    }
    (fields, join.is_some())
}

/// `t` or `t alias`.
fn named(target: &str) -> Fields {
    let (name, alias) = target.split_once(' ').unwrap_or((target, target));
    vec![text("Relation Name", name), text("Alias", alias)]
}

/// A line under a node: `Filter: ...`, or a further table that a change writes.
fn detail(line: &str) -> Fields {
    let Some((name, value)) = line.split_once(": ") else {
        return match line.split_once(" on ") {
            Some((_, target)) => vec![("Target Tables".to_string(), Item::Groups("Target-Table", vec![named(target)]))],
            None => Vec::new(),
        };
    };
    if matches!(name, "Sort Key" | "Conflict Arbiter Indexes") { return vec![(name.to_string(), Item::List(parts(value)))]; }
    vec![text(name, value)]
}

/// Splits at the commas outside quotes and parentheses.
fn parts(list: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut part = String::new();
    let mut open = 0usize;
    let mut quoted = None;
    for c in list.chars() {
        match (quoted, c) {
            (Some(q), _) => if c == q { quoted = None; },
            (None, '\'' | '"') => quoted = Some(c),
            (None, '(' | '[') => open = open.saturating_add(1),
            (None, ')' | ']') => open = open.saturating_sub(1),
            (None, ',') if open == 0 => {
                parts.push(part.trim().to_string());
                part.clear();
                continue;
            }
            _ => {}
        }
        part.push(c);
    }
    parts.push(part.trim().to_string());
    parts
}

pub fn print(format: PlanFormat, mut fields: Fields) -> String {
    merge_targets(&mut fields);
    let mut out = String::new();
    match format {
        PlanFormat::Xml => {
            out.push_str("<explain xmlns=\"http://www.postgresql.org/2009/explain\">\n  <Query>");
            xml(&mut out, &fields, 2);
            out.push_str("\n  </Query>\n</explain>");
        }
        PlanFormat::Yaml => {
            out.push_str("- ");
            yaml(&mut out, &fields, 1);
        }
        PlanFormat::Json | PlanFormat::Text => {
            out.push_str("[\n  {");
            json(&mut out, &fields, 2);
            out.push_str("\n  }\n]");
        }
    }
    out
}

/// Each written partition is a line of its own but an entry of one list.
fn merge_targets(fields: &mut Fields) {
    let mut kept: Fields = Vec::new();
    for (name, mut item) in std::mem::take(fields) {
        match &mut item {
            Item::Group(inner) => merge_targets(inner),
            Item::Groups(_, groups) => for g in groups.iter_mut() { merge_targets(g); },
            _ => {}
        }
        if let (Some((last, Item::Groups(_, all))), Item::Groups(_, more)) = (kept.last_mut(), &mut item) {
            if *last == name { all.append(more); continue; }
        }
        kept.push((name, item));
    }
    *fields = kept;
}

fn line(out: &mut String, depth: usize) {
    out.push('\n');
    for _ in 0..depth { out.push_str("  "); }
}

fn json(out: &mut String, fields: &Fields, depth: usize) {
    for (n, (name, item)) in fields.iter().enumerate() {
        if n > 0 { out.push(','); }
        line(out, depth);
        json::quote(out, name);
        out.push_str(": ");
        match item {
            Item::Text(s) => json::quote(out, s),
            Item::Raw(s) => out.push_str(s),
            Item::List(all) => {
                out.push('[');
                for (n, s) in all.iter().enumerate() {
                    if n > 0 { out.push_str(", "); }
                    json::quote(out, s);
                }
                out.push(']');
            }
            Item::Group(inner) => {
                out.push('{');
                json(out, inner, depth.saturating_add(1));
                line(out, depth);
                out.push('}');
            }
            Item::Groups(_, all) => {
                out.push('[');
                for (n, inner) in all.iter().enumerate() {
                    if n > 0 { out.push(','); }
                    line(out, depth.saturating_add(1));
                    out.push('{');
                    json(out, inner, depth.saturating_add(2));
                    line(out, depth.saturating_add(1));
                    out.push('}');
                }
                line(out, depth);
                out.push(']');
            }
        }
    }
}

/// The first field continues the line it is on, after a list's dash.
fn yaml(out: &mut String, fields: &Fields, depth: usize) {
    for (n, (name, item)) in fields.iter().enumerate() {
        if n > 0 { line(out, depth); }
        out.push_str(name);
        out.push_str(": ");
        let inner_depth = depth.saturating_add(1);
        match item {
            Item::Text(s) => json::quote(out, s),
            Item::Raw(s) => out.push_str(s),
            Item::List(all) => for s in all {
                line(out, inner_depth);
                out.push_str("- ");
                json::quote(out, s);
            },
            Item::Group(inner) => {
                line(out, inner_depth);
                yaml(out, inner, inner_depth);
            }
            Item::Groups(_, all) => for inner in all {
                line(out, inner_depth);
                out.push_str("- ");
                yaml(out, inner, inner_depth.saturating_add(1));
            },
        }
    }
}

fn escaped(out: &mut String, s: &str) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\r' => out.push_str("&#x0d;"),
            _ => out.push(c),
        }
    }
}

fn xml(out: &mut String, fields: &Fields, depth: usize) {
    for (name, item) in fields {
        let tag = name.replace(' ', "-");
        line(out, depth);
        out.push_str(&format!("<{}>", tag));
        match item {
            Item::Text(s) | Item::Raw(s) => escaped(out, s),
            Item::List(all) => {
                for s in all {
                    line(out, depth.saturating_add(1));
                    out.push_str("<Item>");
                    escaped(out, s);
                    out.push_str("</Item>");
                }
                line(out, depth);
            }
            Item::Group(inner) => {
                xml(out, inner, depth.saturating_add(1));
                line(out, depth);
            }
            Item::Groups(each, all) => {
                for inner in all {
                    line(out, depth.saturating_add(1));
                    out.push_str(&format!("<{}>", each));
                    xml(out, inner, depth.saturating_add(2));
                    line(out, depth.saturating_add(1));
                    out.push_str(&format!("</{}>", each));
                }
                line(out, depth);
            }
        }
        out.push_str(&format!("</{}>", tag));
    }
}
