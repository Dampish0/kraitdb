//! One store transaction can span frames, including a suspended portal or
//! COPY FROM. Reserve the writer, but never hold its mutex over socket I/O.

use engine::{Description, Engine, Schema};
use sql::Statement;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use types::SqlError;

pub struct Writer {
    pub engine: Engine,
    reserved: bool,
}

pub struct Shared {
    writer: Mutex<Writer>,
    available: Condvar,
    schema: Mutex<Schema>,
}

impl Shared {
    pub fn new(engine: Engine) -> Shared {
        Shared {
            schema: Mutex::new(engine.schema()),
            writer: Mutex::new(Writer { engine, reserved: false }),
            available: Condvar::new(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Writer> {
        self.writer.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn close(&self) -> Result<(), SqlError> {
        self.lock().engine.close()
    }
}

/// I includes an implicit transaction until Query completion or Sync.
/// E is local to the session. A failed block releases the writer immediately.
pub struct Batch<'a> {
    pub settings: engine::Settings,
    saved: Option<engine::Settings>,
    shared: &'a Shared,
    pub status: u8,
    active: bool,
    refresh: bool,
    ddl: bool,
    pub cancel: Arc<AtomicBool>,
}

impl<'a> Batch<'a> {
    pub fn new(shared: &'a Shared, cancel: Arc<AtomicBool>) -> Batch<'a> {
        Batch { settings: engine::Settings::new(""), saved: None, shared, status: b'I', active: false, refresh: true, ddl: false, cancel }
    }

    pub fn check_cancel(&self) -> Result<(), SqlError> {
        if self.settings.expired()? {
            self.cancel.store(true, Ordering::Relaxed);
            return Err(SqlError::new("57014", "canceling statement due to statement timeout".to_string()));
        }
        if self.cancel.load(Ordering::Relaxed) {
            return Err(SqlError::new("57014", String::from("canceling statement due to user request")));
        }
        Ok(())
    }

    /// Parse without reserving the single writer. A multiplexed client may
    /// be waiting for ParseComplete before it can service the current owner.
    pub fn describe(&self, stmt: &Statement, types: &[u32]) -> Result<Description, SqlError> {
        if self.active {
            self.shared.lock().engine.describe(stmt, types)
        } else {
            self.shared.schema.lock().unwrap_or_else(|e| e.into_inner()).describe_in(stmt, types, &self.settings)
        }
    }

    pub fn acquire(&mut self) -> Result<MutexGuard<'a, Writer>, SqlError> {
        let mut writer = self.shared.lock();
        if !self.active {
            while writer.reserved {
                writer = self.shared.available.wait(writer).unwrap_or_else(|e| e.into_inner());
            }
            self.saved = Some(self.settings.clone());
            writer.reserved = true;
            self.active = true;
            writer.engine.set_cancel(Some(Arc::clone(&self.cancel)));
            writer.engine.begin_batch()?;
        }
        self.check_cancel()?;
        if std::mem::take(&mut self.refresh) { writer.engine.settings = self.settings.clone(); }
        Ok(writer)
    }

    /// Undo must proceed even when cancellation is the reason for failure.
    pub fn rollback_copy(&self, target: &engine::CopyTarget) -> Result<(), SqlError> {
        self.shared.lock().engine.rollback_copy(target)
    }

    pub fn note_statement(&mut self, stmt: &Statement) {
        self.refresh = true;
        self.ddl |= matches!(stmt, Statement::CreateTable(_) | Statement::DropTable(_) | Statement::Alter(..));
    }

    /// Publish only successfully committed definitions, before waking a
    /// waiter. Failed begin (including catalog reload) needs cleanup too.
    pub fn finish(&mut self, commit: bool) -> Result<(), SqlError> {
        let ddl = std::mem::take(&mut self.ddl);
        if !std::mem::take(&mut self.active) { return Ok(()); }
        let mut writer = self.shared.lock();
        let result = writer.engine.end_batch(commit);
        if let Some(saved) = self.saved.take() {
            if !commit || result.is_err() { self.settings = saved; }
        }
        writer.engine.set_cancel(None);
        if commit && ddl && result.is_ok() {
            *self.shared.schema.lock().unwrap_or_else(|e| e.into_inner()) = writer.engine.schema();
        }
        writer.reserved = false;
        self.shared.available.notify_all();
        result
    }
}

impl Drop for Batch<'_> {
    fn drop(&mut self) {
        if let Err(e) = self.finish(false) { eprintln!("kraitd: disconnect rollback: {}", e.message); }
    }
}
