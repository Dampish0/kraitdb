use super::*;
use types::{Decimal, Value};

fn ok<T, E: std::fmt::Debug>(r: Result<T, E>) -> T {
    match r {
        Ok(v) => v,
        Err(e) => panic!("test failed: {:?}", e),
    }
}

fn scratch(name: &str) -> String {
    format!("{}/{}", ok(std::env::var("TEST_TMPDIR")), name)
}

fn open(path: &str) -> Store {
    ok(Store::open(path, Options { frames: 2, segment_size: 4096,
        checkpoint_bytes: 0, synchronous_commit: true }))
}

fn row(n: i32) -> Vec<Value> {
    vec![Value::Int4(n), Value::Null]
}

fn setup(db: &Store) -> (u32, Tid) {
    let mut tx = ok(db.begin());
    let rel = ok(tx.create_relation());
    let tid = ok(tx.insert(rel, &row(1)));
    ok(tx.catalog_put(rel, b"table"));
    ok(tx.commit());
    (rel, tid)
}

fn check(db: &Store, rel: u32, tid: Tid) {
    let mut tx = ok(db.begin());
    assert!(ok(tx.scan(rel)) == vec![(tid, row(1))]);
    assert!(ok(tx.catalog_scan()) == vec![(rel, b"table".to_vec())]);
    ok(tx.abort());
}

#[test]
fn cancel_and_undo_index_work() {
    let db = open(&scratch("indexed_mark"));
    let (rel, tid) = setup(&db);
    let mut tx = ok(db.begin());
    let cancelled = || SqlError::new("57014", "cancelled".to_string());
    assert!(matches!(tx.scan_checked(rel, || Err(cancelled())), Err(e) if e.code == "57014"));
    let spec = btree::Spec {
        name: "idx".to_string(), unique: true,
        columns: vec![btree::Column { ty: types::Type::Int4, desc: false, nulls_first: false }],
    };
    let entries = vec![(vec![Value::Int4(1)], tid)];
    let start = tx.mark();
    let mut calls = 0;
    let result = tx.build_index_checked(spec.clone(), &entries, || {
        calls += 1;
        if calls == 3 { Err(cancelled()) } else { Ok(()) }
    });
    assert!(matches!(result, Err(e) if e.code == "57014"));
    ok(tx.rollback_to(start));
    let index = ok(tx.build_index(spec, &entries));
    let mark = tx.mark();
    let extra = ok(tx.insert(rel, &row(2)));
    assert!(ok(tx.index_edit(index, &[Value::Int4(2)], extra, true)));
    ok(tx.rollback_to(mark));
    let mut pairs = Vec::new();
    ok(tx.range(index, btree::Bound::Unbounded, btree::Bound::Unbounded,
        btree::Direction::Forward, |_, t| {
            pairs.push((t, tx.get(rel, t)?));
            Ok(true)
        }));
    assert!(pairs == vec![(tid, Some(row(1)))]);
    ok(tx.rollback_to(start));
    assert!(tx.check_index(index).is_err());
    ok(tx.commit());
}

/// Undo reads the key's types back from the log, a user's type too: at
/// ROLLBACK, and at a restart after a crash that left the work open.
#[test]
fn undo_keys_of_user_types() {
    let dir = scratch("enum_undo");
    let db = open(&dir);
    let (rel, tid) = setup(&db);
    let column = |ty| btree::Column { ty, desc: false, nulls_first: false };
    let spec = btree::Spec {
        name: "idx".to_string(), unique: true,
        columns: vec![column(types::Type::Named(16999)), column(types::Type::Int4.array())],
    };
    let key = |rank: u32| vec![Value::Enum(16999, rank, "a".to_string()), Value::Null];
    let mut tx = ok(db.begin());
    let index = ok(tx.build_index(spec.clone(), &[(key(1), tid)]));
    ok(tx.commit());
    let mut tx = ok(db.begin());
    ok(tx.open_index(index, spec.clone()));
    let mark = tx.mark();
    let extra = ok(tx.insert(rel, &row(2)));
    assert!(ok(tx.index_edit(index, &key(2), extra, true)));
    ok(tx.rollback_to(mark));
    let extra = ok(tx.insert(rel, &row(3)));
    assert!(ok(tx.index_edit(index, &key(3), extra, true)));
    ok(db.checkpoint());
    drop(tx);
    drop(db);
    let db = open(&dir);
    let mut tx = ok(db.begin());
    ok(tx.open_index(index, spec));
    let mut pairs = Vec::new();
    ok(tx.range(index, btree::Bound::Unbounded, btree::Bound::Unbounded,
        btree::Direction::Forward, |_, t| { pairs.push(t); Ok(true) }));
    assert!(pairs == vec![tid]);
    ok(tx.commit());
}

/// A version two row adds the writer's id; version one rows count as frozen.
#[test]
fn stamped_rows() {
    let values = row(7);
    let old = ok(encode_row(&values));
    let new = ok(crate::codec::encode_stamped(&values, 41));
    assert!(ok(crate::codec::stamp(&old)) == crate::codec::FROZEN_XID);
    assert!(ok(crate::codec::stamp(&new)) == 41);
    assert!(ok(decode_row(&old)) == values && ok(decode_row(&new)) == values);
    assert!(old.len() == new.len());
    assert!(crate::codec::stamp(&[2, 1]).is_err() && crate::codec::stamp(&[]).is_err());
}

#[test]
fn codec() {
    let values = vec![Value::Null, Value::Bool(false), Value::Bool(true), Value::Int4(i32::MIN),
        Value::Int8(i64::MAX), Value::Bpchar("x  ".to_string()), Value::Text("é\0🐍".to_string()),
        Value::Numeric(Decimal { mantissa: -123456789012345678901234567890, scale: 22 }),
        Value::Float8(-0.0), Value::Float8(f64::from_bits(0x7ff8000000000035)),
        Value::Float8(f64::INFINITY), Value::Float8(f64::NEG_INFINITY)];
    let bytes = ok(encode_row(&values));
    assert!(ok(encode_row(&ok(decode_row(&bytes)))) == bytes);
    for end in 0..bytes.len() {
        if let Some(prefix) = bytes.get(..end) {
            assert!(decode_row(prefix).is_err());
        }
    }
    assert!(decode_row(&[1, 1, 0, 0, 0, 6, 1, 0, 0, 0, 255]).is_err());
    let mut seed = 59u32;
    for n in 0..512 {
        let mut bytes = vec![1, 1, 0, 0, 0, (n % 10) as u8];
        for _ in 0..n % 39 {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            bytes.push((seed >> 24) as u8);
        }
        if let Ok(values) = decode_row(&bytes) {
            assert!(ok(encode_row(&values)) == bytes);
        }
        if let Some(tail) = bytes.get(5..) {
            let _ = decode_row(tail);
        }
    }
}

