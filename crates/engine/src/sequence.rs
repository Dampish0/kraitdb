//! DDL replaces a counter heap transactionally. nextval and setval move
//! the cluster-wide live counter (store::Sequencer) outside the user's
//! undo chain, from any write path, logging ahead as PostgreSQL does.
use super::*;
use sql::{IdentityChange, SequenceOptions};

#[derive(Default)]
pub(super) struct Session {
    current: BTreeMap<u32,i64>,
    /// A heap change (even back to an old heap on rollback) invalidates
    /// the unissued part of this session's reservation. The last field is
    /// the WAL position that covers the reservation.
    cached: BTreeMap<u32,(u32,i64,i64,u64)>,
    last: Option<u32>,
    /// The highest WAL position covering a value this batch handed out.
    /// A commit waits for synchronous standbys through it.
    covered: u64,
}

impl Engine {
    /// Forget `currval`, `lastval` and the unissued cached values. Like a
    /// counter advance, this is not undone by a rollback.
    pub(super) fn discard_sequences(&self) -> Result<(),SqlError> {
        let mut session = self.settings.counters.lock().map_err(|_| no_transaction())?;
        session.current.clear();
        session.cached.clear();
        session.last = None;
        Ok(())
    }
}

pub(super) type Counter = std::sync::Arc<std::sync::Mutex<(i64,bool)>>;

#[derive(Clone)]
pub(super) struct Sequence {
    pub local: Option<Counter>,
    pub name: String,
    pub schema: u32,
    pub id: u32,
    pub heap: u32,
    pub width: i32,
    pub start: i64,
    pub min: i64,
    pub max: i64,
    pub step: i64,
    pub cycle: bool,
    pub cache: i64,
    pub owner: Option<(String,String)>,
}

/// Whether a written column is a `serial` one, whose default is its own sequence.
pub(super) fn serial(c: &sql::ColumnDef) -> bool {
    matches!(c.type_name.name.as_str(),"serial" | "serial4" | "bigserial" | "serial8" | "smallserial" | "serial2")
}

fn invalid() -> SqlError { SqlError::new("XX001", "invalid sequence".to_string()) }
fn option(message: String) -> SqlError { SqlError::new("22023",message) }

fn limits(width: i32) -> (i64,i64) {
    match width {
        2 => (i16::MIN as i64,i16::MAX as i64),
        4 => (i32::MIN as i64,i32::MAX as i64),
        _ => (i64::MIN,i64::MAX),
    }
}

impl Sequence {
    pub fn key(&self) -> String { namespace::key(self.schema,&self.name) }

    pub fn decode(id: u32, version: u8, bytes: &[u8]) -> Result<Self,SqlError> {
        use Value::*;
        let (schema,data) = match (version,bytes) {
            (1,_) => (2200,bytes),
            (2,[a,b,c,d,rest @ ..]) => (u32::from_le_bytes([*a,*b,*c,*d]),rest),
            _ => return Err(invalid()),
        };
        let row = store::decode_row(data)?;
        let [Text(name),Int8(heap),Int4(width),Int8(start),Int8(min),Int8(max),Int8(step),Bool(cycle),
            Int8(cache),Text(table),Text(col)] = row.as_slice() else { return Err(invalid()); };
        if !matches!(*width,2|4|8) || min >= max || start < min || start > max || *step == 0 || *cache < 1 {
            return Err(invalid());
        }
        let owner = if table.is_empty() { None } else { Some((table.clone(),col.clone())) };
        Ok(Self { local:None,schema,id, name:name.clone(), heap:u32::try_from(*heap).map_err(|_| invalid())?, width:*width,
            step:*step, start:*start, min:*min, max:*max, cycle:*cycle, cache:*cache, owner })
    }

    pub fn state(&self, tx: &Txn) -> Result<(i64,bool),SqlError> {
        let c = self.live(tx)?;
        Ok((c.value,c.called))
    }

    /// The live counter, including PostgreSQL's log_cnt.
    pub fn live(&self, tx: &Txn) -> Result<store::Counter,SqlError> {
        if let Some(counter) = &self.local {
            let (value,called) = *counter.lock().map_err(|_|invalid())?;
            return Ok(store::Counter { value, called, log: 0 });
        }
        Ok(tx.sequence_read(self.heap)?.0)
    }

    pub(super) fn save(&self, db: &mut Engine) -> Result<(),SqlError> {
        use Value::*;
        let (table,col) = self.owner.clone().unwrap_or_default();
        let mut bytes = vec![244,2];
        bytes.extend_from_slice(&self.schema.to_le_bytes());
        bytes.extend(store::encode_row(&[Text(self.name.clone()),Int8(self.heap as i64),Int4(self.width),
            Int8(self.start),Int8(self.min),Int8(self.max),Int8(self.step),Bool(self.cycle),Int8(self.cache),Text(table),Text(col)])?);
        let tx = db.batch.get_mut().as_mut().ok_or_else(no_transaction)?;
        crate::definition::claim(tx,self.schema,&self.name)?;
        tx.catalog_put(self.id,&bytes)?;
        db.objects.sequences.insert(self.key(),self.clone());
        Ok(())
    }

    pub fn remove(&self, db: &mut Engine) -> Result<(),SqlError> {
        let tx = db.batch.get_mut().as_mut().ok_or_else(no_transaction)?;
        tx.catalog_delete(self.id)?;
        tx.drop_relation(self.heap)?;
        db.objects.sequences.remove(&self.key());
        db.remove_acl(self.id)?;
        Ok(())
    }

    fn configure(&mut self, o: &SequenceOptions, create: bool) -> Result<(),SqlError> {
        let old = limits(self.width);
        self.width = match o.ty.as_deref() {
            Some("int" | "integer" | "int4") => 4,
            Some("smallint" | "int2") => 2,
            Some("bigint" | "int8") => 8,
            Some(_) => return Err(option("sequence type must be smallint, integer, or bigint".to_string())),
            None => self.width,
        };
        let (lo,hi) = limits(self.width);
        self.step = o.increment.unwrap_or(self.step);
        self.cycle = o.cycle.unwrap_or(self.cycle);
        self.cache = o.cache.unwrap_or(self.cache);
        if self.step == 0 { return Err(option("INCREMENT must not be zero".to_string())); }
        if self.cache < 1 { return Err(option(format!("CACHE ({}) must be greater than zero",self.cache))); }
        if create || self.min == old.0 && o.ty.is_some() { self.min = if self.step > 0 { 1 } else { lo }; }
        if create || self.max == old.1 && o.ty.is_some() { self.max = if self.step > 0 { hi } else { -1 }; }
        if let Some(min) = o.min { self.min = min.unwrap_or(if self.step > 0 { 1 } else { lo }); }
        if let Some(max) = o.max { self.max = max.unwrap_or(if self.step > 0 { hi } else { -1 }); }
        if self.min < lo || self.max > hi { return Err(option("sequence bounds out of range".to_string())); }
        if self.min >= self.max {
            return Err(option(format!("MINVALUE ({}) must be less than MAXVALUE ({})",self.min,self.max)));
        }
        if create { self.start = if self.step > 0 { self.min } else { self.max }; }
        self.start = o.start.unwrap_or(self.start);
        self.check("START",self.start)
    }

