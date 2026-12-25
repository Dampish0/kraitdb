//! Physical replication. Only the server's exclusive transaction owner may
//! install a prefix. A failed install leaves the store offline until restart.
use super::*;
use std::io::Read;

pub(super) fn timestamp() -> Result<u64, SqlError> {
    let elapsed = std::time::UNIX_EPOCH.try_elapsed().map_err(io)?;
    u64::try_from(elapsed.as_micros()).ok().and_then(|n| n.checked_sub(946684800000000)).ok_or_else(offline)
}

impl Store {
    pub fn writer_xid(&self) -> Option<u64> {
        self.inner.lock().ok()?.active.and_then(|(xid, last)| if last == 0 { None } else { Some(xid) })
    }

    /// Last commit timestamp through the current WAL end (None: unknown)
    /// and the next transaction ID. At a replica's received position no
    /// transaction is open, so every lower ID was decided before it.
    pub fn consistent(&self) -> Result<(Option<u64>, u64), SqlError> {
        let s = self.inner.lock()?;
        Ok((self.inner.wal.last_commit()?, s.next_xid))
    }

    /// The caller holds the installer. Preserve contiguous record framing
    /// across the switch, including the case of a tail shorter than a header.
    /// Each filler record is appended under the state lock, which orders
    /// it against checkpoints, but written and synced after releasing it.
    pub fn mark_wal(&self, name: Option<&str>) -> Result<u64, SqlError> {
        let wal = &self.inner.wal;
        let size = self.inner.options.segment_size;
        let recovering = || SqlError::new("55000", "recovery is in progress".to_string());
        if let Some(label) = name {
            if label.is_empty() || label.len() > 63 {
                return Err(SqlError::new("22023", "restore point name must be 1 to 63 bytes".to_string()));
            }
            let s = self.inner.lock()?;
            if s.replica { return Err(recovering()); }
            let at = wal.append(&wal::Record::new(0, 0, Kind::RestorePoint(label.to_string())))?;
            drop(s);
            wal.flush_to(at)?;
            return Ok(at);
        }
        loop {
            let s = self.inner.lock()?;
            if s.replica { return Err(recovering()); }
            let at = wal.end_lsn()?;
            if at % size == 0 {
                drop(s);
                wal.flush_to(at)?;
                return Ok(at);
            }
            let mut left = size.saturating_sub(at % size);
            if left < 26 { left = left.checked_add(size).ok_or_else(corrupt)?; }
            let mut n = left.min(wal::MAX_RECORD as u64);
            if n < left && left.saturating_sub(n) < 26 { n = n.saturating_sub(26); }
            let pad = n.checked_sub(26).ok_or_else(corrupt)?;
            let end = wal.append(&wal::Record::new(0, 0, Kind::Padding(pad as usize)))?;
            drop(s);
            wal.flush_to(end)?;
        }
    }

    pub fn position(&self) -> Result<u64, SqlError> {
        self.inner.wal.end_lsn()
    }

    /// Abort can leave buffered records. Never advertise those before sync.
    pub fn durable(&self) -> Result<u64, SqlError> {
        let end = self.position()?;
        self.inner.wal.flush_to(end)?;
        Ok(end)
    }

    pub fn prune(&self, keep: u64) -> Result<u64, SqlError> {
        let c = Control::read(&self.inner.dir)?.ok_or_else(corrupt)?;
        let before = c.redo_lsn.min(keep);
        self.inner.wal.prune(before)?;
        Ok(before)
    }

    /// Promotion holds the engine reservation. Preserve the full-image
    /// horizon at least through the last received record.
    pub fn promote(&self) -> Result<(), SqlError> {
        let mut s = self.inner.lock()?;
        s.replica = false;
        Ok(())
    }

