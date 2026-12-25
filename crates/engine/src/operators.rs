//! User operators: their catalog records, `CREATE`, `DROP` and `ALTER
//! OPERATOR`, and `pg_operator`. `operator_call` binds them in expressions.
use super::*;
use functions_user::qualified;
use plpgsql::{parse_utility, Argument, Declared, ObjectCommand, OperatorChange, OperatorDef, OperatorRef, Utility};
use std::sync::Arc;
use system::deparse::quote;

/// The record tag of an operator, and the one layout so far:
/// `[147, 1, schema, function OID, name length, name, statement]`. A function
/// OID below 16384 is a built-in one.
pub(super) const TAG: u8 = 147;
const VERSION: u8 = 1;

pub(super) struct Operator {
    pub schema: u32,
    pub name: String,
    pub function: u32,
    /// The options as written, with user types pinned. A prefix operator has
    /// no left argument.
    pub def: OperatorDef,
    /// What the function gives, known once it's loaded.
    pub result: Type,
    statement: String,
}

fn definition(message: impl Into<String>) -> SqlError { SqlError::new("42P13", message.into()) }

/// The OID that a signature shows for an argument, 0 for none.
pub(super) fn sig(a: &Option<Argument>) -> u32 {
    a.as_ref().map_or(0, |a| signature::declared_oid(a.ty, &a.declared))
}

/// The built-in functions behind prefix operators: name, operator and argument.
pub(super) const PREFIX: [(&str, &str, Type); 29] = [
    ("int2um", "-", Type::Int2), ("int4um", "-", Type::Int4), ("int8um", "-", Type::Int8),
    ("float4um", "-", Type::Float4), ("float8um", "-", Type::Float8), ("numeric_uminus", "-", Type::Numeric),
    ("interval_um", "-", Type::Interval),
    ("int2up", "+", Type::Int2), ("int4up", "+", Type::Int4), ("int8up", "+", Type::Int8),
    ("float4up", "+", Type::Float4), ("float8up", "+", Type::Float8), ("numeric_uplus", "+", Type::Numeric),
    ("int2abs", "@", Type::Int2), ("int4abs", "@", Type::Int4), ("int8abs", "@", Type::Int8),
    ("float4abs", "@", Type::Float4), ("float8abs", "@", Type::Float8), ("numeric_abs", "@", Type::Numeric),
    ("int2not", "~", Type::Int2), ("int4not", "~", Type::Int4), ("int8not", "~", Type::Int8),
    ("bitnot", "~", Type::Bit), ("inetnot", "~", Type::Inet), ("macaddr_not", "~", Type::Macaddr),
    ("macaddr8_not", "~", Type::Macaddr8),
    ("dsqrt", "|/", Type::Float8), ("dcbrt", "||/", Type::Float8), ("tsquery_not", "!!", Type::TsQuery)
];

pub(super) fn unary_op(symbol: &str) -> sql::UnaryOp {
    match symbol {
        "-" => sql::UnaryOp::Minus,
        "+" => sql::UnaryOp::Plus,
        other => sql::UnaryOp::Other(other.to_string()),
    }
}

/// The operator that means what a built-in function computes, and whether it
/// takes one argument.
pub(super) fn builtin_symbol(name: &str) -> Option<(&'static str, bool)> {
    let binary = |s| Some((s, false));
    if let Some(&(_, symbol, _)) = PREFIX.iter().find(|p| p.0 == name) { return Some((symbol, true)); }
    match name {
        "textcat" | "byteacat" | "jsonb_concat" | "array_cat" | "array_append" | "array_prepend" => return binary("||"),
        "booleq" => return binary("="),
        _ => {}
    }
    let (kind, what) = ["int2", "int4", "int8", "float4", "float8", "numeric_", "interval_", "text", "bool", "date_",
        "timestamp_", "timestamptz_", "uuid_", "enum_", "record_", "array_", "bytea", "jsonb_", "int24", "int42",
        "int48", "int84"].iter().filter_map(|p| name.strip_prefix(p).map(|rest| (*p, rest)))
        .find(|(_, rest)| matches!(*rest, "pl" | "add" | "mi" | "sub" | "mul" | "div" | "mod" | "eq" | "ne" | "lt"
            | "le" | "gt" | "ge"))?;
    let _ = kind;
    binary(match what {
        "pl" | "add" => "+", "mi" | "sub" => "-", "mul" => "*", "div" => "/", "mod" => "%", "eq" => "=",
        "ne" => "<>", "lt" => "<", "le" => "<=", "gt" => ">", _ => ">=",
    })
}