    fn check(&self, what: &str, n: i64) -> Result<(),SqlError> {
        if n < self.min { return Err(option(format!("{} value ({}) cannot be less than MINVALUE ({})",what,n,self.min))); }
        if n > self.max { return Err(option(format!("{} value ({}) cannot be greater than MAXVALUE ({})",what,n,self.max))); }
        Ok(())
    }

    /// Apply one change to the counter. Temporary counters are session
    /// memory and never logged. Returns the covering WAL position.
    fn change(&self, tx: &Txn, f: &mut dyn FnMut(store::Counter) -> Result<store::SequenceChange,SqlError>) -> Result<u64,SqlError> {
        if let Some(counter) = &self.local {
            let mut cell = counter.lock().map_err(|_|invalid())?;
            let (next,_) = f(store::Counter { value: cell.0, called: cell.1, log: i64::MAX })?;
            *cell = (next.value,next.called);
            return Ok(0);
        }
        tx.sequence_change(self.heap,f)
    }

    fn steps(&self) -> store::Steps {
        store::Steps { min: self.min, max: self.max, step: self.step, cycle: self.cycle, cache: self.cache }
    }

    fn reserve(&self, tx: &Txn, session: &mut Session) -> Result<i64,SqlError> {
        if let Some((heap,prev,left,lsn)) = session.cached.get_mut(&self.id) {
            if *heap == self.heap && *left > 0 {
                *prev = prev.checked_add(self.step).ok_or_else(invalid)?;
                *left = left.checked_sub(1).ok_or_else(invalid)?;
                session.covered = session.covered.max(*lsn);
                return Ok(*prev);
            }
        }
        session.cached.remove(&self.id);
        let mut range = None;
        let lsn = self.change(tx,&mut |c| {
            let (values,change) = self.steps().allocate(&self.name,c)?;
            range = Some(values);
            Ok(change)
        })?;
        let (first,last) = range.ok_or_else(invalid)?;
        session.covered = session.covered.max(lsn);
        let distance = (last as i128).checked_sub(first as i128).ok_or_else(invalid)?;
        let left = distance.checked_div(self.step as i128).ok_or_else(invalid)?;
        if left > 0 {
            session.cached.insert(self.id,(self.heap,first,i64::try_from(left).map_err(|_| invalid())?,lsn));
        }
        Ok(first)
    }

}

impl Engine {
    /// The WAL position covering every counter value this batch handed
    /// out, cached ones included (their record may come from an earlier
    /// batch that no standby has acknowledged yet). Zero when none, or
    /// when the session state is poisoned (its counter calls fail too).
    pub fn take_sequence_lsn(&self) -> u64 {
        self.settings.counters.lock().map_or(0,|mut session| std::mem::take(&mut session.covered))
    }

    /// nextval accepts USAGE or UPDATE. Reading a session value accepts
    /// USAGE or SELECT. Changing a counter directly requires UPDATE.
    fn counter_right(&self, seq:&Sequence, op:&str) -> Result<(),SqlError> {
        let right = if matches!(op,"currval"|"lastval") { "select" } else { "update" };
        if op!="setval" && self.allowed(self.uid(),seq.id,"sequence","usage","",false) { return Ok(()); }
        self.require(seq.id,"sequence",&seq.name,right)
    }

    pub(super) fn counter(&self, op: &str, values: &[Value], pos: usize) -> Result<Value,SqlError> {
        use Value::*;
        if values.iter().any(Value::is_null) { return Ok(Null); }
        // An identity default is internal to the target column. Direct SQL
        // calls and ordinary serial defaults still need sequence privileges.
        let identity = op=="#identity";
        let op = if identity { "nextval" } else { op };
        if matches!(op,"nextval" | "setval") { self.check_write(&format!("{}()",op))?; }
        let mut session = self.settings.counters.lock().map_err(|_| no_transaction())?;
        if op == "lastval" {
            let last = session.last.filter(|id| self.objects.sequences.values().any(|s| s.id == *id));
            if let Some(seq)=self.objects.sequences.values().find(|s|Some(s.id)==last) {
                self.counter_right(seq,op)?;
            }
            return last.and_then(|id| session.current.get(&id)).copied().map(Int8)
                .ok_or_else(|| SqlError::new("55000","lastval is not yet defined in this session".to_string()));
        }
        let raw = match values.first() {
            Some(Text(s)) => s.clone(),
            Some(Int8(id)) => id.to_string(),
            _ => return Err(invalid()),
        };
        let oid = self.reg_oid("regclass",&raw).ok_or_else(||
            SqlError::at("42P01",format!("relation \"{}\" does not exist",raw),pos))?;
        if let ("pg_get_serial_sequence",Some(Text(col))) = (op,values.get(1)) {
            let table = self.trigger_table(oid)?;
            table.required_column(col)?;
            return Ok(self.owned_sequences(&table.key(),Some(col)).first().map_or(Null, |s|
                Text(format!("{}.{}",system::quote(self.space_name(s.schema)),system::quote(&s.name)))));
        }
        let seq = self.objects.sequences.values().find(|s| s.id == oid).ok_or_else(||
            SqlError::new("42809",format!("\"{}\" is not a sequence",raw)))?;
        if !identity { self.counter_right(seq,op)?; }
        let name = &seq.name;
        if op == "currval" {
            return session.current.get(&seq.id).copied().map(Int8).ok_or_else(|| SqlError::new("55000",
                format!("currval of sequence \"{}\" is not yet defined in this session",name)));
        }
        let tx = self.tx()?;
        let (next,called) = if op == "setval" {
            let Some(Int8(n)) = values.get(1) else { return Err(invalid()); };
            if *n < seq.min || *n > seq.max {
                return Err(SqlError::new("22003",format!("setval: value {} is out of bounds for sequence \"{}\" ({}..{})",
                    n,name,seq.min,seq.max)));
            }
            let called = !matches!(values.get(2),Some(Bool(false)));
            let lsn = seq.change(&tx,&mut |_| Ok((store::Counter { value: *n, called, log: 0 },Some((*n,called)))))?;
            session.covered = session.covered.max(lsn);
            session.cached.remove(&seq.id);
            (*n,called)
        } else {
            (seq.reserve(&tx,&mut session)?,true)
        };
        if called { session.current.insert(seq.id,next); }
        if op == "nextval" { session.last = Some(seq.id); }
        Ok(Int8(next))
    }

