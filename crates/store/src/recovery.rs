//! Normal abort and restart use the same idempotent slot restoration.
//! A system PageRedo can survive without its following CLR, so restoring
//! a slot also has to work when the slot already has its original value.
use crate::{codec::Input, corrupt, FIRST_REL};
use std::collections::BTreeSet;
use storage::{apply, heap_page, page, DataFiles, Page, PageOp, Tid, PAGE_SIZE};
use types::SqlError;
use wal::{Kind, Record, RecoveryHandler};

pub(crate) fn page_record(rel: u32, page_no: u32, op: &PageOp) -> Kind {
    let mut payload = Vec::new();
    op.encode(&mut payload);
    Kind::PageRedo { rel, page_no, payload }
}

/// Tag zero is a nontransactional reservation. Tags one and two describe
/// a formerly vacant and a formerly occupied slot respectively.
pub(crate) fn allocation(rel: u32) -> Kind {
    let mut payload = vec![0];
    payload.extend_from_slice(&rel.to_le_bytes());
    Kind::Logical { payload }
}

pub(crate) struct Before {
    pub rel: u32,
    pub tid: Tid,
    slots: u16,
    row: Option<Vec<u8>>,
}

impl Before {
    pub fn capture(rel: u32, tid: Tid, p: &Page) -> Result<Before, SqlError> {
        let slots = heap_page::slots(p)?;
        let row = if tid.1 < slots { heap_page::get(p, tid.1)?.map(|r| r.to_vec()) } else { None };
        Ok(Before { rel, tid, slots, row })
    }

    pub fn logical(&self) -> Kind {
        let mut payload = vec![if self.row.is_some() { 2 } else { 1 }];
        payload.extend_from_slice(&self.rel.to_le_bytes());
        payload.extend_from_slice(&self.tid.0.to_le_bytes());
        payload.extend_from_slice(&self.tid.1.to_le_bytes());
        payload.extend_from_slice(&self.slots.to_le_bytes());
        if let Some(row) = &self.row {
            payload.extend_from_slice(row);
        }
        Kind::Logical { payload }
    }

    fn decode(record: &Record) -> Result<Before, SqlError> {
        if let Kind::Logical { payload } = &record.kind {
            let mut input = Input(payload);
            let tag = input.byte()?;
            let rel = input.word()?;
            let tid = (input.word()?, input.short()?);
            let slots = input.short()?;
            let row = match tag {
                1 if input.0.is_empty() => None,
                2 if input.0.len() <= heap_page::MAX_TUPLE_SIZE => Some(input.0.to_vec()),
                _ => return Err(corrupt()),
            };
            return Ok(Before { rel, tid, slots, row });
        }
        Err(corrupt())
    }

    pub fn inverse(&self, p: &Page) -> Result<PageOp, SqlError> {
        let mut copy = Box::new(*p);
        heap_page::restore(&mut copy, self.tid.1, self.slots, self.row.as_deref())?;
        Ok(PageOp::FullImage(copy))
    }
}

/// Keep the last redo page hot for runs of inserts. WAL through redo is
/// durable on entry, and the recovery writer forces each CLR group first.
pub(crate) struct Restart<'a> {
    files: &'a DataFiles,
    present: &'a mut BTreeSet<u32>,
    pub replica: bool,
    last: Option<(u32, u32, Box<Page>)>,
    pub inverses: Vec<Vec<u8>>,
    pub next_rel: u32,
}

