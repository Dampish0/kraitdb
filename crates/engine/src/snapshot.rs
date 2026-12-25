//! Bridge between a worker-local engine and committed store images. A
//! session that has only read can transfer its empty savepoint marks to
//! the physical transaction after validating its cut under admission.
use super::*;
use store::{SnapshotGuard, Budget, Csn};

impl Engine {
    pub fn pin(&mut self, root: SnapshotGuard) -> Result<(),SqlError> {
        if let Some(tx) = self.batch.get_mut().as_mut() {
            tx.repin(root)?;
        } else {
            self.tx_start = micros()?;
            let mut tx = Txn::reader(root);
            tx.attach_sequencer(self.store().ok().map(|s| s.sequencer()));
            *self.batch.get_mut() = Some(tx);
        }
        Ok(())
    }

    /// A snapshot transaction has never mutated either temporary or
    /// persistent storage. Its marks all denote the same empty undo stack.
    /// The image argument is kept for callers; counters no longer follow it.
    pub fn install(&mut self, _root: Option<SnapshotGuard>) -> Result<(),SqlError> {
        if self.batch.get_mut().is_none() {
            self.begin_batch()?;
        } else {
            let early = self.tx()?.early_xid();
            let mut writer = self.store()?.begin_as(early)?;
            let old = self.batch.get_mut().as_mut().ok_or_else(no_transaction)?;
            if !old.read_view() { return Err(no_transaction()); }
            let mut marks: Vec<_> = self.savepoints.iter().map(|(_,m,_,_,_)|*m).collect();
            if let Err(e) = old.replay(&mut writer,&mut marks) {
                writer.abort()?;
                return Err(e);
            }
            writer.temp = std::mem::take(&mut old.temp);
            writer.attach_ssi(old.ssi_session());
            for ((_,mark,_,_,_),physical) in self.savepoints.iter_mut().zip(marks) { *mark = physical; }
            *old = writer;
        }
        Ok(())
    }

    pub fn pending(&self) -> bool { self.tx().map_or(false, |t|t.pending()) }

    /// The open transaction's ID if it has one (pg_stat_activity.backend_xid).
    pub fn xid_if_assigned(&self) -> Option<u64> { self.tx().ok()?.xid_if_assigned() }

    /// txid_current() and pg_current_xact_id() assign an ID on first use;
    /// the _if_assigned forms never do.
    pub(super) fn current_xid(&self, name: &str) -> Result<Value,SqlError> {
        let tx = self.tx()?;
        let xid = if name.ends_with("_if_assigned") { tx.xid_if_assigned() } else { Some(tx.assign_xid()?) };
        match xid {
            Some(x) => Ok(Value::Int8(i64::try_from(x).map_err(|_| no_transaction())?)),
            None => Ok(Value::Null),
        }
    }

    pub fn participate(&mut self,client:store::locks::Client,write:bool) -> Result<(),SqlError> {
        self.batch.get_mut().as_mut().ok_or_else(no_transaction)?.participate(client,write);
        Ok(())
    }

    pub fn attach_ssi(&mut self, session: Option<store::ssi::Session>) -> Result<(),SqlError> {
        self.batch.get_mut().as_mut().ok_or_else(no_transaction)?.attach_ssi(session);
        Ok(())
    }

    pub fn ssi_write_set(&self, prior: Option<&SnapshotGuard>) -> store::ssi::WriteSet {
        self.tx().map_or_else(|_| store::ssi::WriteSet::everything(), |t| t.write_set(prior))
    }

    pub fn clear_probe(&mut self) {
        if let Some(tx) = self.batch.get_mut() {
            if let Some(l) = &mut tx.locks { l.check = None; }
        }
    }

    /// A snapshot reader attempted a write during this transaction.
    pub fn snapshot_denied(&self) -> bool { self.tx().map_or(false, |t| t.denied()) }

    /// Whether committing this transaction changes rows, indexes or
    /// definitions. A read-only installer leaves the decision CSN alone.
    pub fn wrote(&self) -> bool {
        self.dirty || self.changed_catalog || self.tx().map_or(true, |t| t.wrote())
    }

    pub fn command(&mut self, id: store::CommandId, limit: usize) -> Result<(),SqlError> {
        self.batch.get_mut().as_mut().ok_or_else(no_transaction)?.statement(id,limit);
        Ok(())
    }

    pub fn candidate(&mut self, prior: Option<&SnapshotGuard>, budget: &Budget, csn: Csn, schema: u64)
        -> Result<Option<SnapshotGuard>,SqlError> {
        self.batch.get_mut().as_mut().ok_or_else(no_transaction)?.prepare_image(prior,budget,csn,schema)
    }

    /// Rebind only committed catalog objects, preserving the transaction
    /// clock, settings, marks, connection identity and private namespace.
    pub fn rebind(&mut self, schema: &Schema) {
        let local = self.detach();
        self.tables = schema.0.tables.clone();
        self.objects = schema.0.objects.clone();
        self.spaces = schema.0.spaces.clone();
        self.plans = Plans::default();
        self.mount(&local);
        self.temporary = local;
        self.restore_counters();
        self.current();
        self.stale = false;
        self.changed_catalog = false;
    }
}

