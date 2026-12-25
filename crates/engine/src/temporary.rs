//! The session lends its local storage to the single writer for a batch.
//! Detach before publishing a schema snapshot or allowing another session in.
use super::*;

#[derive(Default)]
pub struct Temporary {
    pub(super) data: store::Temporary,
    tables: BTreeMap<String,Table>,
    sequences: BTreeMap<String,sequence::Sequence>,
    /// Counter advances survive rollback. A transactional restart allocates
    /// another heap identity, so undo reattaches the old counter.
    pub(super) counters: BTreeMap<u32,sequence::Counter>,
    acls: BTreeMap<u32,grants::Acl>,
    space: Option<namespace::Namespace>,
    actions: BTreeMap<u32,sql::OnCommit>,
    /// ANALYZE results and counters of this session's temporary tables. They
    /// are not durable, replicated or visible to other sessions.
    pub(super) stats: statistics::Statistics,
    pub(super) stat_ids: u32,
    pub(super) counts: counters::Book,
    /// A stored definition was given the OID of a temporary relation.
    pub(super) referenced: std::cell::Cell<bool>,
    /// Open cursors, which travel with the session like temporary objects.
    pub(super) cursors: cursors::Cursors,
    /// The session's named prepared statements.
    pub(super) statements: prepared_list::PreparedList,
    /// Listened channels, pending notifications and advisory locks.
    pub(super) signals: signals::Signals,
    /// Open large object descriptors.
    pub(super) large: large_objects::Descriptors,
}

impl Temporary {
    /// Whether the session never created a temporary object.
    pub fn is_empty(&self) -> bool { self.space.is_none() }
    /// Whether the session's end may have permanent definitions to drop, so
    /// that it has to run `DISCARD TEMP`.
    pub fn referenced(&self) -> bool { self.referenced.get() }
    pub fn cursors(&self) -> cursors::Cursors { self.cursors.clone() }
    pub fn statements(&self) -> prepared_list::PreparedList { self.statements.clone() }
    pub fn signals(&self) -> signals::Signals { self.signals.clone() }
}

/// What a routine did to the temporary objects outside of the transaction.
/// The caller takes it over once it may change its own state.
pub(super) struct Returned {
    counters: BTreeMap<u32,sequence::Counter>,
    actions: BTreeMap<u32,sql::OnCommit>,
    stats: statistics::Statistics,
    stat_ids: u32,
    referenced: bool,
}

/// The first session-private allocation is always the namespace.
pub(super) const TEMP: u32 = u32::MAX;

impl Engine {
    pub(super) fn restore_counters(&mut self) {
        for seq in self.objects.sequences.values_mut().filter(|s|s.schema==TEMP) {
            seq.local = self.temporary.counters.get(&seq.heap).cloned();
        }
    }

    /// Start a called routine with the state of the temporary objects.
    pub(super) fn hand_over(&self, child: &mut Engine) {
        if !self.has_temporary() && self.returned.borrow().is_none() { return; }
        let (to,from) = (&mut child.temporary,&self.temporary);
        match self.returned.borrow().as_ref() {
            Some(r) => {
                to.counters = r.counters.clone();
                to.actions = r.actions.clone();
                to.stats = r.stats.clone();
                to.stat_ids = r.stat_ids;
            }
            None => {
                to.counters = from.counters.clone();
                to.actions = from.actions.clone();
                to.stats = from.stats.clone();
                to.stat_ids = from.stat_ids;
            }
        }
    }

    /// Keep what the routine that ran in `child` left behind.
    pub(super) fn take_back(&self, child: &Engine) {
        let (to,from) = (&self.returned,&child.temporary);
        let referenced = from.referenced.get();
        if !child.has_temporary() && !referenced { return; }
        *to.borrow_mut() = Some(Returned { counters: from.counters.clone(),actions: from.actions.clone(),
            stats: from.stats.clone(),stat_ids: from.stat_ids,referenced });
    }

    pub(super) fn absorb(&mut self) {
        let Some(r) = self.returned.get_mut().take() else { return; };
        self.temporary.counters = r.counters;
        self.temporary.actions = r.actions;
        self.temporary.stats = r.stats;
        self.temporary.stat_ids = r.stat_ids;
        if r.referenced { self.temporary.referenced.set(true); }
    }

    pub(super) fn mount(&mut self, local: &Temporary) {
        if let Some(space) = &local.space {
            self.spaces.insert(TEMP,space.clone());
            self.tables.extend(local.tables.clone());
            self.objects.sequences.extend(local.sequences.clone());
            self.objects.security.acls.extend(local.acls.clone());
        }
    }