    pub(super) fn sequence(&mut self, name: &QualifiedName, alter: bool, missing: bool, o: &SequenceOptions)
        -> Result<QueryResult,SqlError> {
        let schema = if alter { self.resolve_schema(name) } else if o.temporary { self.temp_schema(name)? } else { self.creation_schema(name)? };
        let key = &name.name;
        let result = QueryResult::command(if alter { "ALTER SEQUENCE" } else { "CREATE SEQUENCE" }.to_string());
        let mut seq = if alter {
            match self.objects.sequences.get(&namespace::key(schema,key)) {
                Some(s) => s.clone(),
                None if missing => return Ok(result.with_notice("NOTICE",SqlError::new("00000",
                    format!("relation \"{}\" does not exist, skipping",key)))),
                None => {
                    self.known_schema(name)?;
                    return Err(SqlError::new("42P01",format!("relation \"{}\" does not exist",key)));
                }
            }
        } else {
            if self.relation_exists(schema,key) {
                if missing { return Ok(result.with_notice("NOTICE",SqlError::new("42P07",format!("relation \"{}\" already exists, skipping",key)))); }
                return Err(SqlError::new("42P07",format!("relation \"{}\" already exists",key)));
            }
            let tx = self.batch.get_mut().as_mut().ok_or_else(no_transaction)?;
            let id = if schema==temporary::TEMP { tx.temp.create_sequence()? } else { tx.catalog_oid()? };
            Sequence { local:None,schema,id, heap:0, name:key.clone(), width:8, start:1, min:1, max:i64::MAX, step:1, cycle:false, cache:1, owner:None }
        };
        if alter { self.require_owner(seq.id,"sequence",key)?; }
        seq.configure(o,!alter)?;
        if let Some(owner) = &o.owner {
            seq.owner = match owner {
                None => None,
                Some((table,col)) => {
                    let t = self.ddl_table(table)?;
                    t.required_column(col)?;
                    let who=if alter { self.owner_id(seq.id) } else { self.uid() };
                    if who!=self.owner_id(t.oid) { return Err(option("sequence must have same owner as table it is linked to".to_string())); }
                    if schema != t.schema { return Err(option("sequence must be in same schema as table it is linked to".to_string())); }
                    Some((t.key(),col.clone()))
                }
            };
        }
        let tx = self.batch.get_mut().as_mut().ok_or_else(no_transaction)?;
        // An ALTER that changes allocation parameters also invalidates
        // cached ranges in other sessions through the heap generation.
        let rewrite = o.restart.is_some() || o.increment.is_some() || o.min.is_some() || o.max.is_some()
            || o.start.is_some() || o.cache.is_some() || o.cycle.is_some() || o.ty.is_some();
        if !alter || rewrite {
            let (n,called) = if alter && o.restart.is_none() { seq.state(tx)? }
                else { (o.restart.flatten().unwrap_or(seq.start),false) };
            seq.check("RESTART",n)?;
            if alter { tx.drop_relation(seq.heap)?; }
            if schema==temporary::TEMP {
                seq.heap = tx.temp.create()?;
                let counter = std::sync::Arc::new(std::sync::Mutex::new((n,called)));
                self.temporary.counters.insert(seq.heap,counter.clone());
                seq.local = Some(counter);
            } else {
                seq.heap = tx.create_relation()?;
                tx.insert(seq.heap,&[Value::Int8(n),Value::Bool(called)])?;
            }
        } else {
            seq.check("RESTART",seq.state(tx)?.0)?;
        }
        seq.save(self)?;
        if !alter { self.initial_acl(seq.id,"sequence",schema,self.uid())?; }
        Ok(result)
    }

    /// `ALTER SEQUENCE .. {RENAME TO | SET SCHEMA | OWNER TO | SET LOGGED}`.
    pub(super) fn alter_sequence(&mut self, name: &QualifiedName, change: &sql::SequenceChange, missing: bool)
        -> Result<QueryResult,SqlError> {
        let done = QueryResult::command("ALTER SEQUENCE".to_string());
        let schema = self.resolve_schema(name);
        let Some(seq) = self.objects.sequences.get(&namespace::key(schema,&name.name)).cloned() else {
            if self.relation_exists(schema,&name.name) {
                return Err(SqlError::new("42809",format!("\"{}\" is not a sequence",name.name)));
            }
            if missing {
                return Ok(done.with_notice("NOTICE",SqlError::new("00000",
                    format!("relation \"{}\" does not exist, skipping",name.name))));
            }
            self.known_schema(name)?;
            return Err(SqlError::new("42P01",format!("relation \"{}\" does not exist",name.name)));
        };
        match change {
            sql::SequenceChange::Alter(action) => { self.alter_sequence_relation(seq,action)?; }
            sql::SequenceChange::Owner(role) => self.change_owner(seq.id,"sequence",&seq.name,role,seq.schema)?,
        }
        Ok(done)
    }

    /// The few things `ALTER TABLE` does to a sequence. Its defaults and
    /// its owning column hold it by number, so a new name reaches them.
    pub(super) fn alter_sequence_relation(&mut self, mut seq: Sequence, action: &sql::Alter) -> Result<QueryResult,SqlError> {
        use sql::Alter;
        let done = QueryResult::command("ALTER TABLE".to_string());
        self.require_owner(seq.id,"sequence",&seq.name)?;
        let what = match action {
            Alter::RenameRelation(new) => {
                if self.relation_exists(seq.schema,&new.name) {
                    return Err(SqlError::new("42P07",format!("relation \"{}\" already exists",new.name)));
                }
                self.objects.sequences.remove(&seq.key());
                seq.name = new.name.clone();
                seq.save(self)?;
                return Ok(done);
            }
            Alter::SetSchema(dest) => {
                let id = self.required_schema(dest)?;
                namespace::allow(id)?;
                if (seq.schema == temporary::TEMP) != (id == temporary::TEMP) {
                    return Err(SqlError::new("0A000","cannot move objects into or out of temporary schemas".to_string()));
                }
                self.require(id,"schema",dest,"create")?;
                if let Some((table,_)) = &seq.owner {
                    let table = self.tables.get(table).map(|t| t.name.clone()).unwrap_or_default();
                    return Err(SqlError::new("0A000","cannot move an owned sequence into another schema".to_string())
                        .with_detail(format!("Sequence \"{}\" is linked to table \"{}\".",seq.name,table)));
                }
                if seq.schema == id { return Ok(done); }
                if self.relation_exists(id,&seq.name) {
                    return Err(SqlError::new("42P07",format!("relation \"{}\" already exists in schema \"{}\"",seq.name,dest)));
                }
                self.objects.sequences.remove(&seq.key());
                seq.schema = id;
                seq.save(self)?;
                return Ok(done);
            }
            Alter::Persistence(false) => return Ok(done),
            Alter::Persistence(true) => return Err(SqlError::new("0A000","unlogged sequences are not supported".to_string())),
            Alter::Rename(..) => {
                return Err(SqlError::new("42809",format!("cannot rename columns of relation \"{}\"",seq.name))
                    .with_detail("This operation is not supported for sequences.".to_string()));
            }
            Alter::Add(_) | Alter::AddMissing(_) => "ADD COLUMN",
            Alter::Drop(..) | Alter::DropExisting(..) => "DROP COLUMN",
            Alter::Set(_) => "SET",
            Alter::Reset(_) => "RESET",
            Alter::Default(_,Some(_)) => "ALTER COLUMN ... SET DEFAULT",
            Alter::Default(_,None) => "ALTER COLUMN ... DROP DEFAULT",
            Alter::ColumnType(..) => "ALTER COLUMN ... SET DATA TYPE",
            Alter::NotNull(_,true) => "ALTER COLUMN ... SET NOT NULL",
            Alter::NotNull(_,false) => "ALTER COLUMN ... DROP NOT NULL",
            Alter::PrimaryKey { .. } | Alter::Unique { .. } | Alter::Constraint(..) | Alter::UsingIndex { .. } => "ADD CONSTRAINT",
            Alter::DropConstraint(..) => "DROP CONSTRAINT",
            Alter::Cluster(Some(_)) => "CLUSTER ON",
            Alter::Cluster(None) => "SET WITHOUT CLUSTER",
            Alter::Replica(_) => "REPLICA IDENTITY",
            Alter::Attach(..) => "ATTACH PARTITION",
            Alter::Inherit(_) => "INHERIT",
            Alter::NoInherit(_) => "NO INHERIT",
            _ => return Err(SqlError::new("42809",format!("\"{}\" is not a table",seq.name))),
        };
        Err(SqlError::new("42809",format!("ALTER action {} cannot be performed on relation \"{}\"",what,seq.name))
            .with_detail("This operation is not supported for sequences.".to_string()))
    }

