//! User aggregates: their catalog records, `CREATE`, `DROP` and `ALTER
//! AGGREGATE`, and `pg_aggregate`. Each is also a routine of the function
//! catalog, so that signatures, owners, grants, comments and renames work as
//! for functions. `aggregate_call` runs them.
use super::*;
use functions_user::qualified;
use plpgsql::{parse_utility, AggregateDef, AggregateRef, Alteration, Argument, Declared, ObjectCommand,
    Routine, Utility, SUPPORT};
use std::sync::Arc;
use system::deparse::quote;

/// The record tag of an aggregate, and the one layout so far:
/// `[146, 1, schema, 8 support function OIDs, name length, name, statement]`.
pub(super) const TAG: u8 = 146;
const VERSION: u8 = 1;

/// The places of [`SUPPORT`].
pub(super) const SFUNC: usize = 0;
pub(super) const FINAL: usize = 1;
const COMBINE: usize = 2;
const MSFUNC: usize = 3;
const MINV: usize = 4;
const MFINAL: usize = 5;
const SERIAL: usize = 6;

pub(super) struct Aggregate {
    /// The support functions, by place in [`SUPPORT`]. An OID below 16384 is
    /// a built-in one, 0 none.
    pub support: [u32; 8],
    /// The options as written, with user types pinned.
    pub def: AggregateDef,
    statement: String,
}

impl Aggregate {
    /// The transition state's declared type.
    pub fn state(&self) -> Result<&Argument, SqlError> { self.def.stype.as_ref().ok_or_else(functions_user::invalid) }
}

fn definition(message: impl Into<String>) -> SqlError { SqlError::new("42P13", message.into()) }

/// The OID that a signature shows for a declared type.
fn sig(a: &Argument) -> u32 { signature::declared_oid(a.ty, &a.declared) }

fn declared(ty: Type, declared: Declared) -> Argument {
    Argument { name: String::new(), ty, declared, mode: "in".to_string(), default: String::new(), bindings: Vec::new() }
}

/// The built-in value type with this OID, of those the built-in support
/// functions give.
fn builtin_type(oid: u32) -> Option<Type> {
    Some(match oid {
        16 => Type::Bool, 17 => Type::Bytea, 20 => Type::Int8, 21 => Type::Int2, 23 => Type::Int4, 25 => Type::Text,
        700 => Type::Float4, 701 => Type::Float8, 1082 => Type::Date, 1114 => Type::Timestamp,
        1184 => Type::Timestamptz, 1186 => Type::Interval, 1700 => Type::Numeric, 3802 => Type::Jsonb,
        1016 => Type::Int8.array(), 1022 => Type::Float8.array(),
        _ => return None,
    })
}

/// A line of `pg_proc` for a built-in function: name, argument types, result
/// and strictness.
pub(super) fn builtin_line(oid: u32) -> Option<(&'static str, Vec<u32>, u32, bool)> {
    let prefix = format!("{}|", oid);
    let mut f = syscat::metadata::PROCS.lines().chain(syscat::builtin_objects::procs())
        .find(|l| l.starts_with(&prefix))?.split('|').skip(1);
    let name = f.next()?;
    let args = f.next()?.split_whitespace().filter_map(|n| n.parse().ok()).collect();
    let result = f.next()?.parse().ok()?;
    let strict = f.nth(2)? == "t";
    Some((name, args, result, strict))
}

fn is_array(a: &Argument) -> bool {
    a.ty.element().is_some() || matches!(a.declared.poly, 2277 | 5078)
}

/// Whether a parameter declared as `param` takes a value declared as `given`.
fn accepts(param: u32, given: &Argument) -> bool {
    if param == sig(given) || param == 2276 { return true; }
    // A polymorphic value only fits a parameter of its own type.
    if given.declared.poly != 0 { return false; }
    match param {
        2283 | 5077 => true,
        2277 | 5078 => is_array(given),
        2776 | 5079 => !is_array(given),
        25 => given.ty == Type::Varchar,
        _ => false,
    }
}

/// What a support function gives.
struct Support {
    oid: u32,
    result: Argument,
    strict: bool,
}

