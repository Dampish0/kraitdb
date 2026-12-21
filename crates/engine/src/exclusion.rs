//! Exclusion constraints on hash and GiST indexes (btree all-`=` ones are
//! unique indexes and stay in `index.rs`). A new row conflicts with a
//! stored row when every key column satisfies its operator.
//!
//! Private writers do not see each other's uncommitted rows, so each one
//! announces its candidate keys in a process-wide registry before it
//! checks. Each (sub)transaction holds an exclusive key lock on its own
//! registry token until it ends; an inserter that finds a conflicting
//! announcement from another session waits for that token (taking and
//! dropping a shared lock, so waiters never queue behind each other),
//! then checks the latest committed state plus its own edits, exactly as
//! PostgreSQL waits for a conflicting in-progress inserter. Savepoints
//! and exception blocks get fresh tokens, so rolling one back releases
//! its waiters, like an aborted subtransaction. Waits report deadlocks
//! (`40P01`), lock timeouts (`55P03`) and cancels like unique-key waits.
//! Serialized writers exclude private ones, so they only check their own
//! view. Temporary relations are session-local and never announce.
use super::*;
use index::Index;
use methods::Access;
use store::Tid;

fn token_key(token: u64) -> Vec<u8> {
    let mut k = b"exclusion ".to_vec();
    k.extend_from_slice(&token.to_be_bytes());
    k
}

fn bad() -> SqlError { SqlError::new("XX000","exclusion constraint key does not match its index".to_string()) }

/// Whether two logical keys conflict. NULL never conflicts.
fn conflicts(access: &Access, a: &[Value], b: &[Value]) -> Result<bool,SqlError> {
    if a.len() != b.len() || access.operators.len() != a.len() { return Err(bad()); }
    for ((op,x),y) in access.operators.iter().zip(a).zip(b) {
        if x.is_null() || y.is_null() { return Ok(false); }
        let hit = match (op.as_str(),x) {
            ("=",_) => types::compare(x,y)? == Some(std::cmp::Ordering::Equal),
            ("<>",_) => types::compare(x,y)? != Some(std::cmp::Ordering::Equal),
            (_,Value::Range(ty,_)) => types::spans::call(*ty,op,&[x.clone(),y.clone()])? == Value::Bool(true),
            _ => return Err(bad()),
        };
        if !hit { return Ok(false); }
    }
    Ok(true)
}

/// Physical spans that hold every row which could conflict with `key`.
fn candidates(access: &Access, types: &[Type], key: &[Value]) -> Result<Option<methods::Probe>,SqlError> {
    if key.iter().any(Value::is_null) { return Ok(None); }
    let spans = match access.method {
        am::Method::Hash => {
            let (Some(ty),Some(v)) = (types.first(),key.first()) else { return Err(bad()); };
            am::hash_key(*ty,v)?.map(|k| vec![(k.clone(),k)]).unwrap_or_default()
        }
        am::Method::Gist => {
            let range = types.iter().position(|t| t.family().is_some());
            let n = range.unwrap_or(types.len());
            // Only an equality prefix narrows the scan; `<>` scans the rest.
            let equal = access.operators.iter().take(n).take_while(|o| *o == "=").count();
            let prefix = key.get(..equal).ok_or_else(bad)?.to_vec();
            match range.filter(|_| equal == n) {
                None => vec![(prefix.clone(),prefix)],
                Some(r) => {
                    let (Some(ty),Some(v),Some(op)) = (types.get(r),key.get(r),access.operators.get(r)) else { return Err(bad()); };
                    let windows = am::gist::windows(op,*ty,v)?.ok_or_else(bad)?;
                    windows.into_iter().map(|w| {
                        let mut lo = prefix.clone();
                        lo.push(Value::Int2(w.class));
                        let mut hi = lo.clone();
                        lo.extend(w.lo);
                        hi.extend(w.hi);
                        (lo,hi)
                    }).collect()
                }
            }
        }
        am::Method::Gin => return Err(bad()),
    };
    Ok(Some(methods::Probe { groups: vec![(false,spans)] }))
}

