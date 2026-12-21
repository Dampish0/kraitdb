//! One installer, with cancellable FIFO handoff. A waiter owns its
//! condition variable. Removing the head always passes the wakeup on.
use std::collections::BTreeMap;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;
use types::SqlError;

#[derive(Default)]
struct Line {
    next: u64,
    busy: bool,
    queue: BTreeMap<u64, Arc<Condvar>>,
}

impl Line {
    fn wake(&self) {
        if !self.busy {
            if let Some((_, next)) = self.queue.iter().next() { next.notify_one(); }
        }
    }

    fn remove(&mut self, ticket: u64) {
        self.queue.remove(&ticket);
        self.wake();
    }
}

#[derive(Default)]
pub struct Gate(Mutex<Line>);
pub struct Lease<'a>(&'a Gate);

impl Gate {
    pub fn enter(&self, check: impl Fn() -> Result<(), SqlError>) -> Result<Lease<'_>, SqlError> {
        let mut line = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if line.busy || !line.queue.is_empty() {
            let ticket = line.next;
            line.next = ticket.checked_add(1)
                .ok_or_else(|| SqlError::new("54000", "admission ticket exhausted".to_string()))?;
            let bell = Arc::new(Condvar::new());
            line.queue.insert(ticket, bell.clone());
            loop {
                let (guard, _) = bell.wait_timeout(line, Duration::from_millis(10))
                    .unwrap_or_else(|e| e.into_inner());
                drop(guard);
                let result = check();
                line = self.0.lock().unwrap_or_else(|e| e.into_inner());
                if let Err(e) = result {
                    line.remove(ticket);
                    return Err(e);
                }
                if !line.busy && line.queue.keys().next() == Some(&ticket) {
                    line.queue.remove(&ticket);
                    break;
                }
            }
        }
        line.busy = true;
        Ok(Lease(self))
    }
}

impl Drop for Lease<'_> {
    fn drop(&mut self) {
        let mut line = self.0.0.lock().unwrap_or_else(|e| e.into_inner());
        line.busy = false;
        line.wake();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn remove_only_our_ticket() {
        let mut line = Line::default();
        for n in 0..4 { line.queue.insert(n, Arc::new(Condvar::new())); }
        for n in [2,0,3] { line.remove(n); }
        assert!(line.queue.keys().copied().collect::<Vec<_>>() == vec![1]);
        line.remove(1);
        assert!(line.queue.is_empty());
    }
}