    /// `DROP SEQUENCE`. Every name is resolved before anything is dropped, so
    /// that the dependents of all of them restrict or cascade together.
    pub(super) fn drop_sequence(&mut self, s: &DropTable) -> Result<QueryResult,SqlError> {
        let mut result = QueryResult::command("DROP SEQUENCE".to_string());
        let mut seqs: Vec<Sequence> = Vec::new();
        let mut named = 0usize;
        for name in &s.names {
            if let Some(seq) = self.objects.sequences.get(&namespace::key(self.resolve_schema(name),&name.name)).cloned() {
                self.require_owner(seq.id,"sequence",&seq.name)?;
                self.guard_identity(&seq)?;
                named = named.saturating_add(1);
                if !seqs.iter().any(|x| x.id == seq.id) { seqs.push(seq); }
            } else if s.if_exists {
                result = result.with_notice("NOTICE",self.schema_skipped(name).unwrap_or_else(||
                    SqlError::new("00000",format!("sequence \"{}\" does not exist, skipping",name.name))));
            } else { self.known_schema(name)?; return Err(SqlError::new("42P01",format!("sequence \"{}\" does not exist",name.name))); }
        }
        let root = match seqs.first() {
            Some(seq) if named == 1 => Some(format!("sequence {}",self.reg_name(2205,seq.id))),
            _ => None,
        };
        let mut found = views::Cascade::default();
        let ids: Vec<u32> = seqs.iter().map(|x| x.id).collect();
        self.drop_dependents(&ids,&Gone::default(),s.cascade,&mut found)?;
        found.finish(s.cascade,root.as_deref(),&mut result)?;
        for seq in seqs { seq.remove(self)?; }
        Ok(result)
    }

    /// An identity column's sequence only goes with the column or its identity.
    fn guard_identity(&self, seq: &Sequence) -> Result<(),SqlError> {
        let Some((table,col)) = &seq.owner else { return Ok(()); };
        let t = self.tables.get(table).ok_or_else(invalid)?;
        if t.columns.get(t.required_column(col)?).ok_or_else(invalid)?.identity.is_none() { return Ok(()); }
        let column = format!("column {} of table {}",col,self.reg_name(2205,t.oid));
        let mut e = SqlError::new("2BP01",format!("cannot drop sequence {} because {} requires it",self.reg_name(2205,seq.id),column));
        e.hint = Some(format!("You can drop {} instead.",column));
        Err(e)
    }