#[test]
fn commit_reopen_and_clean_close() {
    let dir = scratch("commit");
    let db = open(&dir);
    let (rel, tid) = setup(&db);
    drop(db);
    let db = open(&dir);
    check(&db, rel, tid);
    ok(db.close());
    let control = ok(Control::read(&dir));
    assert!(control.map_or(false, |c| c.clean_shutdown && c.redo_lsn == c.checkpoint_lsn));
    let db = open(&dir);
    check(&db, rel, tid);
    assert!(ok(Control::read(&dir)).map_or(false, |c| !c.clean_shutdown));
}

#[test]
fn abort_move_reuse_and_catalog() {
    let db = open(&scratch("abort"));
    let (rel, tid) = setup(&db);
    let mut tx = ok(db.begin());
    let big = vec![Value::Text("b".repeat(6000))];
    ok(tx.insert(rel, &big));
    let moved = ok(tx.update(rel, tid, &big));
    assert!(moved.0 != tid.0);
    assert!(ok(tx.get(rel, tid)).is_none());
    ok(tx.delete(rel, moved));
    ok(tx.insert(rel, &row(3)));
    ok(tx.catalog_put(rel, b"replacement"));
    ok(tx.abort());
    check(&db, rel, tid);
}

#[test]
fn savepoint_and_line_pointer_space() {
    let dir = scratch("mark");
    let db = open(&dir);
    let mut tx = ok(db.begin());
    let rel = ok(tx.create_relation());
    let big = vec![Value::Text("a".repeat(8150))];
    let tid = ok(tx.insert(rel, &big));
    let mark = tx.mark();
    ok(tx.update(rel, tid, &row(2)));
    let stale = tx.mark();
    ok(tx.insert(rel, &row(3)));
    ok(tx.rollback_to(mark));
    assert!(ok(tx.get(rel, tid)) == Some(big.clone()));
    ok(tx.catalog_put(1, b"new branch"));
    assert!(tx.rollback_to(stale).is_err());
    ok(tx.commit());
    drop(db);
    let db = open(&dir);
    let tx = ok(db.begin());
    assert!(ok(tx.scan(rel)) == vec![(tid, big)]);
}

#[test]
fn transactional_files() {
    let dir = scratch("ddl");
    let db = open(&dir);
    let (rel, tid) = setup(&db);
    let mut tx = ok(db.begin());
    let gone = ok(tx.create_relation());
    ok(tx.insert(gone, &row(4)));
    ok(tx.drop_relation(rel));
    ok(tx.catalog_delete(rel));
    assert!(tx.scan(rel).is_err());
    ok(tx.abort());
    assert!(File::open(format!("{}/base/{}", dir, gone)).is_err());
    drop(db);
    let db = open(&dir);
    check(&db, rel, tid);
    let mut tx = ok(db.begin());
    assert!(ok(tx.create_relation()) > gone);
    ok(tx.catalog_delete(rel));
    ok(tx.drop_relation(rel));
    ok(tx.commit());
    assert!(File::open(format!("{}/base/{}", dir, rel)).is_err());
    drop(db);
    let db = open(&dir);
    let tx = ok(db.begin());
    assert!(tx.scan(rel).is_err() && ok(tx.catalog_scan()).is_empty());
}

#[test]
fn loser_and_repeated_restart() {
    let dir = scratch("loser");
    let db = open(&dir);
    let (rel, tid) = setup(&db);
    let mut tx = ok(db.begin());
    ok(tx.delete(rel, tid));
    let mark = tx.mark();
    ok(tx.insert(rel, &row(5)));
    ok(tx.rollback_to(mark));
    ok(tx.drop_relation(rel));
    let abandoned = ok(tx.create_relation());
    ok(tx.insert(abandoned, &row(6)));
    ok(db.checkpoint());
    drop(tx);
    drop(db);
    let db = open(&dir);
    check(&db, rel, tid);
    assert!(File::open(format!("{}/base/{}", dir, abandoned)).is_err());
    drop(db);
    check(&open(&dir), rel, tid);
}

#[test]
fn replay_compensations_before_data_sync() {
    let dir = scratch("clr");
    let db = open(&dir);
    let (rel, tid) = setup(&db);
    ok(db.checkpoint());
    let mut tx = ok(db.begin());
    ok(tx.delete(rel, tid));
    for n in 0..300 {
        ok(tx.insert(rel, &row(n)));
    }
    ok(db.checkpoint());
    drop(tx);
    drop(db);
    // Simulate another crash with forced CLR groups but the last page
    // still in the restart cache, before publishing any new checkpoint.
    {
        let files = ok(DataFiles::open(&dir));
        let mut present = ok(inventory(&dir, &files));
        let mut handler = recovery::Restart::new(&files, &mut present);
        let report = ok(wal::recover_with_segment_size(&dir, 4096, &mut handler));
        assert!(report.undone == 301);
    }
    check(&open(&dir), rel, tid);
}

#[test]
fn prune_and_undo_across_checkpoint() {
    let dir = scratch("retention");
    let db = open(&dir);
    let (rel, tid) = setup(&db);
    ok(db.checkpoint());
    assert!(File::open(format!("{}/wal/0000000000000000", dir)).is_err());
    let mut tx = ok(db.begin());
    ok(tx.update(rel, tid, &row(7)));
    ok(db.checkpoint());
    ok(tx.delete(rel, tid));
    ok(db.inner.wal.flush_to(ok(db.inner.wal.end_lsn())));
    drop(tx);
    drop(db);
    check(&open(&dir), rel, tid);
}

#[test]
fn checkpoint_then_more_work_and_torn_page() {
    use std::io::Write;
    let dir = scratch("torn");
    let db = open(&dir);
    let (rel, tid) = setup(&db);
    ok(db.checkpoint());
    let mut tx = ok(db.begin());
    ok(tx.update(rel, tid, &row(8)));
    ok(tx.commit());
    drop(db);
    let mut file = ok(fs::OpenOptions::new().write(true).open(format!("{}/base/{}", dir, rel)));
    ok(file.write_all(&[255; 64]));
    drop(file);
    let db = open(&dir);
    let tx = ok(db.begin());
    assert!(ok(tx.get(rel, tid)) == Some(row(8)));
}

