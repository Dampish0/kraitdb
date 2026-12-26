//! User types in routine signatures and PL/pgSQL variables: resolving them,
//! keeping them by OID in the stored text, naming them, and the variables
//! that have fields.
use super::*;
use named::Data;
use plpgsql::{Argument, Declared, Routine, TypePin, Var};

/// The OID that the catalogs give a declared type: a domain's own, though its
/// values are those of the base type.
pub(super) fn declared_oid(ty: Type, d: &Declared) -> u32 {
    if d.poly != 0 { return d.poly; }
    if d.domain == 0 { ty.oid() } else { builtin_domains::wire_oid_or_next(d.domain,d.array) }
}

/// What identifies an overload.
pub(super) fn inputs(args: &[Argument]) -> Vec<u32> {
    args.iter().filter(|a| a.mode != "out").map(|a| declared_oid(a.ty, &a.declared)).collect()
}

/// Replace the bytes `start..end` of `src` by each edit's text.
pub(super) fn splice(src: &str, edits: BTreeMap<usize, (usize, String)>) -> Result<String, SqlError> {
    let lost = || SqlError::new("XX001", "invalid type name position".to_string());
    let mut out = String::new();
    let mut at = 0usize;
    for (start, (end, text)) in edits {
        out.push_str(src.get(at..start).ok_or_else(lost)?);
        out.push_str(&text);
        at = end;
    }
    out.push_str(src.get(at..).ok_or_else(lost)?);
    Ok(out)
}

/// Where a signature names a type, which decides how PostgreSQL spells the
/// error for one that doesn't exist.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Place { Argument, Result }

/// Give a type of a stored definition what it was when the definition was
/// made. User types are pins, so a name that is left is of a built-in type,
/// such as `oid` or `name`, or of an extension's.
pub(super) fn restore(ty: &mut Type, d: &mut Declared) -> Result<(), SqlError> {
    if d.name.is_empty() { return Ok(()); }
    let t = sql::parse_type(&d.name).map_err(|_| functions_user::invalid())?;
    let (found, _, domain) = named::stored_field(&t).map_err(|_| functions_user::invalid())?;
    *ty = found;
    d.domain = domain;
    d.name.clear();
    Ok(())
}

/// [`restore`] for each argument.
pub(super) fn restore_all<'a>(args: impl IntoIterator<Item = &'a mut Argument>) -> Result<(), SqlError> {
    for a in args { restore(&mut a.ty, &mut a.declared)?; }
    Ok(())
}

impl Engine {
    /// The type that `text` names: a built-in one, a user type, or a
    /// relation's row type, and arrays of them.
    pub(super) fn signature_type(&self, text: &str, place: Place) -> Result<(Type, Option<usize>, u32), SqlError> {
        if let Some((path, _)) = text.rsplit_once('%') {
            let path = path.trim();
            let path = if path.contains('"') { path.to_string() } else { path.to_ascii_lowercase() };
            let c = self.column_type(&path)?;
            self.note(format!("type reference {}%TYPE converted to {}", path, self.type_name(c.0)));
            return Ok(c);
        }
        let t = sql::parse_type(text)?;
        if let Ok(found) = self.resolve_column(&t) { return Ok(found); }
        let base = t.name.strip_suffix("[]").unwrap_or(&t.name);
        if self.named(base).is_none() {
            if let Some(id) = self.relation_type(base) {
                return Ok((if t.dimensions > 0 { Type::Array(id) } else { Type::Named(id) }, None, 0));
            }
        }
        if let Some((schema, _)) = t.name.split_once('.') {
            if self.space_id(schema).is_none() {
                return Err(SqlError::new("3F000", format!("schema \"{}\" does not exist", schema)));
            }
        }
        let name = if t.dimensions > 0 { format!("{}[]", base) } else { base.to_string() };
        Err(SqlError::new("42704", match place {
            Place::Argument => format!("type {} does not exist", name),
            Place::Result => format!("type \"{}\" does not exist", name),
        }))
    }

    /// The type, modifier and domain of the column that `table.column` names.
    fn column_type(&self, path: &str) -> Result<(Type, Option<usize>, u32), SqlError> {
        let (table, column) = path.rsplit_once('.').ok_or_else(||
            SqlError::new("42703", "missing column name".to_string()))?;
        let column = column.trim_matches('"');
        let relation = self.named_relation(table)?;
        let c = relation.columns.iter().find(|c| c.name == column).ok_or_else(|| SqlError::new("42703",
            format!("column \"{}\" of relation \"{}\" does not exist", column, relation.name)))?;
        Ok((c.ty, c.max_length, c.domain))
    }

