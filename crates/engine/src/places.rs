//! Assigning to a part of a column: a field of a composite value, an element
//! of an array, or any path of both, such as `c.lines[2].price`.
//!
//! The parser writes a target as the call `#put\0COLUMN\0STEP...` over the old
//! value, the subscripts and the new value, where a step is `.FIELD` or
//! `[AXES` (see `subscripts` in the parser). Binding turns field names into
//! numbers: `#ext#set@STEP,STEP`. A target of subscripts alone is `#set...`,
//! which `arrays`, `row_compare` and `hstore_ext` own. A path may end in the
//! subscripts of a jsonb or hstore value.

use super::*;
use sql::Expr;

type Res<T> = Result<T, SqlError>;

/// Where a path ends, and what it takes.
struct Leaf {
    code: String,
    ty: Type,
    modifier: Option<usize>,
    domain: u32,
    /// The start of the message about a value of another type.
    what: String,
    /// The value that each subscript belongs to, in order.
    keys: Vec<Type>,
}

fn mismatch(message: String, at: usize) -> SqlError { SqlError::at(codes::DATATYPE_MISMATCH, message, at) }

/// Follow `path`, `COLUMN\0STEP...`, from a column of type `ty`. `subs` are
/// the positions of the subscripts.
fn walk(db: &Engine, path: &str, ty: Type, at: usize, subs: &[usize]) -> Res<Leaf> {
    let mut parts = path.split('\0');
    let mut name = parts.next().unwrap_or("");
    let mut leaf = Leaf { code: String::new(), ty, modifier: None, domain: 0, what: String::new(), keys: Vec::new() };
    for step in parts {
        if !leaf.code.is_empty() { leaf.code.push(','); }
        if let Some(field) = step.strip_prefix('.') {
            let columns = match leaf.ty { Type::Named(oid) => db.row_columns(oid), _ => None };
            let Some(columns) = columns else {
                return Err(mismatch(format!("cannot assign to field \"{}\" of column \"{}\" because its type {} is not a composite type",
                    field, name, db.type_name(leaf.ty)), at));
            };
            let Some((n, found)) = columns.iter().enumerate().find(|(_, c)| c.name == field) else {
                return Err(SqlError::at(codes::UNDEFINED_COLUMN, format!(
                    "cannot assign to field \"{}\" of column \"{}\" because there is no such column in data type {}",
                    field, name, db.type_name(leaf.ty)), at));
            };
            leaf.code.push_str(&format!(".{}", n));
            leaf.ty = found.ty;
            leaf.modifier = found.modifier;
            leaf.domain = found.domain;
            leaf.what = format!("subfield \"{}\" is of type", field);
            name = field;
        } else {
            let axes = step.strip_prefix('[').unwrap_or("");
            let keyed = matches!(leaf.ty, Type::Jsonb | Type::Hstore);
            let element = match leaf.ty {
                Type::Jsonb => Some(Type::Jsonb),
                Type::Hstore => Some(Type::Text),
                ty => ty.element().or_else(|| crate::geometry::element(ty)),
            };
            let Some(element) = element else {
                return Err(mismatch(format!("cannot subscript type {} because it does not support subscripting", db.type_name(leaf.ty)), at));
            };
            if leaf.ty == Type::Hstore && axes != "i" {
                return Err(SqlError::new("0A000", "hstore allows only one subscript".to_string()));
            }
            if leaf.ty == Type::Jsonb && axes.chars().any(|c| c != 'i') {
                // At the slice's upper bound, as PostgreSQL points.
                let mut before = leaf.keys.len();
                let mut upper = None;
                for c in axes.chars() {
                    if c == 'i' { before = before.saturating_add(1); continue; }
                    upper = match c { 'b' => Some(before.saturating_add(1)), 'r' => Some(before), _ => None };
                    break;
                }
                let first = upper.and_then(|n| subs.get(n)).copied().unwrap_or(at);
                return Err(mismatch("jsonb subscript does not support slices".to_string(), first));
            }
            leaf.code.push('[');
            leaf.code.push_str(axes);
            let container = if keyed { leaf.ty } else { Type::Int4 };
            let width = axes.chars().fold(0usize, |n, c| n.saturating_add(match c { 'a' => 0, 'b' => 2, _ => 1 }));
            for _ in 0..width { leaf.keys.push(container); }
            if axes.chars().all(|c| c == 'i') { leaf.ty = element; }
            leaf.modifier = None;
            leaf.domain = 0;
            leaf.what = format!("subscripted assignment to \"{}\" requires type", name);
        }
    }
    Ok(leaf)
}

