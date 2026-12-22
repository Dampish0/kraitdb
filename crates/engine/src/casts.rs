//! User casts: their catalog records, `CREATE` and `DROP CAST`, `pg_cast`,
//! and the conversion that each stands for in an expression.
use super::*;
use bind::{Binder, Coercion, Kind};
use functions_user::{invalid, qualified};
use plpgsql::{parse_utility, Argument, CastDef, CastMethod, Declared, ObjectCommand, Utility};
use std::sync::Arc;

/// The record tag of a cast, and the one layout so far:
/// `[148, 1, function OID, statement]`, the OID 0 for none.
pub(super) const TAG: u8 = 148;
const VERSION: u8 = 1;

pub(super) struct Cast {
    pub function: u32,
    /// As written, with user types pinned.
    pub def: CastDef,
    statement: String,
}

fn definition(message: impl Into<String>) -> SqlError { SqlError::new("42P17", message.into()) }

fn oid_of(a: &Argument) -> u32 { signature::declared_oid(a.ty, &a.declared) }

/// Whether a value of this type is of a type that a user made.
fn user(ty: Type) -> bool { matches!(ty.element().unwrap_or(ty), Type::Named(_)) }

pub(super) fn load(objects: &mut functions_user::Catalog, oid: u32, bytes: &[u8]) -> Result<bool, SqlError> {
    let [TAG, rest @ ..] = bytes else { return Ok(false); };
    let [VERSION, a, b, c, d, statement @ ..] = rest else { return Err(invalid()); };
    let function = u32::from_le_bytes([*a, *b, *c, *d]);
    let statement = String::from_utf8(statement.to_vec()).map_err(|_| invalid())?;
    let parsed = parse_utility(&statement).map_err(|_| invalid())?;
    let Utility::Object(ObjectCommand::CreateCast(def)) = parsed else { return Err(invalid()); };
    objects.casts.insert(oid, Arc::new(Cast { function, def: *def, statement }));
    Ok(true)
}

impl Engine {
    /// The user cast from one type to the other, if a user has made one.
    pub(super) fn user_cast(&self, from: Type, to: Type) -> Option<&Cast> {
        if from == to || !user(from) && !user(to) { return None; }
        self.objects.casts.values().map(|c| c.as_ref()).find(|c| c.def.source.ty == from && c.def.target.ty == to
            && c.def.source.declared.domain == 0 && c.def.target.declared.domain == 0)
    }

    /// Whether a value converts without being asked to.
    pub(super) fn implicit_user_cast(&self, from: Type, to: Type) -> bool {
        self.user_cast(from, to).map_or(false, |c| c.def.context == 'i')
    }

    fn cast_label(&self, def: &CastDef) -> String {
        format!("cast from {} to {}", self.declared_label(def.source.ty, &def.source.declared),
            self.declared_label(def.target.ty, &def.target.declared))
    }

    /// How dependency reports name a cast.
    pub(super) fn cast_name(&self, id: u32) -> String {
        self.objects.casts.get(&id).map_or_else(String::new, |c| self.cast_label(&c.def))
    }

    fn cast_types(&self, source: &mut Argument, target: &mut Argument) -> Result<(), SqlError> {
        for t in [source, target] {
            self.resolve_arguments(std::slice::from_mut(t), false).map_err(|mut e| {
                if e.code == "42704" { e.message = signature::quoted_type(&e.message); }
                e
            })?;
        }
        Ok(())
    }

    fn find_cast(&self, source: &Argument, target: &Argument) -> Option<u32> {
        self.objects.casts.iter().find(|(_, c)| oid_of(&c.def.source) == oid_of(source)
            && oid_of(&c.def.target) == oid_of(target)).map(|(&oid, _)| oid)
    }

    /// The cast that a command names, or the error for none.
    pub(super) fn cast_for(&self, mut source: Argument, mut target: Argument) -> Result<u32, SqlError> {
        self.cast_types(&mut source, &mut target)?;
        self.find_cast(&source, &target).ok_or_else(|| SqlError::new("42704", format!(
            "cast from type {} to type {} does not exist", self.declared_label(source.ty, &source.declared),
            self.declared_label(target.ty, &target.declared))))
    }

    /// Only the owner of one of the two types may make or drop its cast.
    pub(super) fn own_cast(&self, source: &Argument, target: &Argument) -> Result<(), SqlError> {
        if self.superuser() { return Ok(()); }
        let owns = |a: &Argument| {
            let id = oid_of(a);
            id >= 16384 && self.require_owner(id, "type", "").is_ok()
        };
        if owns(source) || owns(target) { return Ok(()); }
        Err(SqlError::new("42501", format!("must be owner of type {} or type {}",
            self.declared_label(source.ty, &source.declared), self.declared_label(target.ty, &target.declared))))
    }

