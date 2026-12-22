//! Two-phase commit in a session. PREPARE does all that COMMIT does up to
//! the install, then writes one record and gives the locks to a stand-in.
//! COMMIT PREPARED replays the record through the ordinary commit, and
//! `Batch::decide` publishes it. Store and engine do their own parts.
use super::*;
use store::locks::Pinned;
use store::{PreparedLock, PreparedRecord};

/// PostgreSQL's limit: an identifier is shorter than this many bytes.
const MAX_GID: usize = 200;

/// What the session's next commit decision is, if not an ordinary one.
#[derive(Default)]
pub struct State {
    /// The identifier that the transaction is being prepared under.
    pub preparing: Option<String>,
    /// A COMMIT PREPARED is committing; the SSI transaction of its PREPARE.
    pub resolving: Option<Option<u64>>,
    /// That commit is durable.
    pub resolved: bool,
}

impl Shared {
    /// Take up the records of the store, at startup and after WAL replay,
    /// and on a primary lock what they held. A standby grants nothing: its
    /// own statements take writer admission. Promotion comes back here.
    pub(crate) fn restore_prepared(&self) -> Result<(), SqlError> {
        let records = self.store.load_prepared()?;
        if self.node.standby() { return Ok(()); }
        for (record, holder) in records {
            let space = self.spaces().get(&record.database).cloned()
                .or_else(|| Some(self.root.clone()).filter(|r| r.oid == record.database));
            let Some(space) = space else { continue; };
            let mut grants = Vec::new();
            let mut rows = Vec::new();
            for (lock, mode) in &record.locks {
                let resource = match lock {
                    PreparedLock::Schema => Resource::Schema,
                    PreparedLock::Writers => Resource::Writers,
                    PreparedLock::Table(rel) => Resource::Table(*rel),
                    PreparedLock::Key(index, key) => Resource::Key(*index, key.clone()),
                    PreparedLock::Advisory(a, b, c) => Resource::Advisory(*a, *b, *c),
                    PreparedLock::Row { rel, tid, key } => {
                        rows.push(Pinned { rel: *rel, tid: *tid, key: key.clone(), mode: *mode });
                        continue;
                    }
                };
                grants.push((resource, *mode));
            }
            space.locks.stand_in(holder, record.xid, grants, rows)?;
        }
        Ok(())
    }
}

impl<'a> Batch<'a> {
    fn max_prepared(&self) -> usize {
        self.settings.value("max_prepared_transactions").and_then(|v| v.parse().ok()).unwrap_or(0)
    }

    /// PREPARE TRANSACTION of the open block. It is over afterwards,
    /// prepared or rolled back.
    pub fn prepare_transaction(&mut self, gid: &str, stream: &Arc<TcpStream>) -> Result<(), SqlError> {
        self.two_phase.preparing = Some(gid.to_string());
        self.finish(true, Some(stream))
    }

    /// The commit decision of a PREPARE.
    pub(super) fn decide_prepare(&mut self, gid: &str, stream: Option<&Arc<TcpStream>>) -> Result<(u64, u64), SqlError> {
        let result = self.record_prepared(gid, stream);
        if result.is_err() {
            if let Some(db) = &mut self.db { db.end_batch(false)?; }
        }
        result
    }