/// Words that can change durable state directly, through row locks or
/// through dynamic SQL. Matching is lexical, so a column with the same
/// name can also route through the installer.
const EFFECTS: &[&str] = &["insert","update","delete","merge","truncate","create","drop","alter",
    "grant","revoke","comment","refresh","lock","share","vacuum","analyze","reindex","cluster",
    "execute","call","do","copy","notify","listen","unlisten","nextval","setval","pg_switch_wal","pg_create_restore_point","pg_promote",
    "pg_create_physical_replication_slot","pg_drop_replication_slot",
    "lo_creat","lo_create","lo_from_bytea","lo_import","lo_put","lo_truncate","lo_truncate64","lo_unlink","lowrite"];

/// Effectful built-in calls that a stored domain expression could make.
const CALLS: &[&str] = &["nextval","setval","pg_switch_wal","pg_create_restore_point","pg_promote","pg_create_physical_replication_slot",
    "pg_drop_replication_slot",
    "lo_creat","lo_create","lo_from_bytea","lo_import","lo_put","lo_truncate","lo_truncate64","lo_unlink","lowrite"];

/// The members of `EFFECTS` that act only as the first word of a statement.
/// Inside a query they are names, such as a column called `comment`.
const STATEMENTS: &[&str] = &["truncate","create","drop","alter","grant","revoke","comment","refresh","lock","vacuum","analyze",
    "reindex","cluster","execute","call","do","copy","notify","listen","unlisten"];

/// The first words of statements that contain no other statement than the
/// data-modifying ones in a WITH list.
const QUERIES: &[&str] = &["select","with","values","table","insert","update","delete","merge","copy","lock","declare"];

fn words(text: &str) -> Option<BTreeSet<String>> { scan(text).map(|(words,_)| words) }

/// Every word of a text, and the one that its statement begins with.
fn scan(text: &str) -> Option<(BTreeSet<String>,String)> {
    use sql::lexer::TokenKind;
    let tokens = sql::lexer::tokenize(text).ok()?;
    let is = |n: usize, word: &str| matches!(tokens.get(n).map(|t| &t.kind), Some(TokenKind::Word { text, .. }) if text == word);
    // EXPLAIN's option ANALYZE is not the statement; what it explains counts.
    let options = if !is(0,"explain") { 0 }
        else if is(1,"analyze") || is(1,"analyse") { 2 }
        else { tokens.iter().position(|t| matches!(t.kind,TokenKind::RParen)).unwrap_or(0) };
    // The options in parentheses are over where the statement begins.
    let listed = is(0,"explain") && matches!(tokens.get(1).map(|t| &t.kind),Some(TokenKind::LParen));
    let first = tokens.iter().skip(if listed { options } else { 0 }).find_map(|t| match &t.kind {
        TokenKind::Word { text, .. } if !matches!(text.as_str(),"explain" | "analyze" | "analyse" | "verbose") => Some(text.clone()),
        _ => None,
    }).unwrap_or_default();
    Some((tokens.into_iter().enumerate().filter_map(|(n,t)| match t.kind {
        TokenKind::Word { text, .. } if n >= options || !matches!(text.as_str(),"analyze" | "analyse") => Some(text),
        _ => None,
    }).collect(),first))
}

fn effect_word(w: &str) -> bool { EFFECTS.contains(&w) }

/// Whether a word of a query can reach a write.
fn query_effect(w: &str) -> bool { effect_word(w) && !STATEMENTS.contains(&w) }

fn unqualified(name: &str) -> String { name.rsplit('.').next().unwrap_or(name).to_string() }

/// The effect summary of one published schema generation: every name
/// whose use can reach a write. Routines, views and domains enter by
/// name, including through each other. Policies apply implicitly, so an
/// effectful policy taints every statement.
pub struct Effects {
    names: BTreeSet<String>,
    /// Tables whose defaults, checks, generated columns or index keys can
    /// reach a write: reading them is safe, but writing rows is not.
    written: BTreeSet<String>,
    global: bool,
    cache: std::sync::Mutex<BTreeMap<String,bool>>,
}

impl Schema {
    /// The names of the user functions that a stored expression calls.
    fn called(&self, e: &sql::Expr) -> Vec<String> {
        literals::calls(e).iter().filter_map(|id| self.0.objects.functions.get(id)).map(|f| unqualified(&f.name)).collect()
    }

