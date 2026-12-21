//! Leader-follower group commit. Only one thread writes, but appends can run
//! throughout disk I/O. The mutex protects both election and the wait predicate.
use crate::{advance, corrupt, invalid, no_memory, Control, Kind, Lsn, Reader, Record, MAX_RECORD};
use crate::segment::{Segments, DEFAULT_SEGMENT_SIZE};
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::Duration;
use types::SqlError;

struct State {
    pending: Vec<u8>,
    end: Lsn,
    flushed: Lsn,
    writing: bool,
    failed: Option<SqlError>,
    calls: u64,
    // Timestamp of the last commit record through end (None: unknown or
    // a legacy commit). Archive recovery bounds time targets with it.
    last_commit: Option<u64>,
    // pending holds exactly one transaction decision and nothing else.
    lone: bool,
}

/// A commit decision of either version, recognised by kind, not size.
fn decision(kind: &Kind) -> bool {
    matches!(kind, Kind::Commit | Kind::CommitAt(_) | Kind::Abort)
}

fn commit_time(kind: &Kind, prior: Option<u64>) -> Option<u64> {
    match kind {
        Kind::CommitAt(t) => Some(*t),
        Kind::Commit => None,
        _ => prior,
    }
}

fn lock_error() -> SqlError {
    SqlError::new("XX000", "cannot lock WAL state".to_string())
}

impl State {
    fn check(&self) -> Result<(), SqlError> {
        match &self.failed {
            Some(e) => Err(e.clone()),
            None => Ok(()),
        }
    }
}

/// One per cluster. Share via Arc. Drop does no I/O, flush explicitly before shutdown.
pub struct Wal {
    pub(crate) segments: Segments,
    state: Mutex<State>,
    changed: Condvar,
}

impl Wal {
    pub fn open(dir: &str) -> Result<Wal, SqlError> {
        Wal::with_segment_size(dir, DEFAULT_SEGMENT_SIZE)
    }

    /// The data directory must exist. Keep the segment size fixed for this cluster.
    pub fn with_segment_size(dir: &str, size: u64) -> Result<Wal, SqlError> {
        let segments = Segments::lock(dir, size)?;
        let control = Control::read(dir)?;
        let from = control.map_or(0, |c| c.checkpoint_lsn);
        let mut reader = Reader::with_segment_size(dir, from, size)?;
        // A new cluster has committed nothing before its first record.
        let mut last = control.map_or(Some(0), |c| c.commit_time);
        if let Some(c) = control {
            match reader.next_record()? {
                Some((_, Record { kind: Kind::Checkpoint { redo_lsn, .. }, .. })) if redo_lsn == c.redo_lsn => {}
                _ => return Err(corrupt("missing WAL checkpoint")),
            }
        }
        while let Some((_, rec)) = reader.next_record()? { last = commit_time(&rec.kind, last); }
        Wal::resume(segments, reader.position(), last)
    }

    pub(crate) fn resume(segments: Segments, end: Lsn, last_commit: Option<u64>) -> Result<Wal, SqlError> {
        segments.repair(end)?;
        Ok(Wal {
            segments,
            state: Mutex::new(State {
                pending: Vec::new(), end, flushed: end, writing: false, failed: None, calls: 0,
                last_commit, lone: false,
            }),
            changed: Condvar::new(),
        })
    }

