//! Announced exclusion constraint keys, shared by every session of the
//! process. A writer announces a key under its session and its current
//! (sub)transaction token, then waits (through the engine's lock manager)
//! for each other announcement that conflicts with it.
//!
//! Lifetime: a session's announcements are dropped when its transaction
//! commits or aborts ([`finish`], also reached on disconnect), when a
//! savepoint or exception block rolls back past them ([`rewind`]), and
//! when a waiter finds their token ended ([`forget`]). So the registry
//! holds only keys of transactions in progress.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use types::{SqlError, Value};

/// Where announcements live: (database OID, index OID). Index OIDs repeat
/// across databases, so the database is part of the key.
pub type Space = (u32, u32);

/// One announced key: session sequence number, token, logical key.
type Key = (u64, u64, Vec<Value>);

/// One session's announcements in one space.
#[derive(Default)]
struct Entry {
    keys: Vec<Key>,
    /// A deferred check must wait for rivals: a conflict was seen when
    /// one of these keys was announced, as PostgreSQL queues a recheck.
    suspect: bool,
}

/// Per session: the last sequence number and the spaces announced in.
#[derive(Default)]
struct Session {
    seq: u64,
    spaces: BTreeSet<Space>,
}

struct State {
    spaces: BTreeMap<Space, BTreeMap<u32, Entry>>,
    sessions: BTreeMap<u32, Session>,
}

static STATE: Mutex<State> = Mutex::new(State { spaces: BTreeMap::new(), sessions: BTreeMap::new() });
static TOKENS: AtomicU64 = AtomicU64::new(1);

fn state() -> std::sync::MutexGuard<'static, State> { STATE.lock().unwrap_or_else(|e| e.into_inner()) }

/// A fresh (sub)transaction token, unique within the process.
pub fn token() -> u64 { TOKENS.fetch_add(1, Ordering::Relaxed) }

/// Announce `key` under `token` and return the (pid, token) of every
/// other session's key that `conflicts` with it, once per token.
pub fn announce<F>(space: Space, pid: u32, token: u64, key: &[Value], mut conflicts: F) -> Result<Vec<(u32, u64)>, SqlError>
where F: FnMut(&[Value]) -> Result<bool, SqlError> {
    let mut all = state();
    let session = all.sessions.entry(pid).or_default();
    session.seq = session.seq.saturating_add(1);
    let seq = session.seq;
    session.spaces.insert(space);
    let sessions = all.spaces.entry(space).or_default();
    sessions.entry(pid).or_default().keys.push((seq, token, key.to_vec()));
    let mut waits: Vec<(u32, u64)> = Vec::new();
    for (&other, e) in sessions.iter() {
        if other == pid { continue; }
        for (_, t, k) in &e.keys {
            if !waits.contains(&(other, *t)) && conflicts(k)? { waits.push((other, *t)); }
        }
    }
    Ok(waits)
}

/// Mark this session's announcements in `space` for a waiting recheck.
pub fn suspect(space: Space, pid: u32) {
    if let Some(e) = state().spaces.get_mut(&space).and_then(|s| s.get_mut(&pid)) { e.suspect = true; }
}

/// The (pid, token) of every other session's key that `conflicts` with
/// one of this session's keys in `space`, if those were marked suspect.
pub fn rivals<F>(space: Space, pid: u32, mut conflicts: F) -> Result<Vec<(u32, u64)>, SqlError>
where F: FnMut(&[Value], &[Value]) -> Result<bool, SqlError> {
    let all = state();
    let Some(sessions) = all.spaces.get(&space) else { return Ok(Vec::new()); };
    let Some(own) = sessions.get(&pid) else { return Ok(Vec::new()); };
    if !own.suspect { return Ok(Vec::new()); }
    let mut found: Vec<(u32, u64)> = Vec::new();
    for (&other, e) in sessions.iter() {
        if other == pid { continue; }
        for (_, t, k) in &e.keys {
            if found.contains(&(other, *t)) { continue; }
            for (_, _, m) in &own.keys {
                if conflicts(m, k)? { found.push((other, *t)); break; }
            }
        }
    }
    Ok(found)
}

/// Drop the keys selected by `stale` from a session, removing empty
/// entries and spaces.
fn prune<F: Fn(&Key) -> bool>(all: &mut State, pid: u32, only: Option<Space>, stale: F) {
    let spaces: Vec<Space> = match (only, all.sessions.get(&pid)) {
        (Some(s), _) => vec![s],
        (None, Some(s)) => s.spaces.iter().copied().collect(),
        (None, None) => Vec::new(),
    };
    for space in spaces {
        let mut gone = false;
        if let Some(sessions) = all.spaces.get_mut(&space) {
            if let Some(e) = sessions.get_mut(&pid) {
                e.keys.retain(|k| !stale(k));
                if e.keys.is_empty() { sessions.remove(&pid); gone = true; }
            }
            if sessions.is_empty() { all.spaces.remove(&space); }
        }
        if gone {
            if let Some(s) = all.sessions.get_mut(&pid) { s.spaces.remove(&space); }
        }
    }
}