    fn named_relation(&self, path: &str) -> Result<&Table, SqlError> {
        let n = crate::builtin::object(path.trim()).ok_or_else(||
            SqlError::new("42601", format!("invalid type name \"{}\"", path)))?;
        self.known_schema(&n)?;
        self.lookup(&n).map_err(|mut e| { e.position = None; e })
    }

    /// What a stored definition holds in place of the name of this type.
    pub(super) fn type_pin(&self, ty: Type, domain: u32) -> Option<TypePin> {
        if domain != 0 {
            let Some(Data::Domain(d)) = self.objects.types.get(&domain).map(|t| &t.kind) else { return None; };
            return Some(TypePin { oid: domain, base: Some((d.ty, d.modifier)) });
        }
        match ty.element().unwrap_or(ty) {
            Type::Named(oid) if oid != 2249 => Some(TypePin { oid, base: None }),
            _ => None,
        }
    }

    /// Resolve the user types that the arguments name. A pin is only for
    /// stored text, so a client's own is an unknown name.
    pub(super) fn resolve_arguments(&self, args: &mut [Argument], usage: bool) -> Result<(), SqlError> {
        for a in args {
            self.resolve_declared(&mut a.ty, &mut a.declared, Place::Argument, usage)?;
            if a.mode == "variadic" && a.ty.element().is_none() && !matches!(a.declared.poly, 2277 | 5078) {
                return Err(SqlError::new("42P13", "VARIADIC parameter must be an array".to_string()));
            }
        }
        Ok(())
    }

    fn resolve_declared(&self, ty: &mut Type, d: &mut Declared, place: Place, usage: bool) -> Result<(), SqlError> {
        if d.pinned {
            return Err(SqlError::new("42704", "type does not exist".to_string()));
        }
        if d.name.is_empty() { return Ok(()); }
        let (found, _, domain) = self.signature_type(&d.name, place)?;
        if usage { self.type_usage(found, domain)?; }
        *ty = found;
        d.domain = domain;
        Ok(())
    }

    /// Resolve a new routine's types, and return its text as it's stored.
    pub(super) fn resolve_routine(&self, f: &mut Routine, src: &str) -> Result<String, SqlError> {
        self.resolve_arguments(&mut f.args, true)?;
        for ((_, ty), d) in f.outputs.iter_mut().zip(&mut f.results) {
            self.resolve_declared(ty, d, Place::Result, true)?;
        }
        let mut edits = BTreeMap::new();
        let declared = f.args.iter_mut().map(|a| (a.ty, &mut a.declared))
            .chain(f.outputs.iter().map(|o| o.1).zip(f.results.iter_mut()));
        for (ty, d) in declared {
            if d.name.is_empty() { continue; }
            // `%TYPE` is what the column is now, so no trace of it is stored.
            let copied = d.name.contains('%');
            if let Some(pin) = self.type_pin(ty, d.domain) {
                let suffix = if d.array || copied && ty.element().is_some() { "[]" } else { "" };
                edits.insert(d.span.0, (d.span.1, format!("{}{}", pin.write(), suffix)));
            } else if copied {
                let text = builtin_domains::full_label(d.domain,ty.element().is_some()).unwrap_or_else(|| ty.name().to_string());
                edits.insert(d.span.0, (d.span.1, text));
            }
            d.name.clear();
        }
        splice(src, edits)
    }

    /// A declared type's name, as messages and definitions print it.
    pub(super) fn declared_label(&self, ty: Type, d: &Declared) -> String {
        if d.poly != 0 { return plpgsql::polymorphic_name(d.poly).to_string(); }
        if d.domain == 0 { return self.type_name(ty); }
        let name = self.type_name(Type::Named(d.domain));
        if d.array || builtin_domains::is(d.domain) && ty.element().is_some() { format!("{}[]", name) } else { name }
    }

    pub(super) fn argument_labels(&self, args: &[Argument]) -> Vec<String> {
        args.iter().filter(|a| a.mode != "out").map(|a| self.declared_label(a.ty, &a.declared)).collect()
    }

    /// `name(type,...)`.
    pub(super) fn signature(&self, name: &str, args: &[Argument]) -> String {
        format!("{}({})", name, self.argument_labels(args).join(","))
    }

    /// Whether values of `ty` have the fields of a composite or row type.
    pub(super) fn has_fields(&self, ty: Type) -> bool {
        matches!(ty, Type::Named(oid) if oid != 2249) && self.row_columns(ty.oid()).is_some()
    }

    /// The fields of a composite type, as variables that are NULL.
    pub(super) fn field_vars(&self, ty: Type) -> Option<Vec<Var>> {
        if !matches!(ty, Type::Named(oid) if oid != 2249) { return None; }
        Some(self.row_columns(ty.oid())?.into_iter().map(|c| {
            let mut v = Var::new(&c.name, c.ty, Value::Null).modified(c.modifier);
            v.domain = c.domain;
            v
        }).collect())
    }

