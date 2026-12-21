//! Serial analysis, redo and restartable logical undo. See docs/wal.md.
use crate::{corrupt, invalid, no_memory, Control, Kind, Lsn, Reader, Record, Wal, DEFAULT_SEGMENT_SIZE};
use crate::segment::Segments;
use std::collections::HashMap;
use std::time::{Duration, Instant};
use types::SqlError;

/// Page changes must check page LSN before applying. Logical changes and their
/// inverses must be repeatable. A failed callback stops recovery immediately.
pub trait RecoveryHandler {
    fn redo(&mut self, lsn: Lsn, record: &Record) -> Result<(), SqlError>;
    fn undo(&mut self, lsn: Lsn, record: &Record) -> Result<(), SqlError>;

    /// Optional redo-only page operation for a logical inverse. Generate
    /// this from the record alone, as preceding inverses may be buffered.
    /// It precedes the CLR and must tolerate replay without that CLR.
    fn compensation_redo(&mut self, _record: &Record) -> Result<Option<Kind>, SqlError> {
        Ok(None)
    }

    /// Override when an inverse writes pages. Use clr_lsn for their WAL rule
    /// and page LSN check. The default suits idempotent logical handlers.
    fn compensate(&mut self, clr_lsn: Lsn, original_lsn: Lsn, record: &Record) -> Result<(), SqlError> {
        self.undo(original_lsn, record)
    }
}

/// Transaction counts reflect analysis, before appending recovery's aborts.
#[derive(Debug)]
pub struct RecoveryReport {
    pub analyzed: u64,
    pub redone: u64,
    pub undone: u64,
    pub replayed_clrs: u64,
    pub committed: u64,
    pub aborted: u64,
    pub in_flight: u64,
    pub dirty_pages: usize,
    pub next_xid: u64,
    pub next_rel: u32,
    pub end_lsn: Lsn,
    pub elapsed: Duration,
}

/// Publish a consistent snapshot at the observed WAL end. Retry with a fresh
/// snapshot on 40001. Serialize checkpointers, but allow writes during sync.
pub fn checkpoint(wal: &Wal, at: Lsn, snapshot: Kind) -> Result<Lsn, SqlError> {
    publish(wal, at, snapshot, false)
}

/// Publish a checkpoint whose redo boundary also covers all active chains
/// and CLR references. Only then may whole earlier segments be removed.
pub fn checkpoint_and_prune(wal: &Wal, at: Lsn, snapshot: Kind) -> Result<Lsn, SqlError> {
    publish(wal, at, snapshot, true)
}

fn publish(wal: &Wal, at: Lsn, snapshot: Kind, prune: bool) -> Result<Lsn, SqlError> {
    let redo = validate(&snapshot, at)?;
    let mut record = Record::new(0, 0, snapshot);
    record.flags = prune as u8;
    let (end, commit_time) = wal.append_noting(&record, Some(at))?;
    wal.flush_to(end)?;
    wal.publish(&Control { checkpoint_lsn: at, redo_lsn: redo, clean_shutdown: false, commit_time })?;
    if prune {
        wal.segments.prune(redo)?;
    }
    Ok(end)
}

fn validate(snapshot: &Kind, at: Lsn) -> Result<Lsn, SqlError> {
    match snapshot {
        Kind::Checkpoint { redo_lsn, dirty_pages, active_xids, .. } => {
            if *redo_lsn > at {
                return Err(invalid("redo starts after checkpoint"));
            }
            for &(_, _, rec) in dirty_pages {
                if rec <= *redo_lsn || rec > at {
                    return Err(invalid("dirty page outside checkpoint redo range"));
                }
            }
            for &(xid, last) in active_xids {
                if xid == 0 || last > at {
                    return Err(invalid("invalid checkpoint transaction"));
                }
            }
            Ok(*redo_lsn)
        }
        _ => Err(invalid("expected a WAL checkpoint")),
    }
}

#[derive(Clone, Copy)]
enum Txn {
    Active(Lsn),
    Committed,
    Aborted,
}

struct Analysis {
    txns: HashMap<u64, Txn>,
    dirty: HashMap<(u32, u32), Lsn>,
    next_xid: u64,
    next_rel: u32,
    analyzed: u64,
    undo_from: Lsn,
}

impl Analysis {
    fn page(&mut self, key: (u32, u32), rec: Lsn) -> Result<(), SqlError> {
        self.dirty.try_reserve(1).map_err(|_| no_memory())?;
        let first = self.dirty.entry(key).or_insert(rec);
        *first = (*first).min(rec);
        Ok(())
    }

    fn txn(&mut self, xid: u64, status: Txn) -> Result<(), SqlError> {
        self.txns.try_reserve(1).map_err(|_| no_memory())?;
        self.txns.insert(xid, status);
        self.next_xid = self.next_xid.max(xid.checked_add(1).ok_or_else(|| corrupt("xid exhausted"))?);
        Ok(())
    }

