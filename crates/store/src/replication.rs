//! Physical replication. Only the server's exclusive transaction owner may
//! install a prefix. A failed install leaves the store offline until restart.
use super::*;
use std::io::Read;

impl Store {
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
                Kind::Commit | Kind::Abort => { active = None; decision = true; }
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

    pub fn replay(&self, from: u64, checkpoint: Option<u64>) -> Result<(), SqlError> {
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
        s.heaps = registry(&db.pool, &mut present, s.next_rel)?;
        s.horizon = end;
        db.pool.set_redo_lsn(end);
        if let Some(at) = checkpoint {
            for &rel in s.heaps.keys() { db.pool.files().sync(rel)?; }
            db.sync_base()?;
            Control { checkpoint_lsn: at, redo_lsn: at, clean_shutdown: false }.write(&db.dir)?;
            s.base = at;
            s.checkpoint = at;
            db.wal.prune(at)?;
        }
        s.failed = false;
        Ok(())
    }
}