    /// A variable of the type `ty` that holds `value`. One of a composite
    /// type has the value's fields.
    pub(super) fn typed_var(&self, name: &str, ty: Type, domain: u32, value: Value) -> Var {
        let mut v = match self.field_vars(ty) {
            Some(mut fields) => {
                let present = !value.is_null();
                if let Value::Record(_, parts, _) = value {
                    for (field, (_, value)) in fields.iter_mut().zip(parts) { field.value = value; }
                }
                let mut v = Var::record(name, ty, fields);
                v.present(present);
                v
            }
            None => Var::new(name, ty, value),
        };
        v.domain = domain;
        v
    }

    /// Assign a whole row to a variable that has fields. `record` takes the
    /// shape of what it's given; a row type converts field by field.
    pub(super) fn assign_fields(&self, v: &mut Var, from: Type, value: &Value) -> Result<(), SqlError> {
        let other = || SqlError::new("42804", "cannot assign non-composite value to a record variable".to_string());
        if value.is_null() {
            if let Some(fields) = &mut v.fields {
                for f in fields { f.value = Value::Null; }
            }
            v.present(false);
        } else if v.ty.oid() == 2249 {
            let Value::Record(oid, parts, names) = value else { return Err(other()); };
            let declared = self.row_fields(*oid).filter(|_| *oid != 2249);
            v.fields = Some(parts.iter().enumerate().map(|(i, (ty, value))| {
                let name = declared.as_ref().and_then(|f| f.get(i)).map(|f| f.0.clone())
                    .or_else(|| names.as_ref().and_then(|n| n.get(i)).cloned())
                    .unwrap_or_else(|| rows::positional(i));
                Var::new(&name, *ty, value.clone())
            }).collect());
            v.present(true);
        } else {
            if !matches!(value, Value::Record(..)) && from != Type::Unknown { return Err(other()); }
            let Value::Record(_, parts, _) = self.named_value(v.ty, value)? else { return Err(other()); };
            if let Some(fields) = &mut v.fields {
                for (f, (_, value)) in fields.iter_mut().zip(parts) { f.value = value; }
            }
            v.present(true);
        }
        if v.domain != 0 { self.check_domain(v.domain, &v.whole())?; }
        Ok(())
    }

    /// The variable that `DECLARE name spec` makes.
    pub(super) fn declare_var(&self, name: &str, spec: &str) -> Result<Var, SqlError> {
        let spec = spec.trim();
        let lower = spec.to_ascii_lowercase();
        if lower == "record" { return Ok(Var::record(name, Type::Named(2249), Vec::new())); }
        // Folded unless quotes keep the case.
        let text = if spec.contains('"') { spec } else { lower.as_str() };
        let array = |at: usize| -> Result<bool, SqlError> {
            let rest = lower.get(at..).unwrap_or("").trim();
            if rest.is_empty() { return Ok(false); }
            if rest == "array" || rest.starts_with('[') && rest.ends_with(']') { return Ok(true); }
            Err(SqlError::new("42601", format!("syntax error at or near \"{}\"", rest)))
        };
        let (ty, modifier, domain) = if let Some(at) = lower.rfind("%rowtype") {
            let ty = Type::Named(system::relations::row_type(self.named_relation(text.get(..at).unwrap_or(""))?.oid));
            (if array(at.saturating_add(8))? { ty.array() } else { ty }, None, 0)
        } else if let Some(at) = lower.rfind("%type") {
            let c = self.column_type(text.get(..at).unwrap_or("").trim())?;
            (if array(at.saturating_add(5))? { c.0.array() } else { c.0 }, c.1, c.2)
        } else {
            self.signature_type(spec, Place::Result)?
        };
        let mut v = self.typed_var(name, ty, domain, Value::Null).modified(modifier);
        v.domain = domain;
        Ok(v)
    }

    /// The fields of the record variable `table`, as `table.*` expands.
    pub(super) fn local_star(&self, table: &str) -> Result<Vec<(String, Bound)>, SqlError> {
        let prefix = format!("{}.", table);
        let mut out = Vec::new();
        for (i, key) in self.locals.iter().enumerate() {
            if let Some(field) = key.strip_prefix(&prefix) {
                out.push((field.to_string(), self.parameter(i.saturating_add(1), 0)?));
            }
        }
        Ok(out)
    }
}

/// `type x does not exist` as PostgreSQL says it where a signature isn't
/// being declared: with the name in quotes.
pub(crate) fn quoted_type(message: &str) -> String {
    match message.strip_prefix("type ").and_then(|m| m.strip_suffix(" does not exist")) {
        Some(name) => format!("type \"{}\" does not exist", name),
        None => message.to_string(),
    }
}