impl<'a> Binder<'a> {
    /// The call `#put` that the parser writes for a target.
    pub(crate) fn put(&mut self, path: &str, args: &[Expr], at: usize) -> Res<Bound> {
        let mut bounds = Vec::new();
        for (i, e) in args.iter().enumerate() {
            // INSERT starts from no value.
            bounds.push(match (self.target, &e.kind) {
                (Some(ty), ExprKind::Null) if i == 0 => Bound::new(Kind::Const(Value::Null), ty, e.position),
                _ => self.bind(e)?,
            });
        }
        self.placed(path, bounds, at)
    }

    /// `bounds` are the old value, the subscripts and the new value.
    fn placed(&mut self, path: &str, mut bounds: Vec<Bound>, at: usize) -> Res<Bound> {
        let db = self.engine.ok_or_else(crate::no_transaction)?;
        let value = bounds.pop().ok_or_else(crate::no_transaction)?;
        let ty = bounds.first().map_or(Type::Unknown, |b| b.ty);
        let subs: Vec<usize> = bounds.iter().skip(1).map(|b| b.pos).collect();
        let leaf = walk(db, path, ty, at, &subs)?;
        let mut args = Vec::new();
        for (i, b) in bounds.into_iter().enumerate() {
            let pos = b.pos;
            args.push(match i.checked_sub(1).and_then(|n| leaf.keys.get(n)) {
                None => b,
                Some(Type::Jsonb) => self.json_key(b)?,
                Some(Type::Hstore) => {
                    if !(b.ty.is_text() || b.ty == Type::Unknown) {
                        return Err(mismatch("hstore subscript must have type text".to_string(), pos));
                    }
                    self.coerce_implicit(b, Type::Text)?
                }
                Some(_) => self.try_coerce(b, Type::Int4, None, Coercion::Assignment, pos)?
                    .ok_or_else(|| mismatch("array subscript must have type integer".to_string(), pos))?,
            });
        }
        args.push(self.fitted(value, &leaf, at)?);
        Ok(Bound::new(Kind::Call(format!("#ext#set@{}", leaf.code), args), ty, at))
    }

    fn fitted(&mut self, value: Bound, leaf: &Leaf, at: usize) -> Res<Bound> {
        let (from, pos) = (value.ty, value.pos);
        let Some(b) = self.try_coerce(value, leaf.ty, leaf.modifier, Coercion::Assignment, pos)? else {
            let name = |ty: Type| self.engine.map_or_else(|| ty.name().to_string(), |db| db.type_name(ty));
            return Err(mismatch(format!("{} {} but expression is of type {}", leaf.what, name(leaf.ty), name(from)), at)
                .with_hint("You will need to rewrite or cast the expression.".to_string()));
        };
        if leaf.domain == 0 { return Ok(b); }
        Ok(Bound::new(Kind::Call(format!("#domain{}", leaf.domain), vec![b]), leaf.ty, pos))
    }

    /// The value of `column` when the outputs `from` of INSERT's query go to
    /// parts of it.
    pub(crate) fn gathered(&mut self, column: &ColumnDef, places: &[Option<Expr>], from: &[usize], outputs: &mut [Target]) -> Res<Bound> {
        let db = self.engine.ok_or_else(crate::no_transaction)?;
        let mut whole = Bound::new(Kind::Const(Value::Null), column.ty, 0);
        for &n in from {
            let (Some(Some(place)), Some(output)) = (places.get(n), outputs.get_mut(n)) else { continue; };
            let ExprKind::Function { name, args, .. } = &place.kind else { continue; };
            let path = name.strip_prefix("#put\0").unwrap_or("");
            // As for a whole column, literals borrow the type of their target.
            if output.bound.ty == Type::Unknown {
                let subs: Vec<usize> = args.iter().skip(1).map(|e| e.position).collect();
                let leaf = walk(db, path, column.ty, place.position, &subs)?;
                output.bound = self.fitted(output.bound.clone(), &leaf, place.position)?;
            }
            let mut bounds = vec![whole];
            for e in args.iter().skip(1) { bounds.push(self.bind(e)?); }
            bounds.push(Bound::new(Kind::Column(n), output.bound.ty, output.bound.pos));
            whole = self.placed(path, bounds, place.position)?;
        }
        Ok(whole)
    }
}