/// Take a record of an operator from the catalog. Its result type waits for
/// [`link`], as the function may load later.
pub(super) fn load(objects: &mut functions_user::Catalog, oid: u32, bytes: &[u8]) -> Result<bool, SqlError> {
    let [TAG, rest @ ..] = bytes else { return Ok(false); };
    let [VERSION, a, b, c, d, e, f, g, h, i, j, rest @ ..] = rest else { return Err(functions_user::invalid()); };
    let schema = u32::from_le_bytes([*a, *b, *c, *d]);
    let function = u32::from_le_bytes([*e, *f, *g, *h]);
    let (name, statement) = rest.split_at_checked(usize::from(u16::from_le_bytes([*i, *j])))
        .ok_or_else(functions_user::invalid)?;
    let name = String::from_utf8(name.to_vec()).map_err(|_| functions_user::invalid())?;
    let statement = String::from_utf8(statement.to_vec()).map_err(|_| functions_user::invalid())?;
    let def = parsed(&statement)?;
    objects.operators.insert(oid, Arc::new(Operator { schema, name, function, def, result: Type::Unknown, statement }));
    Ok(true)
}

fn parsed(statement: &str) -> Result<OperatorDef, SqlError> {
    let parsed = parse_utility(statement).map_err(|_| functions_user::invalid())?;
    let Utility::Object(ObjectCommand::CreateOperator(def)) = parsed else { return Err(functions_user::invalid()); };
    let mut def = *def;
    signature::restore_all(def.left.iter_mut())?;
    signature::restore_all(def.right.iter_mut())?;
    Ok(def)
}

/// Give each operator the result type of its function.
pub(super) fn link(objects: &mut functions_user::Catalog) -> Result<(), SqlError> {
    let mut results = Vec::new();
    for (&oid, o) in &objects.operators {
        let result = if o.function >= 16384 {
            objects.functions.get(&o.function).and_then(|f| f.outputs.first()).map(|(_, t)| *t)
        } else {
            builtin_result(o.function, &o.def)
        };
        results.push((oid, result.unwrap_or(Type::Unknown)));
    }
    for (oid, result) in results {
        if let Some(o) = objects.operators.get_mut(&oid).and_then(Arc::get_mut) { o.result = result; }
    }
    Ok(())
}

fn builtin_result(function: u32, def: &OperatorDef) -> Option<Type> {
    let (name, ..) = aggregates::builtin_line(function)?;
    // Each prefix operator gives the type it takes.
    if let Some(&(.., ty)) = PREFIX.iter().find(|p| p.0 == name) { return Some(ty); }
    let (symbol, _) = builtin_symbol(name)?;
    if matches!(symbol, "=" | "<>" | "<" | "<=" | ">" | ">=") { return Some(Type::Bool); }
    def.left.as_ref().or(def.right.as_ref()).map(|a| a.ty)
}

impl Engine {
    /// How `pg_get_*` and dependency reports name an operator.
    pub(super) fn operator_label(&self, id: u32) -> String {
        let Some(o) = self.objects.operators.get(&id) else { return String::new(); };
        let ty = |a: &Option<Argument>| a.as_ref().map_or_else(|| "NONE".to_string(),
            |a| self.declared_label(a.ty, &a.declared));
        format!("operator {}({},{})", self.operator_shown(o), ty(&o.def.left), ty(&o.def.right))
    }

