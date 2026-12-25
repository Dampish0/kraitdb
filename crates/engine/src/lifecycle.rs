//! Opening a store, loading its definitions, and the transactions and savepoints around statements.

use super::*;

impl Engine {
    /// Store::open completes recovery before we inspect any definitions or keys.
    pub fn open(dir: &str, options: Options) -> Result<Engine, SqlError> {
        Engine::from_store(Store::open(dir, options)?, None)
    }

    pub fn from_store(store: Store, replication: Option<std::sync::Arc<repl::Node>>) -> Result<Engine, SqlError> {
        Self::with_logins(store,replication,BTreeSet::new())
    }

    /// Reserve configured login names before any SQL session can create or
    /// rename a role. A standby only consumes identities from primary WAL.
    pub fn with_logins(store:Store,replication:Option<std::sync::Arc<repl::Node>>,reserved:BTreeSet<String>) -> Result<Engine,SqlError> {
        let tx = store.begin()?;
        let (tables, spaces, objects) = definition::load(&tx, None)?;
        let mut engine = Engine { temporary: Temporary::default(),returned: RefCell::default(),engine_checks: RefCell::default(),edits: 0,reading: Default::default(),view_depth: std::cell::Cell::new(0),tallies: Default::default(),view_role: std::cell::Cell::new(None),cleared: std::cell::Cell::new(false),path: RefCell::default(),
            defining_view: std::cell::Cell::new(false),failed_build: None,bindings: RefCell::new(None),literals: RefCell::new(None),reach: RefCell::default(),subplans: std::cell::Cell::new(0),settings: Settings::new(""), tx_start: 0, stmt_start: 0,
            patterns: std::sync::Mutex::new(regex::Cache::new(32)), zone_memo: std::sync::Mutex::new(None), replication, reserved, admin: false, changed_catalog:false, counters: counters::Counters::default(),
            tables: tables.into(), spaces, virtuals: std::sync::Arc::new(system::definitions()), started: micros()?, objects, runtime: functions_user::Runtime::default(), stack: functions_user::CallStack::default(),
            locals: Vec::new(), sql_arguments: false, plans: Plans::default(), store: Some(store), batch: RefCell::new(Some(tx)), changes:RefCell::new(changes::Changes::default()),images:RefCell::default(),journal:Default::default(),transitions:Default::default(),event: None,timing:constraints::Timing::default(),savepoints: Vec::new(), explicit: false, implicit_block: false, stale: false, dirty: false, params: None, cancel: None, memory: Default::default() };
        engine.counters.set_database(engine.store()?.space());
        // Cluster-wide entries move to the shared partition before any
        // upgrade below rewrites a role.
        let moved = engine.bootstrap_databases()?;
        engine.upgrade_owners()?;
        engine.upgrade_triggers()?;
        engine.upgrade_keys()?;
        // Upgrade M2 and types-v2 primary keys once. A v3 definition always
        // specifies its backing tree, so normal startup reads no heap rows.
        let legacy: Vec<_> = engine.tables.values().filter(|t| !t.primary_key.is_empty() && t.indexes.is_empty()).cloned().collect();
        for mut table in legacy {
            engine.primary(&mut table,None,&[])?;
            table.save(engine.batch.get_mut().as_mut().ok_or_else(no_transaction)?)?;
            engine.tables.insert(table.key(), table);
        }
        if !engine.replication.as_ref().map_or(false, |node| node.standby()) { engine.drop_dangling_temporary()?; }
        if std::env::var("RATTLEDB_CHECK_INDEX").is_ok() {
            for table in engine.tables.values() {
                for index in &table.indexes { index.check(table, &engine)?; }
            }
        }
        // The upgraded objects belong to `rattledb`; `postgres` starts empty.
        if let Some(id) = moved {
            engine.batch.get_mut().as_mut().ok_or_else(no_transaction)?.move_space(store::DEFAULT_SPACE, id)?;
        }
        engine.end_batch(true)?;
        if moved.is_some() { engine.reload()?; }
        Ok(engine)
    }

