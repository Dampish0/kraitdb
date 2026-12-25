//! ANALYZE beside writers. Each table is read from a snapshot, holding no
//! writer off, and a second transaction takes the writer's place only to store
//! the result. As in PostgreSQL every table is committed on its own, so this
//! runs only outside of a transaction block.

use crate::batch::Batch;
use engine::{AnalyzeSample, AnalyzeTarget, Engine, QueryResult};
use sql::{Maintain, Statement};
use std::sync::Arc;
use tls::Stream as TcpStream;
use types::SqlError;

/// Whether an ANALYZE that begins now can commit table by table.
pub fn beside_writers(batch: &Batch) -> bool {
    batch.status == b'I' && !batch.implicit_block && !batch.pending() && !batch.standby()
        && batch.settings.value("default_transaction_read_only") != Some("on")
}

/// Run `work` in a transaction of its own.
fn step<T>(batch: &mut Batch, stream: &Arc<TcpStream>, statement: &Statement, text: &str,
    work: impl FnOnce(&mut Engine) -> Result<T, SqlError>) -> Result<T, SqlError> {
    let result = batch.note_statement(statement, stream, text, Some("read committed")).and_then(|_| {
        let db = batch.acquire()?;
        let done = work(db);
        db.clear_probe();
        done
    });
    let finished = batch.finish(result.is_ok(), Some(stream));
    let value = result?;
    finished?;
    Ok(value)
}

/// What a transaction that only reads is begun as.
fn reading() -> Result<Statement, SqlError> {
    sql::parse("SELECT")?.into_iter().next()
        .ok_or_else(|| SqlError::new("XX000", "no statement".to_string()))
}

/// Analyze one table. `pause` is asked while it is read whether to go on;
/// `before_store` prepares the wait for the writer's place.
pub fn table(batch: &mut Batch, stream: &Arc<TcpStream>, statement: &Statement, spec: &Maintain, target: &AnalyzeTarget,
    automatic: bool, pause: &dyn Fn() -> Result<(), SqlError>, before_store: &dyn Fn(&mut Batch) -> Result<(), SqlError>)
    -> Result<Vec<engine::Notice>, SqlError> {
    // A temporary table's rows are read where they are stored from.
    let sample: Option<AnalyzeSample> = if target.temporary() { None } else {
        match step(batch, stream, &reading()?, "SELECT", |db| db.analyze_read(spec, target, pause))? {
            Some(sample) => Some(sample),
            None => return Ok(Vec::new()),
        }
    };
    before_store(batch)?;
    // Statistics change no definition that a writer's work depends on.
    batch.statistics = true;
    let stored = step(batch, stream, statement, "ANALYZE", |db| {
        let sample = match sample {
            Some(sample) => Some(sample),
            None => db.analyze_read(spec, target, pause)?,
        };
        match sample { Some(sample) => db.analyze_write(sample, automatic), None => Ok(Vec::new()) }
    });
    batch.statistics = false;
    stored
}

/// The whole of an ANALYZE command.
pub fn command(batch: &mut Batch, stream: &Arc<TcpStream>, statement: &Statement, spec: &Maintain)
    -> Result<QueryResult, SqlError> {
    let (targets, mut result) = step(batch, stream, &reading()?, "SELECT", |db| db.analyze_targets(spec))?;
    for target in &targets {
        batch.check_cancel()?;
        result.notices.extend(table(batch, stream, statement, spec, target, false, &|| Ok(()), &|_| Ok(()))?);
    }
    Ok(result)
}