    /// Every stored object that uses a sequence, function or type accepted by
    /// `wanted`, except those in `gone`. There is no dependency record: the
    /// stored expressions hold the pinned OIDs. `on` names what was asked for, for the detail.
    fn dependents_on(&self, wanted: &dyn Fn(u32) -> bool, on: &str, gone: &Gone) -> Result<Vec<Found>,SqlError> {
        let mut found: Vec<((u32,usize),Found)> = Vec::new();
        let mut add = |at: u32, what: Dependent, label: String, on: &str| {
            found.push(((at,found.len()),Found { what,label,on: on.to_string() }));
        };
        let names = |e: &sql::Expr| -> Result<bool,SqlError> {
            let mut hit = false;
            pinned_arguments(&mut e.clone(),|kind,raw,_| {
                if kind == "regclass" && raw.parse::<u32>().ok().map_or(false,wanted) { hit = true; }
                Ok(())
            })?;
            Ok(hit || literals::uses(e).into_iter().any(|(f,op)| wanted(if op == 0 { f } else { op }))
                || stored_types::cast_types(e).into_iter().any(wanted))
        };
        let operators = self.operators_wanted(wanted);
        let typed = |ty: &Type| matches!(ty.element().unwrap_or(*ty),Type::Named(id) if wanted(id));
        // Whether a declared type uses one, and if so as an array of it.
        let uses = |ty: &Type,domain: u32| {
            if domain != 0 && wanted(domain) || domain == 0 && typed(ty) { Some(ty.element().is_some()) } else { None }
        };
        // An array type's dependents are reported first, as its own.
        let of = |array: bool| if array { format!("{}[]",on) } else { on.to_string() };
        for t in self.tables.values() {
            if gone.objects.contains(&t.oid) { continue; }
            let table = self.reg_name(2205,t.oid);
            let mut keyed = false;
            for (e,_) in t.part.key.iter().flat_map(|k| &k.parts).filter_map(|p| p.expr.as_ref()) { keyed |= names(e)?; }
            if keyed { add(t.oid,Dependent::Partitioned { table: t.oid },format!("table {}",table),on); }
            let mut reads = false;
            for c in &t.columns {
                if gone.column.as_ref().map_or(false,|(oid,name)| *oid == t.oid && *name == c.name) { continue; }
                let column = |add: &mut dyn FnMut(u32,Dependent,String,&str)| {
                    let label = format!("column {} of table {}",c.name,table);
                    add(t.oid,Dependent::Column { table: t.oid,column: c.name.clone() },label.clone(),on);
                    let mut relations = Vec::new();
                    for (oid,label,parent) in self.view_dependents(t.oid,label,Some(&c.name)) {
                        relations.push((oid,label.clone()));
                        add(t.oid,Dependent::View { oid },label,&parent);
                    }
                    for (id,label,parent) in self.policy_dependents(&relations) { add(t.oid,Dependent::Policy { id },label,&parent); }
                };
                if uses(&c.ty,c.domain).is_some() {
                    if t.view.is_none() { column(&mut add); } else { reads = true; }
                    continue;
                }
                if let Some(e) = &c.generated {
                    if names(e)? { column(&mut add); continue; }
                }
                if let Some(e) = &c.default {
                    if names(e)? {
                        add(t.oid,Dependent::Default { table: t.oid,column: c.name.clone() },
                            format!("default value for column {} of table {}",c.name,table),on);
                    }
                }
            }
            for x in &t.indexes {
                let mut hit = false;
                for (e,_) in x.extra.expressions.values().chain(&x.extra.predicate) { hit |= names(e)?; }
                if hit {
                    add(x.oid,Dependent::Index { table: t.oid,oid: x.oid },format!("index {}",self.reg_name(2205,x.oid)),on);
                }
            }
            for r in &t.rules {
                if let constraints::Test::Check(e) = &r.test {
                    if names(e)? {
                        add(r.oid,Dependent::Check { table: t.oid,rule: r.name.clone() },
                            format!("constraint {} on table {}",r.name,table),on);
                    }
                }
            }
            if reads || t.view.as_ref().map_or(false,|v| {
                let facts = if operators { self.view_reads(t.oid,v) } else { None };
                self.bound_uses(&v.calls,facts.as_ref(),wanted)
            }) {
                let label = format!("{} {}",t.kind(),table);
                add(t.oid,Dependent::View { oid: t.oid },label.clone(),on);
                let mut relations = vec![(t.oid,label.clone())];
                for (oid,label,parent) in self.view_dependents(t.oid,label,None) {
                    relations.push((oid,label.clone()));
                    add(t.oid,Dependent::View { oid },label,&parent);
                }
                for (id,label,parent) in self.policy_dependents(&relations) { add(t.oid,Dependent::Policy { id },label,&parent); }
            }
        }
        for (key,s) in &self.objects.extended {
            if gone.objects.contains(&s.table) { continue; }
            let mut hit = false;
            for source in s.expressions() { hit |= names(&policies::stored_expression(source)?)?; }
            if hit {
                let shown = self.path_ids(true).contains(&s.schema);
                let name = if shown { system::quote(&s.name) } else { self.statistics_label(s) };
                add(s.oid,Dependent::Statistics { key: key.clone() },format!("statistics object {}",name),on);
            }
        }
        for (&id,p) in &self.sec().policies {
            let Some(t) = self.tables.of(p.table) else { continue; };
            if gone.objects.contains(&t.oid) { continue; }
            let mut hit = false;
            for c in p.clauses() {
                if c.is_empty() { continue; }
                hit |= names(&policies::stored_expression(&c.src)?)?;
                hit |= if operators { self.clause_uses(t,c,wanted) } else { c.calls.iter().any(|&id| wanted(id)) };
            }
            if hit {
                add(id,Dependent::Policy { id },format!("policy {} on table {}",p.name,self.reg_name(2205,t.oid)),on);
            }
        }
        for (&id,ty) in &self.objects.types {
            if gone.objects.contains(&id) { continue; }
            let d = match &ty.kind {
                named::Data::Domain(d) => d,
                named::Data::Composite(fields) => {
                    for ((name,ty_),domain) in fields.iter().zip(&ty.domains) {
                        let Some(array) = uses(ty_,*domain) else { continue; };
                        add(if array { 0 } else { id },Dependent::Attribute { id,name: name.clone() },
                            format!("column {} of composite type {}",name,self.reg_name(2206,id)),&of(array));
                    }
                    continue;
                }
                named::Data::Enum(_) | named::Data::Multirange(_) => continue,
                named::Data::Range(r) => {
                    if let Some(array) = uses(&r.subtype,r.domain) {
                        add(if array { 0 } else { id },Dependent::Type { id },format!("type {}",self.reg_name(2206,id)),&of(array));
                    }
                    continue;
                }
            };
            let by_operator = operators && self.domain_uses(d,wanted);
            let mut by_default = if d.parent == 0 { typed(&d.ty) } else { wanted(d.parent) };
            if let Some(e) = &d.default { by_default |= names(e)?; }
            if by_default {
                let domain = format!("type {}",self.reg_name(2206,id));
                add(id,Dependent::Type { id },domain.clone(),on);
                for t in self.tables.values() {
                    if gone.objects.contains(&t.oid) || t.view.is_some() { continue; }
                    for c in t.columns.iter().filter(|c| c.domain == id) {
                        add(id,Dependent::Column { table: t.oid,column: c.name.clone() },
                            format!("column {} of table {}",c.name,self.reg_name(2205,t.oid)),&domain);
                    }
                }
                continue;
            }
            for (rule,e) in &d.checks {
                if names(e)? || by_operator && self.domain_uses(&named::Domain { default: None,checks: [(rule.clone(),e.clone())].into(),..d.clone() },wanted) {
                    add(id,Dependent::DomainCheck { id,rule: rule.clone() },format!("constraint {}",rule),on);
                }
            }
        }
        for (&id,f) in &self.objects.functions {
            if gone.objects.contains(&id) { continue; }
            let declared: Vec<bool> = f.args.iter().map(|a| uses(&a.ty,a.declared.domain))
                .chain(f.outputs.iter().zip(&f.results).map(|((_,ty),d)| uses(ty,d.domain))).flatten().collect();
            let array = !declared.is_empty() && declared.iter().all(|&a| a);
            if !declared.is_empty()
                || self.objects.aggregates.get(&id).map_or(false,|a| a.support.iter().any(|&x| wanted(x)))
                || f.args.iter().map(|a| &a.bindings).chain(&f.body_bindings).any(|b| b.iter().any(|&x| wanted(x))) {
                add(if array { 0 } else { id },Dependent::Function { id },self.routine_label(id),&of(array));
            }
        }
        for (&id,o) in &self.objects.operators {
            if gone.objects.contains(&id) { continue; }
            let typed = o.def.left.iter().chain(o.def.right.iter()).any(|a| uses(&a.ty,a.declared.domain).is_some());
            if typed || wanted(o.function) {
                add(id,Dependent::Operator { id },self.operator_label(id),on);
            }
        }
        for (&id,c) in &self.objects.casts {
            if gone.objects.contains(&id) { continue; }
            let typed = [&c.def.source,&c.def.target].into_iter().any(|a| uses(&a.ty,a.declared.domain).is_some());
            if typed || c.function != 0 && wanted(c.function) {
                add(id,Dependent::Cast { id },self.cast_name(id),on);
            }
        }
        for (&id,(t,_)) in &self.objects.triggers {
            if gone.objects.contains(&t.table_oid) || !wanted(t.function_oid) && !t.bindings.iter().any(|&x| wanted(x))
                && !(operators && self.tables.of(t.table_oid).map_or(false,|on| self.condition_uses(t,on,wanted))) { continue; }
            add(id,Dependent::Trigger { table: t.table_oid,name: t.name.clone() },
                format!("trigger {} on table {}",t.name,self.reg_name(2205,t.table_oid)),on);
        }
        for (&id,rule) in &self.objects.rules.list {
            if gone.objects.contains(&rule.rel) || !(self.rule_casts(rule,wanted) || operators && self.rule_uses(rule,wanted)) { continue; }
            let Ok(t) = self.rule_table(rule.rel) else { continue; };
            add(id,Dependent::Rule { id },format!("rule {} on {} {}",rule.name,t.kind(),self.reg_name(2205,t.oid)),on);
        }
        for (name,t) in &self.objects.events {
            if wanted(t.function) {
                add(t.oid,Dependent::EventTrigger { name: name.clone() },format!("event trigger {}",name),on);
            }
        }
        found.sort_by_key(|(at,_)| *at);
        Ok(found.into_iter().map(|(_,f)| f).collect())
    }

