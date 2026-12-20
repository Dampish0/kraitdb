//! Offline benchmark. No live server, network, or SQL. Use a fresh
//! TEST_TMPDIR. Timings include only the work identified by each label.

use moon::{Edit, Extent, Fact, Flat};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use types::SqlError;
use wal::{Kind, Reader, Record, Wal};

type Result<T> = std::result::Result<T, SqlError>;

fn bad() -> SqlError {
    SqlError::new("XX000", "benchmark invariant failed".to_string())
}

fn io(e: std::io::Error) -> SqlError {
    SqlError::new("58030", e.to_string())
}

fn now() -> Result<Instant> {
    Instant::try_now().map_err(|_| SqlError::new("58030", "clock unavailable".to_string()))
}

fn elapsed(start: Instant) -> Result<u128> {
    Ok(now()?.checked_duration_since(start).ok_or_else(bad)?.as_nanos())
}

const ROWS: usize = 262144;
const CUT: u64 = 512;

fn row(seed: u32) -> Option<Fact> {
    let amount = if seed % 19 == 0 { None } else { Some(seed as i32) };
    Some(Fact { key: Some((seed >> 26) as u8), amount })
}

/// A permutation of slots avoids repeated edits in this timing sample.
fn extent() -> Result<Extent> {
    let mut base = Vec::with_capacity(ROWS);
    let mut edits = Vec::with_capacity(4096);
    let mut seed = 41u32;
    for _ in 0..ROWS {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        base.push(row(seed));
    }
    for i in 0..4096usize {
        let slot = (i * 7919) % ROWS;
        let before = *base.get(slot).ok_or_else(bad)?;
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        edits.push(Edit { slot, before, seq: 1 + (i / 4) as u64, after: row(seed) });
    }
    let start = now()?;
    let e = Extent::build(&base, &edits, 1024)?;
    println!("build rows={} edits={} entries={} ns={}", ROWS, edits.len(), e.entries(), elapsed(start)?);
    Ok(e)
}

fn mask(i: u32) -> u64 {
    0x1210090100840000u64.rotate_left(i % 64)
}

/// Vary the requested sets, consume both coordinates and use the exact
/// same 64 queries in the two loops. Time enough repeats for the short one.
fn reads() -> Result<()> {
    let e = extent()?;
    let start = now()?;
    let flat = Flat::materialize(&e, CUT)?;
    println!("flatten ns={}", elapsed(start)?);
    for i in 0..64 {
        if e.aggregate(mask(i), CUT)? != flat.scan(mask(i))
            || e.aggregate(1u64 << i, CUT)?.count != flat.count(i as u8) {
            return Err(bad());
        }
    }
    for pass in 0..3 {
        let start = now()?;
        let mut sum = 0i128;
        for i in 0..128 {
            let state = flat.scan(mask(i));
            sum += i128::from(state.sum) + i128::from(state.count);
        }
        let scan = elapsed(start)?;
        let start = now()?;
        let mut reduced = 0i128;
        for i in 0..131072 {
            let state = e.aggregate(mask(i), CUT)?;
            reduced += i128::from(state.sum) + i128::from(state.count);
        }
        let history = elapsed(start)?;
        if reduced != sum * 1024 { return Err(bad()); }
        println!("pass={} scan128_ns={} reduce131072_ns={} checksum={}", pass, scan, history, sum);

        let start = now()?;
        let mut count = 0i64;
        for i in 0..1024 {
            count += flat.count((i % 64) as u8);
        }
        let simd = elapsed(start)?;
        let start = now()?;
        let mut indexed = 0i64;
        for i in 0..1048576 {
            indexed += e.aggregate(1u64 << (i % 64), CUT)?.count;
        }
        let lookup = elapsed(start)?;
        if indexed != count * 1024 { return Err(bad()); }
        println!("count1024_ns={} lookup1048576_ns={} checksum={}", simd, lookup, count);

        let start = now()?;
        let mut checksum = 0i64;
        for i in 0..1048576usize {
            let slot = (i * 7919) % ROWS;
            if let Some(value) = e.point(slot, CUT)?.and_then(|r| r.amount) {
                checksum += i64::from(value);
            }
        }
        println!("point1048576_ns={} checksum={}", elapsed(start)?, checksum);
    }
    Ok(())
}

/// Isolate the coherence cost of sharing a read-mostly directory. Both
/// paths load a publication word per point. Only the frequency of taking
/// an Arc reference to an already available extent changes.
fn points(e: &Arc<Extent>, published: &AtomicU64, first: usize,
    batches: usize, width: usize) -> Result<i64> {
    let mut checksum = 0i64;
    let mut pos = first;
    for _ in 0..batches {
        let pin = Arc::clone(e);
        for _ in 0..width {
            let seq = published.load(Ordering::Acquire);
            let slot = pos.wrapping_mul(7919) % ROWS;
            if let Some(value) = pin.point(slot, seq)?.and_then(|r| r.amount) {
                checksum = checksum.checked_add(i64::from(value)).ok_or_else(bad)?;
            }
            pos = pos.wrapping_add(1);
        }
    }
    Ok(checksum)
}

