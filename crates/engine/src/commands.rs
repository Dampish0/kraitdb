//! Which command wrote which row, while statements run inside one another.
//!
//! Every statement that writes has a command number, and those of one `WITH`
//! share theirs. A trigger or a function that writes in the middle of such a
//! statement uses a later one. A statement that comes to a row that its own
//! command, or a later one, wrote before leaves it alone or fails, as
//! PostgreSQL's `cmin` and `cmax` make it do. Only writes that an unfinished
//! statement can still come across are kept, so one that runs by itself
//! keeps nothing.
use super::*;
use std::sync::{Arc,Mutex,MutexGuard};

type Key = (u32,store::Tid);

/// What became of a row since a command started.
#[derive(Clone,Copy,PartialEq,Debug)]
pub(super) enum Written {
    No,
    /// The row is new: the command doesn't see it.
    Unseen,
    /// Another statement of the same command changed it.
    Same,
    /// A trigger or function that the command called changed it.
    Later,
}

struct Entry {
    key: Key,
    command: u64,
    made: bool,
    /// The entry before this one for the same row, maybe at another place.
    before: Option<usize>,
    /// The entry that this one replaced for its place.
    replaced: Option<usize>,
}

/// A statement that hasn't finished its writes.
struct Frame {
    /// The tables whose rows it writes.
    tables: BTreeSet<u32>,
    /// It is a `WITH`, whose statements have to know of each other's writes.
    with: bool,
}

#[derive(Default)]
struct Log {
    last: u64,
    frames: Vec<Frame>,
    entries: Vec<Entry>,
    heads: BTreeMap<Key,usize>,
}

impl Log {
    fn push(&mut self, key: Key, command: u64, made: bool, from: Option<Key>) {
        let replaced = self.heads.get(&key).copied();
        let before = replaced.or_else(|| from.and_then(|k| self.heads.get(&k).copied()));
        self.heads.insert(key,self.entries.len());
        self.entries.push(Entry { key,command,made,before,replaced });
    }

    /// Whether an unfinished statement may still come across the table's rows.
    fn wanted(&self, table: u32) -> bool {
        let top = self.frames.len().saturating_sub(1);
        self.frames.iter().enumerate().any(|(i,f)| (f.with || i != top) && f.tables.contains(&table))
    }

    /// The row's state as `command` started decides: what happened to it
    /// first since then.
    fn state(&self, key: Key, command: u64) -> Written {
        let mut found = Written::No;
        let mut at = self.heads.get(&key).copied();
        while let Some(e) = at.and_then(|i| self.entries.get(i)) {
            if e.command < command { break; }
            found = if e.made { Written::Unseen } else if e.command == command { Written::Same } else { Written::Later };
            at = e.before;
        }
        found
    }

    fn rewind(&mut self, length: usize) {
        while self.entries.len() > length {
            let Some(e) = self.entries.pop() else { return; };
            match e.replaced { Some(i) => { self.heads.insert(e.key,i); } None => { self.heads.remove(&e.key); } }
        }
    }
}

/// The log that the engines of a statement and of all it calls share.
#[derive(Clone,Default)]
pub(super) struct Journal(Arc<Mutex<Log>>);

impl Journal {
    fn log(&self) -> MutexGuard<'_,Log> { self.0.lock().unwrap_or_else(|e| e.into_inner()) }

    /// Start a statement: one of the command `shared`, or of a new one.
    pub fn begin(&self, shared: Option<u64>, with: bool) -> u64 {
        let mut log = self.log();
        let command = match shared { Some(c) => c, None => { log.last = log.last.saturating_add(1); log.last } };
        log.frames.push(Frame { tables:BTreeSet::new(),with });
        command
    }

    pub fn end(&self) {
        let mut log = self.log();
        log.frames.pop();
        if log.frames.is_empty() { log.entries.clear(); log.heads.clear(); }
    }

    /// The running statement writes rows of these tables.
    pub fn watch(&self, tables: Vec<u32>) {
        if let Some(f) = self.log().frames.last_mut() { f.tables.extend(tables); }
    }

    /// The running statement has written its rows.
    pub fn written(&self) {
        if let Some(f) = self.log().frames.last_mut() { f.tables.clear(); }
    }

    /// Whether the command `command`, or one that it called, wrote the row.
    pub fn touched(&self, row: Key, command: u64) -> bool { self.log().state(row,command) != Written::No }

    pub fn mark(&self) -> usize { self.log().entries.len() }