impl Engine {
    /// The column of each output of INSERT's query. Several may go to parts of one.
    pub(crate) fn output_columns(&self, table: &Table, s: &sql::Insert) -> Res<Vec<usize>> {
        let Some(columns) = s.columns.as_deref().filter(|_| !s.places.is_empty()) else {
            return self.insert_targets(table, s.columns.as_deref());
        };
        let mut seen: Vec<(usize, bool)> = Vec::new();
        for (ident, place) in columns.iter().zip(&s.places) {
            for index in self.insert_targets(table, Some(std::slice::from_ref(ident)))? {
                let part = place.is_some();
                if seen.iter().any(|&(i, other)| i == index && !(part && other)) {
                    return Err(SqlError::at(codes::DUPLICATE_COLUMN,
                        format!("column \"{}\" specified more than once", ident.name), ident.position));
                }
                seen.push((index, part));
            }
        }
        Ok(seen.into_iter().map(|(i, _)| i).collect())
    }
}

/// Evaluate `#ext#set@CODE`.
pub(crate) fn apply(db: &Engine, code: &str, args: &[Value], ty: Type) -> Res<Value> {
    let (value, rest) = args.split_last().ok_or_else(crate::no_transaction)?;
    let (old, subs) = rest.split_first().ok_or_else(crate::no_transaction)?;
    let steps: Vec<&str> = code.split(',').collect();
    replace(db, old.clone(), ty, &steps, subs, value)
}

/// `old` with the part at `steps` replaced. A missing row on the way is made of NULLs.
fn replace(db: &Engine, old: Value, ty: Type, steps: &[&str], subs: &[Value], value: &Value) -> Res<Value> {
    let Some((step, rest)) = steps.split_first() else { return Ok(value.clone()); };
    if let Some(n) = step.strip_prefix('.') {
        let mut parts = match old {
            Value::Record(_, parts, _) => parts,
            _ => db.row_columns(ty.oid()).ok_or_else(crate::no_transaction)?.into_iter().map(|c| (c.ty, Value::Null)).collect(),
        };
        let part = n.parse::<usize>().ok().and_then(|i| parts.get_mut(i)).ok_or_else(crate::no_transaction)?;
        let inner = std::mem::replace(&mut part.1, Value::Null);
        part.1 = replace(db, inner, part.0, rest, subs, value)?;
        return Ok(Value::Record(ty.oid(), parts, None));
    }
    let axes = step.strip_prefix('[').unwrap_or("");
    let width = axes.chars().fold(0usize, |n, c| n.saturating_add(match c { 'a' => 0, 'b' => 2, _ => 1 }));
    let mine = subs.get(..width).unwrap_or(subs);
    let mut args = vec![old];
    args.extend(mine.iter().cloned());
    // Nothing follows the subscripts of a jsonb or hstore value.
    if ty == Type::Jsonb || ty == Type::Hstore {
        args.push(value.clone());
        return if ty == Type::Jsonb { crate::row_compare::json_apply(true, &args) }
            else { crate::scalar::apply(db, "#ext#seti", &args, ty) };
    }
    let new = if rest.is_empty() { value.clone() } else {
        let inner = ty.element().unwrap_or(ty);
        let part = crate::arrays::apply(&format!("#get{}", axes), &args, inner)?;
        replace(db, part, inner, rest, subs.get(width..).unwrap_or_default(), value)?
    };
    args.push(new);
    crate::arrays::apply(&format!("#set{}", axes), &args, ty)
}
