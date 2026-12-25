//! Automatic ANALYZE. One background thread wakes every naptime and analyzes,
//! a table at a time, those that have changed enough since the last time, as
//! the bootstrap superuser with an empty search path. It gives way: a lock
//! that isn't free at once is left for the next turn, and reading stops when
//! a statement waits for it. There is no automatic VACUUM.

use crate::analyzing;
use crate::batch::Batch;
use crate::spaces::{Shared, Space};
use engine::{AnalyzeTarget, Settings};
use sql::{Maintain, Statement};
use std::collections::BTreeSet;
use std::io;
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::Duration;
use types::SqlError;

/// PostgreSQL's defaults of `autovacuum_analyze_threshold` and `_scale_factor`.
const THRESHOLD: f64 = 50.0;
const SCALE_FACTOR: f64 = 0.1;

/// The worker's process ID in the lock tables. Sessions stay below it.
const PID: u32 = 2_000_000_001;

/// How shutdown stops the worker and waits until it holds nothing.
#[derive(Default)]
pub struct Control {
    stopping: AtomicBool,
    working: Mutex<()>,
}

impl Control {
    fn working(&self) -> MutexGuard<'_, ()> { self.working.lock().unwrap_or_else(|e| e.into_inner()) }

    fn stopped(&self) -> bool { self.stopping.load(Ordering::Acquire) }

    /// No table is begun after this; returns once the current one is done.
    pub fn stop(&self) {
        self.stopping.store(true, Ordering::Release);
        drop(self.working());
    }
}

/// A connection that never closes, for the parts of a session that watch
/// whether their client is still there.
fn connection() -> io::Result<(Arc<tls::Stream>, TcpStream)> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let far = TcpStream::connect(listener.local_addr()?)?;
    let expected = far.local_addr()?;
    loop {
        let (near, peer) = listener.accept()?;
        if peer == expected { return Ok((Arc::new(tls::Stream::new(near)), far)); }
    }
}

pub fn start(shared: Arc<Shared>, naptime: Duration) -> io::Result<()> {
    let (stream, far) = connection()?;
    thread::Builder::new().stack_size(engine::SESSION_STACK).spawn(move || {
        let _far = far;
        let mut reported = BTreeSet::new();
        loop {
            let mut slept = Duration::ZERO;
            while slept < naptime && !shared.autovacuum.stopped() {
                let step = naptime.saturating_sub(slept).min(Duration::from_millis(100));
                thread::sleep(step);
                slept = slept.saturating_add(step);
            }
            if shared.autovacuum.stopped() { return; }
            turn(&shared, &stream, &mut reported);
        }
    })?;
    Ok(())
}

/// Report an error once, however many turns it comes back in.
fn report(reported: &mut BTreeSet<String>, what: String, error: &SqlError) {
    let line = format!("rattled: autovacuum: {}: {} {}", what, error.code, error.message);
    if reported.len() < 1000 && reported.insert(line.clone()) { eprintln!("{}", line); }
}

fn turn(shared: &Shared, stream: &Arc<tls::Stream>, reported: &mut BTreeSet<String>) {
    for space in shared.all() {
        if shared.node.standby() || shared.autovacuum.stopped() { return; }
        if space.dropped.load(Ordering::Acquire) { continue; }
        let (mut db, name) = {
            let root = space.lock();
            // With no snapshot image a table is read in the writer's place;
            // that too is given up as soon as a statement waits.
            if root.offline { continue; }
            let name = root.schema.databases().into_iter().find(|d| d.0 == space.oid).map(|d| d.1).unwrap_or_default();
            (root.schema.session(space.store.clone(), shared.node.clone()), name)
        };
        db.ground();
        for target in db.analyze_due(THRESHOLD, SCALE_FACTOR) {
            let _working = shared.autovacuum.working();
            if shared.node.standby() || shared.autovacuum.stopped() || space.dropped.load(Ordering::Acquire) { return; }
            if let Err(e) = analyze(shared, &space, &name, stream, &target) {
                // Taken by others, or gone: the next turn tries again.
                if !matches!(e.code, "55P03" | "57014" | "40P01" | "40001" | "42P01" | "3D000") {
                    report(reported, format!("analyze of relation {} in database \"{}\" failed", target.oid(), name), &e);
                }
            }
        }
    }
}

fn analyze(shared: &Shared, space: &Arc<Space>, database: &str, stream: &Arc<tls::Stream>, target: &AnalyzeTarget)
    -> Result<(), SqlError> {
    let mut batch = Batch::new(shared, space.clone(), Arc::new(AtomicBool::new(false)), true);
    let mut settings = Settings::new("");
    settings.pid = PID;
    settings.database = database.to_string();
    settings.set_default("search_path", "", false)?;
    settings.set_default("lock_timeout", "100ms", false)?;
    batch.settings = settings;
    let pause = || if shared.autovacuum.stopped() || space.dropped.load(Ordering::Acquire) || space.locks.blocks(PID) {
        Err(SqlError::new("57014", "canceling autovacuum task".to_string()))
    } else { Ok(()) };
    let statement: Statement = sql::parse("ANALYZE")?.into_iter().next()
        .ok_or_else(|| SqlError::new("XX000", "no statement".to_string()))?;
    let spec: &Maintain = match &statement {
        Statement::Maintenance { spec, .. } => spec,
        _ => return Err(SqlError::new("XX000", "not ANALYZE".to_string())),
    };
    // The wait for the writer's place ends even where no lock times out.
    let bounded = |batch: &mut Batch| {
        batch.settings.set_default("statement_timeout", "10s", false)?;
        batch.settings.start()
    };
    analyzing::table(&mut batch, stream, &statement, spec, target, true, &pause, &bounded)?;
    Ok(())
}