    /// The dependents of several sequences, functions or types in PostgreSQL's
    /// report order: an object belongs to the first one named that it uses, and
    /// the last one's objects are reported first, each group in creation order.
    /// What depends on a dependent function or type follows it.
    pub(super) fn dependents_of(&self, ids: &[u32], gone: &Gone) -> Result<Vec<Found>,SqlError> {
        let mut groups: Vec<Vec<Found>> = Vec::new();
        for &root in ids {
            let mut group: Vec<Found> = Vec::new();
            let mut pending = vec![(root,0usize)];
            while let Some((id,at)) = pending.pop() {
                self.check_cancel()?;
                let on = if self.objects.functions.contains_key(&id) { self.routine_label(id) }
                    else if self.objects.operators.contains_key(&id) { self.operator_label(id) }
                    else if self.objects.types.contains_key(&id) || self.tables.values().any(|t| t.oid == id) {
                        format!("type {}",self.reg_name(2206,id))
                    }
                    else { format!("sequence {}",self.reg_name(2205,id)) };
                let mut next = at;
                for f in self.dependents_on(&|other| other == id,&on,gone)? {
                    let known = matches!(f.what,Dependent::Function { id } | Dependent::Type { id } if ids.contains(&id));
                    if known || group.iter().chain(groups.iter().flatten()).any(|x| x.what == f.what) { continue; }
                    group.insert(next.min(group.len()),f);
                    next = next.saturating_add(1);
                }
                // Later ones first, so that the positions of the others hold.
                for (i,f) in group.iter().enumerate().take(next).skip(at) {
                    if let Dependent::Function { id } | Dependent::Type { id } | Dependent::Operator { id } = f.what {
                        pending.push((id,i.saturating_add(1)));
                    }
                    // What uses a range type's multirange goes with it.
                    if let Dependent::Type { id } = f.what {
                        if matches!(self.objects.types.get(&id).map(|t| &t.kind),Some(named::Data::Range(_))) {
                            pending.push((ranges_user::multi_oid(id),i.saturating_add(1)));
                        }
                    }
                }
            }
            groups.push(group);
        }
        Ok(groups.into_iter().rev().flatten().collect())
    }

    /// The routines and types that use a relation's row type, which goes
    /// with the relation.
    pub(super) fn row_type_dependents(&mut self, table: &Table, cascade: bool, gone: &Gone,
                                      out: &mut views::Cascade) -> Result<(),SqlError> {
        // The relation is out of the catalog by now; its type's name isn't.
        self.tables.insert(table.key(),table.clone());
        let found = self.dependents_of(&[table.oid],gone);
        self.tables.remove(&table.key());
        let mut found = found?;
        // Views are reported with the foreign keys, by `dependents`.
        found.retain(|f| !matches!(f.what,Dependent::View { .. }));
        for f in &found { out.add(f.label.clone(),&f.on); }
        if cascade { self.remove_dependents(found)?; }
        Ok(())
    }

    /// Report the dependents of `ids` to `out` and, with CASCADE, remove them.
    pub(super) fn drop_dependents(&mut self, ids: &[u32], gone: &Gone, cascade: bool,
                                  out: &mut views::Cascade) -> Result<(),SqlError> {
        let found = self.dependents_of(ids,gone)?;
        for f in &found { out.add(f.label.clone(),&f.on); }
        if cascade { self.remove_dependents(found)?; }
        Ok(())
    }

    pub(super) fn remove_dependents(&mut self, found: Vec<Found>) -> Result<(),SqlError> {
        if found.is_empty() { return Ok(()); }
        let mut functions = Vec::new();
        let mut types = Vec::new();
        let mut operators = Vec::new();
        for f in found {
            match f.what {
                Dependent::Default { table,column } => self.edit_table(table,|t| {
                    for c in t.columns.iter_mut().filter(|c| c.name == column) { c.default = None; }
                })?,
                Dependent::Check { table,rule } => self.edit_table(table,|t| t.rules.retain(|r| r.name != rule))?,
                Dependent::Policy { id } => {
                    self.remove_policy(id)?;
                }
                Dependent::Column { table,column } => {
                    let Some(t) = self.tables.of(table) else { continue; };
                    if t.column_index(&column).is_none() { continue; }
                    let name = QualifiedName { name: t.name.clone(),schema: Some(self.space_name(t.schema).to_string()),position: 0 };
                    let drop = sql::Alter::Drop(sql::Ident { name: column,position: 0 },true);
                    self.alter_as(&name,&drop,false)?;
                }
                Dependent::Type { id } => types.push(id),
                Dependent::Attribute { id,name } => {
                    let Some(mut ty) = self.objects.types.get(&id).cloned() else { continue; };
                    let change = sql::TypeAction::DropAttribute(name.clone(),true,true);
                    let before = match &ty.kind { named::Data::Composite(fields) => fields.clone(), _ => Vec::new() };
                    ty.alter(&change,&named::stored_field)?;
                    ty.history.push(format!("ALTER TYPE {}.{} DROP ATTRIBUTE {}",
                        system::quote(self.space_name(ty.schema)),system::quote(&ty.name),system::quote(&name)));
                    ty.save(self.batch.get_mut().as_mut().ok_or_else(no_transaction)?,id)?;
                    self.objects.types.insert(id,ty);
                    self.revalidate(id,&change,&before)?;
                }
                Dependent::DomainCheck { id,rule } => {
                    let Some(mut ty) = self.objects.types.get(&id).cloned() else { continue; };
                    ty.alter(&sql::TypeAction::AlterDomain(sql::DomainAction::Drop(rule.clone(),true)),&named::stored_field)?;
                    // The type is rebuilt from its statements when it's loaded.
                    ty.history.push(format!("ALTER DOMAIN {}.{} DROP CONSTRAINT {}",
                        system::quote(self.space_name(ty.schema)),system::quote(&ty.name),system::quote(&rule)));
                    ty.save(self.batch.get_mut().as_mut().ok_or_else(no_transaction)?,id)?;
                    self.objects.types.insert(id,ty);
                }
                Dependent::View { oid } => self.drop_view(oid)?,
                Dependent::Function { id } => functions.push(id),
                Dependent::Index { table,oid } => {
                    let Some(mut t) = self.tables.of(table).cloned() else { continue; };
                    t.indexes.retain(|x| x.oid != oid);
                    t.comments.remove(&(oid,0));
                    let tx = self.batch.get_mut().as_mut().ok_or_else(no_transaction)?;
                    tx.drop_relation(oid)?;
                    t.save(tx)?;
                    self.tables.insert(t.key(),t);
                    self.counters.forget_index(oid);
                }
                Dependent::Trigger { table,name } => self.remove_triggers(table,Some(&name))?,
                Dependent::Operator { id } => operators.push(id),
                Dependent::Rule { id } => self.remove_rule(id)?,
                Dependent::Statistics { key } => self.delete_statistics(&key)?,
                Dependent::Partitioned { table } => {
                    let Some(t) = self.tables.of(table) else { continue; };
                    let name = QualifiedName { name: t.name.clone(),schema: Some(self.space_name(t.schema).to_string()),position: 0 };
                    self.drop_table(&sql::DropTable { names: vec![name],if_exists: false,cascade: true })?;
                }
                Dependent::Cast { id } => self.delete_cast(id)?,
                Dependent::EventTrigger { name } => self.delete_event_trigger(&name)?,
            }
        }
        // Nothing uses them by now.
        for id in operators { self.delete_operator(id)?; }
        for id in functions {
            if self.objects.functions.contains_key(&id) { self.delete_function(id)?; }
        }
        for id in types {
            if self.objects.types.contains_key(&id) { self.delete_type(id)?; }
        }
        self.invalidate();
        Ok(())
    }