#[test]
fn pin_move_reuse_and_rewind() {
    let db = open(&scratch("pin_move"));
    let (rel, tid) = setup(&db);
    let mut tx = ok(db.begin());
    let budget = Budget::new(1 << 20);
    assert!(ok(tx.prepare_image(None,&Budget::new(1),1,1)).is_none());
    let Some(base) = ok(tx.prepare_image(None,&budget,1,1)) else { panic!("no base"); };
    assert!(base.changes().iter().next().is_none());
    let id = ok(base.row_id(rel,tid));
    assert!(id.is_some());
    tx.statement(1,budget.limit());
    let moved = ok(tx.update(rel,tid,&row(2)));
    let mark = tx.mark();
    ok(tx.delete(rel,moved));
    ok(tx.rollback_to(mark));
    let Some(mut next) = ok(tx.prepare_image(Some(&base),&budget,2,1)) else { panic!("no image"); };
    ok(tx.commit());
    ok(next.seal(ok(db.durable())));
    assert!(next.changes().iter().count() == 1);
    assert!(ok(next.row_id(rel,moved)) == id);
    let mut tx = ok(db.begin());
    tx.statement(1,budget.limit());
    ok(tx.delete(rel,moved));
    let new = ok(tx.insert(rel,&row(3)));
    let Some(last) = ok(tx.prepare_image(Some(&next),&budget,3,1)) else { panic!("no image"); };
    ok(tx.commit());
    assert!(ok(last.row_id(rel,new)) != id);
    assert!(ok(Txn::reader(base).scan(rel)) == vec![(tid,row(1))]);
    assert!(ok(Txn::reader(next).scan(rel)) == vec![(moved,row(2))]);
    assert!(ok(Txn::reader(last).scan(rel)) == vec![(new,row(3))]);
}

/// Old and new roots share every untouched leaf. An image above half the
/// limit must survive a commit while a reader still pins the old root.
#[test]
fn shared_leaves_are_charged_once() {
    let db = open(&scratch("shared_leaves"));
    let mut tx = ok(db.begin());
    let rel = ok(tx.create_relation());
    ok(tx.catalog_put(rel, b"table"));
    let wide = |n: i32| vec![Value::Int4(n), Value::Text("x".repeat(100))];
    let mut tids = Vec::new();
    for n in 0..2000 { tids.push(ok(tx.insert(rel, &wide(n)))); }
    ok(tx.commit());
    let mut tx = ok(db.begin());
    let probe = Budget::new(1 << 30);
    let Some(sized) = ok(tx.prepare_image(None,&probe,1,1)) else { panic!("no probe"); };
    let size = sized.bytes();
    drop(sized);
    assert!(probe.live() == 0);
    // The image is 60% of the limit.
    let budget = Budget::new(size / 3 * 5);
    let Some(base) = ok(tx.prepare_image(None,&budget,1,1)) else { panic!("no base"); };
    ok(tx.commit());
    let held = Txn::reader(base.clone());
    let mut tx = ok(db.begin());
    tx.statement(1,budget.limit());
    let Some(&first) = tids.first() else { panic!("no rows"); };
    let moved = ok(tx.update(rel,first,&wide(-1)));
    let Some(next) = ok(tx.prepare_image(Some(&base),&budget,2,1)) else { panic!("second root disabled"); };
    ok(tx.commit());
    assert!(budget.live() <= budget.limit());
    assert!(budget.live() < base.bytes() + next.bytes());
    drop(base);
    assert!(ok(held.get(rel,first)) == Some(wide(0)));
    assert!(ok(Txn::reader(next.clone()).get(rel,moved)) == Some(wide(-1)));
    drop(held);
    let shared = budget.live();
    drop(next);
    assert!(budget.live() == 0 && shared > 0);
}

/// An image four times the budget: what isn't in use is in the scratch
/// file, and every root still reads exactly its own rows.
#[test]
fn images_outgrow_the_budget() {
    let db = open(&scratch("outgrown"));
    let mut tx = ok(db.begin());
    let rel = ok(tx.create_relation());
    ok(tx.catalog_put(rel, b"table"));
    let wide = |n: i32| vec![Value::Int4(n), Value::Text("x".repeat(100))];
    let mut tids = Vec::new();
    for n in 0..4000 { tids.push(ok(tx.insert(rel, &wide(n)))); }
    ok(tx.commit());
    let mut tx = ok(db.begin());
    let probe = Budget::new(1 << 30);
    let Some(sized) = ok(tx.prepare_image(None,&probe,1,1)) else { panic!("no probe"); };
    let size = sized.bytes();
    drop(sized);
    let room = u64::try_from(size).unwrap_or(0);
    let spill = |name: &str, cap: u64| ok(Budget::new(size / 4).with_scratch(&scratch(name),cap));
    // Without room for the rest there is no image, as without the file.
    assert!(ok(tx.prepare_image(None,&Budget::new(size / 4),1,1)).is_none());
    let small = spill("small_scratch",room / 8);
    assert!(ok(tx.prepare_image(None,&small,1,1)).is_none());
    assert!(small.live() == 0 && small.spilled() == 0);
    let budget = spill("large_scratch",room * 4);
    let Some(base) = ok(tx.prepare_image(None,&budget,1,1)) else { panic!("no base"); };
    ok(tx.commit());
    assert!(budget.live() <= budget.limit() && budget.spilled() > room / 4);
    let all: Vec<(Tid,Vec<Value>)> = tids.iter().zip(0..).map(|(t,n)| (*t,wide(n))).collect();
    let old = Txn::reader(base.clone());
    assert!(ok(old.scan(rel)) == all);
    // One commit whose own changes don't fit either.
    let mut tx = ok(db.begin());
    tx.statement(1,budget.limit());
    let mut moved = Vec::new();
    for (tid,n) in tids.iter().zip(0..) {
        if n % 3 == 0 { moved.push((ok(tx.update(rel,*tid,&wide(-n))),n)); }
    }
    if let Some(next) = ok(tx.prepare_image(Some(&base),&budget,2,1)) {
        for (tid,n) in &moved {
            assert!(ok(Txn::reader(next.clone()).get(rel,*tid)) == Some(wide(-n)));
        }
        assert!(ok(Txn::reader(next).scan(rel)).len() == 4000);
    }
    ok(tx.abort());
    // Small commits, each on top of the last.
    let mut root = base.clone();
    for (n,tid) in (0..).zip(tids.iter().step_by(97)) {
        let mut tx = ok(db.begin());
        tx.statement(1,budget.limit());
        let id = ok(root.row_id(rel,*tid));
        let to = ok(tx.update(rel,*tid,&wide(5000 + n)));
        let Some(next) = ok(tx.prepare_image(Some(&root),&budget,u64::try_from(n).unwrap_or(0) + 2,1)) else { panic!("image lost"); };
        ok(tx.commit());
        assert!(budget.live() <= budget.limit());
        assert!(id.is_some() && ok(next.row_id(rel,to)) == id);
        assert!(ok(next.follow(&root,rel,*tid)) == Some((to,true)));
        assert!(ok(Txn::reader(next.clone()).get(rel,to)) == Some(wide(5000 + n)));
        root = next;
    }
    assert!(ok(old.scan(rel)) == all);
    assert!(ok(Txn::reader(root.clone()).scan(rel)).len() == 4000);
    drop((old,base,root));
    assert!(budget.live() == 0 && budget.spilled() == 0);
}

fn counter_step(c: Counter) -> Result<SequenceChange, SqlError> {
    let value = if c.called { c.value.checked_add(1).ok_or_else(corrupt)? } else { c.value };
    if c.called && c.log > 0 {
        return Ok((Counter { value, called: true, log: c.log - 1 }, None));
    }
    Ok((Counter { value, called: true, log: 32 }, Some((value + 32, true))))
}