/// The first stored row other than `own` that conflicts with `key`.
fn first_conflict(db: &Engine, tx: &Txn, table: &Table, index: &Index, access: &Access, key: &[Value], own: Option<Tid>)
    -> Result<Option<Row>,SqlError> {
    let types = methods::types(table,index);
    let Some(probe) = candidates(access,&types,key)? else { return Ok(None); };
    for tid in probe.tids(db,tx,index.oid)? {
        if Some(tid) == own { continue; }
        let row = access::fetch(tx,table,tid)?;
        let Some(other) = index.key(db,&row)? else { continue; };
        if conflicts(access,key,&other)? { return Ok(Some(other)); }
    }
    Ok(None)
}

fn violation(db: &Engine, table: &Table, index: &Index, key: &[Value], other: &[Value], visible: &Visibility, building: bool) -> SqlError {
    let name = &index.spec.name;
    let message = if building { format!("could not create exclusion constraint \"{}\"",name) }
        else { format!("conflicting key value violates exclusion constraint \"{}\"",name) };
    let err = SqlError::new("23P01",message).with_constraint("",&table.name,name);
    if !visible.key(&index.keys) { return err; }
    let names = system::index_columns(table,index,false).join(", ");
    let show = |k: &[Value]| k.iter().map(|v| db.settings.format(v).unwrap_or_else(|| "null".to_string())).collect::<Vec<_>>().join(", ");
    let existing = if building { "key" } else { "existing key" };
    err.with_detail(format!("Key ({})=({}) conflicts with {} ({})=({}).",names,show(key),existing,names,show(other)))
}

/// Database part of a registry space: index OIDs are logical and repeat
/// in databases copied from one template (docs/databases.md), so keys of
/// different databases never meet. Waits then also stay within the one
/// database's lock table, where the announcing token is held.
fn registry_database(db: &Engine) -> u32 { db.sec().database }

fn space(db: &Engine, index: &Index) -> am::registry::Space { (registry_database(db),index.oid) }

/// The current (sub)transaction's token, created on first use.
fn token(db: &Engine) -> u64 {
    if let Some(t) = db.timing.exclusion.get() { return t; }
    let t = am::registry::token();
    db.timing.exclusion.set(Some(t));
    t
}

#[derive(Clone, Copy, PartialEq)]
enum Announce {
    /// Wait for every other session that announced a conflicting key.
    Wait,
    /// Deferrable: only note a conflict, for the recheck to wait on.
    Note,
    /// A key being deleted: conflicts are irrelevant.
    Silent,
}

/// Announce `key` under this transaction's token.
fn announce(db: &Engine, tx: &Txn, index: &Index, access: &Access, key: &[Value], mode: Announce) -> Result<(),SqlError> {
    if tx.temp.contains(index.oid) { return Ok(()); }
    let pid = db.settings.pid;
    let mine = token(db);
    tx.reserve(index.oid,token_key(mine))?;
    let waits = am::registry::announce(space(db,index),pid,mine,key,
        |k| Ok(mode != Announce::Silent && conflicts(access,key,k)?))?;
    match mode {
        Announce::Wait => settle(db,tx,index,waits),
        Announce::Note => {
            if !waits.is_empty() { am::registry::suspect(space(db,index),pid); }
            Ok(())
        }
        Announce::Silent => Ok(()),
    }
}

/// Wait for each listed transaction to end, then drop its stale announcement.
fn settle(db: &Engine, tx: &Txn, index: &Index, waits: Vec<(u32,u64)>) -> Result<(),SqlError> {
    for (other,token) in waits {
        db.check_cancel()?;
        tx.await_key(index.oid,token_key(token))?;
        am::registry::forget(space(db,index),other,token);
    }
    Ok(())
}

/// Registry position to rewind to if the current statement fails.
pub(super) fn mark(db: &Engine) -> u64 { am::registry::mark(db.settings.pid) }

/// Drop announcements made after `mark`, whose writes were rolled back.
pub(super) fn rewind(db: &Engine, mark: u64) { am::registry::rewind(db.settings.pid,mark); }