/// The result of the final function `oid` over a state declared as `state`.
fn final_result(functions: &BTreeMap<u32, Arc<Routine>>, oid: u32, state: &Argument, arguments: &[Argument])
    -> Option<Argument> {
    if oid == 0 { return Some(state.clone()); }
    if oid >= 16384 {
        let f = functions.get(&oid)?;
        let ((_, ty), d) = (f.outputs.first()?, f.results.first()?);
        return Some(declared(*ty, d.clone()));
    }
    let (_, params, result, _) = builtin_line(oid)?;
    if let Some(ty) = builtin_type(result) { return Some(declared(ty, Declared::default())); }
    // A polymorphic result: the state's type, or an argument's.
    let mut all = std::iter::once(state).chain(arguments);
    all.find(|a| sig(a) == result).or_else(|| params.first().filter(|&&p| p == result).map(|_| state)).cloned()
}

/// Take a record of an aggregate from the catalog. Its result type waits for
/// [`link`], as the final function may load later.
pub(super) fn load(objects: &mut functions_user::Catalog, oid: u32, bytes: &[u8]) -> Result<bool, SqlError> {
    let [TAG, rest @ ..] = bytes else { return Ok(false); };
    let [VERSION, a, b, c, d, rest @ ..] = rest else { return Err(functions_user::invalid()); };
    let schema = u32::from_le_bytes([*a, *b, *c, *d]);
    let mut rest = rest;
    let mut support = [0u32; 8];
    for slot in &mut support {
        let [a, b, c, d, more @ ..] = rest else { return Err(functions_user::invalid()); };
        *slot = u32::from_le_bytes([*a, *b, *c, *d]);
        rest = more;
    }
    let [a, b, rest @ ..] = rest else { return Err(functions_user::invalid()); };
    let length = usize::from(u16::from_le_bytes([*a, *b]));
    let (name, statement) = rest.split_at_checked(length).ok_or_else(functions_user::invalid)?;
    let name = String::from_utf8(name.to_vec()).map_err(|_| functions_user::invalid())?;
    let statement = String::from_utf8(statement.to_vec()).map_err(|_| functions_user::invalid())?;
    let def = parsed(&statement)?;
    let f = routine(schema, name, &def);
    objects.functions.insert(oid, Arc::new(f));
    objects.aggregates.insert(oid, Arc::new(Aggregate { support, def, statement }));
    Ok(true)
}

/// The definition in a stored statement.
fn parsed(statement: &str) -> Result<AggregateDef, SqlError> {
    let parsed = parse_utility(statement).map_err(|_| functions_user::invalid())?;
    let Utility::Object(ObjectCommand::CreateAggregate(def)) = parsed else { return Err(functions_user::invalid()); };
    let mut def = *def;
    signature::restore_all(def.args.iter_mut())?;
    signature::restore_all(def.stype.iter_mut())?;
    signature::restore_all(def.mstype.iter_mut())?;
    Ok(def)
}

/// The function catalog's entry for an aggregate, without its result.
fn routine(schema: u32, name: String, def: &AggregateDef) -> Routine {
    Routine { schema, name, args: def.args.clone(), language: "aggregate".to_string(),
        volatility: "immutable".to_string(),
        parallel: def.parallel.as_deref().unwrap_or("unsafe").to_ascii_lowercase(),
        ..Routine::default() }
}

/// Give each aggregate the result type of its final function.
pub(super) fn link(objects: &mut functions_user::Catalog) -> Result<(), SqlError> {
    let mut results = Vec::new();
    for (&oid, a) in &objects.aggregates {
        let result = final_result(&objects.functions, a.support.get(FINAL).copied().unwrap_or(0), a.state()?,
            &a.def.args).ok_or_else(functions_user::invalid)?;
        results.push((oid, result));
    }
    for (oid, result) in results {
        let Some(f) = objects.functions.get_mut(&oid) else { return Err(functions_user::invalid()); };
        let f = Arc::make_mut(f);
        f.outputs = vec![(String::new(), result.ty)];
        f.results = vec![result.declared];
    }
    Ok(())
}

