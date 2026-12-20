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
    pub node: Arc<repl::Node>,
    pub replication_user: Option<String>,
    writer: Mutex<Writer>,
    available: Condvar,
    schema: Mutex<Schema>,
}

impl Shared {
    pub fn new(engine: Engine, node: Arc<repl::Node>, replication_user: Option<String>) -> Shared {
        Shared {
            node, replication_user,
            schema: Mutex::new(engine.schema()),
            writer: Mutex::new(Writer { engine, reserved: false }),
            available: Condvar::new(),
        }
    }

    pub fn admission(&self,user:&str) -> Result<engine::Admission,SqlError> {
        self.schema.lock().unwrap_or_else(|e|e.into_inner()).admission(user)
    }

    fn lock(&self) -> MutexGuard<'_, Writer> {
        self.writer.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn exclusive(&self) -> MutexGuard<'_, Writer> {
        let mut writer = self.lock();
        while writer.reserved {
            writer = self.available.wait(writer).unwrap_or_else(|e| e.into_inner());
        }
        writer
    }

    pub fn promote(&self) -> Result<(), SqlError> {
        self.node.promote(self.exclusive().engine.store()?)
    }

    pub fn close(&self) -> Result<(), SqlError> {
        self.lock().engine.close()
    }
}

impl repl::Host for Shared {
    fn snapshot(&self, pid: u32) -> Result<repl::Snapshot, SqlError> {
        self.node.snapshot(self.exclusive().engine.store()?, pid)
    }

    fn stop_backup(&self) -> Result<u64, SqlError> {
        self.node.publish(self.exclusive().engine.store()?)
    }

    fn install(&self, history: &repl::History, input: &mut std::fs::File, start: u64, end: u64)
        -> Result<(), SqlError> {
        let mut writer = self.exclusive();
        self.node.install(writer.engine.store()?, history, input, start, end)?;
        if start != end {
            writer.engine.reload()?;
            *self.schema.lock().unwrap_or_else(|e| e.into_inner()) = writer.engine.schema();
        }
        Ok(())
    }
}

/// I includes an implicit transaction until Query completion or Sync.
/// E is local to the session. A failed subtransaction retains its writer until rollback.
pub struct Batch<'a> {
    pub settings: engine::Settings,
    saved: Option<engine::Settings>,
    shared: &'a Shared,
    pub status: u8,
    admin: bool,
    pub canceled_wait: bool,
    active: bool,
    begin_lsn: u64,
    refresh: bool,
    ddl: bool,
    local: engine::Temporary,
    plans: engine::Plans,
    pub cancel: Arc<AtomicBool>,
}

impl<'a> Batch<'a> {
    pub fn new(shared: &'a Shared, cancel: Arc<AtomicBool>, admin: bool) -> Batch<'a> {
        Batch { local: engine::Temporary::default(),settings: engine::Settings::new(""), saved: None, refresh: true,
            shared, admin, canceled_wait: false, status: b'I', begin_lsn: 0, active: false, ddl: false, plans: engine::Plans::default(), cancel }
    }

    pub fn recoverable(&self) -> bool {
        self.active && self.shared.lock().engine.has_savepoints()
    }

    pub fn standby(&self) -> bool { self.shared.node.standby() }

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
            self.shared.schema.lock().unwrap_or_else(|e| e.into_inner()).describe_local(stmt, types, &self.settings,&self.local)
        }
    }

    pub fn acquire(&mut self) -> Result<MutexGuard<'a, Writer>, SqlError> {
        let mut writer = self.shared.lock();
        if !self.active {
            while writer.reserved {
                writer = self.shared.available.wait(writer).unwrap_or_else(|e| e.into_inner());
            }
            self.settings.begin(self.standby());
            self.saved = Some(self.settings.clone());
            writer.reserved = true;
            self.active = true;
            writer.engine.set_admin(self.admin);
            writer.engine.set_plans(self.plans.clone());
            writer.engine.set_cancel(Some(Arc::clone(&self.cancel)));
            let began = writer.engine.begin_batch();
            writer.engine.attach(&mut self.local);
            began?;
            self.begin_lsn = writer.engine.store()?.position()?;
        }
        self.check_cancel()?;
        if std::mem::take(&mut self.refresh) { writer.engine.settings = self.settings.clone(); }
        writer.engine.refresh_identity()?;
        Ok(writer)
    }

    /// Undo must proceed even when cancellation is the reason for failure.
    pub fn rollback_copy(&self, target: &engine::CopyTarget) -> Result<(), SqlError> {
        self.shared.lock().engine.rollback_copy(target)
    }

    pub fn note_statement(&mut self, stmt: &Statement) {
        self.refresh = true;
        self.ddl |= matches!(stmt, Statement::Sequence { .. } | Statement::DropSequence(_) | Statement::ViewOwner(..) | Statement::ViewSecurity(..) | Statement::Owner(..) | Statement::TypeDdl(..) | Statement::DropType(..) | Statement::View(_) | Statement::AlterView(..) | Statement::Refresh(..)
            | Statement::DropView(..) | Statement::Temporary(..) | Statement::TableAs(..) | Statement::CreateTable(_) | Statement::DropTable(_) | Statement::Alter(..)
            | Statement::CreateIndex(_) | Statement::DropIndex(_) | Statement::CreateSchema(..)
            | Statement::DropSchema(..) | Statement::RenameSchema(..) | Statement::Comment(..) | Statement::Routine(_) | Statement::Call(_));
    }

    /// Publish only successfully committed definitions, before waking a
    /// waiter. Failed begin (including catalog reload) needs cleanup too.
    pub fn finish(&mut self, commit: bool) -> Result<(), SqlError> {
        let ddl = std::mem::take(&mut self.ddl);
        if !std::mem::take(&mut self.active) { return Ok(()); }
        let mut writer = self.shared.lock();
        // A sequence-only writer has redo but no transaction decision.
        let cached_read = writer.engine.took_cached_value();
        let result = writer.engine.end_batch(commit);
        self.local = writer.engine.detach();
        if let Some(saved) = self.saved.take() {
            if !commit || result.is_err() { self.settings = saved; }
        }
        writer.engine.set_cancel(None);
        if commit && (ddl || writer.engine.catalog_changed()) && result.is_ok() {
            writer.engine.catalog_published();
            *self.shared.schema.lock().unwrap_or_else(|e| e.into_inner()) = writer.engine.schema();
        }
        let published = result.and_then(|_| self.shared.node.publish(writer.engine.store()?));
        writer.reserved = false;
        self.shared.available.notify_all();
        drop(writer);
        // Keep the sender, backups and other transactions moving while we
        // wait. Read-only transactions append no decision and never wait.
        let end = published?;
        if commit && (cached_read || end > self.begin_lsn) && !self.shared.node.wait(end, || {
            Ok(self.cancel.load(Ordering::Relaxed) || self.settings.expired()?)
        })? {
            self.cancel.store(false, Ordering::Relaxed);
            self.canceled_wait = true;
        }
        Ok(())
    }
}

impl Drop for Batch<'_> {
    fn drop(&mut self) {
        if let Err(e) = self.finish(false) { eprintln!("kraitd: disconnect rollback: {}", e.message); }
    }
}