    /// The function of a cast, which takes the value and may take its length
    /// and whether the cast was written.
    fn cast_function(&self, d: &CastDef) -> Result<u32, SqlError> {
        let Some((name, args)) = &d.function else { return Err(invalid()); };
        let id = self.routine_for(Some(false), name, args.clone())?;
        let f = self.objects.functions.get(&id).ok_or_else(invalid)?;
        if self.objects.aggregates.contains_key(&id) {
            return Err(definition("cast function must be a normal function"));
        }
        let params: Vec<_> = f.args.iter().filter(|a| a.mode != "out").collect();
        let Some(first) = params.first().filter(|_| params.len() <= 3) else {
            return Err(definition("cast function must take one to three arguments"));
        };
        if oid_of(first) != oid_of(&d.source) {
            return Err(definition("argument of cast function must match or be binary-coercible from source data type"));
        }
        if params.get(1).map_or(false, |a| a.ty != Type::Int4) {
            return Err(definition("second argument of cast function must be type integer"));
        }
        if params.get(2).map_or(false, |a| a.ty != Type::Bool) {
            return Err(definition("third argument of cast function must be type boolean"));
        }
        let result = f.outputs.first().map(|(_, t)| *t);
        if result != Some(d.target.ty) {
            return Err(definition("return data type of cast function must match or be binary-coercible to target \
                data type"));
        }
        if f.set { return Err(definition("cast function must not return a set")); }
        self.require(id, "function", &f.name, "execute")?;
        Ok(id)
    }

    pub(super) fn create_cast(&mut self, mut d: CastDef) -> Result<QueryResult, SqlError> {
        let mut result = QueryResult::command("CREATE CAST".to_string());
        self.cast_types(&mut d.source, &mut d.target)?;
        self.own_cast(&d.source, &d.target)?;
        for (side, a) in [("source", &d.source), ("target", &d.target)] {
            if a.declared.domain != 0 {
                result = result.with_notice("WARNING", SqlError::new("42809",
                    format!("cast will be ignored because the {} data type is a domain", side)));
            }
        }
        let labels = (self.declared_label(d.source.ty, &d.source.declared),
            self.declared_label(d.target.ty, &d.target.declared));
        let mut function = 0;
        match d.method {
            CastMethod::Function => function = self.cast_function(&d)?,
            CastMethod::Binary => {
                if !self.superuser() {
                    return Err(SqlError::new("42501",
                        "must be superuser to create a cast WITHOUT FUNCTION".to_string()));
                }
                let types = [d.source.ty, d.target.ty];
                if types.iter().any(|t| t.element().is_some()) {
                    return Err(definition("array data types are not binary-compatible"));
                }
                let row = |t: Type| self.row_fields(t.oid()).is_some();
                if self.is_enum(d.source.ty) && row(d.target.ty) || self.is_enum(d.target.ty) && row(d.source.ty) {
                    return Err(definition("source and target data types are not physically compatible"));
                }
                if types.iter().any(|t| self.is_enum(*t)) {
                    return Err(definition("enum data types are not binary-compatible"));
                }
                if types.iter().any(|t| self.row_fields(t.oid()).is_some()) {
                    return Err(definition("composite data types are not binary-compatible"));
                }
                if d.source.declared.domain != 0 || d.target.declared.domain != 0 {
                    return Err(definition("domain data types must not be marked binary-compatible"));
                }
                return Err(definition("source and target data types are not physically compatible"));
            }
            CastMethod::Inout => {}
        }
        if oid_of(&d.source) == oid_of(&d.target) {
            return Err(definition("source data type and target data type are the same"));
        }
        // A conversion that is built in stays what it is.
        let builtin = !user(d.source.ty) && !user(d.target.ty);
        if builtin && !bind::cast_allowed(d.source.ty, d.target.ty, Coercion::Explicit) {
            return Err(SqlError::new("0A000", "casts between two built-in types are not supported".to_string()));
        }
        if builtin || self.find_cast(&d.source, &d.target).is_some() {
            return Err(SqlError::new("42710",
                format!("cast from type {} to type {} already exists", labels.0, labels.1)));
        }
        let how = match d.method {
            CastMethod::Inout => "with inout",
            CastMethod::Binary => "without function",
            CastMethod::Function => "with function f",
        };
        let context = match d.context { 'a' => " as assignment", 'i' => " as implicit", _ => "" };
        let statement = format!("create cast ({} as {}) {}{}", self.pinned_text(&d.source),
            self.pinned_text(&d.target), how, context);
        let tx = self.batch.get_mut().as_mut().ok_or_else(no_transaction)?;
        let id = tx.catalog_oid()?;
        let mut bytes = vec![TAG, VERSION];
        bytes.extend_from_slice(&function.to_le_bytes());
        bytes.extend_from_slice(statement.as_bytes());
        tx.catalog_put(id, &bytes)?;
        d.function = None;
        self.objects.casts.insert(id, Arc::new(Cast { function, def: d, statement }));
        self.invalidate();
        Ok(result)
    }

    pub(super) fn delete_cast(&mut self, id: u32) -> Result<(), SqlError> {
        if self.objects.casts.remove(&id).is_none() { return Ok(()); }
        self.batch.get_mut().as_mut().ok_or_else(no_transaction)?.catalog_delete(id)
    }