    /// The name with its schema, unless the search path finds it.
    pub(super) fn operator_shown(&self, o: &Operator) -> String {
        if self.path_ids(true).contains(&o.schema) { o.name.clone() }
        else { format!("{}.{}", quote(self.space_name(o.schema)), o.name) }
    }

    /// The operators of this name and arity that a statement can mean, the
    /// first of equal signatures by the search path.
    pub(super) fn visible_operators(&self, symbol: &str, binary: bool) -> Result<Vec<u32>, SqlError> {
        let (schema, name) = match symbol.rsplit_once('.') { Some((s, n)) => (Some(s), n), None => (None, symbol) };
        if !self.objects.operators.values().any(|o| o.name == name) { return Ok(Vec::new()); }
        let path = match schema {
            Some(s) => vec![self.required_schema(s)?],
            None => self.path_ids(true),
        };
        let mut seen = Vec::new();
        let mut ids = Vec::new();
        for space in path {
            for (&oid, o) in &self.objects.operators {
                if o.schema != space || o.name != name || o.def.left.is_some() != binary { continue; }
                let types = (sig(&o.def.left), sig(&o.def.right));
                if !seen.contains(&types) { seen.push(types); ids.push(oid); }
            }
        }
        Ok(ids)
    }

    /// The operator that a command names, or the error for none.
    pub(super) fn operator_for(&self, target: OperatorRef) -> Result<u32, SqlError> {
        let (raw, left, right) = target;
        let mut types = [left, right];
        for t in types.iter_mut().flatten() {
            self.resolve_arguments(std::slice::from_mut(t), false).map_err(|mut e| {
                if e.code == "42704" { e.message = signature::quoted_type(&e.message); }
                e
            })?;
        }
        let [left, right] = types;
        let n = qualified(&raw);
        let path = match &n.schema {
            Some(s) => vec![self.required_schema(s)?],
            None => self.path_ids(true),
        };
        for space in path {
            let found = self.objects.operators.iter().find(|(_, o)| o.schema == space && o.name == n.name
                && sig(&o.def.left) == sig(&left) && sig(&o.def.right) == sig(&right));
            if let Some((&oid, _)) = found { return Ok(oid); }
        }
        let label = |a: &Option<Argument>| a.as_ref().map(|a| self.declared_label(a.ty, &a.declared));
        let name = namespace::display_name(&n);
        Err(SqlError::new("42883", match (label(&left), label(&right)) {
            (Some(l), Some(r)) => format!("operator does not exist: {} {} {}", l, name, r),
            (Some(l), None) => format!("operator does not exist: {} {}", l, name),
            (None, r) => format!("operator does not exist: {} {}", name, r.unwrap_or_default()),
        }))
    }

    /// The statement that a record keeps: what was written but the function,
    /// which it keeps by OID, with the types pinned.
    fn operator_statement(&self, d: &OperatorDef) -> String {
        let mut options = Vec::new();
        if let Some(t) = &d.left { options.push(format!("leftarg = {}", self.pinned_text(t))); }
        if let Some(t) = &d.right { options.push(format!("rightarg = {}", self.pinned_text(t))); }
        let operator = |v: &str| {
            let n = qualified(v);
            match n.schema {
                Some(s) => format!("operator(\"{}\".{})", s.replace('"', "\"\""), n.name),
                None => format!("operator({})", n.name),
            }
        };
        if let Some(v) = &d.commutator { options.push(format!("commutator = {}", operator(v))); }
        if let Some(v) = &d.negator { options.push(format!("negator = {}", operator(v))); }
        for (option, value) in [("restrict", &d.restrict), ("join", &d.join)] {
            let Some(v) = value.as_ref().filter(|v| !v.is_empty()) else { continue; };
            options.push(format!("{} = {}", option, quote(&qualified(v).name)));
        }
        if d.hashes { options.push("hashes".to_string()); }
        if d.merges { options.push("merges".to_string()); }
        format!("create operator + ({})", options.join(", "))
    }