    fn seed(&mut self, reader: &mut Reader, control: Control) -> Result<(), SqlError> {
        let (_, record) = reader.next_record()?.ok_or_else(|| corrupt("missing WAL checkpoint"))?;
        if validate(&record.kind, control.checkpoint_lsn)? != control.redo_lsn {
            return Err(corrupt("control and WAL disagree on redo"));
        }
        if let Kind::Checkpoint { dirty_pages, active_xids, next_xid, next_rel, .. } = record.kind {
            self.next_xid = next_xid;
            self.next_rel = next_rel;
            for (rel, page, rec) in dirty_pages {
                self.page((rel, page), rec)?;
            }
            for (xid, last) in active_xids {
                self.txn(xid, Txn::Active(last))?;
                if last != 0 {
                    self.undo_from = if record.flags & 1 != 0 { control.redo_lsn } else { 0 };
                }
            }
        }
        self.analyzed = 1;
        Ok(())
    }

    fn scan(reader: &mut Reader, control: Option<Control>) -> Result<Analysis, SqlError> {
        let mut table = Analysis {
            txns: HashMap::new(), dirty: HashMap::new(), next_xid: 1, next_rel: 1,
            analyzed: 0, undo_from: reader.position(),
        };
        if let Some(c) = control {
            table.seed(reader, c)?;
        }
        while let Some((lsn, rec)) = reader.next_record()? {
            table.analyzed = table.analyzed.saturating_add(1);
            if let Kind::PageRedo { rel, page_no, .. } = &rec.kind {
                table.page((*rel, *page_no), lsn)?;
                table.next_rel = table.next_rel.max(rel.checked_add(1).ok_or_else(|| corrupt("relation id exhausted"))?);
            }
            if rec.xid != 0 {
                let status = match rec.kind {
                    Kind::Commit | Kind::CommitAt(_) => Txn::Committed,
                    Kind::Abort => Txn::Aborted,
                    _ => Txn::Active(lsn),
                };
                table.txn(rec.xid, status)?;
            }
        }
        Ok(table)
    }

    fn report(&self, end_lsn: Lsn) -> RecoveryReport {
        let mut report = RecoveryReport {
            analyzed: self.analyzed, redone: 0, undone: 0, replayed_clrs: 0,
            committed: 0, aborted: 0, in_flight: 0, dirty_pages: self.dirty.len(),
            next_xid: self.next_xid, next_rel: self.next_rel, end_lsn, elapsed: Duration::from_secs(0),
        };
        for txn in self.txns.values() {
            match txn {
                Txn::Committed => report.committed = report.committed.saturating_add(1),
                Txn::Aborted => report.aborted = report.aborted.saturating_add(1),
                Txn::Active(_) => report.in_flight = report.in_flight.saturating_add(1),
            }
        }
        report
    }
}

/// Recover an exclusively owned cluster before opening its writer.
pub fn recover<H: RecoveryHandler>(dir: &str, handler: &mut H) -> Result<RecoveryReport, SqlError> {
    recover_with_segment_size(dir, DEFAULT_SEGMENT_SIZE, handler)
}

/// Use the same size as Wal::with_segment_size on every restart.
pub fn recover_with_segment_size<H: RecoveryHandler>(
    dir: &str, size: u64, handler: &mut H,
) -> Result<RecoveryReport, SqlError> {
    let start = Instant::now();
    let segments = Segments::lock(dir, size)?;
    let control = Control::read(dir)?;
    let mut scan = Reader::with_segment_size(dir, control.map_or(0, |c| c.checkpoint_lsn), size)?;
    let table = Analysis::scan(&mut scan, control)?;
    let mut report = table.report(scan.position());
    // A temporary writer for undo's CLRs and aborts; it publishes no checkpoint.
    let wal = Wal::resume(segments, report.end_lsn, None)?;
    let from = control.map_or(0, |c| c.redo_lsn);
    let first_page = table.dirty.values().copied().min().unwrap_or(report.end_lsn);
    redo(dir, size, from, first_page, handler, &mut report)?;
    if report.in_flight != 0 {
        undo(dir, size, &wal, &table, handler, &mut report)?;
    }
    report.end_lsn = wal.end_lsn()?;
    wal.flush_to(report.end_lsn)?;
    report.elapsed = start.elapsed();
    Ok(report)
}

fn fetch(dir: &str, size: u64, start: Lsn, xid: u64) -> Result<(Lsn, Record), SqlError> {
    let mut scan = Reader::with_segment_size(dir, start, size)?;
    match scan.next_record()? {
        Some((end, rec)) if rec.xid == xid => Ok((end, rec)),
        _ => Err(corrupt("broken WAL transaction link")),
    }
}

/// Logical changes lack a page-table entry, so the checkpoint also gives a
/// conservative start boundary for them. CLRs are redo-only operations.
fn redo<H: RecoveryHandler>(
    dir: &str, size: u64, from: Lsn, first_page: Lsn, handler: &mut H, report: &mut RecoveryReport,
) -> Result<(), SqlError> {
    let (redone, clrs) = replay_range(dir, size, from, first_page, handler, report.end_lsn)?;
    report.redone = redone;
    report.replayed_clrs = clrs;
    Ok(())
}