    fn edit_table(&mut self, oid: u32, edit: impl FnOnce(&mut Table)) -> Result<(),SqlError> {
        let Some(mut t) = self.tables.of(oid).cloned() else { return Ok(()); };
        edit(&mut t);
        t.save(self.batch.get_mut().as_mut().ok_or_else(no_transaction)?)?;
        self.tables.insert(t.key(),t);
        Ok(())
    }

    /// Temporary objects end with the server, so a definition that still names
    /// one when a database is loaded was left by a session that didn't end
    /// cleanly, or by an older version. Drop it as that session's end would.
    pub fn drop_dangling_temporary(&mut self) -> Result<(),SqlError> {
        let found = self.dependents_on(&|id| id >= store::TEMPORARY_OIDS,"a temporary sequence",&Gone::default())?;
        self.remove_dependents(found)
    }

    pub(super) fn owned_sequences(&self, table: &str, column: Option<&str>) -> Vec<Sequence> {
        self.objects.sequences.values().filter(|s| s.owner.as_ref().map_or(false, |(t,c)|
            t == table && column.map_or(true,|col| col == c))).cloned().collect()
    }

    pub(super) fn drop_owned_sequences(&mut self, table: &str, column: Option<&str>) -> Result<(),SqlError> {
        for seq in self.owned_sequences(table,column) { seq.remove(self)?; }
        Ok(())
    }

    pub(super) fn restart(&mut self, seq: &Sequence, value: Option<i64>) -> Result<(),SqlError> {
        let name = QualifiedName { name:seq.name.clone(),schema:Some(self.space_name(seq.schema).to_string()),position:0 };
        let opts = SequenceOptions { restart:Some(value), ..SequenceOptions::default() };
        self.sequence(&name,true,false,&opts)?;
        Ok(())
    }

    pub(super) fn attach_sequence(&mut self, schema:u32, table: &str, c: &mut ColumnDef, opts: &SequenceOptions) -> Result<(),SqlError> {
        let mut n = 0usize;
        let name = loop {
            let suffix = if n == 0 { "seq".to_string() } else { format!("seq{}",n) };
            let name = index::generated(table,&c.name,&suffix);
            if name != table && !self.relation_exists(schema,&name) { break name; }
            n = n.checked_add(1).ok_or_else(invalid)?;
        };
        let name = if let Some(given) = &opts.name {
            if given.schema.is_some() && self.creation_schema(given)? != schema { return Err(option("identity sequence must be in the table schema".to_string())); }
            given.name.clone()
        } else { name };
        let mut options = opts.clone();
        let ty = match c.ty {
            Type::Int2 => "smallint",
            Type::Int4 => "integer",
            Type::Int8 => "bigint",
            _ => return Err(SqlError::new("22023","identity column type must be smallint, integer, or bigint".to_string())),
        };
        options.temporary = schema==temporary::TEMP;
        options.ty = Some(ty.to_string());
        let id = QualifiedName { name:name.clone(), schema:Some(self.space_name(schema).to_string()), position:0 };
        self.sequence(&id,false,false,&options)?;
        let mut seq = self.objects.sequences.get(&namespace::key(schema,&name)).cloned().ok_or_else(invalid)?;
        seq.owner = Some((namespace::key(schema,table),c.name.clone()));
        seq.save(self)?;
        let arg = sql::Expr { kind:ExprKind::String(seq.id.to_string()),position:0,height:1 };
        let kind = ExprKind::Function { name:"nextval".to_string(),args:vec![arg],star:false,distinct:false,builtin:false };
        c.default = Some(sql::Expr { kind,position:0,height:2 });
        Ok(())
    }

    /// CHECKs and column defaults store syntax trees, while policies
    /// and domain history store SQL. Track the exact literal token in
    /// either representation, including inside nested calls and CASE.
    pub(super) fn pin_literals(&self,expr:&mut sql::Expr) -> Result<BTreeMap<usize,String>,SqlError> {
        let mut edits=BTreeMap::new();
        pinned_arguments(expr,|kind,raw,position| {
            let oid=self.literal_oid(kind,raw,position)?;
            self.note_temporary(kind,oid);
            edits.insert(position,oid.to_string());
            *raw=oid.to_string();
            Ok(())
        })?;
        Ok(edits)
    }

    /// Remember that a stored definition may outlive this session while
    /// naming one of its temporary relations.
    pub(super) fn note_temporary(&self,kind:&str,oid:u32) {
        if kind=="regclass" && oid>=store::TEMPORARY_OIDS { self.temporary.referenced.set(true); }
    }

    pub(super) fn pinned_sql(src:&str,mut edits:BTreeMap<usize,String>) -> Result<String,SqlError> {
        if edits.is_empty() { return Ok(src.to_string()); }
        let mut out=String::new();
        let mut at=0;
        let mut name=false;
        for token in sql::lexer::tokenize(src)? {
            if let Some(text)=edits.remove(&token.start) {
                out.push_str(src.get(at..token.start).ok_or_else(invalid)?);
                match token.kind {
                    // The pin of a type takes the place of its whole name.
                    _ if text.starts_with("\"#type:") => { out.push_str(&text); at=plpgsql::type_end(src,token.start)?; }
                    sql::lexer::TokenKind::String(_) => { out.push_str(&format!("'{}'",text)); at=token.end; }
                    // The pin of a function takes the place of its whole name.
                    sql::lexer::TokenKind::Word { .. } => { out.push_str(&format!("\"{}\"",text)); at=token.end; name=true; }
                    _ => return Err(invalid()),
                }
            } else if name {
                if token.kind==sql::lexer::TokenKind::LParen { name=false; } else { at=token.end; }
            }
        }
        if !edits.is_empty() { return Err(invalid()); }
        out.push_str(src.get(at..).ok_or_else(invalid)?);
        Ok(out)
    }

    pub(super) fn resolve_default(&self,c:&mut ColumnDef) -> Result<(),SqlError> {
        let Some(mut e)=c.default.take() else { return Ok(()); };
        self.pin_literals(&mut e)?;
        self.settle_expr(&mut e,|e,db|bind_default(&ColumnDef { default:Some(e.clone()),..c.clone() },db))?;
        // Over a domain it hides the domain's own default.
        let nothing = match &e.kind {
            sql::ExprKind::Null => true,
            sql::ExprKind::Cast { operand, .. } => matches!(operand.kind,sql::ExprKind::Null),
            _ => false,
        };
        c.default = if nothing && c.domain == 0 { None } else { Some(e) };
        Ok(())
    }