    /// Forget what was undone.
    pub fn rewind(&self, mark: usize) { self.log().rewind(mark); }
}

impl Engine {
    /// Note that the running statement moved a row from one place to another,
    /// added it or removed it.
    pub(super) fn note_write(&self, table: u32, from: Option<store::Tid>, to: Option<store::Tid>) -> Result<(),SqlError> {
        let command = self.images.try_borrow().map_err(|_|no_transaction())?.command;
        if command == 0 { return Ok(()); }
        let mut log = self.journal.log();
        if !log.wanted(table) { return Ok(()); }
        if let Some(tid) = from { log.push((table,tid),command,false,None); }
        if let Some(tid) = to.filter(|_| to != from) { log.push((table,tid),command,from.is_none(),from.map(|t| (table,t))); }
        Ok(())
    }

    /// Start a query that locks rows of these tables. `Journal::end` ends it.
    pub(super) fn locking_command(&self, tables: Vec<u32>) -> Result<u64,SqlError> {
        let running = self.images.try_borrow().map_err(|_|no_transaction())?.command;
        let command = self.journal.begin(Some(running).filter(|c| *c != 0),false);
        self.journal.watch(tables);
        Ok(command)
    }

    /// What became of a row since the running statement started.
    pub(super) fn written(&self, table: u32, tid: store::Tid) -> Result<Written,SqlError> {
        let command = self.images.try_borrow().map_err(|_|no_transaction())?.command;
        if command == 0 { return Ok(Written::No); }
        Ok(self.journal.log().state((table,tid),command))
    }

    /// Whether the running statement can't see a row, which is newer.
    pub(super) fn unseen(&self, spot: Option<(u32,store::Tid)>) -> Result<bool,SqlError> {
        Ok(match spot { Some((table,tid)) => self.written(table,tid)? == Written::Unseen, None => false })
    }

    /// Whether a MERGE is running.
    pub(super) fn merging(&self) -> Result<bool,SqlError> {
        Ok(self.images.try_borrow().map_err(|_|no_transaction())?.merge)
    }

    /// The error for a row that a trigger or a function changed first.
    pub(super) fn overtaken(&self, op: &str) -> Result<SqlError,SqlError> {
        let what = if self.merging()? { "updated or deleted" } else if op == "DELETE" { "deleted" } else { "updated" };
        Ok(modified(what))
    }
}

pub(super) fn modified(what: &str) -> SqlError {
    SqlError::new("27000",format!("tuple to be {} was already modified by an operation triggered by the current command",what))
        .with_hint("Consider using an AFTER trigger instead of a BEFORE trigger to propagate changes to other rows.".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn log(frames: &[(u32,bool)]) -> Log {
        let mut log = Log::default();
        for &(table,with) in frames { log.frames.push(Frame { tables:BTreeSet::from([table]),with }); }
        log
    }

    #[test]
    fn only_rows_that_a_statement_can_still_meet_are_wanted() {
        assert!(!log(&[(1,false)]).wanted(1));
        assert!(log(&[(1,true)]).wanted(1));
        assert!(log(&[(1,false),(2,false)]).wanted(1));
        assert!(!log(&[(1,false),(2,false)]).wanted(2));
    }

    #[test]
    fn the_first_write_since_the_command_decides() {
        let mut l = Log::default();
        let (a,b) = ((1,(0,1)),(1,(0,2)));
        l.push(a,3,false,None);
        l.push(b,3,false,Some(a));
        l.push(b,5,false,None);
        assert!(l.state(a,3) == Written::Same);
        assert!(l.state(b,3) == Written::Same);
        assert!(l.state(b,2) == Written::Later);
        assert!(l.state(b,4) == Written::Later);
        assert!(l.state(b,6) == Written::No);
    }

    #[test]
    fn new_rows_stay_unseen_when_changed() {
        let mut l = Log::default();
        let a = (1,(0,1));
        l.push(a,4,true,None);
        l.push(a,5,false,None);
        assert!(l.state(a,3) == Written::Unseen);
        assert!(l.state(a,5) == Written::Same);
    }

    #[test]
    fn undone_writes_are_forgotten() {
        let mut l = Log::default();
        let a = (1,(0,1));
        l.push(a,2,false,None);
        l.push(a,3,false,None);
        l.rewind(1);
        assert!(l.state(a,2) == Written::Same);
        l.rewind(0);
        assert!(l.state(a,2) == Written::No);
        assert!(l.heads.is_empty());
    }
}
