//! Which operator an expression means when users have defined some of its
//! name, and the call that it stands for.
use super::*;
use bind::{Binder, Coercion, Kind};
use sql::BinaryOp;
use functions_user::invalid;
use plpgsql::Argument;

/// Whether a value of this type is of a type that a user made.
fn user(ty: Type) -> bool { matches!(ty.element().unwrap_or(ty), Type::Named(_)) }

/// Whether the parameter takes a value of exactly this type.
fn exact(parameter: &Option<Argument>, value: Option<Type>) -> bool {
    match (parameter, value) {
        (None, None) => true,
        (Some(p), Some(v)) => p.declared.poly == 0 && p.ty == v,
        _ => false,
    }
}

impl Binder<'_> {
    /// The call of a user operator that `symbol` means over these operands,
    /// or `None` for the built-in one, which also reports what's missing.
    pub(super) fn user_operator(&mut self, symbol: &str, left: Option<&Bound>, right: &Bound, at: usize)
        -> Result<Option<Bound>, SqlError> {
        let qualified = symbol.contains('.');
        let Some(db) = self.engine else { return Ok(None); };
        if db.objects.operators.is_empty() && !qualified { return Ok(None); }
        let member = db.extension_type_operator(symbol, left.map(|b| b.ty), right.ty).is_some();
        if qualified && (member || db.extension_operator(symbol)) && db.visible_operators(symbol, left.is_some()).map_or(true, |l| l.is_empty()) {
            return Ok(None);
        }
        let list = db.visible_operators(symbol, left.is_some()).map_err(|e| e.or_at(at))?;
        if list.is_empty() {
            return if qualified { Err(missing(db, symbol, left, right, at)) } else { Ok(None) };
        }
        let l = left.map(|b| b.ty);
        let r = right.ty;
        // An unknown literal is taken to have the other operand's type.
        let as_l = l.map(|t| if t == Type::Unknown { r } else { t });
        let as_r = match l { Some(other) if r == Type::Unknown => other, _ => r };
        let found = list.iter().copied().find(|id| db.objects.operators.get(id)
            .map_or(false, |o| exact(&o.def.left, as_l) && exact(&o.def.right, Some(as_r))));
        let own = l.map_or(false, user) || user(r);
        // A built-in operator of the same operand types comes first, unless
        // the search path names pg_catalog after the user operator's schema.
        let later = || {
            let path = db.path_ids(true);
            let space = found.and_then(|id| db.objects.operators.get(&id)).map(|o| o.schema);
            path.iter().find(|&&s| s == 11 || Some(s) == space) != Some(&11)
        };
        if !qualified && !own && (found.is_none() || !later() && system::has_operator(symbol, as_l, as_r)) {
            let trial = self.builtin_operator(symbol, left, right, at);
            if trial.is_ok() { return Ok(None); }
        }
        if let Some(id) = found { return self.operator_apply(id, left, right, at).map(Some); }
        let mut fits = Vec::new();
        for id in list {
            let Some(o) = db.objects.operators.get(&id) else { continue; };
            let mut ok = true;
            for (parameter, operand) in [(&o.def.left, left), (&o.def.right, Some(right))] {
                let (Some(p), Some(b)) = (parameter, operand) else { continue; };
                ok &= match p.declared.poly {
                    0 => self.try_coerce(b.clone(), p.ty, None, Coercion::Implicit, b.pos)?.is_some(),
                    2277 | 5078 => b.ty.element().is_some(),
                    _ => true,
                };
            }
            if ok { fits.push(id); }
        }
        match fits.as_slice() {
            [] if member => Ok(None),
            [] if qualified || own => Err(missing(db, symbol, left, right, at)),
            [] => Ok(None),
            [id] => self.operator_apply(*id, left, right, at).map(Some),
            _ => {
                let mut e = missing(db, symbol, left, right, at);
                e.code = "42725";
                e.message = e.message.replacen("operator does not exist", "operator is not unique", 1);
                e.hint = Some("Could not choose a best candidate operator. You might need to add explicit type casts."
                    .to_string());
                Err(e)
            }
        }
    }

    /// The built-in operator over copies of the operands.
    fn builtin_operator(&mut self, symbol: &str, left: Option<&Bound>, right: &Bound, at: usize)
        -> Result<Bound, SqlError> {
        match left {
            Some(l) => self.builtin_binary(&binary_op(symbol), l.clone(), right.clone(), at, at),
            None => self.builtin_unary(&operators::unary_op(symbol), right.clone(), at, at),
        }
    }

    /// A stored call of a user operator whose function is a built-in one.
    pub(super) fn pinned_operator(&mut self, pin: &literals::Pin, args: Vec<Bound>, at: usize)
        -> Result<Bound, SqlError> {
        let (name, ..) = aggregates::builtin_line(pin.oid).ok_or_else(invalid)?;
        let (symbol, _) = operators::builtin_symbol(name).ok_or_else(invalid)?;
        let mut operands = Vec::new();
        for (b, &ty) in args.into_iter().zip(&pin.arguments) { operands.push(self.coerce_implicit(b, ty)?); }
        let right = operands.pop().ok_or_else(invalid)?;
        match operands.pop() {
            Some(l) => self.builtin_binary(&binary_op(symbol), l, right, at, at),
            None => self.builtin_operator(symbol, None, &right, at),
        }
    }

    /// The call that the operator `id` stands for.
    fn operator_apply(&mut self, id: u32, left: Option<&Bound>, right: &Bound, at: usize)
        -> Result<Bound, SqlError> {
        let db = self.engine.ok_or_else(invalid)?;
        let o = db.objects.operators.get(&id).ok_or_else(invalid)?;
        let mut operands: Vec<Bound> = left.cloned().into_iter().collect();
        operands.push(right.clone());
        let declared: Vec<&Argument> = o.def.left.iter().chain(o.def.right.iter()).collect();
        if o.function < 16384 {
            let mut converted = Vec::new();
            for (b, a) in operands.into_iter().zip(&declared) {
                converted.push(if a.declared.poly == 0 { self.coerce_implicit(b, a.ty)? } else { b });
            }
            let (name, ..) = aggregates::builtin_line(o.function).ok_or_else(invalid)?;
            let (symbol, _) = operators::builtin_symbol(name).ok_or_else(invalid)?;
            db.note_call(at, &literals::Pin { oid: o.function, result: o.result,
                arguments: converted.iter().map(|b| b.ty).collect(), pack: None, order: Vec::new(), operator: id });
            let right = converted.pop().ok_or_else(invalid)?;
            return match converted.pop() {
                Some(l) => self.builtin_binary(&binary_op(symbol), l, right, at, at),
                None => self.builtin_operator(symbol, None, &right, at),
            };
        }
        let f = db.objects.functions.get(&o.function).ok_or_else(invalid)?;
        let given: Vec<Type> = operands.iter().map(|b| b.ty).collect();
        let concrete;
        let f = if polymorphic::is(f) {
            concrete = db.instance(f, &given)?;
            &concrete
        } else { f.as_ref() };
        let pin = literals::Pin { oid: o.function, result: functions_user::result_type(f),
            arguments: f.args.iter().filter(|a| a.mode != "out").map(|a| a.ty).collect(), pack: None,
            order: Vec::new(), operator: id };
        db.note_call(at, &pin);
        let call = self.pinned_call(&pin, operands, at)?;
        db.record_binding(o.function, true)?;
        if !db.defining_view.get() { db.require(o.function, "function", &f.name, "execute")?; }
        Ok(call)
    }

    /// `left op ANY (array)` for a user operator: the test of one element,
    /// over a row of the two sides.
    pub(super) fn user_quantified(&mut self, symbol: &str, left: Bound, array: Bound, element: Type, all: bool,
        at: usize) -> Result<Option<Bound>, SqlError> {
        let side = |i: usize, ty: Type| Bound::new(Kind::Column(i), ty, at);
        let (a, b) = (side(0, left.ty), side(1, element));
        let test = match self.user_operator(symbol, Some(&a), &b, at)? {
            Some(test) => test,
            // A comparison is left to the built-in quantifier.
            None if is_comparison(symbol) => return Ok(None),
            None => self.builtin_binary(&binary_op(symbol), a, b, at, at)?,
        };
        if test.ty != Type::Bool {
            return Err(SqlError::at("42809", "op ANY/ALL (array) requires operator to yield boolean".to_string(), at));
        }
        Ok(Some(Bound::new(Kind::Quantify { left: Box::new(left), array: Box::new(array), test: Box::new(test), all },
            Type::Bool, at)))
    }

    /// `x ~ ANY ('{a,b}')`: a literal takes the type that the operator has on
    /// its side, or an array of it. Comparisons settle theirs elsewhere.
    pub(super) fn quantified_operands(&mut self, symbol: &str, args: &mut [Bound], at: usize) -> Result<(), SqlError> {
        let [left, array] = args else { return Ok(()); };
        let local = crate::extension_schemas::operator_parts(symbol).1;
        if is_comparison(local) || left.ty != Type::Unknown && array.ty != Type::Unknown { return Ok(()); }
        let element = if array.ty == Type::Unknown { Type::Unknown } else {
            match array.ty.element() { Some(e) => e, None => return Ok(()) }
        };
        let added = crate::extension_schemas::operator_types(local, Some(left.ty.oid()), element.oid())
            .filter(|f| self.engine.map_or(true, |db| db.extension_installed(f.0)));
        let mut types = None;
        if let Some((_, [l, r], _)) = added {
            if let (Some(l), Some(r)) = (Type::scalar(l), Type::scalar(r)) { types = Some((l, r)); }
        }
        if types.is_none() {
            // PostgreSQL takes an unknown operand for the type of the other one.
            let known = if left.ty != Type::Unknown { left.ty } else if element != Type::Unknown { element } else { Type::Text };
            for (l, r) in [(known, known), (known, Type::Text), (Type::Text, known)] {
                if types.is_some() || left.ty != Type::Unknown && l != left.ty || element != Type::Unknown && r != element { continue; }
                let (a, b) = (Bound::new(Kind::Column(0), l, at), Bound::new(Kind::Column(1), r, at));
                if self.binary(&binary_op(symbol), a, b, at, at).is_ok() { types = Some((l, r)); }
            }
        }
        let Some((l, r)) = types else { return Err(bind::not_exist_operator(left.ty, symbol, element, at)); };
        if left.ty == Type::Unknown { *left = self.coerce_implicit(left.clone(), l)?; }
        if array.ty == Type::Unknown { *array = self.coerce_implicit(array.clone(), r.array())?; }
        Ok(())
    }

    /// Whether users have an operator of this name to choose from.
    pub(super) fn has_operator(&self, symbol: &str) -> bool {
        let name = symbol.rsplit_once('.').map_or(symbol, |(_, n)| n);
        symbol.contains('.') || self.engine.map_or(false, |db| db.objects.operators.values().any(|o| o.name == name))
    }
}

