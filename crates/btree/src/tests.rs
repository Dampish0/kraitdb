use super::*;
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use storage::{page, BufferPool, DataFiles, Page, WalFlush, PAGE_SIZE};
use types::{Decimal, Type, Value};
use Bound::{Included, Excluded, Unbounded};
use Direction::{Forward, Backward};
use InsertResult::{Inserted, AlreadyPresent, Conflict};

type Record = (u32, u32, Vec<u8>);

struct Log(Mutex<Vec<Record>>);

impl Log {
    fn append(&self, rel: u32, n: u32, op: &BtreeOp) -> Result<u64, SqlError> {
        let mut bytes = Vec::new();
        op.encode(&mut bytes);
        let mut records = self.0.lock().map_err(|_| internal())?;
        records.push((rel, n, bytes));
        Ok(records.len() as u64)
    }
}

impl WalFlush for Log {
    fn flush_to(&self, lsn: u64) -> Result<(), SqlError> {
        assert!(lsn > 0 && lsn <= self.0.lock().unwrap().len() as u64);
        Ok(())
    }
}

fn spec(ty: Type, unique: bool) -> Spec {
    Spec {
        name: "test_idx".to_string(), columns: vec![Column::new(ty, false)], unique,
    }
}

fn pool(name: &str, frames: usize, log: Arc<Log>) -> Arc<BufferPool> {
    let dir = std::env::var("TEST_TMPDIR").unwrap();
    assert!(!dir.is_empty());
    let path = format!("{}/{}", dir, name);
    let files = Arc::new(DataFiles::open(&path).unwrap());
    Arc::new(BufferPool::new(files, frames, log).unwrap())
}

fn start(name: &str, frames: usize, s: Spec) -> (Btree, Arc<Log>) {
    let log = Arc::new(Log(Mutex::new(Vec::new())));
    let tree = Btree::create(pool(name, frames, log.clone()), 1, s).unwrap();
    (tree, log)
}

fn random(seed: &mut u64) -> u64 {
    *seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
    *seed ^ (*seed >> 31)
}

fn value(ty: Type, seed: &mut u64) -> Value {
    let n = random(seed);
    if n % 8 == 0 {
        return Value::Null;
    }
    match ty {
        Type::Bool => Value::Bool(n & 1 == 1),
        Type::Int4 => Value::Int4(n as i32),
        Type::Int8 => Value::Int8(n as i64),
        Type::Float8 => Value::Float8(match n % 13 {
            0 => f64::NAN,
            1 => -f64::NAN,
            2 => -0.0,
            3 => 0.0,
            4 => f64::INFINITY,
            5 => f64::NEG_INFINITY,
            _ => f64::from_bits(n),
        }),
        Type::Numeric => Value::Numeric(Decimal {
            mantissa: (n as i64 % 1000000000) as i128, scale: (random(seed) % 17) as u32,
        }),
        _ => {
            let mut s = String::new();
            for _ in 0..n % 10 {
                s.push(match random(seed) % 5 {
                    0 => '\0', 1 => 'a', 2 => 'b', 3 => 'é', _ => '中',
                });
            }
            Value::Text(s)
        }
    }
}

/// A direct SQL comparison independent of the encoded representation.
fn compare(c: Column, a: &Value, b: &Value) -> Ordering {
    if a.is_null() || b.is_null() {
        let ord = a.is_null().cmp(&b.is_null());
        return if c.nulls_first { ord.reverse() } else { ord };
    }
    let ord = match (a, b) {
        (Value::Bool(x), Value::Bool(y)) => x.cmp(y),
        (Value::Int4(x), Value::Int4(y)) => x.cmp(y),
        (Value::Int8(x), Value::Int8(y)) => x.cmp(y),
        (Value::Text(x), Value::Text(y)) => x.as_bytes().cmp(y.as_bytes()),
        (Value::Float8(x), Value::Float8(y)) => {
            if x.is_nan() || y.is_nan() { x.is_nan().cmp(&y.is_nan()) }
            else if x < y { Ordering::Less }
            else if x > y { Ordering::Greater }
            else { Ordering::Equal }
        }
        (Value::Number(x), Value::Number(y)) => x.cmp(y),
        _ => panic!("unmatched types"),
    };
    if c.desc { ord.reverse() } else { ord }
}

