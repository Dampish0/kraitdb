//! Named notation for built-in functions: `f(days => 1)` becomes the
//! positional call that the function takes, with the defaults of the
//! parameters that were left out.
use super::*;

/// The defaults of a function's last parameters, as SQL would write them:
/// a number, `true`, `false` or the text of a string.
fn defaults(name: &str) -> &'static [&'static str] {
    match name {
        "make_interval" => &["0","0","0","0","0","0","0.0"],
        "jsonb_insert" => &["false"],
        "jsonb_set" | "parse_ident" => &["true"],
        "jsonb_set_lax" => &["true","'use_json_null"],
        "jsonb_path_exists" | "jsonb_path_match" | "jsonb_path_query" | "jsonb_path_query_array"
            | "jsonb_path_query_first" => &["'{}","false"],
        "json_populate_record" | "json_populate_recordset" => &["false"],
        _ => &[],
    }
}

/// The line of `syscat::argnames` for the function `oid`: parameter names,
/// modes, the count of defaults and the types of all parameters.
pub(super) fn listed(oid: &str) -> Option<(&'static str,&'static str,usize,&'static str)> {
    let line = syscat::argnames::ARGUMENTS.lines().find(|l| l.split('|').next() == Some(oid))?;
    let mut f = line.split('|').skip(3);
    Some((f.next()?,f.next()?,f.next()?.parse().ok()?,f.next()?))
}

fn constant(text: &str,position: usize) -> sql::Expr {
    let kind = match text {
        "true" | "false" => ExprKind::Bool(text == "true"),
        _ => match text.strip_prefix('\'') {
            Some(string) => ExprKind::String(string.to_string()),
            None => ExprKind::Number(text.to_string()),
        },
    };
    sql::Expr { kind,position,height: 1 }
}

fn value(e: &sql::Expr) -> Option<&sql::Expr> {
    match &e.kind {
        ExprKind::Function { name,args,.. } if name.starts_with("\0named:") => args.first(),
        _ => Some(e),
    }
}

/// The arguments of `name` in the order of its parameters, or `None` if no
/// built-in function of that name has parameters that fit the names.
pub(super) fn positional(name: &str,args: &[sql::Expr],at: usize) -> Result<Option<Vec<sql::Expr>>,SqlError> {
    let names = call_names::names(args)?;
    let written = names.iter().filter(|n| n.is_none()).count();
    for line in syscat::argnames::ARGUMENTS.lines() {
        let mut f = line.split('|').skip(1);
        if f.next() != Some(name) { continue; }
        let (Some(_),Some(all),Some(modes),Some(count)) = (f.next(),f.next(),f.next(),f.next()) else { continue; };
        if modes.contains('v') { continue; }
        let inputs: Vec<&str> = all.split(',').enumerate()
            .filter(|(i,_)| modes.is_empty() || matches!(modes.as_bytes().get(*i),Some(b'i' | b'b')))
            .map(|(_,n)| n).collect();
        let Ok(count) = count.parse::<usize>() else { continue; };
        let required = inputs.len().saturating_sub(count);
        let mut slots: Vec<Option<&sql::Expr>> = vec![None; inputs.len()];
        let mut fits = args.len() <= inputs.len();
        for (i,(arg,label)) in args.iter().zip(&names).enumerate() {
            let k = match label {
                Some(n) => inputs.iter().position(|p| *p == n.as_str()).filter(|&k| k >= written),
                None => Some(i),
            };
            match k.and_then(|k| slots.get_mut(k)) {
                Some(slot) if slot.is_none() => *slot = value(arg),
                _ => fits = false,
            }
        }
        if !fits || slots.iter().take(required).any(Option::is_none) { continue; }
        let used = slots.iter().rposition(Option::is_some).map_or(required,|k| k.saturating_add(1)).max(required);
        let known = defaults(name);
        let skipped = inputs.len().saturating_sub(known.len());
        let mut out = Vec::new();
        for (k,slot) in slots.into_iter().take(used).enumerate() {
            match slot {
                Some(e) => out.push(e.clone()),
                None => match k.checked_sub(skipped).and_then(|i| known.get(i)) {
                    Some(text) => out.push(constant(text,at)),
                    None => return Ok(None),
                },
            }
        }
        return Ok(Some(out));
    }
    Ok(None)
}

/// `e` with its named arguments in parameter order, if it is a call of a
/// built-in function that takes them.
pub(super) fn rewritten(db: Option<&Engine>,e: &sql::Expr) -> Result<Option<sql::Expr>,SqlError> {
    let ExprKind::Function { name,args,star: false,distinct,builtin } = &e.kind else { return Ok(None); };
    if name.contains('\0') || !args.iter().any(|a| call_names::label(a).is_some()) { return Ok(None); }
    if !*builtin && db.map_or(false,|db| db.has_user_function(name)) { return Ok(None); }
    let Some(args) = positional(name,args,e.position)? else { return Ok(None); };
    Ok(Some(sql::Expr { kind: ExprKind::Function { name: name.clone(),args,star: false,distinct: *distinct,
        builtin: *builtin },position: e.position,height: e.height }))
}