    fn save_operator(&mut self, id: Option<u32>, mut o: Operator) -> Result<u32, SqlError> {
        o.statement = self.operator_statement(&o.def);
        let tx = self.batch.get_mut().as_mut().ok_or_else(no_transaction)?;
        let id = match id { Some(n) => n, None => tx.catalog_oid()? };
        let mut bytes = vec![TAG, VERSION];
        bytes.extend_from_slice(&o.schema.to_le_bytes());
        bytes.extend_from_slice(&o.function.to_le_bytes());
        let length = u16::try_from(o.name.len()).map_err(|_| definition("operator name is too long"))?;
        bytes.extend_from_slice(&length.to_le_bytes());
        bytes.extend_from_slice(o.name.as_bytes());
        bytes.extend_from_slice(o.statement.as_bytes());
        tx.catalog_put(id, &bytes)?;
        self.objects.operators.insert(id, Arc::new(o));
        Ok(id)
    }

    /// A copy of the operator `id` to change and save.
    fn operator_copy(&self, id: u32) -> Result<Operator, SqlError> {
        let o = self.objects.operators.get(&id).ok_or_else(functions_user::invalid)?;
        Ok(Operator { schema: o.schema, name: o.name.clone(), function: o.function, def: parsed(&o.statement)?,
            result: o.result, statement: o.statement.clone() })
    }

    /// Check the options that depend on the shape of the operator, and give
    /// those that name an operator its schema.
    fn check_operator(&self, d: &mut OperatorDef, schema: u32, result: Type) -> Result<(), SqlError> {
        let binary = d.left.is_some();
        let boolean = result == Type::Bool;
        for (given, only_binary, only_boolean, what) in [
            (d.commutator.is_some(), true, false, "have commutators"),
            (d.join.as_ref().map_or(false, |v| !v.is_empty()), true, true, "have join selectivity"),
            (d.merges, true, true, "merge join"),
            (d.hashes, true, true, "hash"),
            (d.negator.is_some(), false, true, "have negators"),
            (d.restrict.as_ref().map_or(false, |v| !v.is_empty()), false, true, "have restriction selectivity"),
        ] {
            if given && only_binary && !binary {
                return Err(definition(format!("only binary operators can {}", what)));
            }
            if given && only_boolean && !boolean {
                return Err(definition(format!("only boolean operators can {}", what)));
            }
        }
        for other in [&mut d.commutator, &mut d.negator].into_iter().flatten() {
            let n = qualified(other);
            if n.schema.is_none() { *other = format!("{}\0{}", self.space_name(schema), n.name); }
        }
        Ok(())
    }

