//! Physical streaming for rattleDB's single writer. Only publish positions
//! between transactions. The sender does not need the engine reservation.
mod control;
mod transport;
mod sender;
mod receiver;
mod backup;
mod standard;
mod archive;
mod restore;
pub use archive::Stats;
pub use restore::Recovery;

pub use backup::{basebackup, Snapshot};
pub use control::History;
pub use receiver::follow;
pub use sender::serve;

use control::{invalid, Meta, slot_name};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use tls::Stream as TcpStream;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};
use store::Store;
use sqlbase::SqlError;
use types::Value;

/// rattled holds its normal reservation only for these operations, never
/// across a network read or write.
pub trait Host {
    /// The stop position and the last commit timestamp through it.
    fn stop_backup(&self) -> Result<(u64, Option<u64>), SqlError>;
    fn snapshot(&self, pid: u32) -> Result<Snapshot, SqlError>;
    fn install(&self, history: &History, input: &mut File, start: u64, end: u64) -> Result<(), SqlError>;
}

fn io(e: std::io::Error) -> SqlError { SqlError::new("08006", format!("replication I/O: {}", e)) }
fn error(msg: &str) -> SqlError { SqlError::new("55000", msg.to_string()) }
fn bad() -> SqlError { SqlError::new("08P01", "invalid replication message".to_string()) }

fn now() -> u64 {
    std::time::UNIX_EPOCH.try_elapsed().map_or(0, |d|
        (d.as_micros() as u64).saturating_sub(946684800000000))
}

pub fn lsn(n: u64) -> String { format!("{:X}/{:X}", n >> 32, n as u32) }

fn parse_lsn(text: &str) -> Result<u64, SqlError> {
    let (a, b) = text.split_once('/').ok_or_else(bad)?;
    let half = |s: &str| {
        if s.len() > 8 || !s.bytes().all(|b| b.is_ascii_hexdigit()) { return Err(bad()); }
        u32::from_str_radix(s, 16).map_err(|_| bad())
    };
    Ok(((half(a)? as u64) << 32) | half(b)? as u64)
}

/// Session ownership stays in the server. Engine callers authorize by
/// immutable login OID against their effective privileges.
#[derive(Clone, Default)]
pub struct Activity {
    pub pid: u32,
    pub role: u32,
    /// Database OID; 0 for a physical walsender.
    pub datid: u32,
    pub database: String,
    pub application: String,
    pub addr: String,
    pub port: u16,
    pub backend: String,
    pub start: u64,
    pub changed: u64,
    pub transaction: u64,
    pub xid: Option<u64>,
    pub query_start: u64,
    pub query: String,
    pub state: String,
    pub wait: Option<(String, String)>,
}

pub trait Sessions: Send + Sync {
    fn list(&self) -> Vec<Activity>;
    /// The live lock table of every database, for pg_locks.
    fn lock_tables(&self) -> Vec<(u32, std::sync::Arc<store::locks::Manager>)>;
    fn signal(&self, pid: u32, terminate: bool, timeout: u64, allow: &dyn Fn(u32, bool) -> bool)
        -> Result<bool, SqlError>;
    fn running(&self, pid: u32, text: &str);
    /// Load the configuration files again, and say whether that worked.
    fn reload(&self) -> bool;
    /// When they were last loaded, in microseconds since 2000.
    fn loaded(&self) -> Option<i64>;
    /// The path of the access rules file, if one is configured.
    fn access_rules(&self) -> Option<String>;
}

#[derive(Clone, Default)]
pub struct Receiver {
    pub start: u64,
    pub timeline: u32,
    pub slot: Option<String>,
    pub host: String,
    pub port: i32,
    pub written: u64,
    pub flushed: u64,
    pub sent: u64,
    pub receipt: u64,
    pub latest: u64,
}