    /// Validate record framing before appending. Only the single writer's
    /// completed batches are sent, including any intervening aborts.
    pub fn receive<R: Read>(&self, input: &mut R, end: u64) -> Result<(Option<u64>, bool), SqlError> {
        let mut s = self.inner.lock()?;
        if !s.replica || s.active.is_some() { return Err(offline()); }
        s.failed = true;
        let mut at = self.position()?;
        let mut checkpoint = None;
        let mut decision = false;
        let mut active = None;
        while at < end {
            let mut prefix = [0; 4];
            input.read_exact(&mut prefix).map_err(io)?;
            let len = u32::from_le_bytes(prefix) as usize;
            if len < 26 || len > wal::MAX_RECORD { return Err(corrupt()); }
            let next = at.checked_add(len as u64).filter(|n| *n <= end).ok_or_else(corrupt)?;
            let mut bytes = vec![0; len];
            bytes.get_mut(..4).ok_or_else(corrupt)?.copy_from_slice(&prefix);
            input.read_exact(bytes.get_mut(4..).ok_or_else(corrupt)?).map_err(io)?;
            let rec = wal::Record::decode(&bytes)?;
            if rec.xid != 0 {
                s.next_xid = s.next_xid.max(rec.xid.checked_add(1).ok_or_else(corrupt)?);
                if active.is_some() && active != Some(rec.xid) { return Err(corrupt()); }
                active = Some(rec.xid);
            }
            match &rec.kind {
                Kind::Commit | Kind::CommitAt(_) | Kind::Abort => { active = None; decision = true; }
                Kind::Checkpoint { redo_lsn, next_xid, next_rel, active_xids, .. } => {
                    if !active_xids.is_empty() || *redo_lsn != at { return Err(corrupt()); }
                    checkpoint = Some(at);
                    s.next_xid = s.next_xid.max(*next_xid);
                    s.next_rel = s.next_rel.max(*next_rel);
                }
                _ => {}
            }
            if self.inner.wal.append(&rec)? != next { return Err(corrupt()); }
            at = next;
        }
        if active.is_some() || self.durable()? != end { return Err(corrupt()); }
        // Keep the reservation offline until the durable receive pointer
        // has been published and replay has completed.
        Ok((checkpoint, decision))
    }

    pub fn replay(&self, from: u64, checkpoint: Option<u64>, keep: u64) -> Result<(), SqlError> {
        let db = &self.inner;
        let mut s = db.state.lock().map_err(|_| offline())?;
        if !s.failed || !s.replica || s.active.is_some() { return Err(offline()); }
        let end = self.position()?;
        s.trees.clear();
        let mut present: BTreeSet<u32> = s.heaps.keys().copied().collect();
        for &rel in &present { db.pool.discard_relation(rel)?; }
        let mut handler = recovery::Restart::new(db.pool.files(), &mut present);
        handler.replica = true;
        wal::replay_range(&db.dir, db.options.segment_size, from, from, &mut handler, end)?;
        handler.flush()?;
        let allocated = handler.next_rel > FIRST_REL;
        s.next_rel = s.next_rel.max(handler.next_rel);
        drop(handler);
        // After promotion a primary restart expects registered files
        // to exist. Make new directory entries durable before that switch.
        if allocated { db.sync_base()?; }
        let (heaps, names) = registry(&db.pool, &mut present, s.next_rel)?;
        s.heaps = heaps;
        s.names = names;
        s.entries = None;
        s.horizon = end;
        db.pool.set_redo_lsn(end);
        if let Some(at) = checkpoint {
            for &rel in s.heaps.keys() { db.pool.files().sync(rel)?; }
            db.sync_base()?;
            // The commit time covers the whole installed range, which
            // recovery always rescans from this checkpoint.
            let commit_time = db.wal.last_commit()?;
            Control { checkpoint_lsn: at, redo_lsn: at, clean_shutdown: false, commit_time }.write(&db.dir)?;
            s.base = at;
            s.checkpoint = at;
            db.wal.prune(at.min(keep))?;
        }
        s.failed = false;
        Ok(())
    }
}