    fn record_prepared(&mut self, gid: &str, stream: Option<&Arc<TcpStream>>) -> Result<(u64, u64), SqlError> {
        let client = stream.map(|s| self.client(s)).ok_or_else(missing)?;
        let serializable = self.settings.isolation() == "serializable";
        let max = self.max_prepared();
        let pid = self.settings.pid;
        let db = self.db.as_mut().ok_or_else(missing)?;
        db.check_preparable()?;
        if max == 0 {
            return Err(SqlError::new("55000", "prepared transactions are disabled".to_string())
                .with_hint("Set \"max_prepared_transactions\" to a nonzero value.".to_string()));
        }
        if gid.len() >= MAX_GID {
            return Err(SqlError::new("22023", format!("transaction identifier \"{}\" is too long", gid)));
        }
        let reservation = self.space.store.reserve_prepared(gid, max)?;
        db.check_no_notifications()?;
        if self.space.locks.doubly_held(pid) {
            return Err(SqlError::new("0A000",
                "cannot PREPARE while holding both session-level and transaction-level locks on the same object".to_string()));
        }
        if self.ssi_poisoned.load(Ordering::Relaxed) { return Err(store::ssi::rw_conflict()); }
        // A transaction that already holds the lease wrote physically.
        let physical = self.lease.is_some();
        if !physical {
            if db.pending() {
                if let Err(e) = db.validate_private(client.clone()) {
                    if !db.snapshot_denied() { return Err(e); }
                    client.acquire(Resource::Writers, locks::EXCLUSIVE, locks::WAIT, "writers")?;
                }
            }
            // The record is only made from what a private writer did.
            if db.deferred_events() {
                return Err(SqlError::new("0A000",
                    "cannot PREPARE a transaction whose deferred triggers need the serialized path".to_string()));
            }
            self.lease = Some(self.shared.gate.enter(|| client.check.as_ref().map_or(Ok(()), |c| c.check()))?);
        }
        let prior = {
            let root = self.space.lock();
            if root.offline { return Err(offline()); }
            // Definitions that changed under a private write set.
            if !physical && db.pending() && self.version != root.version { return Err(locks::stale()); }
            root.image.clone()
        };
        let log = db.prepared_log(physical)?;
        let xid = db.prepared_xid()?;
        if serializable {
            let id = match self.sxid {
                Some(id) => id,
                None => {
                    let csn = self.space.lock().csn;
                    let id = self.space.locks.ssi.begin(pid, csn, self.settings.read_only());
                    self.sxid = Some(id);
                    id
                }
            };
            let writes = db.ssi_write_set(if physical { prior.as_ref() } else { None });
            self.space.locks.ssi.stage_commit(id, writes).map_err(|e| { self.sxid = None; e })?;
        }
        let image = self.space.locks.latest()?;
        let held = store::export_locks(self.space.locks.held(pid), image.as_ref(), &|rel| db.unique_indexes(rel))?;
        let record = PreparedRecord { gid: gid.to_string(), owner: db.role_oid(), database: self.space.oid,
            at: engine::micros()?, xid, serialized: physical, log, locks: held };
        let covered = db.take_sequence_lsn();
        self.begin_lsn = self.space.store.position()?;
        // A physical writer gives its changes back before the record.
        db.end_batch(false)?;
        let mut tx = self.space.store.begin()?;
        let written = tx.put_prepared(&record).and_then(|keys| tx.commit().map(|_| keys));
        let keys = match written {
            Ok(keys) => keys,
            Err(e) => {
                if e.code != "08007" { tx.abort()?; }
                return Err(e);
            }
        };
        let end = match self.shared.node.publish(&self.shared.store) {
            Ok(end) => end,
            Err(e) => { for s in self.shared.all() { s.lock().offline = true; } return Err(e); }
        };
        let rows = record.locks.iter().filter_map(|(lock, mode)| match lock {
            PreparedLock::Row { rel, tid, key } => Some(Pinned { rel: *rel, tid: *tid, key: key.clone(), mode: *mode }),
            _ => None,
        }).collect();
        let holder = reservation.holder;
        self.space.locks.hand_over(pid, holder);
        self.space.locks.stand_in(holder, record.xid, Vec::new(), rows)?;
        let ssi = self.sxid.take();
        reservation.publish(record, keys, ssi);
        Ok((end, covered))
    }

    /// An engine session for the database, ready to run a commit.
    fn bind_session(&mut self) -> Result<(), SqlError> {
        let root = self.space.lock();
        if root.offline { return Err(offline()); }
        if self.db.is_none() || self.version != root.version || self.cluster != root.cluster {
            match self.db.as_mut() {
                Some(db) => db.rebind(&root.schema),
                None => {
                    let mut db = root.schema.session(self.space.store.clone(), self.shared.node.clone());
                    db.set_admin(self.admin);
                    self.db = Some(db);
                }
            }
            self.version = root.version;
            self.cluster = root.cluster;
        }
        drop(root);
        let db = self.db.as_mut().ok_or_else(missing)?;
        db.settings = self.settings.clone();
        db.refresh_identity()
    }