    fn lock(&self) -> Result<MutexGuard<'_, State>, SqlError> {
        let state = self.state.lock().map_err(|_| lock_error())?;
        state.check()?;
        Ok(state)
    }

    /// The exclusive end including records still in memory.
    pub fn end_lsn(&self) -> Result<Lsn, SqlError> {
        Ok(self.lock()?.end)
    }

    /// Caller holds the replication registry lock across the retention decision.
    pub fn prune(&self, before: Lsn) -> Result<(), SqlError> {
        self.segments.prune(before)
    }

    pub fn flushed_lsn(&self) -> Result<Lsn, SqlError> {
        Ok(self.lock()?.flushed)
    }

    /// Number of segment sync_data calls by completed writer batches since open.
    pub fn sync_count(&self) -> Result<u64, SqlError> {
        Ok(self.lock()?.calls)
    }

    /// Commit timestamp of the last commit record appended or found at
    /// open, including records not yet flushed. None means unknown.
    pub fn last_commit(&self) -> Result<Option<u64>, SqlError> {
        Ok(self.lock()?.last_commit)
    }

    /// Whether the next flush leader gives a lone decision its batching window.
    pub(crate) fn lone_decision(&self) -> Result<bool, SqlError> {
        Ok(self.lock()?.lone)
    }

    /// Return the exclusive end. Backpressure flushes older records if necessary.
    pub fn append(&self, rec: &Record) -> Result<Lsn, SqlError> {
        self.append_frame(rec, None)
    }

    pub(crate) fn append_frame(&self, rec: &Record, expected: Option<Lsn>) -> Result<Lsn, SqlError> {
        Ok(self.append_noting(rec, expected)?.0)
    }

    /// Also returns the last commit time through this record, sampled
    /// atomically with the append (for the checkpoint's control file).
    pub(crate) fn append_noting(&self, rec: &Record, expected: Option<Lsn>) -> Result<(Lsn, Option<u64>), SqlError> {
        let bytes = rec.encode()?;
        loop {
            let mut state = self.lock()?;
            let start = state.end;
            if let Some(at) = expected {
                if at != start {
                    return Err(SqlError::new("40001", "WAL advanced during checkpoint snapshot".to_string()));
                }
            }
            let end = advance(start, bytes.len())?;
            if !state.pending.is_empty() && state.pending.len().saturating_add(bytes.len()) > MAX_RECORD {
                drop(state);
                self.flush_to(start)?;
                continue;
            }
            state.pending.try_reserve(bytes.len()).map_err(|_| no_memory())?;
            state.lone = state.pending.is_empty() && decision(&rec.kind);
            state.pending.extend_from_slice(&bytes);
            state.end = end;
            state.last_commit = commit_time(&rec.kind, state.last_commit);
            return Ok((end, state.last_commit));
        }
    }

    /// Synchronous commits share a flush. For async commits, drive flush_to
    /// periodically as well as at page writeback and shutdown.
    pub fn commit(&self, xid: u64, prev_lsn: Lsn, sync: bool) -> Result<Lsn, SqlError> {
        let end = self.append(&Record::new(xid, prev_lsn, Kind::Commit))?;
        if sync {
            self.flush_to(end)?;
        }
        Ok(end)
    }

    /// Durability barrier for both commit and page writeback. A failed write or
    /// sync is terminal for this handle, including callers already waiting.
    pub fn flush_to(&self, lsn: Lsn) -> Result<(), SqlError> {
        let mut state = self.lock()?;
        if lsn > state.end {
            return Err(invalid("cannot flush past WAL end"));
        }
        while lsn > state.flushed {
            if state.writing {
                state = self.changed.wait(state).map_err(|_| lock_error())?;
                state.check()?;
                continue;
            }
            state.writing = true;
            // Give a lone decision a short opportunity to collect other committers.
            if state.lone {
                drop(state);
                std::thread::sleep(Duration::from_micros(75));
                state = self.lock()?;
            }
            let start = state.flushed;
            let target = state.end;
            let batch = std::mem::take(&mut state.pending);
            state.lone = false;
            drop(state);
            let mut calls = 0;
            let result = self.segments.write(start, &batch, &mut calls);
            state = self.state.lock().map_err(|_| lock_error())?;
            state.calls = state.calls.saturating_add(calls);
            state.writing = false;
            match result {
                Ok(()) => state.flushed = target,
                Err(e) => state.failed = Some(e),
            }
            self.changed.notify_all();
            state.check()?;
        }
        Ok(())
    }

    pub(crate) fn publish(&self, control: &Control) -> Result<(), SqlError> {
        if let Err(e) = control.write(&self.segments.dir) {
            let mut state = self.state.lock().map_err(|_| lock_error())?;
            state.failed = Some(e.clone());
            self.changed.notify_all();
            return Err(e);
        }
        Ok(())
    }
}
