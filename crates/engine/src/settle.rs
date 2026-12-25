//! What follows a statement's writes: its foreign keys, deferred uniqueness
//! and AFTER triggers. The statements of one `WITH` leave all of this until
//! the last of them has run, as in PostgreSQL.
use super::*;
use plpgsql::{Trigger,Var};

/// An AFTER ROW trigger's call: its function and arguments, the transition
/// tables that it reads, and how it can be deferred.
pub(super) type Call = (u32,Vec<Var>,Option<transition::Wants>,Option<constraint_triggers::Deferral>);

/// What the rows that a statement wrote in one table leave to do.
pub(super) struct Rows {
    /// The table that the statement names, whose row type `captured` has.
    pub named: u32,
    /// The tables that store the rows.
    pub tables: BTreeSet<u32>,
    pub edits: Vec<trigger::Edit>,
    pub calls: Vec<Call>,
    pub captured: transition::Captured,
}

/// The AFTER STATEMENT triggers of one table and event.
pub(super) struct Closing {
    pub named: u32,
    pub op: &'static str,
    pub triggers: Vec<(Trigger,Option<Bound>)>,
    /// They fire when this many of `Rest::rows` have had their row triggers.
    pub after: usize,
}

/// In the order of the writes.
#[derive(Default)]
pub(super) struct Rest {
    pub rows: Vec<Rows>,
    pub closing: Vec<Closing>,
}

impl Rest {
    /// The main statement of a `WITH` has run. What it read was written
    /// along with it, so those statement triggers wait for its rows.
    pub fn main_done(&mut self) {
        let done = self.rows.len();
        for c in &mut self.closing { c.after = done; }
    }
}

impl Engine {
    /// The running statement has written its rows. Do what is left, or leave
    /// it to the end of the `WITH` that it belongs to.
    pub(super) fn conclude(&mut self, mut rest: Rest) -> Result<(),SqlError> {
        if self.images.get_mut().command != 0 { self.journal.written(); }
        if let Some(waiting) = &mut self.changes.get_mut().waiting {
            waiting.rows.extend(rest.rows);
            for c in &mut rest.closing { c.after = waiting.rows.len(); }
            waiting.closing.extend(rest.closing);
            return Ok(());
        }
        for c in &mut rest.closing { c.after = c.after.min(rest.rows.len()); }
        self.settle_rest(rest)
    }

    fn settle_rest(&mut self, rest: Rest) -> Result<(),SqlError> {
        let mut captured: BTreeMap<u32,transition::Captured> = BTreeMap::new();
        let (mut edits,mut calls) = (Vec::new(),Vec::new());
        for (group,mut r) in rest.rows.into_iter().enumerate() {
            for t in r.tables.iter().filter_map(|&oid| self.tables.of(oid)) {
                for x in &t.indexes {
                    if let Some(mode) = x.extra.options.mode { self.timing.mark(x.oid,mode); }
                }
            }
            captured.entry(r.named).or_default().append(&mut r.captured);
            edits.append(&mut r.edits);
            let named = r.named;
            calls.extend(r.calls.into_iter().map(|c| (group,named,c)));
        }
        self.foreign_changes(&edits)?;
        self.recheck(false)?;
        let none = transition::Captured::default();
        let mut made: BTreeMap<(u32,transition::Wants),transition::Relations> = BTreeMap::new();
        // Of several statements that did the same to a table, the last one's fire.
        let mut last = BTreeMap::new();
        for (i,c) in rest.closing.iter().enumerate() { last.insert((c.named,c.op),i); }
        let mut closing: std::collections::VecDeque<Closing> = Default::default();
        let keep: BTreeSet<usize> = last.into_values().collect();
        for (i,c) in rest.closing.into_iter().enumerate() { if keep.contains(&i) { closing.push_back(c); } }
        for (group,named,(function,vars,wants,deferral)) in calls {
            while closing.front().map_or(false,|c| c.after <= group) {
                if let Some(c) = closing.pop_front() {
                    self.statement_triggers(c.op,&c.triggers,false,captured.get(&c.named).unwrap_or(&none))?;
                }
            }
            let vars = match deferral {
                Some(of) => match self.timing.defer(of,function,vars) { Some(vars) => vars, None => continue },
                None => vars,
            };
            let relations = wants.map(|w| made.entry((named,w.clone()))
                .or_insert_with(|| w.relations(captured.get(&named).unwrap_or(&none))).clone()).unwrap_or_default();
            self.invoke_trigger(function,vars,relations)?;
        }
        for c in closing {
            self.statement_triggers(c.op,&c.triggers,false,captured.get(&c.named).unwrap_or(&none))?;
        }
        Ok(())
    }

    /// Fire the statement triggers, whose transition tables are in `captured`.
    pub(super) fn statement_triggers(&mut self, op: &str, triggers: &[(Trigger,Option<Bound>)], before: bool,
        captured: &transition::Captured) -> Result<(),SqlError> {
        for (t,condition) in triggers {
            if t.row || t.before != before { continue; }
            if let Some(vars) = self.trigger_vars(t,condition,op,None,None)? {
                let relations = transition::Wants::of(t,op).map(|w| w.relations(captured)).unwrap_or_default();
                self.invoke_trigger(t.function_oid,vars,relations)?;
            }
        }
        Ok(())
    }
}