    pub fn store(&self) -> Result<&Store, SqlError> {
        self.store.as_ref().ok_or_else(no_transaction)
    }

    pub fn set_admin(&mut self, admin: bool) { self.admin = admin; }

    /// The caller excludes readers until both the catalog and tree handles
    /// reflect the same replay boundary. Failed reloads remain stale.
    pub fn reload(&mut self) -> Result<(), SqlError> {
        self.stale = true;
        let tx = self.store()?.begin()?;
        let (tables, spaces, objects) = definition::load(&tx, None)?;
        self.tables = tables.into();
        self.spaces = spaces;
        self.objects = objects;
        self.restore_counters();
        self.current();
        self.stale = false;
        Ok(())
    }

    pub fn close(&mut self) -> Result<(), SqlError> {
        self.end_batch(false)?;
        if let Some(store) = self.store.take() { store.close()?; }
        Ok(())
    }

    pub(crate) fn tx(&self) -> Result<Ref<'_, Txn>, SqlError> {
        let slot = self.batch.try_borrow().map_err(|_| no_transaction())?;
        Ref::filter_map(slot, |s| s.as_ref()).map_err(|_| no_transaction())
    }

    pub(crate) fn reload_transaction(&mut self) -> Result<(), SqlError> {
        // Exception blocks can rewind a read-only SPI frame too. Its
        // definitions are already the ones pinned with the caller's cut.
        self.absorb();
        if self.tx()?.read_view() {
            if self.tx()?.redefined() { return self.merge_definitions(); }
            self.stale = false;
            return Ok(());
        }
        let (tables, spaces, objects) = definition::load(&self.tx()?, self.cancel.as_deref())?;
        self.tables = tables.into();
        self.spaces = spaces;
        self.objects = objects;
        self.restore_counters();
        self.current();
        self.stale = false;
        Ok(())
    }

    pub(crate) fn writer(&self,name:&str) -> Result<(&Table,std::cell::RefMut<'_,Option<Txn>>),SqlError> {
        let table = self.tables.get(name).ok_or_else(no_transaction)?;
        let slot = self.batch.try_borrow_mut().map_err(|_|no_transaction())?;
        Ok((table,slot))
    }

    pub fn in_block(&self) -> bool {
        self.explicit
    }

    /// Whether the open transaction changed a cluster-wide catalog row.
    pub fn wrote_shared(&self) -> bool { self.tx().map_or(false, |t| t.wrote_shared()) }

    /// Whether this database's own catalog partition or relations changed.
    pub fn wrote_local(&self) -> bool { self.tx().map_or(true, |t| t.wrote_local()) }

    /// The server marks statements of a multi-statement Query message.
    pub fn set_implicit_block(&mut self, on: bool) { self.implicit_block = on; }

    /// Reuse a transaction across Query messages in an explicit block.
    pub fn begin_batch(&mut self) -> Result<(), SqlError> {
        if self.batch.get_mut().is_none() {
            let store = self.store.as_ref().ok_or_else(|| SqlError::new("57P01", "server is shutting down".to_string()))?;
            self.tx_start = micros()?;
            self.settings.begin(self.replication.as_ref().map_or(false, |node| node.standby()));
            let mut tx = store.begin()?;
            tx.temp = std::mem::take(&mut self.temporary.data);
            *self.batch.get_mut() = Some(tx);
        }
        if self.stale {
            self.reload_transaction()?;
        }
        Ok(())
    }

    /// Final success waits for the synchronous commit barrier. Exclusion
    /// announcements are dropped only after the outcome is published.
    pub fn end_batch(&mut self, commit: bool) -> Result<(), SqlError> {
        let result = self.end_transaction(commit);
        self.temporary.cursors.end(commit && result.is_ok());
        self.temporary.signals.end(commit && result.is_ok());
        exclusion::finish(self);
        result
    }

    pub(crate) fn end_transaction(&mut self, commit: bool) -> Result<(), SqlError> {
        if commit {
            if let Err(e) = self.recheck(true) {
                self.end_batch(false)?;
                return Err(e);
            }
        }
        self.timing = constraints::Timing::default();
        self.savepoints.clear();
        self.temporary.large.close_all();
        self.explicit = false;
        if let Some(mut tx) = self.batch.get_mut().take() {
            let dirty = std::mem::take(&mut self.dirty);
            let data = std::mem::take(&mut tx.temp);
            data.untouch();
            if !commit {
                self.counters.flush(false);
                self.finish_temporary(data,false)?;
                self.stale |= dirty;
                return tx.abort();
            }
            if let Err(e) = tx.commit() {
                self.counters.flush(false);
                self.finish_temporary(data,false)?;
                self.stale |= dirty;
                // After a failed sync only recovery can resolve the decision.
                if e.code != "08007" { tx.abort()?; }
                return Err(e);
            }
            self.counters.flush(true);
            self.settings.commit();
            self.finish_temporary(data,true)?;
        }
        Ok(())
    }

    /// Cached SPI plans skip run(), so check permissions again at execution.
    pub(crate) fn check_write(&self, name: &str) -> Result<(), SqlError> {
        let private = (matches!(name,"INSERT"|"UPDATE"|"DELETE"|"MERGE") && !self.reading.nested || matches!(name,"nextval()"|"setval()"))
            && self.tx()?.private_writer()
            || !matches!(name,"INSERT"|"UPDATE"|"DELETE"|"MERGE"|"nextval()"|"setval()") && self.tx()?.defining();
        if !name.is_empty() && !private { self.tx()?.deny(); }
        if !name.is_empty() && ((!private && self.tx()?.read_view()) || self.settings.read_only() || self.replication.as_ref().map_or(false, |n| n.standby())) {
            return Err(SqlError::new("25006", format!("cannot execute {} in a read-only transaction", name)));
        }
        Ok(())
    }

    /// The newest matching name shadows earlier marks. ROLLBACK TO
    /// keeps its own mark live, while RELEASE discards it and all children.
    pub fn has_savepoints(&self) -> bool { !self.savepoints.is_empty() }

    pub(crate) fn savepoint(&mut self, name: &str, command: &str) -> Result<QueryResult, SqlError> {
        if !self.explicit {
            return Err(SqlError::new("25P01", format!("{} can only be used in transaction blocks", command)));
        }
        if command == "SAVEPOINT" {
            let mark = self.tx()?.mark();
            let timing = self.timing.moment(exclusion::enter(self));
            let marks = (self.temporary.cursors.mark(),self.temporary.signals.mark(),self.temporary.large.mark());
            self.savepoints.push((name.to_string(), mark, self.settings.clone(),timing,marks));
            return Ok(QueryResult::command("SAVEPOINT".to_string()));
        }
        let i = self.savepoints.iter().rposition(|(n,_,_,_,_)| n == name)
            .ok_or_else(|| SqlError::new("3B001", format!("savepoint \"{}\" does not exist", name)))?;
        if command == "RELEASE SAVEPOINT" {
            self.savepoints.truncate(i);
            return Ok(QueryResult::command("RELEASE".to_string()));
        }
        let (_, mark, settings,timing,(cursors,signals,large)) = self.savepoints.get(i).ok_or_else(no_transaction)?.clone();
        self.batch.get_mut().as_mut().ok_or_else(no_transaction)?.rollback_to(mark)?;
        self.savepoints.truncate(i.saturating_add(1));
        self.temporary.cursors.rewind(cursors);
        self.temporary.signals.rewind(signals);
        self.temporary.large.rewind(large);
        self.timing.rewind(&timing);
        // Work after ROLLBACK TO is still inside the savepoint.
        exclusion::leave(self,timing.exclusion,None);
        self.settings = settings;
        self.settings.start()?;
        self.stale = true;
        self.reload_transaction()?;
        Ok(QueryResult::command("ROLLBACK".to_string()))
    }
}
