//! A connection owns the single writer from BEGIN to COMMIT or ROLLBACK.
//! Release the mutex between messages so shutdown can abort an idle writer.
//! Other sessions wait here, outside Store::begin, so the owner can resume.

use engine::Engine;
use std::sync::{Condvar, Mutex, MutexGuard};
use types::SqlError;

pub struct Shared {
    engine: Mutex<Engine>,
    available: Condvar,
}

impl Shared {
    pub fn new(engine: Engine) -> Shared {
        Shared { engine: Mutex::new(engine), available: Condvar::new() }
    }

    fn lock(&self) -> MutexGuard<'_, Engine> {
        match self.engine.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    pub fn close(&self) -> Result<(), SqlError> {
        self.lock().close()
    }
}

pub struct Session<'a> {
    shared: &'a Shared,
    pub status: u8,
}

impl<'a> Session<'a> {
    pub fn new(shared: &'a Shared) -> Session<'a> {
        Session { shared, status: b'I' }
    }

    pub fn acquire(&self) -> MutexGuard<'a, Engine> {
        let mut engine = self.shared.lock();
        while engine.in_block() && self.status != b'T' {
            engine = match self.shared.available.wait(engine) {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
        }
        engine
    }

    /// The failed block state belongs to this connection. The store can be
    /// released immediately even if the client never sends ROLLBACK.
    pub fn finish(&mut self, engine: &mut Engine, ok: bool) -> Result<(), SqlError> {
        if engine.in_block() {
            self.status = if ok { b'T' } else { b'E' };
            if ok { return Ok(()); }
        }
        let result = engine.end_batch(ok);
        self.shared.available.notify_all();
        result
    }

    pub fn fail(&mut self) -> Result<(), SqlError> {
        if self.status == b'T' {
            let mut engine = self.shared.lock();
            self.finish(&mut engine, false)?;
        }
        Ok(())
    }
}

impl Drop for Session<'_> {
    fn drop(&mut self) {
        if let Err(e) = self.fail() { eprintln!("kraitd: disconnect rollback: {}", e.message); }
    }
}
