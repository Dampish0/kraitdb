//! The SQL text of a stored SQL/JSON expression, spelled as PostgreSQL prints
//! it. Aggregates and JSON_TABLE have no stored form to print here.
use super::*;
use json_sql::Words;
use sql::ExprKind;

fn behavior(word: &str) -> &'static str {
    match word {
        "error" => "ERROR", "true" => "TRUE", "false" => "FALSE", "unknown" => "UNKNOWN",
        "emptyarray" => "EMPTY ARRAY", "emptyobject" => "EMPTY OBJECT", "default" => "DEFAULT", _ => "NULL",
    }
}

fn path(db: &Engine, e: &sql::Expr) -> Option<String> {
    if let ExprKind::String(s) = &e.kind {
        let shown = json::JsonPath::parse(s).ok()?.to_string();
        return Some(format!("'{}'", shown.replace('\'', "''")));
    }
    system::expression(db, e)
}

fn list(db: &Engine, args: &[&sql::Expr]) -> Option<Vec<String>> {
    args.iter().map(|e| system::expression(db, e)).collect()
}

pub(crate) fn expression(db: &Engine, name: &str, args: &[sql::Expr]) -> Option<String> {
    let words = Words::read(name)?;
    let mut args = args.iter();
    let returning = if words.has("returning") {
        let ExprKind::Cast { type_name, .. } = &args.next()?.kind else { return None; };
        let (ty, modifier, domain) = db.expression_type(type_name).ok()?;
        Some(match modifier.filter(|_| matches!(ty, Type::Varchar | Type::Bpchar)) {
            _ if domain != 0 => match crate::stored_types::pin_of(&type_name.name) {
                Some(pin) => format!("{}{}",db.reg_name(2206,pin.oid),if type_name.name.ends_with("[]") { "[]" } else { "" }),
                None => type_name.name.clone(),
            },
            Some(n) => format!("{}({})", db.type_name(ty), n),
            None => db.type_name(ty),
        })
    } else { None };
    let rest: Vec<&sql::Expr> = args.collect();
    let suffix = |default: &str| format!(" RETURNING {}", returning.as_deref().unwrap_or(default));
    Some(match words.form() {
        "object" => {
            let mut pairs = Vec::new();
            for pair in rest.chunks(2) {
                let [key, value] = pair else { return None; };
                pairs.push(format!("{} : {}", system::expression(db, key)?, system::expression(db, value)?));
            }
            let mut s = pairs.join(", ");
            if words.has("absent") { s.push_str(" ABSENT ON NULL"); }
            if words.has("unique") { s.push_str(" WITH UNIQUE KEYS"); }
            format!("JSON_OBJECT({}{})", s, suffix("json"))
        }
        "array" => format!("JSON_ARRAY({}{}{})", list(db, &rest)?.join(", "),
            if words.has("null") { " NULL ON NULL" } else { "" }, suffix("json")),
        "format" => format!("{} FORMAT JSON", system::expression(db, rest.first()?)?),
        "parse" => format!("JSON({}{})", system::expression(db, rest.first()?)?,
            if words.has("unique") { " WITH UNIQUE KEYS" } else { "" }),
        "scalar" => format!("JSON_SCALAR({})", system::expression(db, rest.first()?)?),
        "serialize" => format!("JSON_SERIALIZE({}{})", system::expression(db, rest.first()?)?, suffix("text")),
        "is" => {
            let mut s = format!("({} IS JSON", system::expression(db, rest.first()?)?);
            if let Some(ty) = words.get("type") { s.push(' '); s.push_str(&ty.to_ascii_uppercase()); }
            if words.has("unique") { s.push_str(" WITH UNIQUE KEYS"); }
            s.push(')');
            s
        }
        form @ ("exists" | "value" | "query") => {
            let used = words.number("vars").unwrap_or(0).checked_mul(2)?.checked_add(2)?;
            let mut s = format!("JSON_{}({}, {}", form.to_ascii_uppercase(), system::expression(db, rest.first()?)?, path(db, rest.get(1)?)?);
            let mut passing = Vec::new();
            for pair in rest.get(2..used)?.chunks(2) {
                let [name, value] = pair else { return None; };
                let ExprKind::String(name) = &name.kind else { return None; };
                passing.push(format!("{} AS {}", system::expression(db, value)?, system::quote(name)));
            }
            if !passing.is_empty() { s.push_str(&format!(" PASSING {}", passing.join(", "))); }
            if form != "exists" { s.push_str(&suffix(if form == "value" { "text" } else { "jsonb" })); }
            if form == "query" {
                s.push_str(match words.get("wrap") {
                    Some("cond") => " WITH CONDITIONAL WRAPPER",
                    Some(_) => " WITH UNCONDITIONAL WRAPPER",
                    None => " WITHOUT WRAPPER",
                });
                s.push_str(if words.has("quotes=omit") { " OMIT QUOTES" } else { " KEEP QUOTES" });
            }
            let mut defaults = rest.get(used..)?.iter();
            for (key, clause) in [("empty", "EMPTY"), ("error", "ERROR")] {
                let Some(word) = words.get(key) else { continue; };
                s.push(' ');
                s.push_str(behavior(word));
                if word == "default" { s.push(' '); s.push_str(&system::expression(db, defaults.next()?)?); }
                s.push_str(" ON ");
                s.push_str(clause);
            }
            s.push(')');
            s
        }
        _ => return None,
    })
}