/// Whether a user aggregate of a built-in aggregate's name may take these
/// arguments although the built-in one comes first in the search path.
pub(super) fn builtin_aggregate(name: &str) -> bool {
    matches!(name, "count" | "sum" | "min" | "max" | "avg" | "array_agg" | "string_agg" | "xmlagg" | "every" | "bool_and"
        | "bool_or" | "bit_and" | "bit_or" | "bit_xor" | "json_agg" | "jsonb_agg" | "json_object_agg"
        | "jsonb_object_agg" | "range_agg" | "range_intersect_agg" | "stddev" | "stddev_pop" | "stddev_samp"
        | "variance" | "var_pop" | "var_samp" | "any_value") || crate::json_sql::aggregate(name).is_some()
}

/// Whether a user aggregate of a built-in aggregate's name may take these
/// arguments although the built-in one comes first in the search path.
fn past_builtin(name: &str, args: &[Bound]) -> bool {
    let types = || args.iter().map(|a| a.ty);
    let user = types().any(|t| matches!(t.element().unwrap_or(t), Type::Named(_)));
    match name {
        "sum" | "avg" => user || types().any(|t| !matches!(t, Type::Int2 | Type::Int4 | Type::Int8 | Type::Float4
            | Type::Float8 | Type::Numeric | Type::Interval | Type::Money | Type::Unknown)),
        "min" | "max" => user || types().any(|t| matches!(t, Type::Bool | Type::Uuid | Type::Json | Type::Jsonb)),
        "count" | "array_agg" | "string_agg" | "xmlagg" | "every" | "bool_and" | "bool_or" | "bit_and" | "bit_or"
        | "bit_xor" | "json_agg" | "jsonb_agg" | "json_object_agg" | "jsonb_object_agg" | "range_agg"
        | "range_intersect_agg" | "stddev" | "stddev_pop" | "stddev_samp" | "variance" | "var_pop"
        | "var_samp" | "any_value" => user,
        _ => true,
    }
}

impl Engine {
    /// Whether a call of `name`, which some user aggregate has, means a user
    /// routine rather than a built-in one.
    pub(super) fn takes_aggregate(&self, name: &str, args: &[Bound]) -> bool {
        past_builtin(name, args) && self.objects.functions.values().any(|f| f.name == name
            && call_names::score(self, f, args, &[], false, false).is_some())
    }

    pub(super) fn has_aggregate(&self, name: &str) -> bool {
        if self.objects.aggregates.is_empty() { return false; }
        let name = qualified(name).name;
        self.objects.aggregates.keys().any(|id| self.objects.functions.get(id).map_or(false, |f| f.name == name))
    }

    /// The type of `a` as a stored statement writes it.
    pub(super) fn pinned_text(&self, a: &Argument) -> String {
        if a.declared.poly != 0 { return self.declared_label(a.ty, &a.declared); }
        let suffix = if a.declared.array || a.ty.element().is_some() { "[]" } else { "" };
        match self.type_pin(a.ty, a.declared.domain) {
            Some(pin) => format!("{}{}", pin.write(), suffix),
            // `oid`, `name` and the like, whose values are of another type.
            None if builtin_domains::is(a.declared.domain) =>
                format!("{}{}", builtin_domains::label(a.declared.domain).unwrap_or("text"), suffix),
            None => format!("{}{}", a.ty.element().unwrap_or(a.ty).name(), suffix),
        }
    }

