//! Connection slots. Sessions that have logged in take one of
//! `max_connections`, the last few of which are kept for superusers. Sockets
//! that have not logged in are counted apart, so a client without a password
//! can never use up the slots of those who have one. Both are given back when
//! their guard is dropped, however the session ends.

use std::collections::BTreeMap;
use std::net::{Shutdown, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

/// PostgreSQL's default `superuser_reserved_connections`, which is fixed here.
pub const RESERVED: usize = 3;

pub const TOO_MANY: &str = "sorry, too many clients already";
const ONLY_RESERVED: &str = "remaining connection slots are reserved for roles with the SUPERUSER attribute";

struct Waiting {
    socket: TcpStream,
    evicted: Arc<AtomicBool>,
}

#[derive(Default)]
struct State {
    used: usize,
    next: u64,
    /// Sockets that are logging in, oldest first.
    waiting: BTreeMap<u64, Waiting>,
    /// Guards of such sockets that exist, evicted ones included.
    arrived: usize,
}

pub struct Slots {
    max: usize,
    state: Mutex<State>,
}

/// The place of a socket that has not logged in yet.
pub struct Arrival {
    slots: Arc<Slots>,
    id: u64,
    evicted: Arc<AtomicBool>,
}

/// The slot of a logged-in session.
pub struct Slot(Arc<Slots>);

impl Slots {
    pub fn new(max: usize) -> Slots { Slots { max, state: Mutex::new(State::default()) } }

    fn state(&self) -> MutexGuard<'_, State> { self.state.lock().unwrap_or_else(|e| e.into_inner()) }

    /// Count a new socket. As many may be logging in as PostgreSQL has room
    /// for processes, twice `max_connections`. One more takes the place of the
    /// oldest, whose reading ends: sockets that never send anything would
    /// otherwise keep every client out until they time out. None if even the
    /// threads of evicted sockets have piled up.
    pub fn arrive(slots: &Arc<Slots>, socket: &TcpStream) -> Option<Arrival> {
        let room = slots.max.saturating_mul(2);
        let socket = socket.try_clone().ok()?;
        let mut state = slots.state();
        if state.arrived >= room.saturating_mul(2) { return None; }
        if state.waiting.len() >= room {
            let oldest = state.waiting.keys().next().copied();
            if let Some(old) = oldest.and_then(|id| state.waiting.remove(&id)) {
                old.evicted.store(true, Ordering::Release);
                // The write side stays open for the refusal.
                let _ = old.socket.shutdown(Shutdown::Read);
            }
        }
        let id = state.next;
        state.next = state.next.wrapping_add(1);
        state.arrived = state.arrived.saturating_add(1);
        let evicted = Arc::new(AtomicBool::new(false));
        state.waiting.insert(id, Waiting { socket, evicted: evicted.clone() });
        Some(Arrival { slots: slots.clone(), id, evicted })
    }

    /// Take a slot for a session that has logged in, or say why not.
    pub fn take(slots: &Arc<Slots>, superuser: bool) -> Result<Slot, &'static str> {
        let mut state = slots.state();
        if state.used >= slots.max { return Err(TOO_MANY); }
        if !superuser && state.used >= slots.max.saturating_sub(RESERVED) { return Err(ONLY_RESERVED); }
        state.used = state.used.saturating_add(1);
        Ok(Slot(slots.clone()))
    }
}

impl Arrival {
    /// Whether a newer socket has taken this one's place.
    pub fn evicted(&self) -> bool { self.evicted.load(Ordering::Acquire) }
}

impl Drop for Arrival {
    fn drop(&mut self) {
        let mut state = self.slots.state();
        state.waiting.remove(&self.id);
        state.arrived = state.arrived.saturating_sub(1);
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut state = self.0.state();
        state.used = state.used.saturating_sub(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn last_slots_are_for_superusers_and_come_back() {
        let slots = Arc::new(Slots::new(5));
        let first = Slots::take(&slots, false);
        let second = Slots::take(&slots, false);
        assert!(first.is_ok() && second.is_ok());
        assert!(Slots::take(&slots, false).err() == Some(ONLY_RESERVED));
        let held: Vec<_> = (0..3).map(|_| Slots::take(&slots, true)).collect();
        assert!(held.iter().all(|s| s.is_ok()));
        assert!(Slots::take(&slots, true).err() == Some(TOO_MANY));
        assert!(Slots::take(&slots, false).err() == Some(TOO_MANY));
        drop(held);
        drop(first);
        assert!(Slots::take(&slots, false).is_ok());
    }
}