#[test]
fn ordering_properties() {
    let mut seed = 121;
    for ty in [Type::Bool, Type::Int4, Type::Int8, Type::Float8, Type::Numeric, Type::Text, Type::Varchar] {
        for desc in [false, true] {
            for nulls_first in [false, true] {
                let col = Column { ty, desc, nulls_first };
                for _ in 0..1000 {
                    let a = value(ty, &mut seed);
                    let b = value(ty, &mut seed);
                    let ord = compare(col, &a, &b);
                    let left = encode(&[col], &[a]).unwrap();
                    let right = encode(&[col], &[b]).unwrap();
                    assert!(left.cmp(&right) == ord);
                }
            }
        }
    }
    let cols = [Column::new(Type::Numeric, false)];
    for n in [-1234, 0, 5678] {
        let a = Value::Numeric(Decimal { mantissa: n, scale: 2 });
        let b = Value::Numeric(Decimal { mantissa: n * 100, scale: 4 });
        assert!(encode(&cols, &[a]) == encode(&cols, &[b]));
    }
    let min = Value::Numeric(Decimal { mantissa: i128::MIN, scale: 0 });
    assert!(encode(&cols, &[min]).is_ok());
}

fn scan(tree: &Btree, lo: Bound<'_>, hi: Bound<'_>, d: Direction) -> Vec<Tid> {
    let mut out = Vec::new();
    tree.range(lo, hi, d, |_, tid| {
        out.push(tid);
        Ok(true)
    }).unwrap();
    out
}

#[test]
fn random_model() {
    let (tree, log) = start("model", 64, spec(Type::Int4, false));
    let mut append = |r, n, op: &BtreeOp| log.append(r, n, op);
    let mut seed = 439;
    let mut model = BTreeMap::new();
    for _ in 0..20 {
        for _ in 0..5000 {
            let k = (random(&mut seed) % 12000) as i32 - 6000;
            let tid = (k as u32, 4);
            let key = [Value::Int4(k)];
            if random(&mut seed) % 10 < 6 {
                let was = model.insert(k, tid);
                let result = tree.insert(&key, tid, &mut append).unwrap();
                assert!(result == if was.is_some() { AlreadyPresent } else { Inserted });
            } else {
                assert!(tree.delete(&key, tid, &mut append).unwrap() == model.remove(&k).is_some());
            }
        }
        tree.check().unwrap();
        let lower = (random(&mut seed) % 6000) as i32 - 6000;
        let upper = (random(&mut seed) % 6000) as i32;
        let a = [Value::Int4(lower)];
        let b = [Value::Int4(upper)];
        for lo in [Unbounded, Included(&a), Excluded(&a)] {
            for hi in [Unbounded, Included(&b), Excluded(&b)] {
                let mut expected = Vec::new();
                for (&k, &tid) in &model {
                    let above = match lo {
                        Unbounded => true, Included(_) => k >= lower, Excluded(_) => k > lower,
                    };
                    let below = match hi {
                        Unbounded => true, Included(_) => k <= upper, Excluded(_) => k < upper,
                    };
                    if above && below {
                        expected.push(tid);
                    }
                }
                assert!(scan(&tree, lo, hi, Forward) == expected);
                expected.reverse();
                assert!(scan(&tree, lo, hi, Backward) == expected);
            }
        }
    }
}