    /// The statement that a record keeps: what was written, but the support
    /// functions, which it keeps by OID.
    fn aggregate_statement(&self, d: &AggregateDef) -> String {
        let args = d.args.iter().map(|a| {
            let mode = if a.mode == "variadic" { "variadic " } else { "" };
            let name = if a.name.is_empty() { String::new() } else { format!("{} ", quote(&a.name)) };
            format!("{}{}{}", mode, name, self.pinned_text(a))
        }).collect::<Vec<_>>().join(", ");
        let mut options = Vec::new();
        if let Some(t) = &d.stype { options.push(format!("stype = {}", self.pinned_text(t))); }
        if let Some(t) = &d.mstype { options.push(format!("mstype = {}", self.pinned_text(t))); }
        let text = |v: &str| format!("'{}'", v.replace('\'', "''"));
        for (name, value) in [("initcond", &d.initcond), ("minitcond", &d.minitcond), ("finalfunc_modify", &d.modify),
            ("mfinalfunc_modify", &d.mmodify), ("parallel", &d.parallel), ("sspace", &d.sspace),
            ("msspace", &d.msspace), ("sortop", &d.sortop)] {
            let Some(v) = value else { continue; };
            options.push(format!("{} = {}", name, text(v)));
        }
        if d.extra { options.push("finalfunc_extra".to_string()); }
        if d.mextra { options.push("mfinalfunc_extra".to_string()); }
        format!("create aggregate a({}) ({})", if args.is_empty() { "*".to_string() } else { args }, options.join(", "))
    }

    /// The function `name` that takes values of these declared types.
    fn support_function(&self, name: &str, given: &[Argument]) -> Result<Support, SqlError> {
        let mut found: Option<(usize, Support)> = None;
        for id in self.candidates(name)? {
            let Some(f) = self.objects.functions.get(&id) else { continue; };
            if f.procedure || f.language == "aggregate" { continue; }
            let params: Vec<_> = f.args.iter().filter(|a| a.mode != "out").collect();
            if params.len() != given.len() { continue; }
            if !params.iter().zip(given).all(|(p, g)| accepts(sig(p), g)) { continue; }
            let exact = params.iter().zip(given).filter(|(p, g)| sig(p) == sig(g)).count();
            if found.as_ref().map_or(false, |(best, _)| *best >= exact) { continue; }
            if f.set { return Err(SqlError::new("42804", format!("function {} returns a set", f.name))); }
            let result = match (f.outputs.as_slice(), f.results.first()) {
                ([(_, ty)], Some(d)) => declared(*ty, d.clone()),
                _ => declared(Type::Named(2249), Declared::default()),
            };
            found = Some((exact, Support { oid: id, result, strict: f.strict }));
        }
        if let Some((_, support)) = found { return Ok(support); }
        let n = qualified(name);
        if n.schema.as_deref().map_or(true, |s| s == "pg_catalog") {
            for line in syscat::metadata::PROCS.lines().chain(syscat::builtin_objects::procs()) {
                let Some(oid) = line.split('|').next().and_then(|v| v.parse::<u32>().ok()) else { continue; };
                if line.split('|').nth(1) != Some(n.name.as_str())
                    || !aggregate_call::is_support(&n.name) && operators::builtin_symbol(&n.name).is_none() { continue; }
                let Some((_, params, result, strict)) = builtin_line(oid) else { continue; };
                if params.len() != given.len() || !params.iter().zip(given).all(|(&p, g)| accepts(p, g)) { continue; }
                let result = match builtin_type(result) {
                    Some(ty) => declared(ty, Declared::default()),
                    None => {
                        // Polymorphic: the type given for a like parameter.
                        let same = params.iter().zip(given).find(|(&p, _)| p == result).map(|(_, g)| g.clone());
                        match same { Some(g) => g, None => continue }
                    }
                };
                return Ok(Support { oid, result, strict });
            }
        }
        Err(SqlError::new("42883", format!("function {}({}) does not exist",
            namespace::display_name(&n), self.argument_labels(given).join(", "))))
    }

    /// The function that takes these types, and its result, for an operator.
    pub(super) fn support_function_of(&self, name: &str, given: &[Argument]) -> Result<(u32, Type), SqlError> {
        let found = self.support_function(name, given)?;
        Ok((found.oid, found.result.ty))
    }

    fn type_label_of(&self, a: &Argument) -> String { self.declared_label(a.ty, &a.declared) }