    /// Overloads share a name, so one effectful overload taints them all.
    /// Unknown or untokenizable text counts as effectful.
    pub fn effects(&self) -> Effects {
        let db = &self.0;
        let mut nodes: Vec<(String,BTreeSet<String>,bool)> = Vec::new();
        for (oid,f) in db.objects.functions.iter() {
            let mut all = BTreeSet::new();
            let mut direct = false;
            // An aggregate does what its support functions do.
            if let Some(a) = db.objects.aggregates.get(oid) {
                all.extend(a.support.iter().filter_map(|id| db.objects.functions.get(id)).map(|f| unqualified(&f.name)));
                nodes.push((unqualified(&f.name),all,direct));
                continue;
            }
            for text in std::iter::once(&f.body).chain(f.args.iter().map(|a| &a.default)) {
                match words(text) {
                    Some(w) => all.extend(w),
                    None => direct = true,
                }
            }
            direct |= all.iter().any(|w| effect_word(w));
            nodes.push((unqualified(&f.name),all,direct));
        }
        // Stored domain expressions are syntax trees. Any identifier in
        // their debug form is a candidate call; extra words only widen.
        for t in db.objects.types.values() {
            if let named::Data::Domain(d) = &t.kind {
                let mut all = BTreeSet::new();
                for e in d.default.iter().chain(d.checks.values()) {
                    let text = format!("{:?}",e);
                    all.extend(text.split(|c: char| !(c.is_alphanumeric() || c == '_'))
                        .filter(|w| !w.is_empty()).map(str::to_string));
                    all.extend(self.called(e));
                }
                let direct = all.iter().any(|w| CALLS.contains(&w.as_str()));
                nodes.push((unqualified(&t.name),all,direct));
            }
        }
        for t in db.tables.values() {
            if let Some(view) = &t.view {
                let (all,direct) = match words(&view.source) {
                    Some(w) => { let d = w.iter().any(|x| query_effect(x)); (w,d) }
                    None => (BTreeSet::new(),true),
                };
                nodes.push((unqualified(&t.name),all,direct));
            }
        }
        let mut names = BTreeSet::new();
        let mut done = vec![false; nodes.len()];
        loop {
            let mut grew = false;
            for ((name,all,direct),seen) in nodes.iter().zip(done.iter_mut()) {
                if *seen { continue; }
                if *direct || all.iter().any(|w| names.contains(w)) {
                    *seen = true;
                    grew = true;
                    names.insert(name.clone());
                }
            }
            if !grew { break; }
        }
        // Policies name their functions by pins.
        let policy = |c: &policies::Clause| match words(&c.src) {
            Some(w) => c.calls.iter().filter_map(|id| db.objects.functions.get(id)).any(|f| names.contains(&unqualified(&f.name))) || w.iter().any(|x| query_effect(x) || names.contains(x) || names.contains(&db.called_name(x))),
            None => true,
        };
        // An operator or a cast runs its function without naming it, so an
        // effectful one taints every statement.
        let run = db.objects.operators.values().map(|o| o.function).chain(db.objects.casts.values().map(|c| c.function));
        let hidden = run.filter_map(|id| db.objects.functions.get(&id)).any(|f| names.contains(&unqualified(&f.name)));
        let global = hidden || db.objects.security.policies.values().any(|p| p.clauses().into_iter().any(policy));
        let mut written = BTreeSet::new();
        for t in db.tables.values() {
            let domains = t.columns.iter().filter_map(|c| db.objects.types.get(&c.domain)).any(|d| names.contains(&unqualified(&d.name)));
            if domains || t.expressions().any(|e| self.called(e).iter().any(|f| names.contains(f))) { written.insert(unqualified(&t.name)); }
        }
        Effects { names, written, global, cache: std::sync::Mutex::new(BTreeMap::new()) }
    }
}

impl Effects {
    /// DML and locking SELECT have their own snapshot execution paths.
    /// Keep potentially effectful calls and views on the legacy route.
    /// Counters are cluster-wide and non-transactional, so nextval and
    /// setval are safe on the private path too, and so is ON CONFLICT ...
    /// DO (a DO statement is not a data statement and never gets here).
    pub fn private_safe(&self,source:&str) -> bool {
        !self.global && scan(source).map_or(false, |(w,first)| !w.is_empty() && !w.iter().any(|x|
            self.names.contains(x) || self.written.contains(x) || ((if QUERIES.contains(&first.as_str()) { query_effect(x) } else { effect_word(x) }) && !matches!(x.as_str(),"insert"|"update"|"delete"|"merge"|"copy"|"share"|"lock"|"nextval"|"setval"|"do"))))
    }

    /// Decide before evaluating anything whether a statement can run on a
    /// snapshot. Empty or unlexable text never can. The store and engine
    /// independently deny reader writes; the session then reruns the
    /// statement under the installer.
    pub fn read_safe(&self, source: &str) -> bool {
        if self.global { return false; }
        let cacheable = source.len() <= 4096;
        if cacheable {
            if let Ok(cache) = self.cache.lock() {
                if let Some(&safe) = cache.get(source) { return safe; }
            }
        }
        let safe = match scan(source) {
            // COPY and LOCK contain no other statement, but act themselves.
            Some((w,first)) => !w.is_empty() && !STATEMENTS.contains(&first.as_str()) && !w.iter().any(|x|
                (if QUERIES.contains(&first.as_str()) { query_effect(x) } else { effect_word(x) }) || self.names.contains(x)),
            None => false,
        };
        if cacheable {
            if let Ok(mut cache) = self.cache.lock() {
                if cache.len() >= 1024 { cache.clear(); }
                cache.insert(source.to_string(),safe);
            }
        }
        safe
    }
}