    pub(super) fn create_operator(&mut self, mut d: OperatorDef) -> Result<QueryResult, SqlError> {
        let mut result = QueryResult::command("CREATE OPERATOR".to_string());
        for name in std::mem::take(&mut d.unknown) {
            result = result.with_notice("WARNING", SqlError::new("42601",
                format!("operator attribute \"{}\" not recognized", name)));
        }
        let function = d.function.clone().ok_or_else(|| definition("operator function must be specified"))?;
        if d.left.is_none() && d.right.is_none() {
            return Err(definition("operator argument types must be specified"));
        }
        if d.right.is_none() {
            return Err(definition("operator right argument type must be specified")
                .with_detail("Postfix operators are not supported.".to_string()));
        }
        for t in d.left.iter_mut().chain(d.right.iter_mut()) {
            self.resolve_arguments(std::slice::from_mut(t), true).map_err(|mut e| {
                if e.code == "42704" { e.message = signature::quoted_type(&e.message); }
                e
            })?;
        }
        let n = qualified(&d.name);
        let schema = self.creation_schema(&n)?;
        if schema == temporary::TEMP {
            return Err(SqlError::new("0A000", "temporary operators are not supported".to_string()));
        }
        if self.objects.operators.values().any(|o| o.schema == schema && o.name == n.name
            && sig(&o.def.left) == sig(&d.left) && sig(&o.def.right) == sig(&d.right)) {
            return Err(SqlError::new("42723", format!("operator {} already exists", n.name)));
        }
        let given: Vec<Argument> = d.left.iter().chain(d.right.iter()).cloned().collect();
        let (function, output) = self.operator_function(&function, &given)?;
        self.require(function, "function", &qualified(d.function.as_deref().unwrap_or("")).name, "execute")?;
        self.check_operator(&mut d, schema, output)?;
        let same = |other: &Option<String>| other.as_ref().map_or(false, |v| {
            let other = qualified(v);
            other.name == n.name && other.schema.as_deref() == Some(self.space_name(schema))
        });
        if same(&d.negator) && sig(&d.left) == sig(&d.right) {
            return Err(definition("operator cannot be its own negator"));
        }
        let o = Operator { schema, name: n.name, function, def: d, result: output, statement: String::new() };
        let oid = self.save_operator(None, o)?;
        self.initial_acl(oid, "function", schema, self.uid())?;
        Ok(result)
    }

    /// The function of an operator, and what it gives.
    fn operator_function(&self, name: &str, given: &[Argument]) -> Result<(u32, Type), SqlError> {
        let (oid, result) = self.support_function_of(name, given)?;
        if oid >= 16384 { return Ok((oid, result)); }
        let builtin = aggregates::builtin_line(oid).and_then(|(n, ..)| builtin_symbol(n));
        let Some((symbol, prefix)) = builtin.filter(|(_, prefix)| *prefix == (given.len() == 1)) else {
            return Err(SqlError::new("0A000", format!("function {} cannot implement an operator",
                namespace::display_name(&qualified(name)))));
        };
        let result = if !prefix && matches!(symbol, "=" | "<>" | "<" | "<=" | ">" | ">=") { Type::Bool }
            else { result };
        Ok((oid, result))
    }

    pub(super) fn delete_operator(&mut self, id: u32) -> Result<(), SqlError> {
        if self.objects.operators.remove(&id).is_none() { return Ok(()); }
        self.batch.get_mut().as_mut().ok_or_else(no_transaction)?.catalog_delete(id)?;
        self.remove_acl(id)
    }

    pub(super) fn drop_operator(&mut self, missing: bool, targets: Vec<OperatorRef>, cascade: bool)
        -> Result<QueryResult, SqlError> {
        let mut result = QueryResult::command("DROP OPERATOR".to_string());
        let mut ids: Vec<u32> = Vec::new();
        for target in targets {
            let name = qualified(&target.0);
            let id = match self.operator_for(target) {
                Ok(id) => id,
                Err(e) if missing && (e.code == "42704" || e.code == "42883") => {
                    let message = if e.code == "42704" { format!("{}, skipping", e.message) }
                        else { format!("operator {} does not exist, skipping", namespace::display_name(&name)) };
                    result = result.with_notice("NOTICE", SqlError::new("00000", message));
                    continue;
                }
                Err(e) => return Err(e),
            };
            self.require_owner(id, "operator", &name.name)?;
            if !ids.contains(&id) { ids.push(id); }
        }
        let gone = sequence::Gone { objects: ids.iter().copied().collect(), column: None };
        let root = match ids.as_slice() { [id] => Some(self.operator_label(*id)), _ => None };
        let mut found = views::Cascade::default();
        self.drop_dependents(&ids, &gone, cascade, &mut found)?;
        found.finish(cascade, root.as_deref(), &mut result)?;
        for id in ids { self.delete_operator(id)?; }
        self.invalidate();
        Ok(result)
    }