fn counter_take(seq: &Sequencer, rel: u32) -> i64 {
    let mut got = 0;
    ok(seq.change(rel, &mut |c| {
        let change = counter_step(c)?;
        got = change.0.value;
        Ok(change)
    }));
    got
}

/// Concurrent allocations never repeat, an aborted creator's heap is
/// never consulted, a crash resumes past every logged value and a clean
/// shutdown resumes exactly.
#[test]
fn sequence_counters_are_shared_and_never_reused() {
    let dir = scratch("counters");
    let db = open(&dir);
    let mut tx = ok(db.begin());
    let rel = ok(tx.create_relation());
    ok(tx.insert(rel, &[Value::Int8(1), Value::Bool(false)]));
    ok(tx.commit());
    let mut workers = Vec::new();
    for _ in 0..8 {
        let seq = db.sequencer();
        workers.push(std::thread::spawn(move || (0..100).map(|_| counter_take(&seq, rel)).collect::<Vec<i64>>()));
    }
    let mut all = BTreeSet::new();
    for w in workers {
        for v in ok(w.join().map_err(|_| corrupt())) { assert!(all.insert(v)); }
    }
    assert!(all.len() == 800 && all.iter().next() == Some(&1) && all.iter().last() == Some(&800));
    let (live, _) = ok(db.sequencer().read(rel));
    assert!(live.value == 800 && live.called);
    // An allocation inside an aborted writer still counts.
    let mut tx = ok(db.begin());
    assert!(ok(tx.sequencer()).change(rel, &mut counter_step).is_ok());
    ok(tx.abort());
    drop(db);
    let db = open(&dir);
    let after = counter_take(&db.sequencer(), rel);
    assert!(after > 801 && after <= 801 + 33);
    // A handle that outlives the clean shutdown can no longer allocate:
    // the checkpoint wrote each counter's exact value.
    let late = db.sequencer();
    ok(db.close());
    assert!(late.change(rel, &mut counter_step).is_err());
    drop(late);
    let db = open(&dir);
    assert!(counter_take(&db.sequencer(), rel) == after + 1);
    // A dropped counter that comes back on rollback carries on without a gap.
    let mut tx = ok(db.begin());
    ok(tx.drop_relation(rel));
    ok(tx.abort());
    assert!(counter_take(&db.sequencer(), rel) == after + 2);
    let after = after + 1;
    // A reader without a handle cannot allocate.
    let mut tx = ok(db.begin());
    let image = ok(tx.prepare_image(None, &Budget::new(1 << 20), 1, 1));
    ok(tx.abort());
    let Some(image) = image else { panic!("no image") };
    let mut reader = Txn::reader(image);
    assert!(reader.sequencer().is_err() && reader.denied());
    assert!(reader.sequence_read(rel).is_err());
    reader.attach_sequencer(Some(db.sequencer()));
    assert!(ok(reader.sequence_read(rel)).0.value == after + 1);
}

#[test]
fn databases_copy_isolate_and_drop() {
    let dir = scratch("spaces");
    let db = open(&dir);
    let (rel, tid) = setup(&db);
    let spec = btree::Spec {
        name: "idx".to_string(), unique: true,
        columns: vec![btree::Column { ty: types::Type::Int4, desc: false, nulls_first: false }],
    };
    let mut tx = ok(db.begin());
    let index = ok(tx.build_index(spec.clone(), &[(vec![Value::Int4(1)], tid)]));
    ok(tx.catalog_put_shared(90000, b"role"));
    assert!(tx.wrote_shared());
    ok(tx.commit());
    // An abandoned copy leaves nothing behind after restart.
    let mut tx = ok(db.in_space(30000).begin());
    ok(tx.copy_space(DEFAULT_SPACE, 30000));
    drop(tx);
    drop(db);
    let db = open(&dir);
    assert!(ok(db.space_bytes(30000)) == 0);
    let mut tx = ok(db.in_space(20000).begin());
    ok(tx.copy_space(DEFAULT_SPACE, 20000));
    ok(tx.commit());
    let copy = db.in_space(20000);
    assert!(ok(copy.space_bytes(20000)) == ok(db.space_bytes(DEFAULT_SPACE)));
    let mut tx = ok(copy.begin());
    assert!(ok(tx.scan(rel)) == vec![(tid, row(1))]);
    let mut rows = ok(tx.catalog_scan());
    rows.sort();
    assert!(rows == vec![(rel, b"table".to_vec()), (90000, b"role".to_vec())]);
    ok(tx.open_index(index, spec.clone()));
    let added = ok(tx.insert(rel, &row(2)));
    assert!(ok(tx.index_edit(index, &[Value::Int4(2)], added, true)));
    ok(tx.catalog_put(rel, b"copied"));
    ok(tx.catalog_put(90000, b"renamed"));
    assert!(tx.wrote_shared());
    ok(tx.commit());
    drop(copy);
    drop(db);
    let db = open(&dir);
    let tx = ok(db.begin());
    assert!(ok(tx.scan(rel)) == vec![(tid, row(1))]);
    let mut rows = ok(tx.catalog_scan());
    rows.sort();
    assert!(rows == vec![(rel, b"table".to_vec()), (90000, b"renamed".to_vec())]);
    assert!(!tx.wrote_shared());
    drop(tx);
    let mut tx = ok(db.in_space(20000).begin());
    assert!(ok(tx.scan(rel)).len() == 2);
    ok(tx.open_index(index, spec.clone()));
    let mut keys = 0;
    ok(tx.range(index, btree::Bound::Unbounded, btree::Bound::Unbounded, btree::Direction::Forward, |_, _| { keys += 1; Ok(true) }));
    assert!(keys == 2);
    ok(tx.abort());
    // Each database's images draw on its own share and on the cluster
    // meter; a later image built on a prior root stays enabled.
    let cluster = Budget::new(1 << 20);
    let (first, second) = (cluster.space(), cluster.space());
    first.divide(2);
    second.divide(2);
    assert!(second.limit() == 1 << 19);
    let mut tx = ok(db.begin());
    let Some(home) = ok(tx.prepare_image(None,&first,1,1)) else { panic!("no image in postgres"); };
    ok(tx.abort());
    let mut tx = ok(db.in_space(20000).begin());
    let Some(base) = ok(tx.prepare_image(None,&second,1,1)) else { panic!("no image in copy"); };
    tx.statement(1,second.limit());
    let third = ok(tx.insert(rel, &row(3)));
    let Some(mut next) = ok(tx.prepare_image(Some(&base),&second,2,1)) else { panic!("copy image disabled"); };
    ok(tx.commit());
    ok(next.seal(ok(db.durable())));
    assert!(ok(next.row_id(rel,third)).is_some() && ok(home.row_id(rel,third)).is_none());
    assert!(cluster.live() == first.live() + second.live() && first.live() > 0 && second.live() > 0);
    second.set_share(usize::MAX);
    assert!(second.limit() == 1 << 20);
    drop((home, base, next));
    assert!(cluster.live() == 0);
    // The cluster limit is hard: two databases whose shares each allow
    // an image cannot together exceed it.
    let probe = cluster.space();
    let mut tx = ok(db.begin());
    let Some(view) = ok(tx.prepare_image(None,&probe,1,1)) else { panic!("no probe image"); };
    ok(tx.abort());
    let size = probe.live();
    drop(view);
    let hard = Budget::new(size + size / 2);
    let (a, b) = (hard.space(), hard.space());
    let mut tx = ok(db.begin());
    let kept = ok(tx.prepare_image(None,&a,1,1));
    ok(tx.abort());
    let mut tx = ok(db.begin());
    let refused = ok(tx.prepare_image(None,&b,1,1));
    ok(tx.abort());
    assert!(size > 0 && kept.is_some() && refused.is_none() && hard.live() == size);
    drop(kept);
    assert!(hard.live() == 0);
    let tiny = Budget::new(1).space();
    let mut tx = ok(db.in_space(20000).begin());
    assert!(ok(tx.prepare_image(None,&tiny,1,1)).is_none());
    ok(tx.abort());
    // A rolled-back drop restores everything; a committed one unlinks.
    let mut tx = ok(db.begin());
    ok(tx.drop_space(20000));
    ok(tx.abort());
    assert!(ok(db.space_bytes(20000)) > 0);
    let mut tx = ok(db.begin());
    assert!(tx.drop_space(DEFAULT_SPACE).is_err());
    ok(tx.drop_space(20000));
    ok(tx.commit());
    assert!(ok(db.space_bytes(20000)) == 0);
    let files = ok(std::fs::read_dir(format!("{}/base", dir))).count();
    drop(db);
    let db = open(&dir);
    let tx = ok(db.in_space(20000).begin());
    assert!(tx.scan(rel).is_err());
    assert!(ok(tx.catalog_partition(20000)).is_empty());
    assert!(ok(tx.catalog_partition(SHARED_SPACE)).len() == 1);
    drop(tx);
    assert!(ok(std::fs::read_dir(format!("{}/base", dir))).count() == files);
}

