//! Which commits the statements of a routine see on the concurrent path.
//!
//! In READ COMMITTED every statement of a VOLATILE routine reads the newest
//! commits, as each has a snapshot of its own in PostgreSQL. A STABLE or
//! IMMUTABLE one reads what the statement that called it reads. So does any
//! routine that a query calls while it goes through rows: the query must not
//! have its tables change under it. For the same reason such a routine can't
//! write there, and the whole statement runs again on the serialized path.
use super::*;

#[derive(Default)]
pub(super) struct Reading {
    /// A query is reading rows around the routine that runs here.
    pub nested: bool,
    /// The routine is STABLE or IMMUTABLE.
    pub steady: bool,
    /// The running SELECT is a list of expressions that reads no table.
    pub alone: std::cell::Cell<bool>,
}

impl Engine {
    /// A statement of a routine starts.
    pub(super) fn advance(&mut self) -> Result<(),SqlError> {
        if self.reading.nested || self.reading.steady { return Ok(()); }
        self.renew()
    }

    /// Read the newest commits from here on, unless the isolation level or
    /// the serialized path fixes what is read.
    pub(super) fn renew(&mut self) -> Result<(),SqlError> {
        self.batch.get_mut().as_mut().ok_or_else(no_transaction)?.refresh_write()
    }

    /// Run a SELECT of a routine. An expression such as `new.v + 1` reads
    /// nothing, so it does without the newest commits.
    pub(super) fn select_advanced(&mut self,plan:&query::Plan) -> Result<Vec<Row>,SqlError> {
        let alone = plan.tableless();
        if !alone || plan.targets.iter().map(|t| &t.bound).chain(&plan.filter).any(Bound::can_call) { self.advance()?; }
        let before = self.reading.alone.replace(alone);
        let rows = plan.execute(&Execution::new(self),&[]);
        self.reading.alone.set(before);
        rows
    }
}
