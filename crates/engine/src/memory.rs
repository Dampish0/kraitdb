//! The memory that statements hold in rows, and the limits on it, so that one
//! statement can't use up the machine and take every session down with it.
//!
//! A [`Meter`] counts for one session's statement and adds to the server's
//! [`Pool`]. The count is an estimate by the size of the values (see
//! [`row_bytes`]). Execution of a statement is a stack, so a finished step
//! gives back what it no longer holds with [`Meter::mark`] and
//! [`Meter::release`]; what stays until the statement ends is [`Meter::keep`]t.

use std::sync::{Arc, OnceLock};
use std::sync::atomic::{AtomicUsize, Ordering};
use types::{SqlError, Value};

/// A statement that holds less than this goes on when the server is full.
const SMALL: usize = 16 * 1024 * 1024;
/// Meters take from the pool in steps, to leave it alone for most rows.
const STEP: usize = 1024 * 1024;
/// The default limit if `/proc/meminfo` can't be read.
const UNKNOWN_MACHINE: usize = 4 * 1024 * 1024 * 1024;

/// What all statements of the server hold together.
pub struct Pool {
    used: AtomicUsize,
    limit: OnceLock<usize>,
}

static SERVER: Pool = Pool { used: AtomicUsize::new(0), limit: OnceLock::new() };

impl Pool {
    /// A pool of its own with a given limit, for the tests.
    pub fn new(limit: usize) -> Pool {
        let pool = Pool { used: AtomicUsize::new(0), limit: OnceLock::new() };
        let _ = pool.limit.set(limit);
        pool
    }

    pub fn used(&self) -> usize { self.used.load(Ordering::Relaxed) }

    /// `RATTLEDB_QUERY_MEMORY` in bytes; else half of the machine's memory.
    fn limit(&self) -> usize {
        *self.limit.get_or_init(|| configured(std::env::var("RATTLEDB_QUERY_MEMORY").ok().as_deref(),
            std::fs::read_to_string("/proc/meminfo").ok().as_deref()))
    }
}

pub fn configured(setting: Option<&str>, meminfo: Option<&str>) -> usize {
    if let Some(n) = setting.and_then(|v| v.trim().parse::<usize>().ok()).filter(|&n| n > 0) { return n; }
    meminfo.and_then(|text| text.lines().find_map(|l| l.strip_prefix("MemTotal:")))
        .and_then(|l| l.split_whitespace().next())
        .and_then(|kb| kb.parse::<usize>().ok())
        .map_or(UNKNOWN_MACHINE, |kb| kb.saturating_mul(1024) / 2)
}

/// The bytes of one statement. A statement runs on one thread, so only the
/// pool needs read-modify-write operations.
pub struct Meter {
    pool: &'static Pool,
    /// Given back by `release`.
    held: AtomicUsize,
    /// Given back when the statement ends.
    kept: AtomicUsize,
    /// This meter's share of the pool: at least `held + kept`.
    granted: AtomicUsize,
}

impl Default for Meter {
    fn default() -> Meter { Meter::of(&SERVER) }
}

impl Drop for Meter {
    fn drop(&mut self) {
        self.pool.used.fetch_sub(self.granted.load(Ordering::Relaxed), Ordering::Relaxed);
    }
}

/// What a meter held when a nested statement began; dropping it gives back
/// all that was added since, also after an error.
pub struct Scope {
    meter: Arc<Meter>,
    held: usize,
    kept: usize,
}

impl Drop for Scope {
    fn drop(&mut self) { self.meter.restore(self.held, self.kept); }
}

pub fn scope(meter: &Arc<Meter>) -> Scope {
    Scope { meter: meter.clone(), held: meter.mark(), kept: meter.kept.load(Ordering::Relaxed) }
}

impl Meter {
    pub fn of(pool: &'static Pool) -> Meter {
        Meter { pool, held: AtomicUsize::new(0), kept: AtomicUsize::new(0), granted: AtomicUsize::new(0) }
    }

    pub fn total(&self) -> usize {
        self.held.load(Ordering::Relaxed).saturating_add(self.kept.load(Ordering::Relaxed))
    }

    pub fn mark(&self) -> usize { self.held.load(Ordering::Relaxed) }

    /// Give back what was added since `mark`, apart from what was kept.
    pub fn release(&self, mark: usize) {
        self.held.store(self.mark().min(mark), Ordering::Relaxed);
        self.shrink();
    }

    /// Give back `bytes` that a step added and has dropped.
    pub fn sub(&self, bytes: usize) {
        self.held.store(self.mark().saturating_sub(bytes), Ordering::Relaxed);
        self.shrink();
    }

    /// Count bytes that a later `release` can give back.
    #[inline]
    pub fn add(&self, bytes: usize) -> Result<(), SqlError> {
        let held = self.held.load(Ordering::Relaxed).saturating_add(bytes);
        let total = held.saturating_add(self.kept.load(Ordering::Relaxed));
        if total > self.granted.load(Ordering::Relaxed) { self.grow(total)?; }
        self.held.store(held, Ordering::Relaxed);
        Ok(())
    }

    /// Count bytes that stay until the statement ends: a cache of results.
    pub fn keep(&self, bytes: usize) -> Result<(), SqlError> {
        let total = self.total().saturating_add(bytes);
        if total > self.granted.load(Ordering::Relaxed) { self.grow(total)?; }
        self.kept.store(self.kept.load(Ordering::Relaxed).saturating_add(bytes), Ordering::Relaxed);
        Ok(())
    }

    /// The statement ended.
    pub fn clear(&self) { self.restore(0, 0); }

    fn restore(&self, held: usize, kept: usize) {
        self.held.store(self.mark().min(held), Ordering::Relaxed);
        self.kept.store(self.kept.load(Ordering::Relaxed).min(kept), Ordering::Relaxed);
        if self.total() == 0 { self.give_back(0); } else { self.shrink(); }
    }