pub struct Sender {
    pub pid: u32,
    pub state: String,
    pub sync: String,
    pub sent: String,
    pub write: String,
    pub flush: String,
    pub apply: String,
    pub reply: u64,
}

struct Peer {
    reply: u64,
    application: String,
    addr: String,
    slot: Option<String>,
    sent: u64,
    write: u64,
    flush: u64,
    apply: u64,
    keep: u64,
}

struct State {
    meta: Meta,
    end: u64,
    pruned: u64,
    archived: u64,
    stats: Stats,
    receiver: Option<Receiver>,
    peers: BTreeMap<u32, Peer>,
    backups: BTreeMap<u32, u64>,
    temporary: BTreeMap<u32, String>,
    transfer: Option<standard::Transfer>,
    serial: u64,
}

pub struct Node {
    dir: String,
    required: usize,
    cap: Option<u64>,
    state: Mutex<State>,
    pub sessions: std::sync::Arc<dyn Sessions>,
}

impl Node {
    pub fn open(dir: &str, options: store::Options, standby: bool, required: usize, cap: Option<u64>, archive: Option<&str>, sessions: std::sync::Arc<dyn Sessions>)
        -> Result<(Node, Store), SqlError> {
        let mut metadata = None;
        let mut promote = false;
        let store = Store::open_managed(dir, options, || {
            let m = Meta::read(dir)?;
            promote = standard::import(dir, &m, standby)?;
            if m.received.is_some() != (standby || promote) {
                return Err(error("standby mode requires a base backup and --standby-of; promote before writable restart"));
            }
            let at = m.received;
            metadata = Some(m);
            Ok(at)
        })?;
        let meta = metadata.ok_or_else(invalid)?;
        meta.write(dir)?;
        let end = store.durable()?;
        let archived = archive::begin(dir, archive, end)?;
        let state = State { meta, end, pruned: 0, archived, stats: Stats::default(), receiver: None,
            peers: BTreeMap::new(), backups: BTreeMap::new(), temporary: BTreeMap::new(), transfer: None, serial: 0 };
        let node = Node { dir: dir.to_string(), required, cap, sessions, state: Mutex::new(state) };
        if promote {
            node.promote(&store)?;
            standard::retire(dir)?;
        }
        if !standby { node.publish(&store)?; }
        Ok((node, store))
    }