#[test]
fn versions_nulls_and_limits() {
    let (tree, log) = start("unique", 8, spec(Type::Text, true));
    let mut append = |r, n, op: &BtreeOp| log.append(r, n, op);
    let key = [Value::Text("row".to_string())];
    let a = (1, 0);
    let b = (2, 0);
    assert!(tree.insert(&key, a, &mut append) == Ok(Inserted));
    assert!(tree.insert(&key, b, &mut append) == Ok(Conflict(vec![a])));
    assert!(tree.force(&key, b, &mut append) == Ok(Inserted));
    assert!(tree.insert(&key, (3, 0), &mut append) == Ok(Conflict(vec![a, b])));
    assert!(tree.delete(&key, a, &mut append) == Ok(true));
    assert!(tree.lookup(&key) == Ok(vec![b]));
    for tid in [a, b] {
        assert!(tree.insert(&[Value::Null], tid, &mut append) == Ok(Inserted));
    }
    assert!(tree.lookup(&[Value::Null]) == Ok(vec![a, b]));
    let big = [Value::Text("x".repeat(2692))];
    let error = tree.insert(&big, a, &mut append).err().unwrap();
    assert!(error.code == "54000" && error.message.contains("2701 exceeds btree version 4 maximum 2700"));
    assert!(tree.insert(&key, (3, 0), &mut append) == Ok(Conflict(vec![b])));
    tree.check().unwrap();
}

#[test]
fn duplicate_spans_siblings_and_prefixes() {
    let mut s = spec(Type::Int4, false);
    s.columns.push(Column::new(Type::Int4, true));
    let (tree, log) = start("prefix", 8, s);
    let mut append = |r, n, op: &BtreeOp| log.append(r, n, op);
    let mut middle = Vec::new();
    for i in 0..3 {
        for j in 0..3 {
            for n in 0..600 {
                let tid = ((i * 3 + j) as u32, n);
                let key = [Value::Int4(i), Value::Int4(j)];
                assert!(tree.insert(&key, tid, &mut append) == Ok(Inserted));
                if i == 1 && j == 1 {
                    middle.push(tid);
                }
            }
        }
    }
    let key = [Value::Int4(1), Value::Int4(1)];
    assert!(tree.lookup(&key) == Ok(middle.clone()));
    let prefix = [Value::Int4(1)];
    let all = scan(&tree, Included(&prefix), Included(&prefix), Forward);
    assert!(all.len() == 1800 && all.first() == Some(&(5, 0)) && all.last() == Some(&(3, 599)));
    assert!(scan(&tree, Excluded(&prefix), Unbounded, Backward).len() == 1800);
    assert!(scan(&tree, Unbounded, Excluded(&prefix), Forward).len() == 1800);
    for tid in middle {
        assert!(tree.delete(&key, tid, &mut append) == Ok(true));
    }
    assert!(tree.lookup(&key) == Ok(vec![]));
    tree.check().unwrap();
}

fn wide(i: u32) -> Vec<Value> {
    vec![Value::Text(format!("{}{:06}", "p".repeat(2400), i))]
}

/// Long common prefixes keep even truncated separators wide. The path
/// eventually exceeds the eight-frame pool, forcing repeated dirty eviction.
#[test]
fn tiny_pool_deep_splits() {
    let (tree, log) = start("deep", 8, spec(Type::Text, false));
    let mut append = |r, n, op: &BtreeOp| log.append(r, n, op);
    for i in 0..1200 {
        assert!(tree.insert(&wide(i), (i, 0), &mut append) == Ok(Inserted));
    }
    assert!(tree.meta().unwrap().height > 8);
    tree.check().unwrap();
    for i in 0..1200 {
        assert!(tree.lookup(&wide(i)) == Ok(vec![(i, 0)]));
    }
    let mut tids: Vec<Tid> = (0..1200).map(|i| (i, 0)).collect();
    tids.reverse();
    assert!(scan(&tree, Unbounded, Unbounded, Backward) == tids);
}

fn replay(records: &[Record], pages: &mut BTreeMap<u32, Box<Page>>) {
    for (i, (rel, n, bytes)) in records.iter().enumerate() {
        assert!(*rel == 1);
        let op = BtreeOp::decode(bytes).unwrap();
        let mut encoded = Vec::new();
        op.encode(&mut encoded);
        assert!(encoded == *bytes);
        let p = pages.entry(*n).or_insert_with(|| Box::new([0; PAGE_SIZE]));
        apply(p, &op, i as u64 + 1).unwrap();
    }
}