    pub(super) fn drop_cast(&mut self, missing: bool, source: Argument, target: Argument)
        -> Result<QueryResult, SqlError> {
        let result = QueryResult::command("DROP CAST".to_string());
        let id = match self.cast_for(source, target) {
            Ok(id) => id,
            Err(e) if missing && e.code == "42704" => {
                return Ok(result.with_notice("NOTICE",
                    SqlError::new("00000", format!("{}, skipping", e.message))));
            }
            Err(e) => return Err(e),
        };
        let c = self.objects.casts.get(&id).ok_or_else(invalid)?;
        self.own_cast(&c.def.source, &c.def.target)?;
        self.delete_cast(id)?;
        self.invalidate();
        Ok(result)
    }

    /// That each cast needs its function, which orders a dump.
    pub(super) fn cast_depends(&self, rows: &mut system::Rows) {
        for (&oid, c) in &self.objects.casts {
            if c.function < 16384 { continue; }
            rows.push(&[("classid", system::id(2605)), ("objid", system::id(oid)), ("objsubid", Value::Int4(0)),
                ("refclassid", system::id(1255)), ("refobjid", system::id(c.function)),
                ("refobjsubid", Value::Int4(0)), ("deptype", system::text("n"))]);
        }
    }

    pub(super) fn cast_rows(&self, rows: &mut system::Rows) -> Result<(), SqlError> {
        for (&oid, c) in &self.objects.casts {
            self.check_cancel()?;
            let context = c.def.context.to_string();
            let method = match c.def.method { CastMethod::Function => "f", CastMethod::Binary => "b",
                CastMethod::Inout => "i" };
            rows.push(&[("oid", system::id(oid)), ("castsource", system::id(oid_of(&c.def.source))),
                ("casttarget", system::id(oid_of(&c.def.target))), ("castfunc", system::id(c.function)),
                ("castcontext", system::text(&context)), ("castmethod", system::text(method))]);
        }
        Ok(())
    }
}

impl Binder<'_> {
    /// A built-in operator that nothing takes these operands for, after one
    /// operand's implicit cast. A cast to the other operand's type goes
    /// first; `missing` is the error when no cast helps.
    pub(super) fn binary_through_casts(&mut self, op: &sql::BinaryOp, l: Bound, r: Bound, at: usize, pos: usize,
        missing: SqlError) -> Result<Bound, SqlError> {
        let Some(db) = self.engine else { return Err(missing); };
        let mut tries = Vec::new();
        for c in db.objects.casts.values().filter(|c| c.def.context == 'i') {
            let to = c.def.target.ty;
            if c.def.source.ty == l.ty { tries.push((to != r.ty, true, to)); }
            if c.def.source.ty == r.ty { tries.push((to != l.ty, false, to)); }
        }
        tries.sort_by_key(|t| (t.0, !t.1));
        for (_, left, to) in tries {
            let side = if left { &l } else { &r };
            let Some(Some(converted)) = self.user_conversion(side, to, Coercion::Implicit, side.pos)? else {
                continue;
            };
            let (a, b) = if left { (converted, r.clone()) } else { (l.clone(), converted) };
            if let Ok(found) = self.builtin_binary(op, a, b, at, pos) { return Ok(found); }
        }
        Err(missing)
    }

    /// The conversion of `b` by a user's cast: `None` when there's no cast,
    /// and `Some(None)` when there is one that doesn't apply here.
    pub(super) fn user_conversion(&mut self, b: &Bound, to: Type, coercion: Coercion, pos: usize)
        -> Result<Option<Option<Bound>>, SqlError> {
        let Some(db) = self.engine else { return Ok(None); };
        if db.objects.casts.is_empty() { return Ok(None); }
        let Some(cast) = db.user_cast(b.ty, to) else { return Ok(None); };
        let allowed = match cast.def.context {
            'i' => true,
            'a' => coercion != Coercion::Implicit,
            _ => coercion == Coercion::Explicit,
        };
        if !allowed { return Ok(Some(None)); }
        let call = match cast.def.method {
            CastMethod::Function => {
                let f = db.objects.functions.get(&cast.function).ok_or_else(invalid)?;
                let arguments: Vec<Type> = f.args.iter().filter(|a| a.mode != "out").map(|a| a.ty).collect();
                let mut operands = vec![b.clone()];
                if arguments.len() > 1 {
                    operands.push(Bound::new(Kind::Const(Value::Int4(-1)), Type::Int4, pos));
                }
                if arguments.len() > 2 {
                    let written = coercion == Coercion::Explicit;
                    operands.push(Bound::new(Kind::Const(Value::Bool(written)), Type::Bool, pos));
                }
                let pin = literals::Pin { oid: cast.function, result: to, arguments, pack: None, order: Vec::new() };
                db.note_call(pos, &pin);
                db.record_binding(cast.function, true)?;
                self.pinned_call(&pin, operands, pos)?
            }
            _ => {
                let text = Bound::new(Kind::Cast { operand: Box::new(b.clone()), truncate: None }, Type::Text, pos);
                match self.try_coerce(text, to, None, Coercion::Explicit, pos)? {
                    Some(value) => value,
                    None => return Ok(Some(None)),
                }
            }
        };
        Ok(Some(Some(call)))
    }
}
