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
            let mut marks: Vec<_> = self.savepoints.iter().map(|(_,m,_,_)|*m).collect();
            if let Err(e) = old.replay(&mut writer,&mut marks) {
                writer.abort()?;
                return Err(e);
            }
            writer.temp = std::mem::take(&mut old.temp);
            for ((_,mark,_,_),physical) in self.savepoints.iter_mut().zip(marks) { *mark = physical; }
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
        self.stale = false;
        self.changed_catalog = false;
    }
}

/// Words that can change durable state directly, through row locks or
/// through dynamic SQL. Matching is lexical, so a column with the same
/// name also routes through the installer.
const EFFECTS: &[&str] = &["insert","update","delete","merge","truncate","create","drop","alter",
    "grant","revoke","comment","refresh","lock","share","vacuum","analyze","reindex","cluster",
    "execute","call","do","copy","notify","listen","unlisten","nextval","setval","pg_switch_wal","pg_create_restore_point","pg_promote",
    "pg_create_physical_replication_slot","pg_drop_replication_slot"];

/// Effectful built-in calls that a stored domain expression could make.
const CALLS: &[&str] = &["nextval","setval","pg_switch_wal","pg_create_restore_point","pg_promote","pg_create_physical_replication_slot",
    "pg_drop_replication_slot"];

fn words(text: &str) -> Option<BTreeSet<String>> {
    let tokens = sql::lexer::tokenize(text).ok()?;
    Some(tokens.into_iter().filter_map(|t| match t.kind {
        sql::lexer::TokenKind::Word { text, .. } => Some(text),
        _ => None,
    }).collect())
}

fn effect_word(w: &str) -> bool { EFFECTS.contains(&w) }

fn unqualified(name: &str) -> String { name.rsplit('.').next().unwrap_or(name).to_string() }

/// The effect summary of one published schema generation: every name
/// whose use can reach a write. Routines, views and domains enter by
/// name, including through each other. Policies apply implicitly, so an
/// effectful policy taints every statement.
pub struct Effects {
    names: BTreeSet<String>,
    global: bool,
    cache: std::sync::Mutex<BTreeMap<String,bool>>,
}

impl Schema {
    /// Overloads share a name, so one effectful overload taints them all.
    /// Unknown or untokenizable text counts as effectful.
    pub fn effects(&self) -> Effects {
        let db = &self.0;
        let mut nodes: Vec<(String,BTreeSet<String>,bool)> = Vec::new();
        for f in db.objects.functions.values() {
            let mut all = BTreeSet::new();
            let mut direct = false;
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
                }
                let direct = all.iter().any(|w| CALLS.contains(&w.as_str()));
                nodes.push((unqualified(&t.name),all,direct));
            }
        }
        for t in db.tables.values() {
            if let Some(view) = &t.view {
                let (all,direct) = match words(&view.source) {
                    Some(w) => { let d = w.iter().any(|x| effect_word(x)); (w,d) }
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
        let global = db.objects.security.policies.values().any(|p| match words(&p.using) {
            Some(w) => w.iter().any(|x| effect_word(x) || names.contains(x)),
            None => true,
        });
        Effects { names, global, cache: std::sync::Mutex::new(BTreeMap::new()) }
    }
}

impl Effects {
    /// DML and locking SELECT have their own snapshot execution paths.
    /// Keep potentially effectful calls and views on the legacy route.
    /// Counters are cluster-wide and non-transactional, so nextval and
    /// setval are safe on the private path too, and so is ON CONFLICT ...
    /// DO (a DO statement is not a data statement and never gets here).
    pub fn private_safe(&self,source:&str) -> bool {
        !self.global && words(source).map_or(false, |w| !w.is_empty() && !w.iter().any(|x|
            self.names.contains(x) || (effect_word(x) && !matches!(x.as_str(),"insert"|"update"|"delete"|"share"|"lock"|"nextval"|"setval"|"do"))))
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
        let safe = match words(source) {
            Some(w) => !w.is_empty() && !w.iter().any(|x| effect_word(x) || self.names.contains(x)),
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

#[cfg(test)]
mod tests {
    use super::*;

    fn run(db: &mut Engine, text: &str) -> Result<QueryResult,SqlError> {
        let mut last = Err(no_transaction());
        for s in sql::parse(text)? {
            last = db.execute(&s);
            if last.is_err() { return last; }
        }
        last
    }

    fn count(db: &mut Engine) -> Vec<Vec<Option<String>>> {
        match run(db, "select count(*) from t") { Ok(r) => r.rows, Err(e) => panic!("{:?}", e) }
    }

    /// A handler that swallows a denied reader write must not turn the
    /// skipped write into a successful statement.
    #[test]
    fn caught_reader_write_is_void() {
        let dir = match std::env::var("TEST_TMPDIR") {
            Ok(d) => format!("{}/caught_reader_write", d),
            Err(_) => panic!("missing TEST_TMPDIR"),
        };
        let mut db = match Engine::open(&dir, Options { frames: 2, ..Options::default() }) {
            Ok(e) => e,
            Err(e) => panic!("open failed: {:?}", e),
        };
        assert!(run(&mut db, "create table t(i int); create function f() returns int language plpgsql as \
            $$ begin insert into t values (1); return 1; exception when others then return 0; end $$").is_ok());
        let budget = Budget::new(1 << 24);
        assert!(db.begin_batch().is_ok());
        let image = match db.candidate(None,&budget,1,1) { Ok(Some(i)) => i, _ => panic!("no image") };
        assert!(db.end_batch(true).is_ok());
        assert!(db.pin(image).is_ok());
        let select = match sql::parse("select f()") { Ok(s) => s, Err(e) => panic!("{:?}", e) };
        let Some(stmt) = select.first() else { panic!("no statement") };
        assert!(db.execute(stmt).err().map_or(false, |e| e.code == "25006"));
        assert!(db.snapshot_denied());
        assert!(db.end_batch(false).is_ok());
        assert!(!db.snapshot_denied());
        assert!(count(&mut db) == vec![vec![Some("0".to_string())]]);
        assert!(run(&mut db, "select f()").is_ok());
        assert!(count(&mut db) == vec![vec![Some("1".to_string())]]);
    }

    #[test]
    fn effects_follow_routines_views_and_domains() {
        let dir = match std::env::var("TEST_TMPDIR") {
            Ok(d) => format!("{}/effects_follow", d),
            Err(_) => panic!("missing TEST_TMPDIR"),
        };
        let mut db = match Engine::open(&dir, Options { frames: 2, ..Options::default() }) {
            Ok(e) => e,
            Err(e) => panic!("open failed: {:?}", e),
        };
        assert!(run(&mut db, "create table t(i int); create sequence s; \
            create function g(x int) returns boolean language sql as $$ select nextval('s') > 0 $$; \
            create function pure(x int) returns int language sql as $$ select x + 1 $$; \
            create function outer_call() returns boolean language sql as $$ select g(1) $$; \
            create domain d as int check (nextval('s') > 0); \
            create view v as select 1::d as x; create view w as select i from t").is_ok());
        let effects = db.schema().effects();
        for safe in ["select i from t", "select pure(i) from t", "select * from w", "select 1::int"] {
            assert!(effects.read_safe(safe));
        }
        for unsafe_text in ["", " ", "select g(1)", "select outer_call()", "select 1::d", "select * from v",
            "lock t", "select i from t for share", "refresh materialized view w", "comment on table t is 'x'",
            "vacuum", "analyze t", "select 'unterminated"] {
            assert!(!effects.read_safe(unsafe_text));
        }
    }
}