#[test]
fn durable_replay_twice() {
    let s = spec(Type::Text, false);
    let (tree, log) = start("redo", 8, s.clone());
    let mut append = |r, n, op: &BtreeOp| log.append(r, n, op);
    for i in 0..100 {
        let n = (i * 37) % 100;
        assert!(tree.insert(&wide(n), (n, 0), &mut append) == Ok(Inserted));
    }
    let at = log.0.lock().unwrap().len() as u64;
    tree.pool.set_redo_lsn(at);
    tree.set_redo_lsn(at).unwrap();
    for n in 0..50 {
        assert!(tree.delete(&wide(n), (n, 0), &mut append) == Ok(true));
    }
    tree.check().unwrap();
    tree.pool.flush_all().unwrap();
    tree.pool.files().sync(1).unwrap();
    drop(tree);
    let p = pool("redo", 8, log.clone());
    p.files().open_relation(1).unwrap();
    let mut pages = BTreeMap::new();
    let records = log.0.lock().unwrap();
    let mut tags = std::collections::BTreeSet::new();
    for (_, _, bytes) in records.iter() {
        tags.insert(*bytes.first().unwrap());
        assert!(BtreeOp::decode(bytes.get(..bytes.len() - 1).unwrap()).is_err());
    }
    for tag in 32..=42 {
        assert!(tags.contains(&tag));
    }
    for _ in 0..2 {
        replay(&records, &mut pages);
        assert!(p.files().num_pages(1).unwrap() as usize == pages.len());
        for (&n, data) in &mut pages {
            page::set_checksum(data);
            assert!(*data == p.files().read_page(1, n).unwrap());
        }
    }
    drop(records);
    let reopened = Btree::open(p, 1, s).unwrap();
    assert!(scan(&reopened, Unbounded, Unbounded, Forward).len() == 50);
    reopened.check().unwrap();
}

fn restart(name: &str, records: &[Record]) -> (Btree, Arc<Log>) {
    let log = Arc::new(Log(Mutex::new(records.to_vec())));
    let p = pool(name, 8, log.clone());
    let files = p.files();
    files.create(1).unwrap();
    let mut pages = BTreeMap::new();
    replay(records, &mut pages);
    for (n, data) in pages {
        while files.num_pages(1).unwrap() <= n {
            files.extend(1).unwrap();
        }
        files.write_page(1, n, &data).unwrap();
    }
    (Btree::open(p, 1, spec(Type::Text, false)).unwrap(), log)
}

#[test]
fn interrupted_splits() {
    // Decreasing keys split the leftmost leaf with a live neighbor on the right.
    let (tree, log) = start("split", 8, spec(Type::Text, false));
    let mut append = |r, n, op: &BtreeOp| log.append(r, n, op);
    let mut covered = [false; 3];
    for i in (0..40).rev() {
        let start = log.0.lock().unwrap().len();
        assert!(tree.insert(&wide(i), (i, 0), &mut append) == Ok(Inserted));
        let records = log.0.lock().unwrap();
        for (j, (_, _, bytes)) in records.iter().enumerate().skip(start) {
            if let BtreeOp::BeginSplit(data) = BtreeOp::decode(bytes).unwrap() {
                let Some(node::Plan::Split(plan)) = node::Meta::read(&data).unwrap().pending else { panic!() };
                let kind = if plan.parent == 0 { 0 } else if plan.next > 0 { 1 } else { 2 };
                if *covered.get(kind).unwrap() {
                    continue;
                }
                *covered.get_mut(kind).unwrap() = true;
                // Crash just before publication, just after, and after each
                // individual step up to (but excluding) the completion marker.
                for end in j..records.len() {
                    let prefix = records.get(..end).unwrap();
                    let name = format!("crash_{}_{}", kind, end);
                    let (recovered, wal) = restart(&name, prefix);
                    let expected: Vec<Tid> = (i + 1..40).map(|n| (n, 0)).collect();
                    assert!(scan(&recovered, Unbounded, Unbounded, Forward) == expected);
                    let mut backward = expected.clone();
                    backward.reverse();
                    assert!(scan(&recovered, Unbounded, Unbounded, Backward) == backward);
                    for n in i + 1..40 {
                        assert!(recovered.lookup(&wide(n)) == Ok(vec![(n, 0)]));
                    }
                    recovered.check().unwrap();
                    assert!(recovered.insert(&wide(i), (i, 0), &mut |r, b, op| wal.append(r, b, op))
                        == Ok(Inserted));
                    assert!(recovered.meta().unwrap().pending.is_none());
                    recovered.check().unwrap();
                    if records.get(end).unwrap().2.first() == Some(&41) {
                        break;
                    }
                }
            }
        }
    }
    assert!(covered.iter().all(|v| *v));
    tree.check().unwrap();
}