/// Fixed total work. Use a start gate so thread creation is outside
/// the interval. Keep join, scheduler skew and the final reduction in it.
fn scaling() -> Result<()> {
    let extent = Arc::new(extent()?);
    let published = Arc::new(AtomicU64::new(CUT));
    let mut expected = None;
    for pass in 0..3 {
        for n in [1usize, 4, 8, 16] {
            let per_worker = 4194304usize / n;
            for step in 0..3 {
                let width = match (step + pass) % 3 {
                    0 => 1,
                    1 => 64,
                    _ => per_worker,
                };
                let gate = Arc::new(Mutex::new(()));
                let blocked = gate.lock().map_err(|_| bad())?;
                let mut handles = Vec::new();
                for worker in 0..n {
                    let g = Arc::clone(&gate);
                    let e = Arc::clone(&extent);
                    let p = Arc::clone(&published);
                    handles.push(std::thread::Builder::new().spawn(move || {
                        drop(g.lock().map_err(|_| bad())?);
                        points(&e, &p, worker * per_worker, per_worker / width, width)
                    }).map_err(io)?);
                }
                let start = now()?;
                let mut total = 0i64;
                drop(blocked);
                for handle in handles {
                    let partial = handle.join().map_err(|_| bad())??;
                    total = total.checked_add(partial).ok_or_else(bad)?;
                }
                let ns = elapsed(start)?;
                if expected.map_or(false, |v| v != total) { return Err(bad()); }
                expected = Some(total);
                println!("pass={} workers={} width={} points4194304_ns={} check={}",
                    pass, n, width, ns, total);
            }
        }
    }
    Ok(())
}

const WRITERS: usize = 16;
const ROUNDS: usize = 32;

/// One synthetic transaction with a 128-byte payload. Force through
/// the decision end and check what every caller observed on return.
fn commit(wal: &Wal, id: u64) -> Result<()> {
    let prev = wal.append(&Record::new(id, 0, Kind::Logical { payload: vec![id as u8; 128] }))?;
    let end = wal.commit(id, prev, true)?;
    if wal.flushed_lsn()? < end { return Err(bad()); }
    Ok(())
}

fn writer(wal: Arc<Wal>, gate: Arc<Mutex<()>>, outer: Arc<Mutex<()>>,
    serial: bool, index: usize) -> Result<Vec<u128>> {
    let mut samples = Vec::with_capacity(ROUNDS);
    drop(gate.lock().map_err(|_| bad())?);
    for round in 0..ROUNDS {
        let id = (index * ROUNDS + round + 1) as u64;
        let start = now()?;
        if serial {
            let _guard = outer.lock().map_err(|_| bad())?;
            commit(&wal, id)?;
        } else {
            commit(&wal, id)?;
        }
        samples.push(elapsed(start)?);
    }
    Ok(samples)
}

/// Check every link and decision, including interleaved records. This is
/// a normal readback check, not power-loss testing or store recovery.
fn readback(dir: &str, from: u64, end: u64) -> Result<()> {
    let mut reader = Reader::open(dir, from)?;
    let mut links = vec![0u64; WRITERS * ROUNDS];
    while let Some((pos, rec)) = reader.next_record()? {
        let slot = rec.xid.checked_sub(1).ok_or_else(bad)?;
        let link = links.get_mut(slot as usize).ok_or_else(bad)?;
        match rec.kind {
            Kind::Logical { payload } if *link == 0 && rec.prev_lsn == 0
                && payload == vec![rec.xid as u8; 128] => *link = pos,
            Kind::Commit if *link != 0 && *link != u64::MAX && rec.prev_lsn == *link => *link = u64::MAX,
            _ => return Err(bad()),
        }
    }
    if reader.position() != end || links.iter().any(|&v| v != u64::MAX) { return Err(bad()); }
    Ok(())
}

fn writes(tmp: &str, serial: bool, pass: usize) -> Result<()> {
    let dir = format!("{}/moon-{}-{}", tmp, pass, serial);
    std::fs::create_dir(&dir).map_err(io)?;
    let wal = Arc::new(Wal::open(&dir)?);
    commit(&wal, 9999)?;
    let from = wal.flushed_lsn()?;
    let calls = wal.sync_count()?;
    let gate = Arc::new(Mutex::new(()));
    let outer = Arc::new(Mutex::new(()));
    let blocked = gate.lock().map_err(|_| bad())?;
    let mut handles = Vec::new();
    for index in 0..WRITERS {
        let w = Arc::clone(&wal);
        let g = Arc::clone(&gate);
        let lock = Arc::clone(&outer);
        handles.push(std::thread::Builder::new().spawn(move || writer(w, g, lock, serial, index)).map_err(io)?);
    }
    let mut samples = Vec::with_capacity(WRITERS * ROUNDS);
    let start = now()?;
    drop(blocked);
    for handle in handles {
        samples.extend(handle.join().map_err(|_| bad())??);
    }
    let ns = elapsed(start)?;
    samples.sort_by(|a, b| a.cmp(b));
    let n = samples.len();
    let p50 = samples.get(255).ok_or_else(bad)?;
    let p99 = samples.get(506).ok_or_else(bad)?;
    let end = wal.flushed_lsn()?;
    let syncs = wal.sync_count()?.checked_sub(calls).ok_or_else(bad)?;
    let bytes = end.checked_sub(from).ok_or_else(bad)?;
    drop(wal);
    readback(&dir, from, end)?;
    println!("pass={} serial={} n={} ns={} p50_ns={} p99_ns={} syncs={} bytes={}",
        pass, serial, n, ns, p50, p99, syncs, bytes);
    Ok(())
}

fn run() -> Result<()> {
    if std::env::var("MOON_POINTS_ONLY").is_ok() { return scaling(); }
    let tmp = std::env::var("TEST_TMPDIR").map_err(|_| bad())?;
    if tmp.is_empty() { return Err(bad()); }
    reads()?;
    for pass in 0..3 {
        writes(&tmp, pass % 2 == 0, pass)?;
        writes(&tmp, pass % 2 != 0, pass)?;
    }
    Ok(())
}

fn main() {
    if let Err(e) = run() {
        eprintln!("{} {}", e.code, e.message);
        std::process::exit(1);
    }
}