/// Repeat history over a durable WAL prefix. The standby supplies an
/// already decided range and therefore needs neither analysis nor undo.
pub fn replay_range<H: RecoveryHandler>(
    dir: &str, size: u64, from: Lsn, first_page: Lsn, handler: &mut H, end_lsn: Lsn,
) -> Result<(u64, u64), SqlError> {
    let mut redone = 0u64;
    let mut clrs = 0u64;
    let mut scan = Reader::with_segment_size(dir, from, size)?;
    while scan.position() < end_lsn {
        let start = scan.position();
        let (lsn, rec) = scan.next_record()?.ok_or_else(|| corrupt("gap in WAL redo range"))?;
        if lsn > end_lsn {
            return Err(corrupt("invalid redo boundary"));
        }
        match &rec.kind {
            Kind::PageRedo { .. } if lsn < first_page => {}
            Kind::PageRedo { .. } | Kind::Logical { .. } => {
                handler.redo(lsn, &rec)?;
                redone = redone.saturating_add(1);
            }
            Kind::Compensation { original_start, undo_next_lsn } => {
                let (end, original) = fetch(dir, size, *original_start, rec.xid)?;
                if end > start || original.prev_lsn != *undo_next_lsn
                    || !matches!(&original.kind, Kind::PageRedo { .. } | Kind::Logical { .. }) {
                    return Err(corrupt("invalid WAL compensation"));
                }
                handler.compensate(lsn, end, &original)?;
                clrs = clrs.saturating_add(1);
            }
            _ => {}
        }
    }
    Ok((redone, clrs))
}

/// Force one bounded group before any callback can write its pages.
fn apply_group<H: RecoveryHandler>(
    wal: &Wal, handler: &mut H, pending: &mut Vec<(Lsn, Lsn, Record)>,
) -> Result<(), SqlError> {
    if let Some((through, _, _)) = pending.last() {
        wal.flush_to(*through)?;
    }
    for (clr, original, record) in pending.drain(..) {
        handler.compensate(clr, original, &record)?;
    }
    Ok(())
}

/// End pointers have no length trailer. Index only losers' record boundaries,
/// never their payloads. A chain can reach behind the checkpoint.
fn undo<H: RecoveryHandler>(
    dir: &str, size: u64, wal: &Wal, table: &Analysis, handler: &mut H, report: &mut RecoveryReport,
) -> Result<(), SqlError> {
    let mut starts = HashMap::new();
    let mut scan = Reader::with_segment_size(dir, table.undo_from, size)?;
    while scan.position() < report.end_lsn {
        let start = scan.position();
        let (end, rec) = scan.next_record()?.ok_or_else(|| corrupt("gap in WAL undo range"))?;
        if matches!(table.txns.get(&rec.xid), Some(Txn::Active(_))) {
            starts.try_reserve(1).map_err(|_| no_memory())?;
            starts.insert(end, start);
        }
    }
    for (&xid, &txn) in &table.txns {
        if let Txn::Active(mut cursor) = txn {
            let mut last = cursor;
            let mut pending = Vec::new();
            while cursor != 0 {
                let start = *starts.get(&cursor).ok_or_else(|| corrupt("missing WAL predecessor"))?;
                let (end, rec) = fetch(dir, size, start, xid)?;
                if end != cursor || rec.prev_lsn > start {
                    return Err(corrupt("invalid WAL predecessor"));
                }
                match &rec.kind {
                    Kind::Compensation { undo_next_lsn, .. } => {
                        if *undo_next_lsn > start {
                            return Err(corrupt("forward WAL compensation link"));
                        }
                        cursor = *undo_next_lsn;
                    }
                    Kind::PageRedo { .. } | Kind::Logical { .. } => {
                        let page = handler.compensation_redo(&rec)?;
                        let batch = page.is_some() && cursor.saturating_sub(start) <= 32768;
                        if let Some(page) = page {
                            if !matches!(&page, Kind::PageRedo { .. }) {
                                return Err(invalid("expected page redo for compensation"));
                            }
                            wal.append(&Record::new(0, 0, page))?;
                        }
                        let clr = Kind::Compensation { original_start: start, undo_next_lsn: rec.prev_lsn };
                        last = wal.append(&Record::new(xid, last, clr))?;
                        report.undone = report.undone.saturating_add(1);
                        let next = rec.prev_lsn;
                        pending.push((last, cursor, rec));
                        if !batch || pending.len() >= 128 {
                            apply_group(wal, handler, &mut pending)?;
                        }
                        cursor = next;
                    }
                    _ => return Err(corrupt("unexpected WAL record in undo chain")),
                }
            }
            apply_group(wal, handler, &mut pending)?;
            wal.append(&Record::new(xid, last, Kind::Abort))?;
        }
    }
    Ok(())
}