    fn unmount(&mut self) {
        if self.spaces.remove(&TEMP).is_some() {
            for t in self.tables.values().filter(|t|t.schema==TEMP) { self.objects.security.acls.remove(&t.oid); }
            self.tables.retain(|_,t| t.schema != TEMP);
            for s in self.objects.sequences.values().filter(|s|s.schema==TEMP) { self.objects.security.acls.remove(&s.id); }
            self.objects.sequences.retain(|_,s|s.schema!=TEMP);
        }
    }

    pub fn attach(&mut self, local: &mut Temporary) {
        self.mount(local);
        self.temporary = std::mem::take(local);
        self.counters.put_local(std::mem::take(&mut self.temporary.counts));
        if let Some(tx) = self.batch.get_mut().as_mut() { tx.temp = std::mem::take(&mut self.temporary.data); }
    }

    pub fn detach(&mut self) -> Temporary {
        self.unmount();
        self.temporary.counts = self.counters.take_local();
        std::mem::take(&mut self.temporary)
    }

    pub(super) fn finish_temporary(&mut self, mut data: store::Temporary, commit: bool) -> Result<(),SqlError> {
        if !self.spaces.contains_key(&TEMP) && self.temporary.space.is_none() && !data.contains(TEMP) {
            return Ok(());
        }
        if commit {
            let mut drop = Vec::new();
            for t in self.tables.values().filter(|t| t.schema == TEMP) {
                match self.temporary.actions.get(&t.oid) {
                    Some(sql::OnCommit::Drop) => {
                        for i in &t.indexes { data.remove(i.oid)?; }
                        if let Some(a)=self.objects.security.acls.remove(&t.oid) { data.remove(a.id)?; }
                        data.remove(t.oid)?;
                        drop.push(t.key());
                    }
                    Some(sql::OnCommit::Delete) => {
                        data.clear(t.oid);
                        for i in &t.indexes { data.clear(i.oid); }
                    }
                    _ => {}
                }
            }
            for key in drop { self.tables.remove(&key); }
            data.commit();
            self.temporary.tables = self.tables.iter().filter(|(_,t)| t.schema == TEMP).map(|(k,t)| (k.clone(),t.clone())).collect();
            self.temporary.sequences = self.objects.sequences.iter().filter(|(_,s)|s.schema==TEMP).map(|(k,s)|(k.clone(),s.clone())).collect();
            self.temporary.acls = self.objects.security.acls.iter().filter(|(_,a)|data.contains(a.id))
                .map(|(&id,a)|(id,a.clone())).collect();
            self.temporary.space = self.spaces.get(&TEMP).cloned();
        } else {
            data.rollback(0)?;
            self.unmount();
            let saved = std::mem::take(&mut self.temporary);
            self.mount(&saved);
            self.temporary = saved;
        }
        self.temporary.counters.retain(|id,_|data.contains(*id));
        self.temporary.actions.retain(|id,_| data.contains(*id));
        // Statistics and counts of dropped or rolled-back temporary relations go with them.
        self.temporary.stats.retain(|id| data.contains(id));
        self.counters.retain_local(|id| data.contains(id));
        self.temporary.data = data;
        Ok(())
    }

    /// Whether the mounted session has a temporary namespace.
    pub fn has_temporary(&self) -> bool { self.spaces.contains_key(&TEMP) }

    /// `DISCARD`. There are no cached generic plans to drop, so `PLANS`
    /// has nothing to do. `ALL` also needs the session's prepared
    /// statements and portals gone, which the server does.
    pub(super) fn discard(&mut self,what: sql::Discard) -> Result<QueryResult,SqlError> {
        let tag = match what {
            sql::Discard::All => {
                self.standalone("DISCARD ALL")?;
                self.temporary.cursors.close_all();
                self.discard_signals()?;
                self.reset_authorization();
                self.settings.run("reset","all",None)?;
                self.discard_sequences()?;
                self.discard_temporary()?;
                "DISCARD ALL"
            }
            sql::Discard::Plans => "DISCARD PLANS",
            sql::Discard::Sequences => { self.discard_sequences()?; "DISCARD SEQUENCES" }
            sql::Discard::Temp => { self.discard_temporary()?; "DISCARD TEMP" }
        };
        Ok(QueryResult::command(tag.to_string()))
    }