/// Enter a savepoint or exception block: later keys get a fresh token,
/// so a rollback to here ends exactly their waits. Returns what
/// [`leave`] restores.
pub(super) fn enter(db: &Engine) -> (Option<u64>,u64) {
    let saved = (db.timing.exclusion.get(),mark(db));
    db.timing.exclusion.set(None);
    saved
}

/// Roll back to a point taken by [`enter`], continuing under `token`.
pub(super) fn leave(db: &Engine, saved: (Option<u64>,u64), token: Option<u64>) {
    rewind(db,saved.1);
    db.timing.exclusion.set(token);
}

/// The transaction ended: drop all of the session's announcements.
pub(super) fn finish(db: &Engine) { am::registry::finish(db.settings.pid); }

/// Announce the key of a row this transaction deletes or replaces, so a
/// conflicting inserter waits for the outcome, as PostgreSQL waits on xmax.
pub(super) fn release(db: &Engine, tx: &Txn, index: &Index, access: &Access, key: &[Value]) -> Result<(),SqlError> {
    if key.iter().any(Value::is_null) || !tx.private_writer() { return Ok(()); }
    announce(db,tx,index,access,key,Announce::Silent)
}

/// Check a row about to enter a general exclusion index. Deferrable
/// constraints only announce here; they wait and validate at their check
/// point, like PostgreSQL's deferred recheck.
pub(super) fn insert(db: &Engine, tx: &Txn, table: &Table, index: &Index, access: &Access, key: &[Value], visible: &Visibility)
    -> Result<(),SqlError> {
    if key.iter().any(Value::is_null) { return Ok(()); }
    let deferrable = index.extra.options.mode.is_some();
    if tx.private_writer() {
        announce(db,tx,index,access,key,if deferrable { Announce::Note } else { Announce::Wait })?;
    }
    if deferrable { return Ok(()); }
    let latest = tx.constraint_view(table.oid)?;
    let view = latest.as_ref().unwrap_or(tx);
    if let Some(other) = first_conflict(db,view,table,index,access,key,None)? {
        return Err(violation(db,table,index,key,&other,visible,false));
    }
    Ok(())
}

/// Validate every row: at a deferred check point, or when building.
pub(super) fn validate(db: &Engine, table: &Table, index: &Index, building: bool) -> Result<(),SqlError> {
    let Some(access) = &index.extra.access else { return Ok(()); };
    if access.operators.is_empty() { return Ok(()); }
    let current = db.tx()?;
    if !building && current.private_writer() {
        let waits = am::registry::rivals(space(db,index),db.settings.pid,|a,b| conflicts(access,a,b))?;
        settle(db,&current,index,waits)?;
    }
    let latest = if building { None } else { current.constraint_view(table.oid)? };
    let tx = latest.as_ref().unwrap_or(&current);
    let visible = db.visibility(table,&[]);
    let mut failure = None;
    tx.visit(table.oid,|tid,row| {
        db.check_cancel()?;
        let Some(key) = index.key(db,&row)? else { return Ok(true); };
        if let Some(other) = first_conflict(db,tx,table,index,access,&key,Some(tid))? {
            failure = Some(violation(db,table,index,&key,&other,&visible,building));
            return Ok(false);
        }
        Ok(true)
    })?;
    failure.map_or(Ok(()),Err)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operators() {
        let access = Access { method: am::Method::Gist, classes: vec![15009,10078],
            operators: vec!["=".to_string(),"&&".to_string()], options: Vec::new() };
        let clock = types::Clock::new(types::Zone::UTC,0).unwrap();
        let r = |s: &str| types::spans::parse(Type::Int4Range,s,clock.clone()).unwrap();
        assert!(conflicts(&access,&[Value::Int4(1),r("[1,5)")],&[Value::Int4(1),r("[4,9)")]).unwrap());
        assert!(!conflicts(&access,&[Value::Int4(1),r("[1,5)")],&[Value::Int4(2),r("[4,9)")]).unwrap());
        assert!(!conflicts(&access,&[Value::Int4(1),r("[1,5)")],&[Value::Int4(1),r("[5,9)")]).unwrap());
        assert!(!conflicts(&access,&[Value::Null,r("[1,5)")],&[Value::Null,r("[1,5)")]).unwrap());
        assert!(token_key(1) != token_key(2));
    }
}
