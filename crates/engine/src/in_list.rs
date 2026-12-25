//! `x IN (a, b, …)` over constants, and `x = ANY (array)` and
//! `x <> ALL (array)` over a constant array.
//!
//! A long list is looked up rather than compared item by item: its values
//! are kept for the statement, as those of an `IN (SELECT …)` are. An index
//! or the bounds of partitions see an array as the list of its elements.
use super::*;
use crate::bind::{Bound, CmpOp, Kind};
use query::Members;
use std::borrow::Cow;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

/// From how many items on a list is looked up. PostgreSQL hashes from 9 on.
const LONG: usize = 9;

/// What `= ANY (array)` and `<> ALL (array)` call.
pub(crate) const ANY: &str = "#ext#any=";
const ALL: &str = "#ext#all<>";

/// Which values the list has, for a list that has the same ones all through
/// a statement. It says nothing about what they are, so all are equal.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Listed(Option<u64>);

impl PartialEq for Listed {
    fn eq(&self, _: &Listed) -> bool { true }
}

impl Listed {
    /// An identity that no other list of this process has: cached expressions
    /// of several sessions can meet in one statement.
    fn new() -> Listed {
        static LAST: AtomicU64 = AtomicU64::new(0);
        Listed(Some(LAST.fetch_add(1, Ordering::Relaxed)))
    }
}

/// `x IN (…)`, or `NOT IN`, by its tests.
pub(crate) fn list(tests: Vec<Bound>, negated: bool, pos: usize) -> Bound {
    let known = if tests.len() >= LONG && plain(&tests) { Listed::new() } else { Listed(None) };
    Bound::new(Kind::InList { tests, negated, known }, Type::Bool, pos)
}

/// Whether every test compares the same operand with a constant in a type
/// whose equal values have equal keys.
fn plain(tests: &[Bound]) -> bool {
    let mut first: Option<&Bound> = None;
    for t in tests {
        let Kind::Cmp(CmpOp::Eq, x, item) = &t.kind else { return false; };
        if !fixed(item) || !keyed(x.ty, item.ty) { return false; }
        match first {
            Some(f) => if !(f == &**x) { return false; },
            None => first = Some(&**x),
        }
    }
    true
}

fn keyed(a: Type, b: Type) -> bool {
    use Type::*;
    let whole = |t: Type| matches!(t, Int2 | Int4 | Int8);
    whole(a) && whole(b) || a == b && matches!(a, Bool | Numeric | Float4 | Float8 | Text | Bpchar | Citext | Uuid | Bytea
        | Date | Time | Timestamp | Timestamptz | Money)
}

/// Whether `b` has one value for the whole statement, whatever the row.
fn fixed(b: &Bound) -> bool {
    match &b.kind {
        Kind::Const(_) | Kind::NumericLiteral(_) | Kind::Param(_) | Kind::Stable(..) => true,
        Kind::Cast { operand, .. } => fixed(operand),
        Kind::Call(name, items) if name == "array" => {
            for i in items { if !fixed(i) { return false; } }
            true
        }
        _ => false,
    }
}

/// `x = ANY (array)` and `x <> ALL (array)` as lists, if the array is
/// constant. Anything else stays as it is.
pub(crate) fn quantified(b: Bound) -> Bound {
    let negated = match &b.kind {
        Kind::Call(name, args) if name == ANY || name == ALL => match args.as_slice() {
            [_, array] if fixed(array) => Some(name == ALL),
            _ => None,
        },
        _ => None,
    };
    let Some(negated) = negated else { return b; };
    let Bound { kind, ty, typmod, pos } = b;
    let Kind::Call(_, args) = kind else { return Bound { kind, ty, typmod, pos }; };
    let known = match args.as_slice() {
        [x, array] if array.ty.element().is_some_and(|t| keyed(x.ty, t)) => Listed::new(),
        _ => Listed(None),
    };
    let test = Bound { kind: Kind::Call(ANY.to_string(), args), ty, typmod, pos };
    Bound { kind: Kind::InList { tests: vec![test], negated, known }, ty, typmod, pos }
}

/// The operand and the array of a list that [`quantified`] made.
pub(crate) fn array(tests: &[Bound]) -> Option<(&Bound, &Bound)> {
    let [Bound { kind: Kind::Call(name, args), .. }] = tests else { return None; };
    match args.as_slice() {
        [x, array] if name == ANY => Some((x, array)),
        _ => None,
    }
}

/// The comparisons of which one has to hold, for an index or for the bounds
/// of partitions. `None` if the array isn't known.
pub(crate) fn tests<'b>(engine: &Execution, tests: &'b [Bound]) -> Option<Cow<'b, [Bound]>> {
    let Some((x, items)) = array(tests) else { return Some(Cow::Borrowed(tests)); };
    let ty = items.ty.element()?;
    let found = if matches!(items.kind, Kind::Call(..)) { eval::eval(engine, items, &[], &[]).ok()? } else { access::literal(engine, items, items.ty)? };
    let Value::Array(_, found) = found else { return None; };
    // An index on a narrower integer still finds the values.
    let x = match &x.kind {
        Kind::Cast { operand, truncate: None } if keyed(Type::Int8, operand.ty) && keyed(Type::Int8, x.ty) => &**operand,
        _ => x,
    };
    let mut out = Vec::new();
    // NULL equals nothing.
    for v in found.unnest().flatten() {
        let item = Bound::new(Kind::Const(v.clone()), ty, items.pos);
        out.push(Bound::new(Kind::Cmp(CmpOp::Eq, Box::new(x.clone()), Box::new(item)), Type::Bool, x.pos));
    }
    Some(Cow::Owned(out))
}

/// The values of the list. `None` if one can't be computed, which is left to
/// the comparison that needs it.
fn members(engine: &Execution, tests: &[Bound]) -> Result<Option<Members>, SqlError> {
    let mut found = Members::default();
    if let Some((_, items)) = array(tests) {
        match eval::eval(engine, items, &[], &[]) {
            Ok(Value::Array(_, items)) => for v in items.unnest() {
                found.add(engine, v.as_ref().unwrap_or(&Value::Null))?;
            },
            _ => return Ok(None),
        }
        return Ok(Some(found));
    }
    for t in tests {
        let Kind::Cmp(_, _, item) = &t.kind else { return Ok(None); };
        let Ok(v) = eval::eval(engine, item, &[], &[]) else { return Ok(None); };
        found.add(engine, &v)?;
    }
    Ok(Some(found))
}

pub(crate) fn evaluate(engine: &Execution, tests: &[Bound], known: Listed, row: &[Value], aggregates: &[Value]) -> Result<Option<bool>, SqlError> {
    if let Some(id) = known.0 {
        let kept = engine.memo()?.lists.get(&id).cloned();
        let kept = match kept {
            Some(kept) => kept,
            None => {
                let made = Arc::new(members(engine, tests)?);
                engine.memo()?.lists.insert(id, made.clone());
                made
            }
        };
        let x = match tests.first().map(|t| &t.kind) {
            Some(Kind::Cmp(_, x, _)) => Some(&**x),
            _ => array(tests).map(|a| a.0),
        };
        if let (Some(kept), Some(x)) = (kept.as_ref(), x) {
            return Ok(kept.contains(&eval::eval(engine, x, row, aggregates)?));
        }
    }
    let mut null = false;
    for test in tests {
        match eval::as_bool(&eval::eval(engine, test, row, aggregates)?) {
            Some(true) => return Ok(Some(true)),
            Some(false) => {}
            None => null = true,
        }
    }
    Ok(if null { None } else { Some(false) })
}