#[test]
fn concurrent_disjoint_ranges() {
    let (tree, log) = start("workers", 16, spec(Type::Int4, false));
    let index = Arc::new(tree);
    let mut threads = Vec::new();
    for worker in 0..4 {
        let tree = index.clone();
        let wal = log.clone();
        threads.push(std::thread::Builder::new().stack_size(8 * 1024 * 1024).spawn(move || {
            for i in 0..1500 {
                let n = worker * 1500 + i;
                let key = [Value::Int4(n)];
                let result = tree.insert(&key, (n as u32, 0), &mut |r, b, op| wal.append(r, b, op));
                assert!(result == Ok(Inserted));
            }
        }).unwrap());
    }
    for worker in threads {
        worker.join().unwrap();
    }
    for n in 0..6000 {
        assert!(index.lookup(&[Value::Int4(n)]) == Ok(vec![(n as u32, 0)]));
    }
    index.check().unwrap();
}

#[test]
fn bottom_up_fill_and_contents() {
    let s = spec(Type::Int4, false);
    let (normal, log) = start("bulk", 8, s.clone());
    let mut append = |r, n, op: &BtreeOp| log.append(r, n, op);
    let mut entries = Vec::new();
    for i in 0..2500 {
        let key = vec![Value::Int4(i / 2)];
        let tid = (i as u32, 7);
        normal.insert(&key, tid, &mut append).unwrap();
        entries.push((key, tid));
    }
    normal.check().unwrap();
    for (rel, factor) in [(2, None), (3, Some(55))] {
        let bulk = Btree::create(normal.pool.clone(), rel, s.clone()).unwrap();
        bulk.bulk_build(&entries, factor, &mut append).unwrap();
        bulk.check().unwrap();
        for (key, _) in &entries {
            assert!(bulk.lookup(key) == normal.lookup(key));
        }
        for d in [Forward, Backward] {
            let from = [Value::Int4(100)];
            let to = [Value::Int4(888)];
            assert!(scan(&bulk, Included(&from), Excluded(&to), d)
                == scan(&normal, Included(&from), Excluded(&to), d));
            assert!(scan(&bulk, Unbounded, Unbounded, d) == scan(&normal, Unbounded, Unbounded, d));
        }
        let target = node::CAPACITY * factor.unwrap_or(90) as usize / 100;
        let meta = bulk.meta().unwrap();
        for n in 1..bulk.pool.files().num_pages(rel).unwrap() {
            let leaf = bulk.read(&meta, n).unwrap();
            if leaf.level == 0 {
                assert!(leaf.used() <= target);
                if leaf.right != 0 {
                    assert!(leaf.used() + 13 > target);
                }
            }
        }
    }
}

