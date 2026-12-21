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

/// PostgreSQL logs this many values ahead of the live counter.
const SEQ_LOG_VALS: i64 = 32;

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
        db.batch.get_mut().as_mut().ok_or_else(no_transaction)?.catalog_put(self.id,&bytes)?;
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
        tx.sequencer()?.change(self.heap,f)
    }

    /// PostgreSQL's nextval_internal: hand out up to CACHE values, never
    /// across a cycle boundary, and log SEQ_LOG_VALS more when the logged
    /// room runs out. Returns the first and last values handed out.
    /// Computed in O(1): it runs under the cluster-wide counter lock, and
    /// CACHE may be huge.
    fn allocate(&self, c: store::Counter) -> Result<((i64,i64),store::SequenceChange),SqlError> {
        let cache = self.cache as i128;
        let step = self.step as i128;
        let (min, max) = (self.min as i128, self.max as i128);
        let (mut fetch, mut log, mut count) = (cache, c.log as i128, 0i128);
        let (mut result, mut last, mut next) = (c.value as i128, c.value as i128, c.value as i128);
        if !c.called {
            count = 1;
            fetch -= 1;
        }
        let logit = log < fetch || !c.called;
        if logit {
            fetch = fetch.checked_add(SEQ_LOG_VALS as i128).filter(|f| *f <= i64::MAX as i128).ok_or_else(invalid)?;
            log = fetch;
        }
        // The first value after a called counter may wrap (or fail); later
        // steps stop at the bound instead.
        if fetch > 0 && count == 0 {
            let n = next + step;
            if n >= min && n <= max { next = n; } else {
                let (what,limit,wrap) = if step > 0 { ("maximum",max,min) } else { ("minimum",min,max) };
                if !self.cycle {
                    return Err(SqlError::new("2200H",format!("nextval: reached {} value of sequence \"{}\" ({})",what,self.name,limit)));
                }
                next = wrap;
            }
            fetch -= 1;
            log -= 1;
            count = 1;
            last = next;
            result = next;
        }
        if fetch > 0 {
            let room = if step > 0 { (max - next) / step } else { (next - min) / -step };
            let steps = fetch.min(room.max(0));
            let handed = steps.min((cache - count).max(0));
            if handed > 0 { last = next + handed * step; }
            log -= handed;
            next += steps * step;
            fetch -= steps;
        }
        log -= fetch;
        let narrow = |v: i128| i64::try_from(v).map_err(|_| invalid());
        let live = store::Counter { value: narrow(last)?, called: true, log: narrow(log.max(i64::MIN as i128))? };
        let logged = if logit { Some((narrow(next)?,true)) } else { None };
        Ok(((narrow(result)?,narrow(last)?),(live, logged)))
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
            let (values,change) = self.allocate(c)?;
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
                None => return Err(SqlError::new("42P01",format!("relation \"{}\" does not exist",key))),
            }
        } else {
            if self.relation_exists(schema,key) {
                if missing { return Ok(result.with_notice("NOTICE",SqlError::new("42P07",format!("relation \"{}\" already exists, skipping",key)))); }
                return Err(SqlError::new("42P07",format!("relation \"{}\" already exists",key)));
            }
            let tx = self.batch.get_mut().as_mut().ok_or_else(no_transaction)?;
            let id = if schema==temporary::TEMP { tx.temp.create()? } else { tx.catalog_oid()? };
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

    pub(super) fn drop_sequence(&mut self, s: &DropTable) -> Result<QueryResult,SqlError> {
        let mut result = QueryResult::command("DROP SEQUENCE".to_string());
        for name in &s.names {
            if let Some(seq) = self.objects.sequences.get(&namespace::key(self.resolve_schema(name),&name.name)).cloned() {
                self.require_owner(seq.id,"sequence",&seq.name)?;
                if let Some((table,col)) = &seq.owner {
                    let mut t = self.tables.get(table).ok_or_else(invalid)?.clone();
                    let i = t.required_column(col)?;
                    let c = t.columns.get_mut(i).ok_or_else(invalid)?;
                    if c.identity.is_some() || (!s.cascade && c.default.is_some()) {
                        return Err(SqlError::new("2BP01",format!("cannot drop sequence {} because other objects depend on it",seq.name))
                            .with_detail(format!("default value for column {} of table {} depends on sequence {}",col,table,seq.name)));
                    }
                    if s.cascade {
                        c.default = None;
                        t.save(self.batch.get_mut().as_mut().ok_or_else(no_transaction)?)?;
                        self.tables.insert(table.clone(),t);
                    }
                }
                seq.remove(self)?;
            } else if s.if_exists {
                result = result.with_notice("NOTICE",SqlError::new("00000",format!("sequence \"{}\" does not exist, skipping",name.name)));
            } else { return Err(SqlError::new("42P01",format!("sequence \"{}\" does not exist",name.name))); }
        }
        Ok(result)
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

    fn attach_sequence(&mut self, schema:u32, table: &str, c: &mut ColumnDef, opts: &SequenceOptions) -> Result<(),SqlError> {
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
        let kind = ExprKind::Function { name:"nextval".to_string(),args:vec![arg],star:false,distinct:false };
        c.default = Some(sql::Expr { kind,position:0,height:2 });
        Ok(())
    }

    /// CHECKs and column defaults store syntax trees, while policies
    /// and domain history store SQL. Track the exact literal token in
    /// either representation, including inside nested calls and CASE.
    pub(super) fn pin_literals(&self,expr:&mut sql::Expr) -> Result<BTreeMap<usize,u32>,SqlError> {
        let mut edits=BTreeMap::new();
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
                if let ExprKind::String(raw)=&mut arg.kind {
                    let oid=self.literal_oid(kind,raw,arg.position)?;
                    edits.insert(arg.position,oid);
                    *raw=oid.to_string();
                }
            }
            views::children(e,&mut pending,&mut Vec::new());
        }
        Ok(edits)
    }

    pub(super) fn pinned_sql(src:&str,mut edits:BTreeMap<usize,u32>) -> Result<String,SqlError> {
        if edits.is_empty() { return Ok(src.to_string()); }
        let mut out=String::new();
        let mut at=0;
        for token in sql::lexer::tokenize(src)? {
            if let Some(id)=edits.remove(&token.start) {
                if !matches!(token.kind,sql::lexer::TokenKind::String(_)) { return Err(invalid()); }
                out.push_str(src.get(at..token.start).ok_or_else(invalid)?);
                out.push_str(&format!("'{}'",id));
                at=token.end;
            }
        }
        if !edits.is_empty() { return Err(invalid()); }
        out.push_str(src.get(at..).ok_or_else(invalid)?);
        Ok(out)
    }

    pub(super) fn resolve_default(&self,c:&mut ColumnDef) -> Result<(),SqlError> {
        if let Some(e)=&mut c.default { self.pin_literals(e)?; }
        Ok(())
    }

    pub(super) fn make_column(&mut self, schema:u32, table: &str, src: &sql::ColumnDef) -> Result<ColumnDef,SqlError> {
        let name = src.type_name.name.as_str();
        let serial = matches!(name,"serial" | "serial4" | "bigserial" | "serial8" | "smallserial" | "serial2");
        let small = matches!(name,"smallserial" | "serial2") || src.identity.is_some() && matches!(name,"int2" | "smallint");
        let (ty,max_length,domain) = if small || serial {
            (if small { Type::Int2 } else if matches!(name,"bigserial" | "serial8") { Type::Int8 } else { Type::Int4 },None,0)
        } else { self.declared_column(&src.type_name)? };
        let mut c = ColumnDef { generated:src.generated.clone(), domain, name:src.name.name.clone(), ty,max_length,small:false,dimensions:src.type_name.dimensions,
            identity:src.identity.as_ref().map(|(always,_)| *always), not_null:serial || src.not_null,default:src.default.clone() };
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

pub(super) fn identity_error(c: &ColumnDef, insert: bool) -> SqlError {
    let message = if insert { format!("cannot insert a non-DEFAULT value into column \"{}\"",c.name) }
        else { format!("column \"{}\" can only be updated to DEFAULT",c.name) };
    let mut error = SqlError::new("428C9",message).with_detail(format!("Column \"{}\" is an identity column defined as GENERATED ALWAYS.",c.name));
    if insert { error.hint = Some("Use OVERRIDING SYSTEM VALUE to override.".to_string()); }
    error
}


#[cfg(test)]
mod tests {
    use super::*;

    /// The direct port of PostgreSQL's loop, as the reference.
    fn looped(s: &Sequence, c: store::Counter) -> Result<((i64,i64),store::SequenceChange),SqlError> {
        let cache = s.cache;
        let (mut fetch, mut log, mut count) = (cache, c.log, 0i64);
        let (mut result, mut last, mut next) = (c.value, c.value, c.value);
        if !c.called {
            count = 1;
            fetch = fetch.checked_sub(1).ok_or_else(invalid)?;
        }
        let logit = log < fetch || !c.called;
        if logit {
            fetch = fetch.checked_add(SEQ_LOG_VALS).ok_or_else(invalid)?;
            log = fetch;
        }
        while fetch > 0 {
            match next.checked_add(s.step).filter(|n| *n >= s.min && *n <= s.max) {
                Some(n) => next = n,
                None => {
                    if count > 0 { break; }
                    if !s.cycle { return Err(SqlError::new("2200H", String::new())); }
                    next = if s.step > 0 { s.min } else { s.max };
                }
            }
            fetch -= 1;
            if count < cache {
                log -= 1;
                count += 1;
                last = next;
                if count == 1 { result = next; }
            }
        }
        log -= fetch;
        let live = store::Counter { value: last, called: true, log };
        Ok(((result,last),(live, if logit { Some((next,true)) } else { None })))
    }

    fn seq(min: i64, max: i64, step: i64, cycle: bool, cache: i64) -> Sequence {
        Sequence { local: None, name: "s".to_string(), schema: 2200, id: 1, heap: 2, width: 8, start: min,
            min, max, step, cycle, cache, owner: None }
    }

    #[test]
    fn allocation_matches_the_loop() {
        let mut cases = 0;
        for &(min,max) in &[(1i64,10i64),(-5,5),(1,100),(i64::MIN,i64::MAX),(-100,-1)] {
            for &step in &[1i64,2,3,7,-1,-2,-3,i64::MAX,i64::MIN] {
                for &cycle in &[false,true] {
                    for &cache in &[1i64,2,5,20,33,40] {
                        let s = seq(min,max,step,cycle,cache);
                        let mut values: Vec<i64> = vec![min,max,0,1,-1];
                        for v in [min.saturating_add(1),max.saturating_sub(1),min.saturating_add(3),max.saturating_sub(3)] { values.push(v); }
                        for &value in &values {
                            if value < min || value > max { continue; }
                            for &called in &[false,true] {
                                for &log in &[0i64,1,5,31,32,40] {
                                    let c = store::Counter { value, called, log };
                                    let (a, b) = (s.allocate(c), looped(&s,c));
                                    match (a, b) {
                                        (Ok(x), Ok(y)) => assert!(x == y),
                                        (Err(x), Err(y)) => assert!(x.code == y.code),
                                        _ => panic!("allocation differs"),
                                    }
                                    cases += 1;
                                }
                            }
                        }
                    }
                }
            }
        }
        assert!(cases > 1000);
        // A huge CACHE is answered at once, stopping at the bound.
        let s = seq(1,i64::MAX,1,false,10_000_000_000);
        let got = s.allocate(store::Counter { value: 1, called: false, log: 0 });
        let Ok(((first,last),(live,logged))) = got else { panic!("huge cache") };
        assert!(first == 1 && last == 10_000_000_000 && live.value == last && live.log == 32);
        assert!(logged == Some((10_000_000_032,true)));
    }
}