impl<'a> Restart<'a> {
    pub fn new(files: &'a DataFiles, present: &'a mut BTreeSet<u32>) -> Restart<'a> {
        Restart { files, present, replica: false, last: None, inverses: Vec::new(), next_rel: FIRST_REL }
    }

    pub fn flush(&mut self) -> Result<(), SqlError> {
        if let Some((rel, n, p)) = self.last.take() {
            self.files.write_page(rel, n, &p)?;
        }
        Ok(())
    }

    fn page(&mut self, rel: u32, n: u32, image: bool) -> Result<&mut Page, SqlError> {
        if self.last.as_ref().map(|(r, b, _)| (*r, *b)) != Some((rel, n)) {
            self.flush()?;
            let pages = self.files.num_pages(rel)?;
            if n >= pages {
                if !image { return Err(corrupt()); }
                // Builds reserve block zero and publish it last. Splits can
                // also leave unreachable, unwritten allocations behind.
                for _ in pages..=n { self.files.extend(rel)?; }
            }
            let p = match self.files.read_page(rel, n) {
                Err(e) if image && e.code == "XX001" => Box::new([0; PAGE_SIZE]),
                other => other?,
            };
            self.last = Some((rel, n, p));
        }
        Ok(self.last.as_mut().ok_or_else(corrupt)?.2.as_mut())
    }

}

impl RecoveryHandler for Restart<'_> {
    fn redo(&mut self, lsn: u64, record: &Record) -> Result<(), SqlError> {
        match &record.kind {
            Kind::PageRedo { rel, page_no, payload } if self.present.contains(rel) => {
                if let Some((&43, bytes)) = payload.split_first() {
                    if crate::index::relation(bytes)? != *rel { return Err(corrupt()); }
                    if !self.replica { self.inverses.push(bytes.to_vec()); }
                    return Ok(());
                }
                if matches!(payload.first(), Some(32..=42 | 44..=47)) {
                    let op = btree::BtreeOp::decode(payload)?;
                    let p = self.page(*rel, *page_no, op.is_image())?;
                    return btree::apply(p, &op, lsn);
                }
                let op = PageOp::decode(payload)?;
                let p = self.page(*rel, *page_no, matches!(&op, PageOp::FullImage(_)))?;
                apply(p, &op, lsn)?;
            }
            Kind::Logical { payload } if record.xid == 0 => {
                let mut input = Input(payload);
                if input.byte()? != 0 || input.0.len() != 4 {
                    return Err(corrupt());
                }
                let rel = input.word()?;
                if rel < FIRST_REL { return Err(corrupt()); }
                self.next_rel = self.next_rel.max(rel.checked_add(1).ok_or_else(corrupt)?);
                // A primary creates files outside WAL after forcing the reservation.
                // A standby may only have that reservation on disk after a crash.
                if self.replica && self.present.insert(rel) {
                    self.files.create(rel)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn compensation_redo(&mut self, record: &Record) -> Result<Option<Kind>, SqlError> {
        if let Kind::Logical { payload } = &record.kind {
            if matches!(payload.first(), Some(3 | 4)) {
                let rel = crate::index::relation(payload)?;
                self.inverses.push(payload.clone());
                let mut redo = vec![43];
                redo.extend_from_slice(payload);
                return Ok(Some(Kind::PageRedo { rel, page_no: 0, payload: redo }));
            }
        }
        let b = Before::decode(record)?;
        // A logical-only prefix may name an unwritten reservation. Every
        // changed page has a covering image since the retained undo boundary.
        if !self.present.contains(&b.rel) || b.tid.0 >= self.files.num_pages(b.rel)? {
            if b.row.is_some() && self.present.contains(&b.rel) {
                return Err(corrupt());
            }
            return Ok(None);
        }
        let op = PageOp::Restore { slot: b.tid.1, slots: b.slots, tuple: b.row };
        Ok(Some(page_record(b.rel, b.tid.0, &op)))
    }

    fn undo(&mut self, _: u64, _: &Record) -> Result<(), SqlError> {
        Err(corrupt())
    }

    fn compensate(&mut self, clr: u64, _: u64, record: &Record) -> Result<(), SqlError> {
        if let Kind::Logical { payload } = &record.kind {
            if matches!(payload.first(), Some(3 | 4)) { return Ok(()); }
        }
        let b = Before::decode(record)?;
        if self.present.contains(&b.rel) && b.tid.0 < self.files.num_pages(b.rel)? {
            let p = self.page(b.rel, b.tid.0, false)?;
            if page::lsn(p) < clr {
                let op = PageOp::Restore { slot: b.tid.1, slots: b.slots, tuple: b.row };
                apply(p, &op, clr)?;
            }
        }
        Ok(())
    }
}
