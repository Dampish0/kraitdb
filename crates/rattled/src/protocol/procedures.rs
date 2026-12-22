//! `CALL` and `DO` outside of a transaction block, which may COMMIT and ROLLBACK.
//! The engine is lent to the statement, and comes back to the batch for as
//! long as one transaction ends and the next begins.
use super::*;
use crate::batch::Batch;

struct Turning<'s, 'a> {
    batch: &'s mut Batch<'a>,
    stream: &'s Arc<TcpStream>,
    statement: &'s Statement,
    text: &'s str,
}

impl Turning<'_, '_> {
    /// The next transaction. A chained one gets the characteristics of the last.
    fn begin(&mut self, chained: Option<(String, bool, bool)>) -> Result<Engine, SqlError> {
        let mode = chained.as_ref().map(|c| c.0.as_str());
        self.batch.note_statement(self.statement, self.stream, self.text, mode)?;
        if let Some((_, read_only, deferrable)) = chained { self.batch.settings.resume(read_only, deferrable); }
        let mut db = self.batch.lend()?;
        match db.begin_batch() {
            Ok(()) => Ok(db),
            Err(e) => {
                db.clear_probe();
                self.batch.give_back(db);
                Err(e)
            }
        }
    }
}

impl engine::Turn for Turning<'_, '_> {
    fn turn(&mut self, db: &mut Engine, commit: bool, chain: bool) -> Result<(), SqlError> {
        if commit { db.finish_turn()?; }
        let chained = if chain { Some(db.settings.characteristics()) } else { None };
        self.batch.settings = db.settings.clone();
        let hollow = db.hollow();
        self.batch.give_back(std::mem::replace(db, hollow));
        self.batch.finish(commit, Some(self.stream))?;
        *db = self.begin(chained)?;
        Ok(())
    }
}

impl Session<'_> {
    /// Whether `statement` may end the transaction it runs in: nothing else
    /// belongs to that transaction.
    pub(super) fn turns(&self, statement: &Statement) -> bool {
        self.batch.status == b'I' && !self.batch.implicit_block && !self.batch.pending() && Engine::turns(statement)
    }

    pub(super) fn run_turning(&mut self, stream: &Arc<TcpStream>, out: &mut Vec<u8>, statement: &Statement, text: &str,
                              params: Option<(&[u32], Vec<Value>)>) -> Result<QueryResult, Failure> {
        self.batch.note_statement(statement, stream, text, None)?;
        let mut db = self.batch.lend()?;
        let mut turning = Turning { batch: &mut self.batch, stream, statement, text };
        let result = db.execute_turning(statement, params, &mut turning);
        // The probe holds the connection, which the reply needs for itself.
        db.clear_probe();
        if result.is_err() { error_notices(out, &db, &self.text); }
        // A transaction that could not end or begin has left the engine there.
        if !self.batch.lent() { return Ok(result?); }
        if result.is_ok() { self.batch.settings = db.settings.clone(); }
        self.batch.give_back(db);
        Ok(result?)
    }
}