    /// Find the support functions of a definition whose types are resolved,
    /// and check them as PostgreSQL does.
    fn aggregate_support(&self, d: &AggregateDef) -> Result<([u32; 8], Argument), SqlError> {
        let state = d.stype.as_ref().ok_or_else(|| definition("aggregate stype must be specified"))?;
        let name = |slot: usize| d.support.get(slot).and_then(Option::as_deref);
        let sfunc = name(SFUNC).ok_or_else(|| definition("aggregate sfunc must be specified"))?;
        for poly in [Some(state), d.mstype.as_ref()].iter().flatten() {
            if poly.declared.poly != 0 && !d.args.iter().any(|a| a.declared.poly != 0) {
                return Err(SqlError::new("42P13", "cannot determine transition data type".to_string()).with_detail(
                    format!("A result of type {} requires at least one input of type anyelement, anyarray, \
                        anynonarray, anyenum, anyrange, or anymultirange.", self.type_label_of(poly))));
            }
        }
        let mut support = [0u32; 8];
        let moving: [(usize, &str); 3] = [(MSFUNC, "msfunc"), (MINV, "minvfunc"), (MFINAL, "mfinalfunc")];
        if d.mstype.is_none() {
            for (slot, option) in moving {
                if name(slot).is_some() {
                    return Err(definition(format!("aggregate {} must not be specified without mstype", option)));
                }
            }
        } else {
            for (slot, option) in moving.iter().take(2) {
                if name(*slot).is_none() {
                    return Err(definition(format!("aggregate {} must be specified when mstype is specified", option)));
                }
            }
        }
        // A transition function takes the state and the arguments, and
        // gives the state.
        let transition = |slot: usize, state: &Argument| -> Result<Option<Support>, SqlError> {
            let Some(function) = name(slot) else { return Ok(None); };
            let mut given = vec![state.clone()];
            if slot == COMBINE { given.push(state.clone()); } else { given.extend(d.args.iter().cloned()); }
            let found = self.support_function(function, &given)?;
            if sig(&found.result) != sig(state) {
                return Err(SqlError::new("42804", format!("return type of {} function {} is not {}",
                    if slot == COMBINE { "combine" } else { "transition" },
                    namespace::display_name(&qualified(function)), self.type_label_of(state))));
            }
            Ok(Some(found))
        };
        let first = transition(SFUNC, state)?.ok_or_else(|| definition("aggregate sfunc must be specified"))?;
        if first.strict && d.initcond.is_none() {
            let fits = d.args.first().map_or(false, |a| sig(a) == sig(state)
                || a.ty == Type::Varchar && state.ty == Type::Text);
            if !fits {
                return Err(definition("must not omit initial value when transition function is strict and \
                    transition type is not compatible with input type"));
            }
        }
        if let Some(s) = support.get_mut(SFUNC) { *s = first.oid; }
        let mut put = |slot: usize, found: Option<Support>| if let (Some(s), Some(f)) = (support.get_mut(slot), found) {
            *s = f.oid;
        };
        put(COMBINE, transition(COMBINE, state)?);
        if let Some(mstate) = &d.mstype {
            put(MSFUNC, transition(MSFUNC, mstate)?);
            put(MINV, transition(MINV, mstate)?);
        }
        let finish = |slot: usize, state: &Argument, extra: bool| -> Result<Option<Support>, SqlError> {
            let Some(function) = name(slot) else { return Ok(None); };
            let mut given = vec![state.clone()];
            if extra { given.extend(d.args.iter().cloned()); }
            let found = self.support_function(function, &given)?;
            if extra && found.strict {
                return Err(definition("final function with extra arguments must not be declared STRICT"));
            }
            Ok(Some(found))
        };
        let last = finish(FINAL, state, d.extra)?;
        let result = last.as_ref().map_or_else(|| state.clone(), |f| f.result.clone());
        put(FINAL, last);
        if let Some(mstate) = &d.mstype {
            let moving = finish(MFINAL, mstate, d.mextra)?;
            let moved = moving.as_ref().map_or_else(|| mstate.clone(), |f| f.result.clone());
            if sig(&moved) != sig(&result) {
                return Err(definition(format!("moving-aggregate implementation returns type {}, but plain \
                    implementation returns type {}", self.type_label_of(&moved), self.type_label_of(&result))));
            }
            put(MFINAL, moving);
        }
        for slot in SERIAL..SUPPORT.len() {
            if name(slot).is_some() {
                return Err(definition("serialization functions may be specified only when the aggregate \
                    transition data type is internal"));
            }
        }
        if result.declared.poly != 0 && !d.args.iter().any(|a| a.declared.poly != 0) {
            return Err(definition("cannot determine result data type"));
        }
        Ok((support, result))
    }

