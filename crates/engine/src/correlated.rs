//! Subqueries that compare a column of their own with one of the query
//! around them, as in `EXISTS (SELECT 1 FROM b WHERE b.aid = a.id)`.
//!
//! Read once for each outer row, their tables would be scanned as often.
//! From the second row on, the rows that pass the subquery's own conditions
//! are kept for the statement, by the values that have to be equal. The
//! subquery then runs over the few that match, and applies its whole WHERE
//! to them again. PostgreSQL gets there with semi-joins, hashed subplans
//! and Memoize.
//!
//! Whatever could make the kept rows differ from those that a new scan
//! gives, or raise an error that the plain way would not, leaves the
//! subquery to be read the plain way.

use super::*;
use bind::CmpOp;
use query::Plan;
use std::sync::Arc;

/// How much the kept rows of one subquery may take.
const KEPT_BYTES: usize = 128 * 1024 * 1024;

/// The rows of a subquery by the values that outer rows are compared with.
pub(crate) struct Matches {
    /// Conditions that read outer columns only.
    gates: Vec<Bound>,
    /// The outer sides of the equalities.
    keys: Vec<Bound>,
    places: BTreeMap<Vec<u8>, Arc<Vec<Row>>>,
    none: Arc<Vec<Row>>,
}

/// What a statement knows about one of its subqueries.
#[derive(Clone)]
pub(crate) enum Seen {
    /// It ran once, the plain way.
    Once,
    Plain,
    Kept(Arc<Matches>),
}

/// Which columns `b` reads: its own query's, before `width`, and outer ones.
/// `None` if it reads more than columns.
fn reads(b: &Bound, width: usize) -> Option<(bool, bool)> {
    match &b.kind {
        Kind::Agg(_) | Kind::OuterAgg(_) | Kind::Extra(_) | Kind::Grouping(_) => return None,
        kind => if let Some(i) = kind.column_slot() { return Some((i < width, i >= width)); },
    }
    let mut all = (false, false);
    for c in b.children() {
        let (own, outer) = reads(c, width)?;
        all = (all.0 || own, all.1 || outer);
    }
    Some(all)
}

/// Whether `b` gives the same value every time, from the first `width`
/// columns alone.
pub(super) fn local(b: &Bound, width: usize) -> bool {
    query::repeatable(b) && matches!(reads(b, width), Some((_, false)))
}

/// `None` when a part is NULL, which equals nothing.
fn key(e: &Execution, parts: &[Bound], row: &[Value]) -> Result<Option<Vec<u8>>, SqlError> {
    let mut key = Vec::new();
    for b in parts {
        let v = eval(e, b, row, &[])?;
        if v.is_null() { return Ok(None); }
        catalog::encode_key_part(&v, &mut key);
    }
    Ok(Some(key))
}

/// An error that the statement has to end with, whoever meets it.
fn final_error(e: &SqlError) -> bool { matches!(e.code, "57014" | "57P01" | "54001") }

impl Matches {
    /// `None` if the condition has no part that equates the two sides.
    fn collect(plan: &Plan, e: &Execution, outer: usize) -> Result<Option<Matches>, SqlError> {
        let width = plan.width;
        let (mut own, mut gates, mut keys, mut inner) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for term in access::terms(plan.filter.as_ref()) {
            if !query::repeatable(term) {
                // A nested query is left to the matching rows. Anything
                // else has to run as often as it would.
                if term.queries() { continue; }
                return Ok(None);
            }
            match reads(term, width) {
                Some((true, false)) => own.push(term.clone()),
                Some((false, _)) => gates.push(term.clone()),
                Some((true, true)) => if let Kind::Cmp(CmpOp::Eq, a, b) = &term.kind {
                    if a.ty != b.ty { continue; }
                    match (reads(a, width), reads(b, width)) {
                        (Some((true, false)), Some((false, true))) => { inner.push((**a).clone()); keys.push((**b).clone()); }
                        (Some((false, true)), Some((true, false))) => { inner.push((**b).clone()); keys.push((**a).clone()); }
                        _ => {}
                    }
                },
                None => {}
            }
        }
        if keys.is_empty() { return Ok(None); }
        let filter = own.into_iter().reduce(|a, b| Bound::new(Kind::And(Box::new(a), Box::new(b)), Type::Bool, 0));
        let mut places: BTreeMap<Vec<u8>, Vec<Row>> = BTreeMap::new();
        for mut row in plan.sources(filter).execute(&e.within(KEPT_BYTES), &[])? {
            e.engine.check_cancel()?;
            row.resize(width.saturating_add(outer), Value::Null);
            let Some(k) = key(e, &inner, &row)? else { continue; };
            row.truncate(width);
            places.entry(k).or_default().push(row);
        }
        Ok(Some(Matches { gates, keys, none: Arc::new(Vec::new()),
            places: places.into_iter().map(|(k, rows)| (k, Arc::new(rows))).collect() }))
    }

    fn find(&self, plan: &Plan, e: &Execution, outer: &[Value]) -> Result<Arc<Vec<Row>>, SqlError> {
        if self.places.is_empty() { return Ok(self.none.clone()); }
        let mut row = vec![Value::Null; plan.width];
        row.extend_from_slice(outer);
        for g in &self.gates {
            if !is_true(&eval(e, g, &row, &[])?) { return Ok(self.none.clone()); }
        }
        let found = key(e, &self.keys, &row)?.and_then(|k| self.places.get(&k));
        Ok(found.unwrap_or(&self.none).clone())
    }
}

impl Plan {
    /// Its sources' rows that pass `filter`, with every column.
    fn sources(&self, filter: Option<Bound>) -> Plan {
        let targets = (0..self.width).map(|i| Target { name: String::new(), bound: Bound::new(Kind::Column(i), Type::Text, 0),
            wire: None, origin: None, collation: 0 }).collect();
        Plan::reading(self.inputs.clone(), self.width, filter, targets)
    }

    /// The rows that can pass WHERE beside `outer`, as far as the statement
    /// keeps them; `None` if the sources have to be read.
    pub(super) fn matching(&self, e: &Execution, outer: &[Value]) -> Result<Option<Arc<Vec<Row>>>, SqlError> {
        let Some(id) = self.id.0 else { return Ok(None); };
        if outer.is_empty() || self.filter.is_none() || self.alone() { return Ok(None); }
        let seen = e.memo()?.matches.get(&id).cloned();
        let next = match seen {
            Some(Seen::Plain) => return Ok(None),
            Some(Seen::Kept(m)) => return match m.find(self, e, outer) {
                Err(error) if !final_error(&error) => Ok(None),
                found => found.map(Some),
            },
            None => if self.steady(e) { Seen::Once } else { Seen::Plain },
            Some(Seen::Once) => {
                let meter = &e.engine.memory;
                let mark = meter.mark();
                let found = Matches::collect(self, e, outer.len());
                let held = meter.mark().saturating_sub(mark);
                meter.release(mark);
                match found {
                    Ok(Some(m)) if meter.keep(held).is_ok() => Seen::Kept(Arc::new(m)),
                    Err(error) if final_error(&error) => return Err(error),
                    _ => Seen::Plain,
                }
            }
        };
        let kept = matches!(next, Seen::Kept(_));
        e.memo()?.matches.insert(id, next);
        if kept { self.matching(e, outer) } else { Ok(None) }
    }

    /// Whether another scan of its sources gives the same rows.
    fn steady(&self, e: &Execution) -> bool {
        self.joins_only() && self.marks.is_empty() && !self.inputs.is_empty() && self.inputs.iter().all(|i| i.steady(e))
    }
}
