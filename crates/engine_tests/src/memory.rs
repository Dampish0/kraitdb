//! The meter of the memory that statements hold.

use engine::memory::{configured, scope, Meter, Pool};
use std::sync::Arc;

const MB: usize = 1024 * 1024;

fn pool(limit: usize) -> &'static Pool { Box::leak(Box::new(Pool::new(limit))) }

#[test]
fn limit_of_one_statement_and_release() {
    let pool = pool(64 * MB);
    let m = Meter::of(pool);
    assert!(m.add(40 * MB).is_ok());
    assert!(m.add(9 * MB).map_err(|e| e.code == "53200") == Err(true));
    let mark = m.mark();
    assert!(m.add(8 * MB).is_ok());
    m.release(mark);
    assert!(m.mark() == 40 * MB);
    assert!(m.keep(MB).is_ok());
    m.release(0);
    assert!(m.total() == MB);
    m.clear();
    assert!(m.total() == 0 && pool.used() == 0);
}

#[test]
fn full_server_lets_small_statements_through() {
    let pool = pool(64 * MB);
    let a = Meter::of(pool);
    let b = Meter::of(pool);
    assert!(a.add(48 * MB).is_ok());
    assert!(b.add(32 * MB).is_err());
    assert!(b.add(15 * MB).is_ok());
    assert!(b.add(2 * MB).is_err());
    drop(a);
    assert!(b.add(2 * MB).is_ok());
    drop(b);
    assert!(pool.used() == 0);
}

#[test]
fn scope_gives_back() {
    let m = Arc::new(Meter::of(pool(64 * MB)));
    assert!(m.add(MB).is_ok());
    {
        let _inner = scope(&m);
        assert!(m.add(3 * MB).is_ok() && m.keep(MB).is_ok());
    }
    assert!(m.total() == MB);
}

#[test]
fn setting_or_half_of_the_machine() {
    let info = Some("MemTotal:       2048 kB\nMemFree: 1 kB\n");
    assert!(configured(Some("1000"), info) == 1000);
    assert!(configured(Some("junk"), info) == MB);
    assert!(configured(None, None) == 4096 * MB);
}