    /// Drop every temporary relation, keeping the namespace. No ownership
    /// check applies: PostgreSQL drops them whatever the current role is.
    /// What depends on a temporary sequence goes with it, silently, as with
    /// CASCADE: a permanent column loses its default.
    fn discard_temporary(&mut self) -> Result<(),SqlError> {
        if !self.has_temporary() { return Ok(()); }
        self.invalidate();
        let gone = sequence::Gone { objects: self.tables.values().filter(|t| t.schema == TEMP).map(|t| t.oid).collect(),column: None };
        let ids: Vec<u32> = self.objects.sequences.values().filter(|s| s.schema == TEMP).map(|s| s.id).collect();
        let dependents = self.dependents_of(&ids,&gone)?;
        self.remove_dependents(dependents)?;
        let tables: Vec<Table> = self.tables.values().filter(|t| t.schema == TEMP).cloned().collect();
        for table in tables {
            self.tables.remove(&table.key());
            self.remove_acl(table.oid)?;
            self.drop_owned_sequences(&table.key(),None)?;
            self.remove_triggers(table.oid,None)?;
            let tx = self.batch.get_mut().as_mut().ok_or_else(no_transaction)?;
            let indexes: Vec<u32> = table.indexes.iter().map(|i| i.oid).collect();
            for &index in &indexes { tx.drop_relation(index)?; }
            tx.catalog_delete(table.oid)?;
            tx.drop_relation(table.oid)?;
            self.forget_statistics(table.oid,&indexes)?;
            self.forget_access_method(table.oid)?;
        }
        let sequences: Vec<sequence::Sequence> = self.objects.sequences.values().filter(|s| s.schema == TEMP).cloned().collect();
        for sequence in sequences { sequence.remove(self)?; }
        Ok(())
    }

    pub(super) fn temp_schema(&mut self, name: &QualifiedName) -> Result<u32,SqlError> {
        if let Some(s) = &name.schema {
            if s != "pg_temp" && self.space_id(s) != Some(TEMP) {
                return Err(SqlError::new("42P16","cannot create temporary relation in non-temporary schema".to_string()));
            }
        }
        self.require(self.sec().database,"database",&self.settings.database,"temp")?;
        if !self.spaces.contains_key(&TEMP) {
            let tx = self.batch.get_mut().as_mut().ok_or_else(no_transaction)?;
            let id = tx.temp.create()?;
            if id != TEMP { return Err(no_transaction()); }
            let space = namespace::Namespace { name: format!("pg_temp_{}",self.settings.pid),owner: self.settings.user.clone(),comment: String::new() };
            space.save(tx,id)?;
            self.spaces.insert(id,space);
        }
        Ok(TEMP)
    }

    /// CTAS shares the materialized view projection and population paths.
    /// Bind before publishing the name, so it cannot hide a source.
    pub(super) fn create_from(&mut self,s: &CreateTable,action: Option<sql::OnCommit>,cols:&[sql::Ident],
        q: Option<&Select>,data:bool) -> Result<QueryResult,SqlError> {
        let mut def = s.clone();
        let schema = if action.is_some() {
            def.name.schema = Some("pg_temp".to_string());
            self.temp_schema(&s.name)?
        } else { self.creation_schema(&s.name)? };
        let key = namespace::key(schema,&s.name.name);
        let exists = self.tables.contains_key(&key);
        let plan = match q { Some(q) => Some(self.plan(q,None,None)?),None => None };
        let mut result = self.create_table(&def)?;
        if exists { return Ok(result); }
        let mut t = self.tables.get(&key).cloned().ok_or_else(no_transaction)?;
        if let Some(a)=action { self.temporary.actions.insert(t.oid,a); }
        if let Some(plan) = plan {
            t.columns = views::columns(&plan,cols)?;
            for c in &t.columns { crate::system_columns::reserved(&c.name)?; self.type_usage(c.ty,c.domain)?; }
            t.save(self.batch.get_mut().as_mut().ok_or_else(no_transaction)?)?;
            if data { result.tag = format!("SELECT {}",self.populate(&t,&plan)?); }
            self.tables.insert(key,t);
        }
        Ok(result)
    }
}

impl Schema {
    pub fn describe_local(&mut self, stmt: &Statement, declared: &[u32], settings: &Settings, local: &Temporary)
        -> Result<Description,SqlError> {
        self.0.mount(local);
        let r = self.describe_in(stmt,declared,settings);
        self.0.unmount();
        r
    }
}