    /// COMMIT PREPARED or ROLLBACK PREPARED, outside any transaction.
    pub fn finish_prepared(&mut self, gid: &str, commit: bool, stream: &Arc<TcpStream>) -> Result<(), SqlError> {
        self.check_cancel()?;
        if self.standby() {
            let what = if commit { "COMMIT PREPARED" } else { "ROLLBACK PREPARED" };
            return Err(SqlError::new("25006", format!("cannot execute {} in a read-only transaction", what)));
        }
        self.bind_session()?;
        let db = self.db.as_ref().ok_or_else(missing)?;
        let (user, superuser, database) = (db.role_oid(), db.is_superuser(), self.space.oid);
        let mut claim = self.space.store.claim_prepared(gid, |record| {
            if record.owner != user && !superuser {
                return Err(SqlError::new("42501", "permission denied to finish prepared transaction".to_string())
                    .with_hint("Must be superuser or the user that prepared the transaction.".to_string()));
            }
            if record.database != database {
                return Err(SqlError::new("0A000", "prepared transaction belongs to another database".to_string())
                    .with_hint("Connect to the database where the transaction was prepared to finish it.".to_string()));
            }
            Ok(())
        })?;
        if commit {
            let done = self.commit_record(&claim, stream);
            if std::mem::take(&mut self.two_phase.resolved) {
                self.release_prepared(&mut claim);
            }
            done
        } else {
            self.discard_record(&mut claim, stream)
        }
    }

    fn release_prepared(&self, claim: &mut store::Claim) {
        claim.resolved();
        self.space.locks.end(claim.holder);
    }

    /// Replay the log as this session's transaction and commit it.
    fn commit_record(&mut self, claim: &store::Claim, stream: &Arc<TcpStream>) -> Result<(), SqlError> {
        let client = self.client(stream);
        let lease = self.shared.gate.enter(|| client.check.as_ref().map_or(Ok(()), |c| c.check()))?;
        self.bind_session()?;
        self.begin_lsn = self.space.store.position()?;
        self.command = advance(self.command)?;
        let command = self.command;
        let limit = self.space.budget.limit();
        self.was_standby = false;
        self.settings.begin(false);
        self.saved = Some(self.settings.clone());
        self.lease = Some(lease);
        let db = self.db.as_mut().ok_or_else(missing)?;
        let record = &claim.record;
        let applied = db.open_prepared(if record.serialized { 0 } else { record.xid }).and_then(|_| {
            db.attach(&mut self.local);
            self.attached = true;
            db.command(command, limit)?;
            db.apply_prepared(&record.log, &claim.keys)
        });
        if let Err(e) = applied {
            self.finish(false, Some(stream))?;
            return Err(e);
        }
        self.two_phase.resolving = Some(claim.ssi);
        self.finish(true, Some(stream))
    }

    fn discard_record(&mut self, claim: &mut store::Claim, stream: &Arc<TcpStream>) -> Result<(), SqlError> {
        let client = self.client(stream);
        let lease = self.shared.gate.enter(|| client.check.as_ref().map_or(Ok(()), |c| c.check()))?;
        let before = self.space.store.position()?;
        let mut tx = self.space.store.begin()?;
        if let Err(e) = tx.delete_prepared(&claim.keys).and_then(|_| tx.commit()) {
            if e.code != "08007" { tx.abort()?; }
            return Err(e);
        }
        let end = match self.shared.node.publish(&self.shared.store) {
            Ok(end) => end,
            Err(e) => { for s in self.shared.all() { s.lock().offline = true; } return Err(e); }
        };
        if let Some(id) = claim.ssi { self.space.locks.ssi.abort(id); }
        self.release_prepared(claim);
        drop(lease);
        let canceled = || -> Result<bool, SqlError> { Ok(self.cancel.load(Ordering::Relaxed) || self.settings.expired()?) };
        if end > before && !self.shared.node.wait(end, canceled)? {
            self.cancel.store(false, Ordering::Relaxed);
            self.canceled_wait = true;
        }
        Ok(())
    }
}