fn sweep(tree: &Btree, append: &mut Append<'_>) -> u32 {
    let mut freed = 0;
    let mut from: Option<Vec<u8>> = None;
    loop {
        let step = tree.sweep(from.as_deref(), append).unwrap();
        freed += step.freed;
        if step.next.is_none() {
            return freed;
        }
        assert!(from < step.next);
        from = step.next;
    }
}

fn both_ways(tree: &Btree, expected: &[Tid]) {
    assert!(scan(tree, Unbounded, Unbounded, Forward) == expected);
    let mut backward = expected.to_vec();
    backward.reverse();
    assert!(scan(tree, Unbounded, Unbounded, Backward) == backward);
    tree.check().unwrap();
}

#[test]
fn emptied_pages_are_used_again() {
    // A queue: rows come in at the end and go from the front.
    let (tree, log) = start("queue", 8, spec(Type::Int4, true));
    let mut append = |r, n, op: &BtreeOp| log.append(r, n, op);
    let mut most = 0;
    for round in 0..12i32 {
        for i in 0..3000 {
            let n = round * 3000 + i;
            assert!(tree.insert(&[Value::Int4(n)], (n as u32, 0), &mut append) == Ok(Inserted));
        }
        if round > 0 {
            for i in 0..3000 {
                let n = (round - 1) * 3000 + i;
                assert!(tree.delete(&[Value::Int4(n)], (n as u32, 0), &mut append) == Ok(true));
            }
        }
        let freed = sweep(&tree, &mut append);
        assert!((freed > 5) == (round > 0));
        assert!(sweep(&tree, &mut append) == 0);
        let first = round * 3000;
        let expected: Vec<Tid> = (first..first + 3000).map(|n| (n as u32, 0)).collect();
        both_ways(&tree, &expected);
        let pages = tree.pool.files().num_pages(1).unwrap();
        if round == 2 {
            most = pages;
        }
        assert!(round < 3 || pages <= most + 1);
    }
    // Keys of a freed range go to the neighbour, and are still unique.
    assert!(tree.insert(&[Value::Int4(5)], (5, 0), &mut append) == Ok(Inserted));
    assert!(tree.insert(&[Value::Int4(5)], (6, 0), &mut append) == Ok(Conflict(vec![(5, 0)])));
    // An index that loses every row works on.
    assert!(tree.delete(&[Value::Int4(5)], (5, 0), &mut append) == Ok(true));
    for n in 33000..36000 {
        assert!(tree.delete(&[Value::Int4(n)], (n as u32, 0), &mut append) == Ok(true));
    }
    sweep(&tree, &mut append);
    both_ways(&tree, &[]);
    let before = tree.pool.files().num_pages(1).unwrap();
    for n in 0..3000 {
        assert!(tree.insert(&[Value::Int4(n)], (n as u32, 0), &mut append) == Ok(Inserted));
    }
    assert!(tree.pool.files().num_pages(1).unwrap() == before);
    both_ways(&tree, &(0..3000).map(|n| (n, 0)).collect::<Vec<Tid>>());
}