    pub(super) fn alter_operator(&mut self, target: OperatorRef, change: OperatorChange)
        -> Result<QueryResult, SqlError> {
        let name = qualified(&target.0).name;
        let id = self.operator_for(target)?;
        self.require_owner(id, "operator", &name)?;
        let mut o = self.operator_copy(id)?;
        match change {
            OperatorChange::Owner(role) => self.change_owner(id, "operator", &name, &role, o.schema)?,
            OperatorChange::Schema(schema) => {
                let target = self.required_schema(&schema)?;
                if target != o.schema {
                    namespace::allow(target)?;
                    self.require(target, "schema", &schema, "create")?;
                    if self.objects.operators.values().any(|x| x.schema == target && x.name == o.name
                        && sig(&x.def.left) == sig(&o.def.left) && sig(&x.def.right) == sig(&o.def.right)) {
                        return Err(SqlError::new("42723",
                            format!("operator {} already exists in schema \"{}\"", o.name, schema)));
                    }
                    o.schema = target;
                    self.save_operator(Some(id), o)?;
                }
            }
            OperatorChange::Set(set) => {
                if set.function.is_some() || set.left.is_some() || set.right.is_some() {
                    return Err(SqlError::new("42601", "operator attribute cannot be changed".to_string()));
                }
                if let Some(v) = set.restrict { o.def.restrict = Some(v); }
                if let Some(v) = set.join { o.def.join = Some(v); }
                for (old, new, what) in [(&mut o.def.commutator, set.commutator, "commutator"),
                    (&mut o.def.negator, set.negator, "negator")] {
                    let Some(new) = new else { continue; };
                    let new_name = qualified(&new).name;
                    if old.as_ref().map_or(false, |v| qualified(v).name != new_name) {
                        return Err(definition(format!(
                            "operator attribute \"{}\" cannot be changed if it has already been set", what)));
                    }
                    *old = Some(new);
                }
                o.def.hashes |= set.hashes;
                o.def.merges |= set.merges;
                let (schema, output) = (o.schema, o.result);
                self.check_operator(&mut o.def, schema, output)?;
                self.save_operator(Some(id), o)?;
            }
        }
        self.invalidate();
        Ok(QueryResult::command("ALTER OPERATOR".to_string()))
    }

    /// The operator that the `COMMUTATOR` or `NEGATOR` of one names, with
    /// these argument types; 0 while there is none.
    fn related_operator(&self, name: &Option<String>, left: u32, right: u32) -> u32 {
        let Some(n) = name.as_ref().map(|v| qualified(v)) else { return 0; };
        let space = n.schema.as_deref().and_then(|s| self.space_id(s));
        self.objects.operators.iter().find(|(_, o)| Some(o.schema) == space && o.name == n.name
            && sig(&o.def.left) == left && sig(&o.def.right) == right).map_or(0, |(&oid, _)| oid)
    }

    pub(super) fn operator_rows(&self, rows: &mut system::Rows) -> Result<(), SqlError> {
        for (&oid, o) in &self.objects.operators {
            self.check_cancel()?;
            let (left, right) = (sig(&o.def.left), sig(&o.def.right));
            let result = signature::declared_oid(o.result, &Declared::default());
            rows.push(&[("oid", system::id(oid)), ("oprname", system::text(&o.name)),
                ("oprnamespace", system::id(o.schema)), ("oprowner", system::id(self.owner_id(oid))),
                ("oprkind", system::text(if o.def.left.is_some() { "b" } else { "l" })),
                ("oprcanmerge", Value::Bool(o.def.merges)), ("oprcanhash", Value::Bool(o.def.hashes)),
                ("oprleft", system::id(left)), ("oprright", system::id(right)), ("oprresult", system::id(result)),
                ("oprcom", system::id(self.related_operator(&o.def.commutator, right, left))),
                ("oprnegate", system::id(self.related_operator(&o.def.negator, left, right))),
                ("oprcode", system::id(o.function)), ("oprrest", system::id(0)), ("oprjoin", system::id(0))]);
        }
        Ok(())
    }
}