    fn save_aggregate(&mut self, id: Option<u32>, f: Routine, a: Aggregate) -> Result<u32, SqlError> {
        let tx = self.batch.get_mut().as_mut().ok_or_else(no_transaction)?;
        let id = match id { Some(n) => n, None => tx.catalog_oid()? };
        let mut bytes = vec![TAG, VERSION];
        bytes.extend_from_slice(&f.schema.to_le_bytes());
        for s in a.support { bytes.extend_from_slice(&s.to_le_bytes()); }
        let length = u16::try_from(f.name.len()).map_err(|_| definition("aggregate name is too long"))?;
        bytes.extend_from_slice(&length.to_le_bytes());
        bytes.extend_from_slice(f.name.as_bytes());
        bytes.extend_from_slice(a.statement.as_bytes());
        tx.catalog_put(id, &bytes)?;
        self.objects.functions.insert(id, Arc::new(f));
        self.objects.aggregates.insert(id, Arc::new(a));
        Ok(id)
    }

    /// Store the aggregate `id` under the name and schema that `f` has now.
    pub(super) fn move_aggregate(&mut self, id: u32, f: Routine) -> Result<(), SqlError> {
        let a = self.objects.aggregates.get(&id).ok_or_else(functions_user::invalid)?;
        let a = Aggregate { support: a.support, def: parsed(&a.statement)?, statement: a.statement.clone() };
        self.save_aggregate(Some(id), f, a)?;
        Ok(())
    }

