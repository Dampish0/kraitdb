//! Operands that several tests read: `CASE x WHEN a WHEN b`, `x IN (a, b)` and
//! `x BETWEEN a AND b`. A small one is copied into each test, which is the
//! form that indexes, joins and partitions look for. Any other is evaluated
//! once and held for the tests. Copies of it would do its work again, and
//! those of nested expressions would double at every level.
//!
//! Also the limit on the copies of whole sub-queries that a plan makes.
use super::*;
use crate::bind::{Binder, Bound, Kind};

/// The most parts that an operand may have and still be copied.
const SMALL: usize = 32;

/// The most sub-queries that a query holds once it copies one, copies of
/// copies included.
const MAX_WEIGHT: usize = 4096;

impl Binder<'_> {
    /// Whether to hold `b`. A volatile call counts if PostgreSQL makes it `once`.
    fn heavy(&self, b: &Bound, once: bool) -> bool {
        let mut stack = vec![b];
        let mut parts = 0usize;
        while let Some(b) = stack.pop() {
            parts = parts.saturating_add(1);
            if parts > SMALL || b.plan().is_some() { return true; }
            let fixed = match &b.kind {
                Kind::User(oid, _) => self.engine.and_then(|db| db.objects.functions.get(oid)).map_or(false, |f| f.volatility == "immutable"),
                _ => query::steady(b),
            };
            if once && !fixed { return true; }
            stack.extend(b.children());
        }
        false
    }

    /// What tests should read for `b`: itself, or its place among `values`.
    /// The columns of a written row are held one by one.
    pub(crate) fn hold(&self, b: Bound, once: bool, values: &mut Vec<Bound>) -> Bound {
        if let Kind::Call(name, cells) = &b.kind {
            if name == "#row" {
                let cells = cells.iter().map(|c| self.hold_one(c.clone(), once, values)).collect();
                return Bound { kind: Kind::Call(name.clone(), cells), ty: b.ty, typmod: b.typmod, pos: b.pos };
            }
        }
        self.hold_one(b, once, values)
    }

    fn hold_one(&self, b: Bound, once: bool, values: &mut Vec<Bound>) -> Bound {
        if b.ty == Type::Unknown || !self.heavy(&b, once) { return b; }
        let held = Bound { kind: Kind::Held(values.len(), builtin::wire(&b)), ty: b.ty, typmod: b.typmod, pos: b.pos };
        values.push(b);
        held
    }
}

/// `test` with the values that it reads.
pub(crate) fn once(values: Vec<Bound>, test: Bound) -> Bound {
    if values.is_empty() { return test; }
    Bound { ty: test.ty, typmod: test.typmod, pos: test.pos, kind: Kind::Once { values, test: Box::new(test) } }
}

pub(crate) fn evaluate(engine: &Execution, values: &[Bound], test: &Bound, row: &[Value], aggregates: &[Value]) -> Result<Value, SqlError> {
    let mut found = Vec::new();
    for v in values { found.push(eval::eval(engine, v, row, aggregates)?); }
    let before = {
        let mut held = engine.held.try_borrow_mut().map_err(|_| no_transaction())?;
        let before = held.len();
        held.extend(found.into_iter().rev());
        before
    };
    let result = eval::eval(engine, test, row, aggregates);
    engine.held.try_borrow_mut().map_err(|_| no_transaction())?.truncate(before);
    result
}

/// Value `i` of the innermost [`Kind::Once`]. Its first value is on top.
pub(crate) fn value(engine: &Execution, i: usize) -> Result<Value, SqlError> {
    let held = engine.held.try_borrow().map_err(|_| no_transaction())?;
    held.iter().rev().nth(i).cloned().ok_or_else(no_transaction)
}

/// The sub-queries in `b`, with all that they hold.
pub(crate) fn weight(b: &Bound) -> usize {
    let mut stack = vec![b];
    let mut sum = 0usize;
    while let Some(b) = stack.pop() {
        if let Some(plan) = b.plan() { sum = sum.saturating_add(plan.weight()); }
        stack.extend(b.children());
    }
    sum
}

pub(crate) fn too_heavy(weight: usize) -> Result<(), SqlError> {
    if weight <= MAX_WEIGHT { return Ok(()); }
    Err(SqlError::new("54001", "statement is too complex".to_string())
        .with_hint("Sub-queries that are repeated by GROUP BY, ORDER BY or WITH RECURSIVE are nested too deeply.".to_string()))
}