#[test]
fn interrupted_unlinks_and_reuse() {
    let (tree, log) = start("unlink", 8, spec(Type::Text, false));
    let mut append = |r, n, op: &BtreeOp| log.append(r, n, op);
    for i in 0..60 {
        assert!(tree.insert(&wide(i), (i, 0), &mut append) == Ok(Inserted));
    }
    assert!(tree.meta().unwrap().height > 1);
    // Empty leaves in the middle, side by side, and at the right edge.
    for i in (0..20).chain(30..60) {
        assert!(tree.delete(&wide(i), (i, 0), &mut append) == Ok(true));
    }
    let start = log.0.lock().unwrap().len();
    assert!(sweep(&tree, &mut append) > 3);
    let swept = log.0.lock().unwrap().len();
    let left: Vec<Tid> = (20..30).map(|n| (n, 0)).collect();
    both_ways(&tree, &left);
    // Splits take the free pages.
    let pages = tree.pool.files().num_pages(1).unwrap();
    for i in 40..50 {
        assert!(tree.insert(&wide(i), (i, 0), &mut append) == Ok(Inserted));
    }
    assert!(tree.pool.files().num_pages(1).unwrap() == pages);
    let records = log.0.lock().unwrap().clone();
    let mut tags = std::collections::BTreeSet::new();
    for (_, _, bytes) in records.iter().skip(start) {
        tags.insert(*bytes.first().unwrap());
        assert!(BtreeOp::decode(bytes.get(..bytes.len() - 1).unwrap()).is_err());
    }
    for tag in 44..=47 {
        assert!(tags.contains(&tag));
    }
    let count = |end: usize| records.iter().take(end).skip(swept).filter(|r| r.2.first() == Some(&35)
        && matches!(BtreeOp::decode(&r.2), Ok(BtreeOp::Insert { child: 0, .. }))).count() as u32;
    for end in start..=records.len() {
        let (recovered, wal) = restart(&format!("unlink_{}", end), records.get(..end).unwrap());
        let mut expected = left.clone();
        expected.extend((40..40 + count(end)).map(|n| (n, 0)));
        // First as a reader meets it, with a plan that stands.
        both_ways(&recovered, &expected);
        let mut more = |r, b, op: &BtreeOp| wal.append(r, b, op);
        recovered.initialize(&mut more).unwrap();
        assert!(recovered.meta().unwrap().pending.is_none());
        both_ways(&recovered, &expected);
        sweep(&recovered, &mut more);
        for i in 60..80 {
            assert!(recovered.insert(&wide(i), (i, 0), &mut more) == Ok(Inserted));
        }
        expected.extend((60..80).map(|n| (n, 0)));
        both_ways(&recovered, &expected);
    }
}

#[test]
fn a_sweep_after_a_checkpoint_writes_whole_pages() {
    let (tree, log) = start("horizon", 8, spec(Type::Text, false));
    let mut append = |r, n, op: &BtreeOp| log.append(r, n, op);
    for i in 0..40 {
        assert!(tree.insert(&wide(i), (i, 0), &mut append) == Ok(Inserted));
    }
    for i in 0..30 {
        assert!(tree.delete(&wide(i), (i, 0), &mut append) == Ok(true));
    }
    let at = log.0.lock().unwrap().len();
    tree.pool.set_redo_lsn(at as u64);
    tree.set_redo_lsn(at as u64).unwrap();
    let freed = sweep(&tree, &mut append);
    assert!(freed > 2);
    let records = log.0.lock().unwrap();
    let mut seen = std::collections::BTreeSet::new();
    for (_, n, bytes) in records.iter().skip(at) {
        if seen.insert(*n) {
            assert!(BtreeOp::decode(bytes).unwrap().is_image());
        }
    }
}

#[test]
fn free_pages_change_the_metapage_only_while_there_are_any() {
    let mut meta = node::Meta { root: 3, height: 2, signature: vec![1], pending: None, free: 0, lsn: 0 };
    let old = meta.image().unwrap();
    meta.free = 7;
    let new = meta.image().unwrap();
    assert!(old != new && node::Meta::read(&new).unwrap().free == 7);
    let mut p = new.clone();
    apply(&mut p, &BtreeOp::SetFree { free: 0 }, 1).unwrap();
    assert!(p.get(8..) == old.get(8..));
    // The root is never free, nor a page twice in one plan.
    meta.free = 3;
    assert!(node::Meta::read(&meta.image().unwrap()).is_err());
    for (leaf, left, right, parent, free) in [(5, 4, 0, 5, 0), (5, 5, 0, 3, 0), (5, 4, 4, 3, 0), (5, 4, 6, 3, 5),
        (3, 4, 6, 2, 0), (0, 4, 6, 3, 0), (5, 0, 6, 3, 0)] {
        meta.free = free;
        meta.pending = Some(node::Plan::Unlink(node::Unlink { leaf, left, right, parent, slot: 0, free }));
        assert!(node::Meta::read(&meta.image().unwrap()).is_err());
    }
}
