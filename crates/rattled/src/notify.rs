//! Delivery of NOTIFY. Each database has a hub with a mailbox for every
//! listening session. A committing session puts its notifications into the
//! mailboxes and never does I/O for another one: each session sends its own.
//! Nothing is written to disk, and nothing reaches a standby.
//!
//! A mailbox holds at most `MAX_QUEUED` bytes, so a session that doesn't
//! read can neither slow the others nor grow memory without bound. One that
//! overflows loses its queue and is ended.
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Mutex, MutexGuard};

/// The most bytes of notifications that may wait for one session.
pub const MAX_QUEUED: usize = 16 << 20;
/// What a queued notification costs beyond its two strings.
const OVERHEAD: usize = 64;

pub struct Notification {
    /// The backend that raised it.
    pub sender: u32,
    pub channel: String,
    pub payload: String,
}

#[derive(Default)]
struct Mailbox {
    channels: BTreeSet<String>,
    queue: VecDeque<Notification>,
    bytes: usize,
    overflowed: bool,
}

/// What an idle session has to do.
pub enum Waiting {
    /// It listens to nothing and nothing is queued: no need to look again.
    Never,
    Nothing,
    Queued,
    Overflowed,
}

#[derive(Default)]
pub struct Hub(Mutex<BTreeMap<u32, Mailbox>>);

impl Hub {
    fn lock(&self) -> MutexGuard<'_, BTreeMap<u32, Mailbox>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Replace the channels `pid` listens to.
    pub fn subscribe(&self, pid: u32, channels: Vec<String>) {
        let mut boxes = self.lock();
        let mailbox = boxes.entry(pid).or_default();
        mailbox.channels = channels.into_iter().collect();
        if mailbox.channels.is_empty() && mailbox.queue.is_empty() && !mailbox.overflowed { boxes.remove(&pid); }
    }

    /// Queue one committed transaction's notifications, all under one lock,
    /// so that every listener sees transactions whole and in one order.
    pub fn publish(&self, sender: u32, raised: &[(String, String)]) {
        let mut boxes = self.lock();
        for mailbox in boxes.values_mut() {
            for (channel, payload) in raised {
                if mailbox.overflowed || !mailbox.channels.contains(channel) { continue; }
                let size = channel.len().saturating_add(payload.len()).saturating_add(OVERHEAD);
                mailbox.bytes = mailbox.bytes.saturating_add(size);
                if mailbox.bytes > MAX_QUEUED {
                    mailbox.overflowed = true;
                    mailbox.queue = VecDeque::new();
                } else {
                    mailbox.queue.push_back(Notification { sender, channel: channel.clone(), payload: payload.clone() });
                }
            }
        }
    }

    pub fn waiting(&self, pid: u32) -> Waiting {
        match self.lock().get(&pid) {
            None => Waiting::Never,
            Some(m) if m.overflowed => Waiting::Overflowed,
            Some(m) if !m.queue.is_empty() => Waiting::Queued,
            Some(_) => Waiting::Nothing,
        }
    }

    /// Take what is queued for `pid` on the channels it still listens to,
    /// or `None` if its queue overflowed.
    pub fn drain(&self, pid: u32) -> Option<Vec<Notification>> {
        let mut boxes = self.lock();
        let Some(mailbox) = boxes.get_mut(&pid) else { return Some(Vec::new()) };
        if mailbox.overflowed { return None; }
        mailbox.bytes = 0;
        let queue = std::mem::take(&mut mailbox.queue);
        let out = queue.into_iter().filter(|n| mailbox.channels.contains(&n.channel)).collect();
        if mailbox.channels.is_empty() { boxes.remove(&pid); }
        Some(out)
    }

    pub fn remove(&self, pid: u32) { self.lock().remove(&pid); }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queue_is_bounded_and_filtered() {
        let hub = Hub::default();
        hub.subscribe(1, vec!["a".to_string(), "b".to_string()]);
        hub.subscribe(2, vec!["b".to_string()]);
        let note = |c: &str| (c.to_string(), "p".repeat(7999));
        hub.publish(9, &[note("a"), note("b"), note("c")]);
        hub.subscribe(1, vec!["b".to_string()]);
        assert!(hub.drain(1).map_or(0, |q| q.len()) == 1);
        let many = vec![note("b"); MAX_QUEUED / 8000 + 1];
        hub.publish(9, &many);
        assert!(matches!(hub.waiting(2), Waiting::Overflowed));
        assert!(hub.drain(2).is_none());
        hub.remove(2);
        assert!(matches!(hub.waiting(2), Waiting::Never));
    }
}