    pub(super) fn create_aggregate(&mut self, mut d: AggregateDef) -> Result<QueryResult, SqlError> {
        let mut result = QueryResult::command("CREATE AGGREGATE".to_string());
        for name in std::mem::take(&mut d.unknown) {
            result = result.with_notice("WARNING", SqlError::new("42601",
                format!("aggregate attribute \"{}\" not recognized", name)));
        }
        if d.ordered || d.hypothetical {
            return Err(SqlError::new("0A000", "ordered-set aggregates are not supported".to_string()));
        }
        if d.stype.is_none() { return Err(definition("aggregate stype must be specified")); }
        if d.support.first().map_or(true, Option::is_none) { return Err(definition("aggregate sfunc must be specified")); }
        if d.old_style {
            match d.basetype.take() {
                None => return Err(definition("aggregate input type must be specified")),
                Some(Some(t)) => d.args = vec![t],
                Some(None) => d.args = Vec::new(),
            }
        } else if d.basetype.is_some() {
            return Err(definition("basetype is redundant with aggregate input type specification"));
        }
        if d.args.iter().any(|a| !matches!(a.mode.as_str(), "in" | "variadic")) {
            return Err(definition("aggregates cannot have output arguments"));
        }
        if d.args.iter().any(|a| !a.default.is_empty()) {
            return Err(definition("aggregates cannot have default arguments"));
        }
        for (option, value) in [("finalfunc_modify", &mut d.modify), ("mfinalfunc_modify", &mut d.mmodify)] {
            let Some(v) = value else { continue; };
            *v = v.to_ascii_lowercase();
            if !matches!(v.as_str(), "read_only" | "shareable" | "read_write") {
                return Err(SqlError::new("42601",
                    format!("parameter \"{}\" must be READ_ONLY, SHAREABLE, or READ_WRITE", option)));
            }
        }
        if let Some(v) = &mut d.parallel {
            *v = v.to_ascii_lowercase();
            if !matches!(v.as_str(), "safe" | "restricted" | "unsafe") {
                return Err(SqlError::new("42601",
                    "parameter \"parallel\" must be SAFE, RESTRICTED, or UNSAFE".to_string()));
            }
        }
        self.resolve_arguments(&mut d.args, true)?;
        for t in d.stype.iter_mut().chain(d.mstype.iter_mut()) {
            self.resolve_arguments(std::slice::from_mut(t), true)?;
        }
        let n = qualified(&d.name);
        let schema = self.creation_schema(&n)?;
        if schema == temporary::TEMP {
            return Err(SqlError::new("0A000", "temporary aggregates are not supported".to_string()));
        }
        let (support, output) = self.aggregate_support(&d)?;
        for (text, state) in [(&d.initcond, &d.stype), (&d.minitcond, &d.mstype)] {
            if let (Some(text), Some(state)) = (text, state) {
                if state.declared.poly == 0 {
                    self.converted(&Value::Text(text.clone()), Type::Unknown, state.ty)?;
                }
            }
        }
        let mut f = routine(schema, n.name.clone(), &d);
        f.outputs = vec![(String::new(), output.ty)];
        f.results = vec![output.declared];
        let inputs = functions_user::inputs(&f.args);
        let old = self.objects.functions.iter().find(|(_,o)| d.replace && o.schema == f.schema && o.name == f.name
            && functions_user::inputs(&o.args) == inputs).map(|(&oid,_)| oid);
        self.hold_routine(f.schema, &f.name, &inputs, d.replace, old)?;
        let mut id = None;
        for (&oid, other) in &self.objects.functions {
            if other.schema != f.schema || other.name != f.name || functions_user::inputs(&other.args) != inputs {
                continue;
            }
            if !d.replace {
                return Err(SqlError::new("42723",
                    format!("function \"{}\" already exists with same argument types", f.name)));
            }
            if !self.objects.aggregates.contains_key(&oid) {
                let kind = if other.procedure { "procedure" } else { "function" };
                return Err(SqlError::new("42809", "cannot change routine kind".to_string())
                    .with_detail(format!("\"{}\" is a {}.", f.name, kind)));
            }
            if other.outputs != f.outputs || other.results.iter().map(|d| (d.domain, d.poly))
                .ne(f.results.iter().map(|d| (d.domain, d.poly))) {
                let mut e = definition("cannot change return type of existing function");
                e.hint = Some(format!("Use DROP AGGREGATE {} first.",
                    self.signature(&self.reg_name(24, oid), &other.args)));
                return Err(e);
            }
            self.own_aggregate(oid, &f.name)?;
            id = Some(oid);
        }
        let statement = self.aggregate_statement(&d);
        let oid = self.save_aggregate(id, f, Aggregate { support, def: parsed(&statement)?, statement })?;
        if id.is_none() { self.initial_acl(oid, "function", schema, self.uid())?; }
        Ok(result)
    }

    pub(super) fn own_aggregate(&self, id: u32, name: &str) -> Result<(), SqlError> {
        self.require_owner(id, "function", name).map_err(|mut e| {
            e.message = e.message.replacen("function", "aggregate", 1);
            e
        })
    }

    /// The aggregate that a command names, or the error for none.
    pub(super) fn aggregate_for(&self, raw: &str, mut args: Vec<Argument>) -> Result<u32, SqlError> {
        self.resolve_arguments(&mut args, false).map_err(|mut e| {
            if e.code == "42704" { e.message = signature::quoted_type(&e.message); }
            e
        })?;
        let name = namespace::display_name(&qualified(raw));
        match self.find_routine(None, raw, Some(&args))? {
            routine_alter::Found::Routine(id, _) if self.objects.aggregates.contains_key(&id) => Ok(id),
            routine_alter::Found::Routine(..) => Err(SqlError::new("42809",
                format!("function {}({}) is not an aggregate", name, self.argument_labels(&args).join(", ")))),
            routine_alter::Found::Missing(_) => {
                let labels = if args.is_empty() { "*".to_string() } else { self.argument_labels(&args).join(", ") };
                Err(SqlError::new("42883", format!("aggregate {}({}) does not exist", name, labels)))
            }
        }
    }