/// Counters belong to physical relations: a copied database starts its
/// own counter at the template's live value, crash recovery resumes each
/// one past its logged value, a committed DROP DATABASE forgets the
/// copy's counters, and moving a database (the upgrade) keeps counting.
#[test]
fn sequence_counters_per_database() {
    let dir = scratch("space-counters");
    let db = open(&dir);
    let mut tx = ok(db.begin());
    let rel = ok(tx.create_relation());
    ok(tx.insert(rel, &[Value::Int8(1), Value::Bool(false)]));
    ok(tx.commit());
    for want in 1..=3 { assert!(counter_take(&db.sequencer(), rel) == want); }
    let mut tx = ok(db.in_space(20000).begin());
    ok(tx.copy_space(DEFAULT_SPACE, 20000));
    ok(tx.commit());
    let copy = db.in_space(20000);
    assert!(counter_take(&copy.sequencer(), rel) == 4);
    assert!(counter_take(&copy.sequencer(), rel) == 5);
    assert!(counter_take(&db.sequencer(), rel) == 4);
    assert!(ok(db.inner.lock()).counters.len() == 2);
    // The copy's counter is logged through its own heap.
    drop(copy);
    drop(db);
    let db = open(&dir);
    let copied = counter_take(&db.in_space(20000).sequencer(), rel);
    let home = counter_take(&db.sequencer(), rel);
    assert!(copied > 5 && copied <= 5 + 33 && home > 4 && home <= 4 + 33);
    assert!(db.in_space(30000).sequencer().read(rel).is_err());
    let mut tx = ok(db.begin());
    ok(tx.drop_space(20000));
    ok(tx.commit());
    assert!(ok(db.inner.lock()).counters.len() == 1);
    assert!(db.in_space(20000).sequencer().read(rel).is_err());
    let mut tx = ok(db.in_space(30000).begin());
    ok(tx.move_space(DEFAULT_SPACE, 30000));
    ok(tx.commit());
    assert!(counter_take(&db.in_space(30000).sequencer(), rel) == home + 1);
    assert!(db.sequencer().read(rel).is_err());
}

/// The index over the system heap follows every way the heap changes.
#[test]
fn catalog_index_follows_undo() {
    let dir = scratch("entries");
    let db = open(&dir);
    let get = |tx: &Txn, key: u32| ok(tx.catalog_scan()).into_iter().find(|e| e.0 == key).map(|e| e.1);
    let mut tx = ok(db.begin());
    for key in 1..=200 { ok(tx.catalog_put(key, format!("first {}", key).as_bytes())); }
    ok(tx.commit());
    let mut tx = ok(db.begin());
    // Longer values move rows to other places; the undo moves them back.
    let long = vec![b'x'; 3000];
    for key in 1..=20 { ok(tx.catalog_put(key, &long)); }
    ok(tx.catalog_delete(30));
    let mark = tx.mark();
    for key in 1..=20 { ok(tx.catalog_put(key, b"later")); }
    ok(tx.catalog_put(30, b"again"));
    let rel = ok(tx.create_relation());
    ok(tx.rollback_to(mark));
    assert!(tx.drop_relation(rel).is_err());
    assert!(get(&tx, 30).is_none());
    for key in 1..=10 { ok(tx.catalog_delete(key)); }
    ok(tx.catalog_put(30, b"kept"));
    assert!(ok(tx.catalog_scan()).len() == 190);
    ok(tx.abort());
    let mut tx = ok(db.begin());
    assert!(ok(tx.catalog_scan()).len() == 200);
    for key in 1..=200 {
        assert!(get(&tx, key) == Some(format!("first {}", key).into_bytes()));
        ok(tx.catalog_put(key, b"second"));
    }
    ok(tx.catalog_delete(200));
    ok(tx.commit());
    drop(db);
    let db = open(&dir);
    let mut tx = ok(db.begin());
    ok(tx.catalog_put(200, b"third"));
    ok(tx.catalog_put(1, b"third"));
    let all = ok(tx.catalog_scan());
    assert!(all.len() == 200);
    assert!(all.iter().filter(|e| e.1 == b"third").count() == 2);
    ok(tx.commit());
}

/// A private transaction that may change definitions, over `root`.
fn definer(db: &Store, root: &SnapshotGuard) -> Txn {
    let mut tx = Txn::reader(root.clone());
    tx.attach_sequencer(Some(db.sequencer()));
    tx.participate(locks::Client { manager: Arc::default(), pid: 1, timeout: 0, deadlock: 0,
        repeatable: false, check: None }, true);
    tx.statement(1, 1 << 20);
    tx.define_privately(true);
    tx
}

fn image(db: &Store, csn: Csn) -> SnapshotGuard {
    let mut tx = ok(db.begin());
    let Some(root) = ok(tx.prepare_image(None, &Budget::new(1 << 22), csn, 1)) else { panic!("no image"); };
    ok(tx.commit());
    root
}

