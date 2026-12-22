//! Choosing a user routine for a call, by position and by parameter name.
use super::*;
use plpgsql::Routine;

/// The parameter name of a `name => value` argument.
pub(super) fn label(e: &sql::Expr) -> Option<&str> {
    match &e.kind {
        ExprKind::Function { name, args, .. } if name == "\0variadic" => label(args.first()?),
        ExprKind::Function { name, .. } => name.strip_prefix("\0named:"),
        _ => None,
    }
}

/// The name of each argument, after the checks that hold for every call.
pub(super) fn names(source: &[sql::Expr]) -> Result<Vec<Option<String>>, SqlError> {
    let mut out: Vec<Option<String>> = Vec::new();
    for e in source {
        let name = label(e).map(str::to_string);
        match &name {
            Some(n) => if out.iter().any(|x| x.as_deref() == Some(n.as_str())) {
                return Err(SqlError::at("42601", format!("argument name \"{}\" used more than once", n), e.position));
            },
            None => if out.iter().any(Option::is_some) {
                return Err(SqlError::at("42601", "positional argument cannot follow named argument".to_string(), e.position));
            },
        }
        out.push(name);
    }
    Ok(out)
}

/// `function f(a => integer) does not exist`.
pub(super) fn no_match(name: &str, source: &[sql::Expr], types: &[String], at: usize) -> SqlError {
    let written: Vec<String> = types.iter().enumerate().map(|(i, t)| match source.get(i).and_then(label) {
        Some(n) => format!("{} => {}", n, t),
        None => t.clone(),
    }).collect();
    let mut e = bind::not_exist_function(name, &[], at);
    e.message = format!("function {}({}) does not exist", name, written.join(", "));
    e
}

/// How a routine takes the arguments of a call.
pub(super) struct Match {
    /// Exact types, preferred types, strings, and not variadic.
    pub rank: (usize, usize, usize, bool),
    /// What each argument converts to, in the order of the parameters.
    pub types: Vec<Type>,
    /// With names: which argument each parameter takes. Empty otherwise.
    pub order: Vec<Option<usize>>,
}

/// How well a routine takes these arguments. A parameter of the argument's
/// own type beats one of a domain over it, and a polymorphic one counts for
/// neither.
pub(super) fn score(db: &Engine, f: &Routine, args: &[Bound], names: &[Option<String>], procedure: bool,
                    explicit: bool) -> Option<Match> {
    let params: Vec<_> = f.args.iter().filter(|a| procedure || a.mode != "out").collect();
    let variadic = params.last().map_or(false, |a| a.mode == "variadic");
    let named = names.iter().any(Option::is_some);
    if explicit && (!variadic || params.len() != args.len()) { return None; }
    // Names reach a variadic parameter only as the array itself.
    if named && variadic && !explicit { return None; }
    if !variadic && args.len() > params.len() { return None; }
    let mut order: Vec<Option<usize>> = Vec::new();
    if named {
        let mut slots = vec![None; params.len()];
        for i in 0..args.len() {
            let k = match names.get(i).and_then(Option::as_deref) {
                Some(n) => params.iter().position(|a| a.name == n)?,
                None => i,
            };
            let slot = slots.get_mut(k)?;
            if slot.is_some() { return None; }
            *slot = Some(i);
        }
        if params.iter().zip(&slots).any(|(a, s)| s.is_none() && a.default.is_empty()) { return None; }
        let used = slots.iter().rposition(Option::is_some).map_or(0, |k| k.saturating_add(1));
        slots.truncate(used);
        order = slots;
    } else if params.iter().skip(args.len()).any(|a| a.default.is_empty()) {
        return None;
    }
    let mut exact = 0usize;
    let mut preferred = 0usize;
    let mut strings = 0usize;
    let mut types = Vec::new();
    let places: Vec<Option<usize>> = if named { order.clone() } else { (0..args.len()).map(Some).collect() };
    let mut polys = Vec::new();
    for (k, place) in places.iter().enumerate() {
        let a = params.get(k).or_else(|| params.last())?;
        if a.declared.poly != 0 {
            let each = a.mode == "variadic" && !explicit;
            let poly = if each { polymorphic::item(a.declared.poly) } else { a.declared.poly };
            if let Some(b) = place.and_then(|i| args.get(i)) { polys.push((types.len(), poly, b.ty)); }
            types.push(Type::Unknown);
            continue;
        }
        let t = if a.mode == "variadic" && !explicit { a.ty.element()? } else { a.ty };
        let Some(b) = place.and_then(|i| args.get(i)) else { types.push(t); continue; };
        if b.ty == t { exact = exact.saturating_add(if a.declared.domain == 0 { 2 } else { 1 }); }
        else if b.ty == Type::Named(2249) && db.has_fields(t) {}
        else if b.ty != Type::Unknown && !bind::implicit_cast(b.ty, t)
            && !db.implicit_user_cast(b.ty, t) { return None; }
        else if b.ty == Type::Unknown {
            if t.is_text() { strings = strings.saturating_add(if t == Type::Text { 2 } else { 1 }); }
        } else if matches!(t, Type::Float8 | Type::Text) { preferred = preferred.saturating_add(1); }
        types.push(t);
    }
    if !polys.is_empty() {
        let given: Vec<(u32, Type)> = polys.iter().map(|p| (p.1, p.2)).collect();
        let solved = polymorphic::solve(&given, &|t| db.is_enum(t))?;
        for (i, poly, _) in polys {
            if let (Some(slot), Some(t)) = (types.get_mut(i), solved.concrete(poly)) { *slot = t; }
        }
    }
    Some(Match { rank: (exact, preferred, strings, !variadic), types, order })
}

impl Engine {
    /// The arguments of a named call in the order of the parameters, with
    /// the defaults of those that are skipped. The order that is returned is
    /// empty if nothing moved.
    pub(super) fn in_order(&self, binder: &mut Binder, f: &Routine, args: Vec<Bound>, order: &[Option<usize>],
                           procedure: bool) -> Result<(Vec<Bound>, Vec<Option<usize>>), SqlError> {
        if order.iter().enumerate().all(|(k, i)| *i == Some(k)) { return Ok((args, Vec::new())); }
        let params = f.args.iter().filter(|a| procedure || a.mode != "out");
        let mut out = Vec::new();
        for (a, place) in params.zip(order) {
            out.push(match place {
                Some(i) => args.get(*i).cloned().ok_or_else(functions_user::invalid)?,
                None => {
                    let ids = if a.bindings.is_empty() { None } else { Some(a.bindings.as_slice()) };
                    let value = self.argument_default(&a.default, ids)?.0;
                    binder.coerce_implicit(value, a.ty)?
                }
            });
        }
        Ok((out, order.to_vec()))
    }
}