    pub(super) fn drop_aggregate(&mut self, missing: bool, targets: Vec<AggregateRef>, cascade: bool)
        -> Result<QueryResult, SqlError> {
        let mut result = QueryResult::command("DROP AGGREGATE".to_string());
        let mut ids = Vec::new();
        for (raw, args) in targets {
            let id = match self.aggregate_for(&raw, args.clone()) {
                Ok(id) => id,
                Err(e) if missing && (e.code == "42704" || e.code == "42883") => {
                    let message = if e.code == "42704" {
                        format!("{}, skipping", e.message)
                    } else {
                        let mut args = args;
                        self.resolve_arguments(&mut args, false)?;
                        let labels = args.iter().map(|a| match a.ty {
                            t if a.declared.poly == 0 && !matches!(t.element().unwrap_or(t), Type::Named(_)) =>
                                format!("pg_catalog.{}{}", t.element().unwrap_or(t).internal_name(),
                                    if t.element().is_some() { "[]" } else { "" }),
                            _ => self.type_label_of(a),
                        }).collect::<Vec<_>>().join(",");
                        format!("aggregate {}({}) does not exist, skipping",
                            namespace::display_name(&qualified(&raw)), labels)
                    };
                    result = result.with_notice("NOTICE", SqlError::new("00000", message));
                    continue;
                }
                Err(e) => return Err(e),
            };
            let name = self.objects.functions.get(&id).map(|f| f.name.clone()).unwrap_or_default();
            self.own_aggregate(id, &name)?;
            if !ids.contains(&id) { ids.push(id); }
        }
        let root = match ids.as_slice() { [id] => Some(self.routine_label(*id)), _ => None };
        let gone = sequence::Gone { objects: ids.iter().copied().collect(), column: None };
        let mut found = views::Cascade::default();
        self.drop_dependents(&ids, &gone, cascade, &mut found)?;
        found.finish(cascade, root.as_deref(), &mut result)?;
        for id in ids { self.delete_function(id)?; }
        Ok(result)
    }

    pub(super) fn alter_aggregate(&mut self, target: AggregateRef, action: Alteration)
        -> Result<QueryResult, SqlError> {
        let (raw, args) = target;
        self.aggregate_for(&raw, args.clone())?;
        self.alter_routine(None, &raw, Some(args), action)?;
        Ok(QueryResult::command("ALTER AGGREGATE".to_string()))
    }

    pub(super) fn aggregate_rows(&self, rows: &mut system::Rows) -> Result<(), SqlError> {
        for (&oid, a) in &self.objects.aggregates {
            self.check_cancel()?;
            let support = |slot: usize| system::id(a.support.get(slot).copied().unwrap_or(0));
            let state = |t: &Option<Argument>| system::id(t.as_ref().map_or(0, sig));
            let text = |v: &Option<String>| v.as_ref().map_or(Value::Null, |s| system::text(s));
            let number = |v: &Option<String>| system::num(v.as_ref().and_then(|s| s.parse().ok()).unwrap_or(0));
            let modify = |v: &Option<String>| system::text(match v.as_deref() {
                Some("shareable") => "s", Some("read_write") => "w", _ => "r" });
            let d = &a.def;
            rows.push(&[("aggfnoid", system::id(oid)), ("aggkind", system::text("n")),
                ("aggnumdirectargs", system::num(0)), ("aggtransfn", support(SFUNC)), ("aggfinalfn", support(FINAL)),
                ("aggcombinefn", support(COMBINE)), ("aggserialfn", support(SERIAL)),
                ("aggdeserialfn", support(SERIAL.saturating_add(1))), ("aggmtransfn", support(MSFUNC)),
                ("aggminvtransfn", support(MINV)), ("aggmfinalfn", support(MFINAL)),
                ("aggfinalextra", Value::Bool(d.extra)), ("aggmfinalextra", Value::Bool(d.mextra)),
                ("aggfinalmodify", modify(&d.modify)), ("aggmfinalmodify", modify(&d.mmodify)),
                ("aggsortop", system::id(0)), ("aggtranstype", state(&d.stype)), ("aggtransspace", number(&d.sspace)),
                ("aggmtranstype", state(&d.mstype)), ("aggmtransspace", number(&d.msspace)),
                ("agginitval", text(&d.initcond)), ("aggminitval", text(&d.minitcond))]);
        }
        Ok(())
    }
}