/// Install a private transaction as a session's COMMIT does.
fn install(db: &Store, tx: &Txn, marks: &mut [Mark]) -> Result<(), SqlError> {
    let mut writer = ok(db.begin());
    if let Err(e) = tx.replay(&mut writer, marks) { ok(writer.abort()); return Err(e); }
    writer.commit()
}

/// New relations and definitions stay private until they are installed,
/// follow savepoints, and survive a restart.
#[test]
fn private_definitions() {
    let dir = scratch("private_ddl");
    let db = open(&dir);
    let (old, _) = setup(&db);
    let root = image(&db, 1);
    let mut tx = definer(&db, &root);
    let rel = ok(tx.create_relation());
    ok(tx.catalog_put(rel, b"new table"));
    let first = ok(tx.insert(rel, &row(1)));
    let spec = btree::Spec { name: "key".to_string(), unique: true,
        columns: vec![btree::Column { ty: types::Type::Int4, desc: false, nulls_first: false }] };
    let index = ok(tx.index_heap(rel, spec.clone(), &[(vec![Value::Int4(1)], first)], || Ok(())));
    assert!(tx.created(rel) && tx.created(index) && !tx.created(old));
    let mark = tx.mark();
    let lost = ok(tx.create_relation());
    ok(tx.catalog_put(lost, b"lost"));
    ok(tx.catalog_put(rel, b"changed"));
    ok(tx.catalog_put(old, b"changed"));
    let second = ok(tx.insert(rel, &row(2)));
    assert!(ok(tx.membership(rel, index, &[Value::Int4(2)], second, true)));
    ok(tx.rollback_to(mark));
    assert!(!tx.has_relation(lost));
    let kept = ok(tx.create_relation());
    ok(tx.catalog_put(kept, b"kept"));
    let gone = ok(tx.create_relation());
    ok(tx.catalog_put(gone, b"gone"));
    ok(tx.drop_relation(gone));
    ok(tx.catalog_delete(gone));
    let expected = vec![(old, b"table".to_vec()), (rel, b"new table".to_vec()), (kept, b"kept".to_vec())];
    assert!(ok(tx.catalog_scan()) == expected);
    // Nobody else sees any of it, and someone else's commit doesn't undo it.
    let mut other = ok(db.begin());
    assert!(ok(other.catalog_scan()) == vec![(old, b"table".to_vec())]);
    let theirs = ok(other.create_relation());
    ok(other.catalog_put(theirs, b"theirs"));
    ok(other.commit());
    ok(tx.repin(image(&db, 2)));
    assert!(!tx.denied() && tx.defined());
    assert!(ok(tx.catalog_scan()).len() == 4);
    assert!(ok(tx.scan(rel)) == vec![(first, row(1))]);
    let mut marks = [mark];
    ok(install(&db, &tx, &mut marks));
    drop(tx);
    drop(db);
    let db = open(&dir);
    let tx = ok(db.begin());
    let mut found = ok(tx.catalog_scan());
    found.sort();
    let mut all = expected;
    all.push((theirs, b"theirs".to_vec()));
    all.sort();
    assert!(found == all);
    assert!(!tx.has_relation(gone) && tx.has_relation(kept));
    ok(tx.open_index(index, spec));
    ok(tx.check_index(index));
    let rows = ok(tx.scan(rel));
    assert!(rows.len() == 1 && rows.first().map(|r| r.1.clone()) == Some(row(1)));
}

/// A sequence made privately counts without the store's counters. A later
/// OID never repeats one that was reserved, even after a crash.
#[test]
fn private_sequences() {
    let dir = scratch("private_sequence");
    let db = open(&dir);
    let _ = setup(&db);
    let root = image(&db, 1);
    let mut tx = definer(&db, &root);
    let rel = ok(tx.create_relation());
    ok(tx.insert(rel, &[Value::Int8(1), Value::Bool(false)]));
    let mark = tx.mark();
    let mut take = |c: Counter| {
        let value = if c.called { c.value.saturating_add(1) } else { c.value };
        Ok((Counter { value, called: true, log: 0 }, None))
    };
    for _ in 0..3 { assert!(ok(tx.sequence_change(rel, &mut take)) == 0); }
    ok(tx.rollback_to(mark));
    assert!(ok(tx.sequence_read(rel)).0 == Counter { value: 3, called: true, log: 0 });
    let key = ok(tx.catalog_oid());
    ok(tx.catalog_put(key, b"sequence"));
    ok(install(&db, &tx, &mut []));
    drop(tx);
    assert!(ok(db.sequencer().read(rel)).0.value == 3);
    drop(db);
    let db = open(&dir);
    assert!(ok(db.sequencer().read(rel)).0.value == 3);
    let mut tx = ok(db.begin());
    assert!(ok(tx.catalog_oid()) > key);
}

/// A name that is being defined can't be taken twice, and a definition
/// read before someone else's commit is not trusted.
#[test]
fn private_names() {
    let db = open(&scratch("private_names"));
    let _ = setup(&db);
    let root = image(&db, 1);
    let manager: Arc<locks::Manager> = Arc::default();
    manager.publish(Some(root.clone()));
    let start = |pid: u32, timeout: u64| {
        let mut tx = definer(&db, &root);
        tx.participate(locks::Client { manager: manager.clone(), pid, timeout, deadlock: 0, repeatable: false, check: None }, true);
        tx
    };
    let mut one = start(1, 0);
    // The entries of this test are their names.
    let claim = |tx: &Txn, space: u32, name: &str| tx.claim(space, name, &|_, bytes| bytes == name.as_bytes());
    ok(claim(&one, 2200, "t"));
    let rel = ok(one.create_relation());
    ok(one.catalog_put(rel, b"t"));
    assert!(one.owns_definition(rel));
    let two = start(2, 20);
    ok(claim(&two, 2200, "other"));
    ok(claim(&two, 2201, "t"));
    assert!(matches!(claim(&two, 2200, "t"), Err(e) if e.code == "55P03") && !two.outdated());
    ok(install(&db, &one, &mut []));
    manager.publish(Some(image(&db, 2)));
    manager.end(1);
    ok(claim(&two, 2200, "unrelated"));
    assert!(!two.outdated() && !two.denied());
    assert!(matches!(claim(&two, 2200, "t"), Err(e) if e.code == "XX000"));
    assert!(two.outdated() && two.denied());
    two.again();
    assert!(!two.outdated() && !two.denied());
}