/// Forget another session's keys in `space` announced under `token`,
/// after waiting for that token's (sub)transaction to end.
pub fn forget(space: Space, pid: u32, token: u64) {
    prune(&mut state(), pid, Some(space), |k| k.1 == token);
}

/// The session's current sequence number, for [`rewind`].
pub fn mark(pid: u32) -> u64 { state().sessions.get(&pid).map_or(0, |s| s.seq) }

/// Drop the session's keys announced after `mark`: a savepoint or
/// exception block rolled back, so nobody should wait for them.
pub fn rewind(pid: u32, mark: u64) {
    prune(&mut state(), pid, None, |k| k.0 > mark);
}

/// Drop every announcement of the session: its transaction ended.
pub fn finish(pid: u32) {
    let mut all = state();
    prune(&mut all, pid, None, |_| true);
    all.sessions.remove(&pid);
}

/// Number of announced keys, for tests and diagnostics.
pub fn len() -> usize {
    state().spaces.values().flat_map(|s| s.values()).map(|e| e.keys.len()).sum()
}

/// Number of announced keys of one session.
pub fn session_len(pid: u32) -> usize {
    state().spaces.values().filter_map(|s| s.get(&pid)).map(|e| e.keys.len()).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    // Tests share the process-wide registry; each uses its own pids.
    #[test]
    fn announcements() {
        let a = token();
        let b = token();
        assert!(a != b);
        let same = |k: &[Value]| -> Result<bool, SqlError> { Ok(k.first() == Some(&Value::Int4(1))) };
        assert!(announce((0, 7), 101, a, &[Value::Int4(1)], same).unwrap().is_empty());
        assert!(announce((0, 7), 102, b, &[Value::Int4(1)], same).unwrap() == vec![(101, a)]);
        // Another database's index with the same OID is separate.
        assert!(announce((1, 7), 103, token(), &[Value::Int4(1)], same).unwrap().is_empty());
        forget((0, 7), 101, a);
        assert!(announce((0, 7), 104, token(), &[Value::Int4(1)], same).unwrap() == vec![(102, b)]);
        finish(102);
        finish(103);
        finish(104);
        let c = token();
        let d = token();
        let none = |_: &[Value]| -> Result<bool, SqlError> { Ok(false) };
        assert!(announce((0, 8), 101, c, &[Value::Int4(5)], none).unwrap().is_empty());
        assert!(announce((0, 8), 102, d, &[Value::Int4(5)], none).unwrap().is_empty());
        let equal = |a: &[Value], b: &[Value]| -> Result<bool, SqlError> { Ok(a == b) };
        assert!(rivals((0, 8), 102, equal).unwrap().is_empty());
        suspect((0, 8), 102);
        assert!(rivals((0, 8), 102, equal).unwrap() == vec![(101, c)]);
        assert!(rivals((0, 8), 101, equal).unwrap().is_empty());
        finish(101);
        finish(102);
        assert!(session_len(101) == 0 && session_len(102) == 0);
    }

    #[test]
    fn lifetimes() {
        let all = |_: &[Value]| -> Result<bool, SqlError> { Ok(true) };
        // Commit or rollback: finish drops a bulk load's keys at once.
        let t = token();
        for i in 0..1000 { announce((0, 20), 201, t, &[Value::Int4(i)], |_| Ok(false)).unwrap(); }
        assert!(session_len(201) == 1000);
        finish(201);
        assert!(session_len(201) == 0 && mark(201) == 0);
        // Savepoint rollback drops only later keys; the subtransaction's
        // token no longer appears as a wait.
        let top = token();
        announce((0, 21), 202, top, &[Value::Int4(1)], |_| Ok(false)).unwrap();
        let m = mark(202);
        let sub = token();
        announce((0, 21), 202, sub, &[Value::Int4(2)], |_| Ok(false)).unwrap();
        announce((0, 22), 202, sub, &[Value::Int4(3)], |_| Ok(false)).unwrap();
        assert!(announce((0, 21), 203, token(), &[Value::Int4(9)], all).unwrap() == vec![(202, top), (202, sub)]);
        rewind(202, m);
        assert!(session_len(202) == 1);
        assert!(announce((0, 22), 204, token(), &[Value::Int4(9)], all).unwrap().is_empty());
        // Disconnect reaches finish through the session's rollback.
        finish(202);
        finish(203);
        finish(204);
        for pid in 201..205 { assert!(session_len(pid) == 0); }
    }
}