    fn shrink(&self) {
        let total = self.total();
        if self.granted.load(Ordering::Relaxed) > total.saturating_add(2 * STEP) {
            self.give_back(total.saturating_add(STEP));
        }
    }

    fn give_back(&self, down_to: usize) {
        let granted = self.granted.load(Ordering::Relaxed);
        if granted > down_to {
            self.pool.used.fetch_sub(granted.saturating_sub(down_to), Ordering::Relaxed);
            self.granted.store(down_to, Ordering::Relaxed);
        }
    }

    /// Take enough from the pool for `total` bytes, or say why not.
    fn grow(&self, total: usize) -> Result<(), SqlError> {
        let limit = self.pool.limit();
        let most = limit.saturating_sub(limit / 4);
        if total > most {
            return Err(refused(format!(
                "The statement needs more than {} bytes of memory, the most for one statement: three quarters of RATTLEDB_QUERY_MEMORY.",
                most)));
        }
        let granted = self.granted.load(Ordering::Relaxed);
        let mut want = total.saturating_add(STEP - 1) / STEP * STEP;
        want = want.min(most).max(total);
        let more = want.saturating_sub(granted);
        let before = self.pool.used.fetch_add(more, Ordering::Relaxed);
        if before.saturating_add(more) > limit && total > SMALL {
            self.pool.used.fetch_sub(more, Ordering::Relaxed);
            return Err(refused(format!(
                "The statements of all sessions together need more than {} bytes of memory, the limit set by RATTLEDB_QUERY_MEMORY.",
                limit)));
        }
        self.granted.store(want, Ordering::Relaxed);
        Ok(())
    }
}

fn refused(detail: String) -> SqlError {
    SqlError::new("53200", "out of memory".to_string()).with_detail(detail)
}

/// A vector's header where the row is held, and the allocator's part of its
/// buffer.
const ROW: usize = 64;
/// Rows are mostly built by pushing, which starts a buffer for four values.
const SLOTS: usize = 4;

/// The bytes of a heap allocation of `n` bytes, as glibc rounds it.
fn heap(n: usize) -> usize {
    if n == 0 { 0 } else { (n.saturating_add(23) & !15).max(32) }
}

/// An estimate of the memory that a row of values takes. Measured as the
/// server's growth for a million rows of `(int)`, `(int, text)`, `(text)` of
/// 500 bytes and `(numeric)`, it is within 5 % for each.
#[inline]
pub(crate) fn row_bytes(row: &[Value]) -> usize {
    if row.is_empty() { return ROW; }
    let mut bytes = ROW.saturating_add(row.len().max(SLOTS).saturating_mul(std::mem::size_of::<Value>()));
    for value in row {
        // Most rows of most tables are these: not worth a call for each.
        if !matches!(value, Value::Null | Value::Int4(_) | Value::Int8(_) | Value::Bool(_)) {
            bytes = bytes.saturating_add(value_bytes(value, 0));
        }
    }
    bytes
}

pub(crate) fn rows_bytes(rows: &[Vec<Value>]) -> usize {
    rows.iter().fold(0, |n, r| n.saturating_add(row_bytes(r)))
}

/// The same for a row as text, as a result is sent.
pub(crate) fn text_bytes(rows: &[Vec<Option<String>>]) -> usize {
    rows.iter().fold(0, |n, r| r.iter().flatten().fold(
        n.saturating_add(ROW).saturating_add(r.len().saturating_mul(std::mem::size_of::<Option<String>>())),
        |n, s| n.saturating_add(heap(s.len()))))
}

/// What a value holds besides itself.
pub(crate) fn value_bytes(value: &Value, depth: usize) -> usize {
    use Value::*;
    // Values nest no deeper than the types that hold them.
    if depth > 32 { return 0; }
    let inner = depth.saturating_add(1);
    match value {
        Null | Bool(_) | Int2(_) | Int4(_) | Int8(_) | Float4(_) | Float8(_) | Money(_) | Xid(_) | Tid(..)
        | Temporal(_) | Timetz(..) | Uuid(_) | Inet(_) | Cidr(_) | Macaddr(_) | Macaddr8(_) => 0,
        Text(s) | Bpchar(s) | Citext(s) | Enum(_, _, s) => heap(s.len()),
        Bytea(b) => heap(b.len()),
        Bit(b) | Varbit(b) => heap(b.len() / 8 + 1),
        // The shared digits have a header of their own.
        Number(n) => 48usize.saturating_add(heap(n.digit_count().saturating_mul(2))),
        Json(j) => heap(j.as_str().len()),
        Jsonb(j) => j.heap_bytes(),
        Hstore(h) => h.pairs().iter().fold(0, |n, (k, v)| n.saturating_add(64)
            .saturating_add(heap(k.len())).saturating_add(heap(v.as_ref().map_or(0, String::len)))),
        Array(_, a) => a.unnest().fold(64, |n, item| n.saturating_add(std::mem::size_of::<Option<Value>>())
            .saturating_add(item.as_ref().map_or(0, |v| value_bytes(v, inner)))),
        Record(_, parts, _) => parts.iter().fold(64, |n, part| n.saturating_add(std::mem::size_of::<(types::Type, Value)>())
            .saturating_add(value_bytes(&part.1, inner))),
        SearchRecord(fields) => fields.iter().fold(64, |n, v| n.saturating_add(std::mem::size_of::<Value>())
            .saturating_add(value_bytes(v, inner))),
        // Boxed structures whose parts aren't counted.
        TsVector(_) | TsQuery(_) | JsonPath(_) | Geo(_) | Range(..) => 512,
    }
}