/// Two transactions that change one definition: the second one to commit
/// fails, whether or not it saw the first one's commit.
#[test]
fn private_definitions_conflict() {
    let db = open(&scratch("private_ddl_conflict"));
    let (rel, _) = setup(&db);
    let root = image(&db, 1);
    let mut one = definer(&db, &root);
    ok(one.catalog_put(rel, b"one"));
    let mut two = definer(&db, &root);
    ok(two.catalog_put(rel, b"two"));
    ok(install(&db, &one, &mut []));
    assert!(matches!(two.repin(image(&db, 2)), Err(e) if e.code == "XX000"));
    let mut two = definer(&db, &root);
    ok(two.catalog_delete(rel));
    assert!(matches!(install(&db, &two, &mut []), Err(e) if e.code == "XX000"));
    let tx = ok(db.begin());
    assert!(ok(tx.catalog_scan()) == vec![(rel, b"one".to_vec())]);
}

/// A power loss can forget the files that an open transaction created,
/// whatever part of its log survives.
#[test]
fn uncommitted_files_may_vanish() {
    let dir = scratch("vanish");
    let db = open(&dir);
    let (rel, tid) = setup(&db);
    let mut tx = ok(db.begin());
    let mark = tx.mark();
    let undone = ok(tx.create_relation());
    ok(tx.insert(undone, &row(5)));
    ok(tx.rollback_to(mark));
    let new = ok(tx.create_relation());
    ok(tx.catalog_put(new, b"new"));
    ok(db.checkpoint());
    let first = ok(tx.insert(new, &row(1)));
    let spec = btree::Spec { name: "key".to_string(), unique: true,
        columns: vec![btree::Column { ty: types::Type::Int4, desc: false, nulls_first: false }] };
    let index = ok(tx.build_index(spec, &[(vec![Value::Int4(1)], first)]));
    let second = ok(tx.insert(new, &row(2)));
    assert!(ok(tx.membership(new, index, &[Value::Int4(2)], second, true)));
    ok(tx.update(rel, tid, &row(9)));
    ok(db.inner.wal.flush_to(ok(db.inner.wal.end_lsn())));
    for lost in [vec![new, index], vec![index], vec![new], vec![]] {
        let copy = format!("{}-{}", dir, lost.iter().map(|n| n.to_string()).collect::<Vec<_>>().join("-"));
        duplicate(&dir, &copy);
        for n in &lost { ok(fs::remove_file(format!("{}/base/{}", copy, n))); }
        let other = open(&copy);
        check(&other, rel, tid);
        let mut tx = ok(other.begin());
        assert!(!tx.has_relation(new) && !tx.has_relation(index));
        // The lost numbers are not used again.
        assert!(ok(tx.create_relation()) > index);
        ok(tx.commit());
    }
    ok(tx.abort());
    check(&db, rel, tid);
}

/// Copy a cluster's files as they are now.
fn duplicate(from: &str, to: &str) {
    ok(fs::create_dir_all(to));
    for item in ok(fs::read_dir(from)) {
        let item = ok(item);
        let name = ok(item.file_name().into_string());
        let (source, target) = (format!("{}/{}", from, name), format!("{}/{}", to, name));
        if ok(item.file_type()).is_dir() { duplicate(&source, &target); }
        else { ok(fs::copy(source, target)); }
    }
}

/// A catalog entry that takes several rows behaves like any other.
#[test]
fn large_catalog_entries() {
    let dir = scratch("large-entries");
    let db = open(&dir);
    let text = |n: usize, seed: usize| (0..n).map(|i| (i.wrapping_mul(31).wrapping_add(seed) % 251) as u8).collect::<Vec<u8>>();
    let stored = |db: &Store| {
        let mut rows = ok(ok(db.begin()).catalog_scan());
        rows.sort();
        rows
    };
    // Around the size of a page, and of two parts.
    for (key, n) in [(1, 8150), (2, 8151), (3, 8152), (4, 8160), (5, 16000), (6, 16001), (7, 300_000)] {
        let mut tx = ok(db.begin());
        ok(tx.catalog_put(key, &text(n, 1)));
        assert!(ok(tx.entry_bytes(key)) == Some(text(n, 1)));
        ok(tx.commit());
    }
    let mut tx = ok(db.begin());
    ok(tx.catalog_put(8, b"small"));
    // Fewer parts, one part, more parts, and an entry that grows.
    ok(tx.catalog_put(7, &text(20_000, 2)));
    ok(tx.catalog_put(6, b"six"));
    ok(tx.catalog_put(5, &text(50_000, 2)));
    ok(tx.catalog_put(1, &text(9_000, 2)));
    ok(tx.catalog_delete(4));
    ok(tx.commit());
    let expected = vec![(1, text(9_000, 2)), (2, text(8151, 1)), (3, text(8152, 1)), (5, text(50_000, 2)),
        (6, b"six".to_vec()), (7, text(20_000, 2)), (8, b"small".to_vec())];
    assert!(stored(&db) == expected);
    let mut tx = ok(db.begin());
    ok(tx.catalog_put(7, &text(90_000, 3)));
    ok(tx.catalog_delete(5));
    ok(tx.catalog_put(8, &text(70_000, 3)));
    ok(tx.abort());
    assert!(stored(&db) == expected);
    // Whatever a stopped server had not committed is gone.
    let mut tx = ok(db.begin());
    ok(tx.catalog_put(2, &text(90_000, 3)));
    ok(tx.catalog_delete(7));
    drop(tx);
    drop(db);
    let db = open(&dir);
    assert!(stored(&db) == expected);
    let mut tx = ok(db.in_space(20000).begin());
    ok(tx.copy_space(DEFAULT_SPACE, 20000));
    ok(tx.commit());
    assert!(stored(&db.in_space(20000)) == expected);
    let mut tx = ok(db.begin());
    ok(tx.drop_space(20000));
    ok(tx.commit());
    assert!(stored(&db.in_space(20000)).is_empty());
    assert!(stored(&db) == expected);
}

/// A row whose encoded length is `n` plus ten.
fn long(n: usize) -> Vec<Value> {
    vec![Value::Text((0..n).map(|i| char::from(b'a' + (i % 23) as u8)).collect())]
}

/// Every tuple of a heap, parts included.
fn tuples(db: &Store, rel: u32) -> usize {
    let s = ok(db.inner.lock());
    let mut count = 0;
    ok(s.heaps.get(&rel).map_or(Err(corrupt()), |h| h.scan(|_, _| { count += 1; Ok(()) })));
    count
}

#[test]
fn long_rows_round_trip_and_reopen() {
    let dir = scratch("long_rows");
    let db = open(&dir);
    let mut tx = ok(db.begin());
    let rel = ok(tx.create_relation());
    ok(tx.catalog_put(rel, b"table"));
    let mut rows = Vec::new();
    // A full tuple, one byte more, and many pages.
    for n in [8150, 8151, 8160, 16000, 16296, 100_000, 3] {
        let tid = ok(tx.insert(rel, &long(n)));
        assert!(ok(tx.get(rel, tid)) == Some(long(n)));
        assert!(ok(tx.stamp(rel, tid)) == ok(tx.row_xid()));
        rows.push((tid, long(n)));
    }
    rows.sort_by_key(|r| r.0);
    assert!(ok(tx.scan(rel)) == rows);
    ok(tx.commit());
    drop(db);
    let db = open(&dir);
    let tx = ok(db.begin());
    assert!(ok(tx.scan(rel)) == rows);
}