    pub(super) fn make_column(&mut self, schema:u32, table: &str, src: &sql::ColumnDef) -> Result<ColumnDef,SqlError> {
        let name = src.type_name.name.as_str();
        let serial = serial(src);
        let small = matches!(name,"smallserial" | "serial2") || src.identity.is_some() && matches!(name,"int2" | "smallint");
        let (ty,max_length,domain) = if small || serial {
            (if small { Type::Int2 } else if matches!(name,"bigserial" | "serial8") { Type::Int8 } else { Type::Int4 },None,0)
        } else { self.declared_column(&src.type_name)? };
        let named = src.collation.as_ref();
        let collation = match named {
            Some(n) => self.column_collation(Some(&n.name),ty).map_err(|e| e.or_at(n.position))?,
            None => self.domain_collation(domain)?,
        };
        let mut c = ColumnDef { collation, generated:src.generated.clone(), domain, name:src.name.name.clone(), ty,max_length,small:false,dimensions:src.type_name.dimensions,
            identity:src.identity.as_ref().map(|(always,_)| *always), not_null:serial || src.not_null,default:src.default.clone(),physical:Default::default() };
        self.declared_storage(&mut c,src)?;
        if c.generated.is_some() && (serial || c.identity.is_some() || c.default.is_some()) {
            return Err(SqlError::new("42601",format!("both default and generation expression specified for column \"{}\" of table \"{}\"",c.name,table)));
        }
        if serial || c.identity.is_some() {
            if c.default.is_some() {
                return Err(SqlError::new("42601",format!("both default and identity specified for column \"{}\" of table \"{}\"",c.name,table)));
            }
            let opts = src.identity.as_ref().map(|(_,opts)| opts.clone()).unwrap_or_default();
            self.attach_sequence(schema,table,&mut c,&opts)?;
        } else { self.resolve_default(&mut c)?; }
        Ok(c)
    }

    pub(super) fn override_identity(&self, column: &ColumnDef, mode: Option<bool>) -> Result<bool,SqlError> {
        if column.generated.is_some() { return Err(stored::write_error(column,true)); }
        if column.identity == Some(true) && mode.is_none() { return Err(identity_error(column,true)); }
        Ok(column.identity.is_some() && mode == Some(false))
    }

    pub(super) fn identity(&mut self, table: &mut Table, id: &sql::Ident, change: &IdentityChange) -> Result<(),SqlError> {
        let key = table.key();
        let i = table.required_column(&id.name)?;
        let c = table.columns.get_mut(i).ok_or_else(invalid)?;
        match change {
            IdentityChange::Add(always,opts) => {
                if !c.not_null { return Err(SqlError::new("55000",format!(
                    "column \"{}\" of relation \"{}\" must be declared NOT NULL before identity can be added",id.name,table.name))); }
                if c.default.is_some() { return Err(SqlError::new("55000",format!(
                    "column \"{}\" of relation \"{}\" already has a default value",id.name,table.name))); }
                c.identity = Some(*always);
                self.attach_sequence(table.schema,&table.name,c,opts)?;
            }
            IdentityChange::Drop(true) if c.identity.is_none() => {}
            _ if c.identity.is_none() => return Err(SqlError::new("55000",format!(
                "column \"{}\" of relation \"{}\" is not an identity column",id.name,table.name))),
            IdentityChange::Drop(_) => {
                c.identity = None;
                c.default = None;
                let mut gone = Gone::default();
                gone.column = Some((table.oid,id.name.clone()));
                let owned = self.owned_sequences(&key,Some(&id.name));
                let root = owned.first().map(|s| format!("sequence {}",self.reg_name(2205,s.id)));
                let ids: Vec<u32> = owned.iter().map(|s| s.id).collect();
                let mut found = views::Cascade::default();
                self.drop_dependents(&ids,&gone,false,&mut found)?;
                found.finish(false,root.as_deref(),&mut QueryResult::command(String::new()))?;
                self.drop_owned_sequences(&key,Some(&id.name))?;
            }
            IdentityChange::Set(always) => c.identity = Some(*always),
            IdentityChange::Restart(n) => {
                let seqs = self.owned_sequences(&key,Some(&id.name));
                self.restart(seqs.first().ok_or_else(invalid)?,*n)?;
            }
        }
        Ok(())
    }
}

/// Each string literal that a stored expression reads as a `reg*` value:
/// the first argument of a sequence function, or a cast's operand.
fn pinned_arguments(expr: &mut sql::Expr,
    mut visit: impl FnMut(&str,&mut String,usize) -> Result<(),SqlError>) -> Result<(),SqlError> {
    let mut pending=vec![expr];
    while let Some(e)=pending.pop() {
        let target=match &mut e.kind {
            ExprKind::Function { name,args,.. } if matches!(name.as_str(),"nextval"|"currval"|"setval") =>
                args.first_mut().map(|arg|("regclass",arg)),
            ExprKind::Cast { operand,type_name } if type_name.name.starts_with("reg") &&
                builtin::cast_alias(&type_name.name).is_some() => Some((type_name.name.as_str(),&mut **operand)),
            _ => None,
        };
        if let Some((kind,arg))=target {
            if let ExprKind::String(raw)=&mut arg.kind { visit(kind,raw,arg.position)?; }
        }
        views::children(e,&mut pending,&mut Vec::new());
    }
    Ok(())
}

/// The relations that a stored expression names in its literals.
pub(super) fn named(e: &sql::Expr) -> Result<Vec<u32>,SqlError> {
    let mut found = Vec::new();
    pinned_arguments(&mut e.clone(),|kind,raw,_| {
        if kind == "regclass" { found.extend(raw.parse::<u32>().ok()); }
        Ok(())
    })?;
    Ok(found)
}

/// A stored object that uses a sequence, function or type.
#[derive(PartialEq)]
pub(super) enum Dependent {
    Default { table: u32, column: String },
    Check { table: u32, rule: String },
    Policy { id: u32 },
    Type { id: u32 },
    /// A column whose type or generation expression is dropped.
    Column { table: u32, column: String },
    Index { table: u32, oid: u32 },
    /// A column of a composite type.
    Attribute { id: u32, name: String },
    DomainCheck { id: u32, rule: String },
    View { oid: u32 },
    Function { id: u32 },
    Trigger { table: u32, name: String },
    Operator { id: u32 },
    Cast { id: u32 },
    EventTrigger { name: String },
    Rule { id: u32 },
    /// Extended statistics, by their key.
    Statistics { key: String },
    /// A partitioned table whose key uses a type.
    Partitioned { table: u32 },
}

/// One dependent, with the two halves of its detail line.
pub(super) struct Found {
    pub what: Dependent,
    pub label: String,
    pub on: String,
}

/// What the running command drops anyway, so it isn't reported.
#[derive(Default)]
pub(super) struct Gone {
    pub objects: BTreeSet<u32>,
    pub column: Option<(u32,String)>,
}

pub(super) fn identity_error(c: &ColumnDef, insert: bool) -> SqlError {
    let message = if insert { format!("cannot insert a non-DEFAULT value into column \"{}\"",c.name) }
        else { format!("column \"{}\" can only be updated to DEFAULT",c.name) };
    let mut error = SqlError::new("428C9",message).with_detail(format!("Column \"{}\" is an identity column defined as GENERATED ALWAYS.",c.name));
    if insert { error.hint = Some("Use OVERRIDING SYSTEM VALUE to override.".to_string()); }
    error
}
