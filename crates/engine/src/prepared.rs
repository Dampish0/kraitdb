//! The engine's part of two-phase commit: what a transaction may not have
//! done if it is to be prepared, its logical log, and the replay of that log
//! by COMMIT PREPARED. The record and the locks are the store's
//! (`store::PreparedRecord`), and the order of the steps is the server's.
use super::*;
use store::PreparedLog;

fn refused(what: &str) -> SqlError {
    SqlError::new("0A000", format!("cannot PREPARE a transaction that has {}", what))
}

impl Engine {
    /// The role that owns what the session does now.
    pub fn role_oid(&self) -> u32 { self.uid() }

    pub fn is_superuser(&self) -> bool { self.superuser() }

    /// PostgreSQL's refusals that come before the identifier is looked at.
    pub fn check_preparable(&self) -> Result<(), SqlError> {
        if self.temporary.cursors.holding_current() {
            return Err(refused("created a cursor WITH HOLD"));
        }
        if self.batch.borrow().as_ref().map_or(false, |tx| tx.temp.touched()) {
            return Err(refused("operated on temporary objects"));
        }
        Ok(())
    }

    /// LISTEN, UNLISTEN and NOTIFY live in the session until commit.
    pub fn check_no_notifications(&self) -> Result<(), SqlError> {
        if self.temporary.signals.pending_actions() {
            return Err(refused("executed LISTEN, UNLISTEN, or NOTIFY"));
        }
        Ok(())
    }

    /// The edits of the transaction. A private write set is its own log, and
    /// the server has already validated it. A physical writer runs its
    /// deferred checks here, and its journal is read back; definition changes
    /// have no logical form.
    pub fn prepared_log(&mut self, physical: bool) -> Result<PreparedLog, SqlError> {
        if !physical { return self.tx()?.private_log(); }
        self.recheck(true)?;
        let changed = self.changed_catalog || self.tx()?.wrote_shared() || self.tx()?.wrote_local();
        let heaps: BTreeMap<u32, u32> = self.tables.values()
            .flat_map(|t| t.indexes.iter().map(move |x| (x.oid, t.oid))).collect();
        let log = if changed { None } else { self.tx()?.journal_log(&|index| heaps.get(&index).copied())? };
        log.ok_or_else(|| SqlError::new("0A000",
            "cannot PREPARE a transaction that has changed definitions or cannot be logged".to_string()))
    }

    /// The transaction's ID, which PREPARE assigns if nothing else did.
    pub fn prepared_xid(&self) -> Result<u64, SqlError> { self.tx()?.assign_xid() }

    /// The unique indexes of the relation `oid`.
    pub fn unique_indexes(&self, oid: u32) -> Vec<u32> {
        self.tables.values().filter(|t| t.oid == oid)
            .flat_map(|t| t.indexes.iter().filter(|x| x.spec.unique).map(|x| x.oid)).collect()
    }

    /// Open the physical writer for a COMMIT PREPARED under the ID the
    /// transaction was prepared with (0: a new one).
    pub fn open_prepared(&mut self, xid: u64) -> Result<(), SqlError> {
        if self.batch.get_mut().is_some() { return Err(no_transaction()); }
        let mut tx = self.store()?.begin_as(xid)?;
        tx.temp = std::mem::take(&mut self.temporary.data);
        *self.batch.get_mut() = Some(tx);
        Ok(())
    }

    /// Apply the log and delete the record in the open transaction.
    pub fn apply_prepared(&mut self, log: &PreparedLog, keys: &[u32]) -> Result<(), SqlError> {
        let tx = self.batch.get_mut().as_mut().ok_or_else(no_transaction)?;
        tx.replay_log(log)?;
        tx.delete_prepared(keys)
    }

    /// How many prepared transactions belong to the database `oid`.
    pub(crate) fn prepared_in(&self, oid: u32) -> usize {
        self.store().map_or(0, |s| s.prepared().iter().filter(|p| p.database == oid).count())
    }

    /// The rows of `pg_prepared_xact()`.
    pub(crate) fn prepared_rows(&self) -> Result<Vec<Vec<Value>>, SqlError> {
        Ok(self.store()?.prepared().into_iter().map(|p| vec![
            i64::try_from(p.xid).map_or(Value::Null,Value::Int8), Value::Text(p.gid), types::Temporal::recv(types::TimeKind::Timestamptz, &p.at.to_be_bytes()).map_or(Value::Null,Value::Temporal),
            Value::Int8(i64::from(p.owner)), Value::Int8(i64::from(p.database))]).collect())
    }

    /// DROP, RENAME and TEMPLATE refuse a database that has some. `subject`
    /// names it in the message.
    pub(crate) fn no_prepared_in(&self, oid: u32, subject: &str) -> Result<(), SqlError> {
        let n = self.prepared_in(oid);
        if n == 0 { return Ok(()); }
        let detail = if n == 1 { "There is 1 prepared transaction using the database.".to_string() }
            else { format!("There are {} prepared transactions using the database.", n) };
        Err(SqlError::new("55006", format!("{} is being accessed by other users", subject))
            .with_detail(detail))
    }
}