    fn lock(&self) -> Result<MutexGuard<'_, State>, SqlError> {
        self.state.lock().map_err(|_| error("replication lock failed"))
    }

    pub fn archiving(&self) -> Result<bool, SqlError> { Ok(self.lock()?.archived != u64::MAX) }

    pub fn receiver(&self) -> Result<Option<Receiver>, SqlError> { Ok(self.lock()?.receiver.clone()) }

    pub fn senders(&self) -> Result<Vec<Sender>, SqlError> {
        let s = self.lock()?;
        Ok(s.peers.iter().map(|(&pid,p)| Sender {
            pid, state: if p.apply == s.end { "streaming" } else { "catchup" }.to_string(),
            sync: if self.required > 0 { "quorum" } else { "async" }.to_string(),
            sent: lsn(p.sent), write: lsn(p.write), flush: lsn(p.flush), apply: lsn(p.apply), reply: p.reply,
        }).collect())
    }

    /// Whether commits wait for synchronous standbys.
    pub fn synchronous(&self) -> bool { self.required > 0 }

    pub fn standby(&self) -> bool {
        self.state.lock().map_or(true, |s| s.meta.received.is_some())
    }

    /// Checkpoint pruning and sender registration share this lock. The
    /// checkpoint's own undo/redo horizon remains an independent upper bound.
    pub fn publish(&self, store: &Store) -> Result<u64, SqlError> {
        let end = store.durable()?;
        let mut s = self.lock()?;
        if s.meta.received.is_some() { return Ok(end); }
        s.end = end;
        let mut keep = end.min(s.archived);
        for peer in s.peers.values() { keep = keep.min(peer.keep); }
        for &start in s.backups.values() { keep = keep.min(start); }
        if let Some(t) = &s.transfer { keep = keep.min(t.start); }
        let mut changed = false;
        for (name, pos) in &mut s.meta.slots {
            if self.cap.map_or(false, |limit| end.saturating_sub(*pos) > limit) {
                eprintln!("replication slot {} invalidated: max-slot-wal-keep exceeded", name);
                *pos = u64::MAX;
                changed = true;
            }
            keep = keep.min(*pos);
        }
        if changed { s.meta.write(&self.dir)?; }
        if keep / wal::DEFAULT_SEGMENT_SIZE > s.pruned / wal::DEFAULT_SEGMENT_SIZE {
            s.pruned = store.prune(keep)?;
        }
        Ok(end)
    }

    /// Only actual flush reports count. Polling also bounds the time to
    /// notice a CancelRequest or timeout with no sender connected.
    pub fn wait<F>(&self, end: u64, canceled: F) -> Result<bool, SqlError>
    where F: Fn() -> Result<bool, SqlError> {
        if self.required == 0 { return Ok(true); }
        loop {
            if self.lock()?.peers.values().filter(|p| p.flush >= end).count() >= self.required {
                return Ok(true);
            }
            if canceled()? { return Ok(false); }
            std::thread::sleep(Duration::from_micros(250));
        }
    }

    fn slot(&self, name: &str, create: bool) -> Result<u64, SqlError> {
        if !slot_name(name) { return Err(SqlError::new("42602", "invalid replication slot name".to_string())); }
        let mut s = self.lock()?;
        if s.meta.received.is_some() { return Err(error("cannot manage replication slots during recovery")); }
        let mut meta = s.meta.clone();
        if create {
            if meta.slots.len() >= 4096 { return Err(error("too many replication slots")); }
            if s.temporary.values().any(|v| v == name) || meta.slots.insert(name.to_string(), s.end).is_some() {
                return Err(SqlError::new("42710", "replication slot already exists".to_string()));
            }
        } else {
            if s.peers.values().any(|p| p.slot.as_deref() == Some(name)) {
                return Err(error("replication slot is active"));
            }
            if meta.slots.remove(name).is_none() {
                return Err(SqlError::new("42704", "replication slot does not exist".to_string()));
            }
        }
        meta.write(&self.dir)?;
        s.meta = meta;
        Ok(s.end)
    }

    pub fn promote(&self, store: &Store) -> Result<(), SqlError> {
        let mut s = self.lock()?;
        if s.meta.received.is_none() { return Err(error("recovery is not in progress")); }
        if store.position()? != s.end || s.meta.history.forks.len() >= 4096 { return Err(invalid()); }
        let mut meta = s.meta.clone();
        meta.history.forks.push((s.end, control::random()?));
        archive::atomic(&self.dir, &format!("{:08X}.history", meta.history.timeline()),
            meta.history.text(meta.history.timeline())?.as_bytes())?;
        meta.received = None;
        meta.write(&self.dir)?;
        store.promote()?;
        s.meta = meta;
        eprintln!("promoted to timeline {} at {}", s.meta.history.timeline(), lsn(s.end));
        Ok(())
    }

    /// A killed receiver either discards the suffix or repeats it in full.
    /// The caller refreshes engine definitions before releasing readers.
    pub fn install(&self, store: &Store, history: &History, input: &mut File, start: u64, end: u64)
        -> Result<(), SqlError> {
        let mut s = self.lock()?;
        if s.meta.received != Some(start) || !history.follows(&s.meta.history, start) ||
            store.position()? != start || end < start { return Err(error("stale replication stream")); }
        if start == end && *history == s.meta.history { return Ok(()); }
        let mut meta = s.meta.clone();
        // Do not claim a child timeline until its fork point has arrived.
        meta.history = history.clone();
        meta.history.forks.retain(|(fork, _)| *fork <= end);
        if start != end {
            let (checkpoint, decision) = store.receive(&mut std::io::BufReader::new(input), end)?;
            if decision { meta.timestamp = now(); }
            meta.received = Some(end);
            meta.write(&self.dir)?;
            store.replay(start, checkpoint, s.backups.values().copied().min().unwrap_or(u64::MAX))?;
        } else {
            meta.write(&self.dir)?;
        }
        s.meta = meta;
        s.end = end;
        Ok(())
    }

    pub fn function(&self, store: &Store, admin: bool, name: &str, args: &[Value]) -> Result<Value, SqlError> {
        match name {
            "pg_switch_wal" | "pg_create_restore_point" | "pg_promote" | "pg_create_physical_replication_slot" | "pg_drop_replication_slot" if !admin =>
                return Err(SqlError::new("42501", "must be superuser to manage replication".to_string())),
            "pg_switch_wal" => return Ok(Value::Text(lsn(store.mark_wal(None)?))),
            "pg_create_restore_point" => {
                let Some(Value::Text(name)) = args.first() else { return Ok(Value::Null); };
                return Ok(Value::Text(lsn(store.mark_wal(Some(name))?)));
            }
            "pg_promote" => { self.promote(store)?; return Ok(Value::Bool(true)); }
            "pg_create_physical_replication_slot" | "pg_drop_replication_slot" => {
                let slot = match args.first() { Some(Value::Text(s)) => s, _ => return Ok(Value::Null) };
                let pos = self.slot(slot, name == "pg_create_physical_replication_slot")?;
                return Ok(Value::Text(lsn(pos)));
            }
            _ => {}
        }
        let s = self.lock()?;
        let standby = s.meta.received.is_some();
        match name {
            "pg_is_in_recovery" => Ok(Value::Bool(standby)),
            "pg_current_wal_lsn" if standby => Err(error("recovery is in progress")),
            "pg_current_wal_lsn" => Ok(Value::Text(lsn(store.position()?))),
            "pg_last_wal_receive_lsn" | "pg_last_wal_replay_lsn" =>
                Ok(s.meta.received.map_or(Value::Null, |v| Value::Text(lsn(v)))),
            "pg_last_xact_replay_timestamp" if s.meta.timestamp != 0 => Ok(Value::Text(s.meta.timestamp.to_string())),
            "pg_last_xact_replay_timestamp" => Ok(Value::Null),
            "rattledb_replication_status" => {
                let mut out = String::new();
                for p in s.peers.values() {
                    out.push_str(&format!("{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
                        p.application, p.addr, if p.apply == s.end { "streaming" } else { "catchup" },
                        lsn(p.sent), lsn(p.write), lsn(p.flush), lsn(p.apply),
                        if self.required > 0 { "quorum" } else { "async" }));
                }
                Ok(Value::Text(out))
            }
            "nextval" | "setval" if standby => Err(SqlError::new("25006",
                format!("cannot execute {}() in a read-only transaction", name))),
            _ => Err(SqlError::new("42883", format!("function {} does not exist", name))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions() {
        for n in [0, 1, 0xffff_ffff, u64::MAX] { assert!(parse_lsn(&lsn(n)).ok() == Some(n)); }
        for bad in ["0", "/1", "3/-1", "F/100000000", "0/0/0"] { assert!(parse_lsn(bad).is_err()); }
    }

    #[test]
    fn history_prefix() {
        let old = History { id: 8, forks: vec![(12, 3)] };
        let new = History { id: 8, forks: vec![(12, 3), (40, 4)] };
        assert!(new.follows(&old, 40));
        assert!(!new.follows(&old, 41));
        assert!(!old.follows(&new, 12));
        assert!(!new.follows(&History { id: 8, forks: vec![(12, 7)] }, 12));
        assert!(new.text(3).and_then(|s| History::parse(8, &s)).ok() == Some(new));
    }
}