pub(super) fn is_comparison(symbol: &str) -> bool { matches!(symbol, "=" | "<>" | "<" | "<=" | ">" | ">=") }

pub(super) fn binary_op(symbol: &str) -> BinaryOp {
    match symbol {
        "=" => BinaryOp::Eq, "<>" => BinaryOp::NotEq, "<" => BinaryOp::Lt, "<=" => BinaryOp::LtEq,
        ">" => BinaryOp::Gt, ">=" => BinaryOp::GtEq, "+" => BinaryOp::Add, "-" => BinaryOp::Sub,
        "*" => BinaryOp::Mul, "/" => BinaryOp::Div, "%" => BinaryOp::Mod, "^" => BinaryOp::Pow,
        "||" => BinaryOp::Concat, other => BinaryOp::Other(other.to_string()),
    }
}

/// PostgreSQL's error for an operator that nothing matches.
fn missing(db: &Engine, symbol: &str, left: Option<&Bound>, right: &Bound, at: usize) -> SqlError {
    let name = |b: &Bound| if b.ty == Type::Unknown { "unknown".to_string() } else { db.type_name(b.ty) };
    let what = match left {
        Some(l) => format!("{} {} {}", name(l), symbol, name(right)),
        None => format!("{} {}", symbol, name(right)),
    };
    let mut e = SqlError::at("42883", format!("operator does not exist: {}", what), at);
    e.hint = Some(if left.is_some() { "No operator matches the given name and argument types. You might need to add explicit type casts." }
        else { "No operator matches the given name and argument type. You might need to add an explicit type cast." }.to_string());
    e
}
