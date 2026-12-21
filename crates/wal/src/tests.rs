use super::*;
use std::fs::{self, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::sync::Arc;
use types::SqlError;

fn ok<T, E: std::fmt::Debug>(value: Result<T, E>) -> T {
    match value {
        Ok(v) => v,
        Err(e) => panic!("test failed: {:?}", e),
    }
}

fn scratch(name: &str) -> String {
    let dir = format!("{}/{}", ok(std::env::var("TEST_TMPDIR")), name);
    ok(fs::create_dir(&dir));
    dir
}

fn logical(xid: u64, prev: Lsn, len: usize) -> Record {
    Record::new(xid, prev, Kind::Logical { payload: vec![93; len] })
}

fn page(xid: u64, prev: Lsn) -> Record {
    Record::new(xid, prev, Kind::PageRedo { rel: 7, page_no: 9, payload: vec![1, 2, 3] })
}

fn snapshot(redo_lsn: Lsn, rec_lsn: Lsn) -> Kind {
    Kind::Checkpoint {
        redo_lsn, dirty_pages: vec![(7, 9, rec_lsn)], active_xids: vec![(5, rec_lsn)],
        next_xid: 6, next_rel: 8,
    }
}

#[test]
fn codec() {
    for mut rec in vec![
        logical(77, 42, 133), page(5, 0), Record::new(0, 0, snapshot(10, 55)),
        Record::new(3, 5, Kind::CommitAt(42)), Record::new(0, 0, Kind::Padding(11)),
        Record::new(0, 0, Kind::RestorePoint("before".to_string())),
        Record::new(3, 5, Kind::Commit), Record::new(8, 999, Kind::Abort),
        Record::new(2, 555, Kind::Compensation { original_start: 105, undo_next_lsn: 92 }),
    ] {
        rec.flags = 177;
        let mut bytes = ok(rec.encode());
        assert!(ok(Record::decode(&bytes)) == rec);
        while bytes.pop().is_some() {
            assert!(Record::decode(&bytes).is_err());
        }
    }
}

#[test]
fn malformed() {
    let mut seed = 12u32;
    for len in 0..512 {
        let mut bytes = Vec::new();
        for _ in 0..len {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            bytes.push((seed >> 24) as u8);
        }
        assert!(Record::decode(&bytes).is_err());
        if let Some(prefix) = bytes.get_mut(..4) {
            prefix.copy_from_slice(&(len as u32).to_le_bytes());
            assert!(Record::decode(&bytes).is_err());
        }
    }
    let mut bytes = ok(Record::new(0, 0, snapshot(0, 91)).encode());
    if let Some(count) = bytes.get_mut(46..50) {
        count.copy_from_slice(&u32::MAX.to_le_bytes());
    }
    if let Some(crc) = bytes.get_mut(4..8) {
        crc.fill(0);
    }
    let checksum = crc32c::crc32c(&bytes);
    if let Some(crc) = bytes.get_mut(4..8) {
        crc.copy_from_slice(&checksum.to_le_bytes());
    }
    assert!(Record::decode(&bytes).is_err());
    if let Some(len) = bytes.get_mut(..4) {
        len.copy_from_slice(&u32::MAX.to_le_bytes());
    }
    assert!(Record::decode(&bytes).is_err());
}

#[test]
fn cross_segments() {
    let dir = scratch("cross");
    let size = 16384;
    let wal = ok(Wal::with_segment_size(&dir, size));
    let mut ends = Vec::new();
    let mut last = 0;
    let mut spans = 0;
    for i in 0..10000 {
        let end = ok(wal.append(&logical(1, last, i % 431)));
        if end / size != last / size && end % size != 0 {
            spans += 1;
        }
        ends.push(end);
        last = end;
    }
    assert!(spans > 100);
    ok(wal.flush_to(last));
    drop(wal);
    let reopened = ok(Wal::with_segment_size(&dir, size));
    assert!(ok(reopened.flushed_lsn()) == last);
    let mut reader = ok(Reader::with_segment_size(&dir, 0, size));
    let mut prev = 0;
    for (i, end) in ends.into_iter().enumerate() {
        assert!(ok(reader.next_record()) == Some((end, logical(1, prev, i % 431))));
        prev = end;
    }
    assert!(ok(reader.next_record()).is_none());
}

#[test]
fn torn_tail() {
    let dir = scratch("torn");
    let wal = ok(Wal::with_segment_size(&dir, 1024));
    let good = ok(wal.append(&logical(0, 0, 996)));
    let torn = ok(wal.append(&logical(0, 0, 250)));
    ok(wal.flush_to(torn));
    drop(wal);
    let mut f = ok(OpenOptions::new().write(true).open(segment::path(&dir, 1024)));
    ok(f.seek(SeekFrom::Start(torn - 1024 - 100)));
    ok(f.write_all(&[0xee; 100]));
    drop(f);
    let mut scan = ok(Reader::with_segment_size(&dir, 0, 1024));
    assert!(ok(scan.next_record()).is_some());
    assert!(ok(scan.next_record()).is_none());
    assert!(scan.position() == good);
    let wal = ok(Wal::with_segment_size(&dir, 1024));
    assert!(ok(wal.end_lsn()) == good);
    let end = ok(wal.commit(1, 0, true));
    let mut scan = ok(Reader::with_segment_size(&dir, good, 1024));
    assert!(ok(scan.next_record()) == Some((end, Record::new(1, 0, Kind::Commit))));
    assert!(ok(scan.next_record()).is_none());
    let tail = ok(fs::read(segment::path(&dir, 1024)));
    assert!(tail.iter().skip(24).all(|b| *b == 0));
}

#[test]
fn shared_commits() {
    let dir = scratch("group");
    let wal = Arc::new(ok(Wal::open(&dir)));
    let mut threads = Vec::new();
    for i in 0..8u64 {
        let shared = Arc::clone(&wal);
        threads.push(ok(std::thread::Builder::new().spawn(move || {
            for j in 1..=500 {
                let end = ok(shared.commit(i * 500 + j, 0, true));
                assert!(ok(shared.flushed_lsn()) >= end);
            }
        })));
    }
    for handle in threads {
        assert!(handle.join().is_ok());
    }
    let calls = ok(wal.sync_count());
    println!("4000 synchronous commits, {} segment sync_data calls", calls);
    assert!(ok(wal.flushed_lsn()) == 4000 * 26);
    assert!(calls > 0 && calls < 2000);
}

#[test]
fn lone_decisions_and_commit_time() {
    let dir = scratch("lone");
    let wal = ok(Wal::open(&dir));
    assert!(ok(wal.last_commit()) == Some(0));
    // A version 2 commit (34 bytes) is still a lone decision.
    let end = ok(wal.append(&Record::new(1, 0, Kind::CommitAt(500))));
    assert!(end == 34 && ok(wal.lone_decision()));
    assert!(ok(wal.last_commit()) == Some(500));
    ok(wal.append(&page(2, 0)));
    assert!(!ok(wal.lone_decision()));
    ok(wal.flush_to(ok(wal.end_lsn())));
    assert!(!ok(wal.lone_decision()));
    ok(wal.append(&page(2, 0)));
    ok(wal.flush_to(ok(wal.end_lsn())));
    ok(wal.append(&Record::new(2, 34, Kind::Abort)));
    assert!(ok(wal.lone_decision()) && ok(wal.last_commit()) == Some(500));
    ok(wal.flush_to(ok(wal.end_lsn())));
    ok(wal.commit(3, 0, true));
    assert!(ok(wal.last_commit()).is_none());
    ok(wal.append(&Record::new(4, 0, Kind::CommitAt(900))));
    ok(wal.flush_to(ok(wal.end_lsn())));
    let at = ok(wal.end_lsn());
    ok(checkpoint(&wal, at, Kind::Checkpoint { redo_lsn: at, dirty_pages: vec![], active_xids: vec![], next_xid: 5, next_rel: 8 }));
    assert!(ok(Control::read(&dir)).map(|c| c.commit_time) == Some(Some(900)));
    ok(wal.append(&Record::new(5, 0, Kind::CommitAt(950))));
    ok(wal.flush_to(ok(wal.end_lsn())));
    drop(wal);
    // Reopening resumes from control and scans later commits.
    assert!(ok(ok(Wal::open(&dir)).last_commit()) == Some(950));
}

#[test]
fn sticky_failure() {
    let dir = scratch("sticky");
    let wal = ok(Wal::open(&dir));
    let end = ok(wal.commit(1, 0, false));
    assert!(ok(wal.flushed_lsn()) == 0);
    // Force create_new to fail. Removing the obstacle must not permit retry.
    let path = segment::path(&dir, 0);
    ok(fs::create_dir(&path));
    let failure = wal.flush_to(end);
    assert!(failure.is_err());
    ok(fs::remove_dir(&path));
    assert!(wal.flush_to(end) == failure);
    assert!(wal.commit(2, 0, false).is_err());
}

#[test]
fn control_file() {
    let dir = scratch("control");
    assert!(ok(Control::read(&dir)).is_none());
    let mut c = Control { checkpoint_lsn: 90, redo_lsn: 42, clean_shutdown: false, commit_time: None };
    ok(c.write(&dir));
    assert!(ok(Control::read(&dir)) == Some(c));
    c.clean_shutdown = true;
    c.commit_time = Some(77);
    ok(c.write(&dir));
    assert!(ok(Control::read(&dir)) == Some(c));
    assert!(ok(fs::metadata(format!("{}/krait.control", dir))).len() == 37);
    // Version 3 is written. Version 2 (same layout) still opens; others fail.
    let current = ok(fs::read(format!("{}/krait.control", dir)));
    assert!(current.get(4..8) == Some(3u32.to_le_bytes().as_slice()));
    for (version, accepted) in [(2u32, true), (4, false), (1, false)] {
        let mut body = current.get(..33).unwrap_or_default().to_vec();
        if let Some(v) = body.get_mut(4..8) { v.copy_from_slice(&version.to_le_bytes()); }
        let crc = crc32c::crc32c(&body);
        body.extend_from_slice(&crc.to_le_bytes());
        ok(fs::write(format!("{}/krait.control", dir), &body));
        assert!(Control::read(&dir).is_ok() == accepted);
    }
    // Version 1 (29 bytes) still opens, with an unknown commit time.
    let mut v1 = Vec::new();
    v1.extend_from_slice(&0x4b524149u32.to_le_bytes());
    v1.extend_from_slice(&1u32.to_le_bytes());
    v1.extend_from_slice(&90u64.to_le_bytes());
    v1.extend_from_slice(&42u64.to_le_bytes());
    v1.push(0);
    let crc = crc32c::crc32c(&v1);
    v1.extend_from_slice(&crc.to_le_bytes());
    ok(fs::write(format!("{}/krait.control", dir), &v1));
    assert!(ok(Control::read(&dir)) == Some(Control { checkpoint_lsn: 90, redo_lsn: 42, clean_shutdown: false, commit_time: None }));
    // A version 2 header on a 29-byte file is rejected, and vice versa.
    if let Some(v) = v1.get_mut(4) { *v = 2; }
    ok(fs::write(format!("{}/krait.control", dir), &v1));
    assert!(Control::read(&dir).is_err());
    ok(c.write(&dir));
    let mut file = ok(OpenOptions::new().write(true).open(format!("{}/krait.control", dir)));
    ok(file.seek(SeekFrom::Start(24)));
    ok(file.write_all(&[0]));
    assert!(Control::read(&dir).is_err());
}

struct Mock {
    events: Vec<(bool, Lsn)>,
    live: Vec<Lsn>,
    fail: bool,
}

impl RecoveryHandler for Mock {
    fn redo(&mut self, lsn: Lsn, _: &Record) -> Result<(), SqlError> {
        self.events.push((true, lsn));
        if !self.live.contains(&lsn) {
            self.live.push(lsn);
        }
        Ok(())
    }

    fn undo(&mut self, lsn: Lsn, _: &Record) -> Result<(), SqlError> {
        if self.fail {
            return Err(invalid("interrupted undo"));
        }
        self.events.push((false, lsn));
        self.live.retain(|v| *v != lsn);
        Ok(())
    }
}

#[test]
fn recover_twice() {
    let dir = scratch("recover");
    let wal = ok(Wal::open(&dir));
    let before = ok(wal.append(&page(0, 0)));
    let a = ok(wal.append(&page(5, 0)));
    assert!(checkpoint(&wal, before, snapshot(0, before)).is_err());
    ok(checkpoint(&wal, a, snapshot(before, a)));
    let b = ok(wal.append(&logical(5, a, 16)));
    let c = ok(wal.append(&page(6, 0)));
    ok(wal.commit(6, c, true));
    drop(wal);
    let mut handler = Mock { events: Vec::new(), live: Vec::new(), fail: false };
    let report = ok(recover(&dir, &mut handler));
    let calls = vec![(true, a), (true, b), (true, c), (false, b), (false, a)];
    assert!(handler.events == calls);
    assert!(report.committed == 1 && report.in_flight == 1);
    assert!(report.undone == 2 && report.redone == 3 && report.dirty_pages == 1);
    assert!(handler.live == vec![c]);
    handler.events.clear();
    let again = ok(recover(&dir, &mut handler));
    assert!(again.aborted == 1 && again.in_flight == 0 && again.undone == 0);
    assert!(again.end_lsn == report.end_lsn && again.replayed_clrs == 2);
    assert!(handler.live == vec![c] && handler.events == calls);
}

#[test]
fn interrupted_undo() {
    let dir = scratch("interrupted");
    let wal = ok(Wal::open(&dir));
    let first = ok(wal.append(&logical(7, 0, 9)));
    let second = ok(wal.append(&logical(7, first, 9)));
    ok(wal.flush_to(second));
    drop(wal);
    let mut handler = Mock { events: Vec::new(), live: Vec::new(), fail: true };
    assert!(recover(&dir, &mut handler).is_err());
    handler.fail = false;
    let report = ok(recover(&dir, &mut handler));
    assert!(report.replayed_clrs == 1 && report.undone == 1);
    assert!(handler.live.is_empty());
}

struct Count(u64);

impl RecoveryHandler for Count {
    fn redo(&mut self, _: Lsn, _: &Record) -> Result<(), SqlError> {
        self.0 += 1;
        Ok(())
    }

    fn undo(&mut self, _: Lsn, _: &Record) -> Result<(), SqlError> {
        Err(invalid("unexpected undo"))
    }
}

#[test]
fn recovery_time() {
    let dir = scratch("timing");
    let wal = ok(Wal::open(&dir));
    let record = page(0, 0);
    for _ in 0..100000 {
        ok(wal.append(&record));
    }
    ok(wal.flush_to(ok(wal.end_lsn())));
    drop(wal);
    let mut counter = Count(0);
    let report = ok(recover(&dir, &mut counter));
    assert!(counter.0 == 100000 && report.analyzed == 100000);
    println!("100000 records recovered in {} us", report.elapsed.as_micros());
}