#[test]
fn long_row_updates_and_savepoints_leave_no_parts() {
    let db = open(&scratch("long_updates"));
    let mut tx = ok(db.begin());
    let rel = ok(tx.create_relation());
    let tid = ok(tx.insert(rel, &long(50_000)));
    let parts = tuples(&db, rel);
    assert!(parts == 7);
    let mark = tx.mark();
    let short = ok(tx.update(rel, tid, &long(5)));
    assert!(tuples(&db, rel) == 1);
    let again = ok(tx.update(rel, short, &long(90_000)));
    assert!(ok(tx.get(rel, again)) == Some(long(90_000)));
    ok(tx.delete(rel, again));
    assert!(tuples(&db, rel) == 0);
    ok(tx.rollback_to(mark));
    assert!(tuples(&db, rel) == parts);
    assert!(ok(tx.scan(rel)) == vec![(tid, long(50_000))]);
    ok(tx.commit());
    let mut tx = ok(db.begin());
    ok(tx.update(rel, tid, &long(20_000)));
    ok(tx.insert(rel, &long(30_000)));
    ok(tx.abort());
    assert!(tuples(&db, rel) == parts);
    let mut tx = ok(db.begin());
    assert!(ok(tx.scan(rel)) == vec![(tid, long(50_000))]);
    ok(tx.delete(rel, tid));
    ok(tx.commit());
    assert!(tuples(&db, rel) == 0);
}

#[test]
fn an_unfinished_long_row_is_undone_at_restart() {
    let dir = scratch("long_crash");
    let db = open(&dir);
    let mut tx = ok(db.begin());
    let rel = ok(tx.create_relation());
    ok(tx.catalog_put(rel, b"table"));
    let tid = ok(tx.insert(rel, &long(40_000)));
    ok(tx.commit());
    let parts = tuples(&db, rel);
    let mut tx = ok(db.begin());
    ok(tx.update(rel, tid, &long(70_000)));
    ok(tx.insert(rel, &long(25_000)));
    drop(tx);
    drop(db);
    let db = open(&dir);
    assert!(tuples(&db, rel) == parts);
    let tx = ok(db.begin());
    assert!(ok(tx.scan(rel)) == vec![(tid, long(40_000))]);
}

/// A chain is file content: each way it can lie is refused.
#[test]
fn broken_chains_are_refused() {
    let db = open(&scratch("long_broken"));
    let mut tx = ok(db.begin());
    let rel = ok(tx.create_relation());
    let head = |length: u32, next: Tid| {
        let mut out = vec![3];
        out.extend_from_slice(&length.to_le_bytes());
        out.extend_from_slice(&next.0.to_le_bytes());
        out.extend_from_slice(&next.1.to_le_bytes());
        out.extend_from_slice(&[2, 3, 0, 0, 0]);
        out
    };
    let part = |next: Tid| {
        let mut out = vec![4];
        out.extend_from_slice(&next.0.to_le_bytes());
        out.extend_from_slice(&next.1.to_le_bytes());
        out.push(0);
        out
    };
    let h = ok(db.inner.lock()).heaps.get(&rel).cloned();
    let h = ok(h.ok_or_else(corrupt));
    let mut lsn = 1_000_000;
    let mut put = |bytes: &[u8]| {
        ok(h.insert(bytes, &mut |_, _, _| { lsn += 1; Ok(lsn) })).0
    };
    // A part that names itself, one that is missing, a short chain, a head
    // that claims the most there is, and a head that names a row.
    let looped = put(&part((0, 0)));
    assert!(looped == (0, 0));
    let bad = [put(&head(1000, looped)), put(&head(100, (9, 9))), put(&head(7, (u32::MAX, u16::MAX))),
        put(&head(u32::MAX, (u32::MAX, u16::MAX)))];
    let other = put(&head(6, bad[0]));
    for tid in bad.into_iter().chain([other]) {
        assert!(matches!(tx.get(rel, tid), Err(e) if e.code == "XX001"));
    }
    assert!(tx.scan(rel).is_err());
    // A part is not a row.
    assert!(ok(tx.get(rel, looped)) == None);
    assert!(matches!(tx.delete(rel, looped), Err(e) if e.code == "02000"));
}

/// A rewrite keeps every row's bytes and its place in the index, and is all
/// or nothing across an abort and a restart.
#[test]
fn rewrite_compacts_or_leaves_all() {
    let dir = scratch("rewrite");
    let db = open(&dir);
    let spec = btree::Spec { name: "idx".to_string(), unique: true,
        columns: vec![btree::Column { ty: types::Type::Int4, desc: false, nulls_first: false }] };
    let wide = |n: i32| vec![Value::Int4(n), Value::Text("x".repeat(if n == 7 { 20000 } else { 1000 }))];
    let mut tx = ok(db.begin());
    let rel = ok(tx.create_relation());
    let index = ok(tx.build_index(spec.clone(), &[]));
    for n in 0..80 {
        let tid = ok(tx.insert(rel, &wide(n)));
        ok(tx.index_edit(index, &[Value::Int4(n)], tid, true));
    }
    for (tid, values) in ok(tx.scan(rel)) {
        if let Some(Value::Int4(n)) = values.first() {
            if n % 8 != 7 {
                ok(tx.index_edit(index, &[Value::Int4(*n)], tid, false));
                ok(tx.delete(rel, tid));
            }
        }
    }
    ok(tx.commit());
    let rows = |db: &Store| {
        let mut tx = ok(db.begin());
        ok(tx.open_index(index, spec.clone()));
        ok(tx.check_index(index));
        let mut found = Vec::new();
        for (tid, values) in ok(tx.scan(rel)) {
            let stamp = ok(tx.stamp(rel, tid));
            found.push((values, stamp));
        }
        let size = ok(tx.relation_bytes(rel));
        ok(tx.abort());
        (found, size)
    };
    let (before, size) = rows(&db);
    assert!(before.len() == 10);
    let mut tx = ok(db.begin());
    ok(tx.rewrite_relation(rel, &[(index, spec.clone())], || Ok(())));
    ok(tx.abort());
    assert!(rows(&db) == (before.clone(), size));
    let mut tx = ok(db.begin());
    let mut left = 3;
    assert!(tx.rewrite_relation(rel, &[(index, spec.clone())], || {
        if left == 0 { return Err(SqlError::new("57014", "cancelled".to_string())); }
        left -= 1;
        Ok(())
    }).is_err());
    ok(tx.abort());
    assert!(rows(&db) == (before.clone(), size));
    let mut tx = ok(db.begin());
    ok(tx.rewrite_relation(rel, &[(index, spec.clone())], || Ok(())));
    ok(tx.commit());
    drop(db);
    let db = open(&dir);
    let (after, smaller) = rows(&db);
    assert!(after == before && smaller < size);
}
