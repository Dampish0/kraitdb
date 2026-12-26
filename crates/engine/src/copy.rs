//! COPY FROM shares INSERT constraints and one store mark across all frames.
use super::*;

fn twice(name: &str) -> SqlError { SqlError::new("42701",format!("column \"{}\" specified more than once",name)) }

fn unreferenced(option: &str, name: &str) -> SqlError {
    SqlError::new("42P10",format!("{} column \"{}\" not referenced by COPY",option,name))
}

fn absent(name: &str, table: Option<&str>) -> SqlError {
    SqlError::new("42703",match table {
        Some(table) => format!("column \"{}\" of relation \"{}\" does not exist",name,table),
        None => format!("column \"{}\" does not exist",name),
    })
}

/// Which of the fields a FORCE option names.
fn forced(table: &Table, slots: &[usize], names: &Option<Vec<sql::Ident>>, option: &str) -> Result<Vec<bool>, SqlError> {
    let mut flags = vec![false; slots.len()];
    let Some(names) = names else { return Ok(flags); };
    if names.is_empty() { flags.fill(true); }
    for id in names {
        let i = table.column_index(&id.name).ok_or_else(|| absent(&id.name,Some(&table.name)))?;
        if table.columns.get(i).map_or(false,|c| c.generated.is_some()) { return Err(generated(&id.name)); }
        let flag = slots.iter().position(|&s| s == i).and_then(|f| flags.get_mut(f)).ok_or_else(|| unreferenced(option,&id.name))?;
        if *flag { return Err(twice(&id.name)); }
        *flag = true;
    }
    Ok(flags)
}

fn generated(name:&str) -> SqlError {
    SqlError::new("42P10",format!("column \"{}\" is a generated column",name))
        .with_detail("Generated columns cannot be used in COPY.".to_string())
}

/// What the binder calls the WHERE clause of COPY FROM.
pub(super) const FILTER: &str = "COPY FROM WHERE conditions";

/// What sends a COPY to the serialized path when its private write was refused.
fn refused() -> SqlError { SqlError::new("25006","cannot execute a write in a snapshot reader".to_string()) }

pub struct CopyTarget {
    mark: store::Mark,
    announced: u64,
    queued: constraint_triggers::QueueMark,
    /// The places in the statement's notifications and large objects.
    session: (crate::signals::Mark,u64),
    events: trigger::Events,
    defaults: Vec<Option<Bound>>,
    /// The defaults of the columns that the data gives, under the DEFAULT
    /// option. A column without one has none here.
    marked: Vec<Option<Bound>>,
    filter: Option<Bound>,
    /// Gives back what the notices about skipped rows take.
    _memory: crate::memory::Scope,
    pub force_null: Vec<bool>,
    pub force_not_null: Vec<bool>,
    pub columns: Vec<(String, Type)>,
    slots: Vec<usize>,
    modifiers: Vec<Option<usize>>,
    domains: Vec<u32>,
    pub invalid_field: Option<usize>,
}

impl CopyTarget {
    /// Whether this field's text goes to `copy_row` as it is, because the
    /// type's input function needs the catalog (`oid`, `regclass`).
    pub fn unparsed(&self,field: usize) -> bool {
        self.domains.get(field).map_or(false,|&id| builtin_domains::is(id))
    }

    /// A field's value with its column's length or precision applied.
    pub fn fit(&self,field: usize,mut value: Value) -> Result<Value,SqlError> {
        apply_modifier(&mut value,self.modifiers.get(field).copied().flatten())?;
        Ok(value)
    }

    /// Whether the data may ask for this field's default.
    pub fn defaulted(&self,field: usize) -> bool { self.marked.get(field).is_some_and(|d| d.is_some()) }

    /// The type that this field's binary form is read as.
    pub fn wire(&self,field: usize) -> u32 {
        let Some(&(_,ty)) = self.columns.get(field) else { return 0; };
        self.domains.get(field).and_then(|&id| builtin_domains::column_wire(id,ty)).unwrap_or_else(|| ty.oid())
    }
}

impl Engine {
    /// The table and the columns that COPY FROM writes, or the error that it
    /// owes before it asks for data.
    fn copy_slots(&self, name: &QualifiedName, list: &Option<Vec<sql::Ident>>) -> Result<(&Table,Vec<usize>), SqlError> {
        self.known_schema(name)?;
        let table = self.writable(name)?;
        let mut slots = Vec::new();
        if let Some(list) = list {
            for id in list {
                let i = table.column_index(&id.name).ok_or_else(|| absent(&id.name,Some(&table.name)))?;
                if table.columns.get(i).map_or(false,|c|c.generated.is_some()) { return Err(generated(&id.name)); }
                if slots.contains(&i) { return Err(twice(&id.name)); }
                slots.push(i);
            }
        } else {
            slots.extend(table.columns.iter().enumerate().filter(|(_,c)|c.generated.is_none()).map(|(i,_)|i));
        }
        self.table_right(table,"insert",&slots)?;
        if self.protected(table) { return Err(SqlError::new("0A000","COPY FROM not supported with row-level security".to_string())); }
        Ok((table,slots))
    }

    /// The columns that each row of COPY FROM has a field for. All that can
    /// be wrong with the statement is reported here.
    pub fn copy_names(&mut self, name: &QualifiedName, list: &Option<Vec<sql::Ident>>, spec: &sql::CopyStatement) -> Result<Vec<String>, SqlError> {
        let (table,slots) = self.copy_slots(name,list)?;
        self.copy_filter(name,table,spec)?;
        forced(table,&slots,&spec.force_not_null,"FORCE_NOT_NULL")?;
        forced(table,&slots,&spec.force_null,"FORCE_NULL")?;
        Ok(slots.iter().filter_map(|&i| table.columns.get(i)).map(|c| c.name.clone()).collect())
    }

    fn copy_filter(&self, name: &QualifiedName, table: &Table, spec: &sql::CopyStatement) -> Result<Option<Bound>, SqlError> {
        let Some(expr) = &spec.filter else { return Ok(None); };
        let r = sql::TableRef { sample: None, column_types:Vec::new(), item_columns: Vec::new(), lateral:false, rows_from:Vec::new(), name: name.clone(), alias:None,
            function:None, derived:None, columns:Vec::new(), system_columns:0, known: Vec::new(), only: false, nested: None };
        let scope = Scope::table(table,&r)?;
        let mut binder = Binder::query(self,Some(&scope),FILTER);
        let bound = binder.bind(expr)?;
        let bound = binder.require_bool(bound,"WHERE")?;
        let read = constraints::references(&bound);
        if let Some(c) = read.iter().filter_map(|&i| table.columns.get(i)).find(|c| c.generated.is_some()) {
            return Err(SqlError::new("42P10","generated columns are not supported in COPY FROM WHERE conditions".to_string())
                .with_detail(format!("Column \"{}\" is a generated column.",c.name)));
        }
        Ok(Some(bound))
    }

    /// The columns that COPY TO quotes in every row.
    pub fn copy_quoted(&self, spec: &sql::CopyStatement, columns: &[Column]) -> Result<Vec<bool>, SqlError> {
        let mut quoted = vec![false; columns.len()];
        let Some(names) = &spec.force_quote else { return Ok(quoted); };
        if names.is_empty() { quoted.fill(true); }
        let table = match &spec.source {
            sql::CopySource::Table(name,_) => Some(self.lookup(name)?),
            sql::CopySource::Query(_) => None,
        };
        for id in names {
            if let Some(table) = table {
                let c = table.column_index(&id.name).and_then(|i| table.columns.get(i)).ok_or_else(|| absent(&id.name,Some(&table.name)))?;
                if c.generated.is_some() { return Err(generated(&id.name)); }
            }
            let slot = columns.iter().position(|c| c.name == id.name).and_then(|i| quoted.get_mut(i))
                .ok_or_else(|| if table.is_some() { unreferenced("FORCE_QUOTE",&id.name) } else { absent(&id.name,None) })?;
            if *slot { return Err(twice(&id.name)); }
            *slot = true;
        }
        Ok(quoted)
    }

    /// Tells the client about rows that ON_ERROR ignore leaves out. Each
    /// counts as memory of the statement, which holds them until it ends.
    pub fn copy_notice(&self, message: String, context: Option<String>) -> Result<(), SqlError> {
        if !self.settings.hears("NOTICE") { return Ok(()); }
        let text = message.len().saturating_add(context.as_ref().map_or(0,|c| c.len()));
        self.memory.keep(text.saturating_add(std::mem::size_of::<SqlError>()).saturating_add(64))?;
        let mut error = SqlError::new("00000",message);
        error.context = context;
        self.inform(error);
        Ok(())
    }

    pub fn copy_target(&mut self, name: &QualifiedName, list: &Option<Vec<sql::Ident>>, spec: &sql::CopyStatement) -> Result<CopyTarget, SqlError> {
        let (table,slots) = self.copy_slots(name,list)?;
        let filter = self.copy_filter(name,table,spec)?;
        let force_null = forced(table,&slots,&spec.force_null,"FORCE_NULL")?;
        let force_not_null = forced(table,&slots,&spec.force_not_null,"FORCE_NOT_NULL")?;
        let mut marked = Vec::new();
        if spec.default.is_some() {
            for c in slots.iter().filter_map(|&i| table.columns.get(i)) {
                let b = self.column_default(c)?;
                marked.push(if matches!(b.kind,Kind::Const(Value::Null)) { None } else { Some(b) });
            }
        }
        let mut defaults = Vec::new();
        for (i,c) in table.columns.iter().enumerate() {
            defaults.push(if slots.contains(&i) { None } else { Some(self.column_default(c)?) });
        }
        let columns = slots.iter().filter_map(|&i| table.columns.get(i)).map(|c| (c.name.clone(),c.ty)).collect();
        let modifiers = slots.iter().filter_map(|&i| table.columns.get(i)).map(|c| c.max_length).collect();
        let domains = slots.iter().filter_map(|&i| table.columns.get(i).map(|c| c.domain)).collect();
        let written:Vec<_>=slots.iter().filter_map(|&i|table.columns.get(i)).map(|c|c.name.clone()).collect();
        let mark = self.tx()?.mark();
        let announced = exclusion::mark(self);
        let queued = self.timing.queue_mark();
        let session = (self.temporary.signals.mark(),self.temporary.large.mark());
        self.dirty = true;
        // A BEFORE STATEMENT trigger may have written before it failed, or
        // caught the refusal of a write.
        let events = match self.writing(false,|db| db.events(name, "INSERT", &written)) {
            Ok(events) if !self.snapshot_denied() => events,
            result => {
                self.undo_copy(mark,announced,queued,session)?;
                return Err(result.err().unwrap_or_else(refused));
            }
        };
        Ok(CopyTarget { mark, announced, queued, session, events, defaults, marked, filter, _memory: crate::memory::scope(&self.memory), force_null, force_not_null, columns, slots, modifiers, domains,invalid_field: None })
    }

    /// Roll back every frame, including writes already evicted from the pool.
    pub fn rollback_copy(&mut self, target: &CopyTarget) -> Result<(), SqlError> {
        self.undo_copy(target.mark,target.announced,target.queued,target.session)
    }

    fn undo_copy(&mut self, mark: store::Mark, announced: u64, queued: constraint_triggers::QueueMark,
        session: (crate::signals::Mark,u64)) -> Result<(), SqlError> {
        let tx = self.tx()?;
        let private = tx.read_view() && !tx.defining();
        drop(tx);
        self.stale |= !private;
        self.batch.get_mut().as_mut().ok_or_else(no_transaction)?.rollback_to(mark)?;
        exclusion::rewind(self,announced);
        self.timing.rewind_queue(queued);
        self.temporary.signals.rewind(session.0);
        self.temporary.large.rewind(session.1);
        self.memory.clear();
        Ok(())
    }

    /// Writes a row, unless the WHERE clause or a trigger drops it. A field
    /// that is `None` gets its column's default.
    pub fn copy_row(&mut self, target: &mut CopyTarget, values: Vec<Option<Value>>) -> Result<bool, SqlError> {
        self.check_cancel()?;
        let mut row = vec![Value::Null; target.defaults.len()];
        let mut open = Vec::new();
        for (field,(&i, value)) in target.slots.iter().zip(values).enumerate() {
            let Some(mut value) = value else {
                open.push((field,i));
                continue;
            };
            if let Some(&id) = target.domains.get(field) {
                if id != 0 {
                    target.invalid_field = Some(field);
                    if builtin_domains::is(id) {
                        let array = target.columns.get(field).map_or(false,|(_,ty)| ty.element().is_some());
                        value = self.builtin_value(id,array,&value)?;
                    } else {
                        self.check_domain(id,&value)?;
                    }
                    target.invalid_field = None;
                }
            }
            if let Some(slot) = row.get_mut(i) { *slot = value; }
        }
        // A field's error comes before the defaults, whose functions may have
        // effects.
        for (slot, default) in row.iter_mut().zip(&target.defaults) {
            if let Some(b) = default { *slot = eval(&Execution::new(self), b, &[], &[])?; }
        }
        for (field,i) in open {
            if let (Some(slot),Some(Some(b))) = (row.get_mut(i),target.marked.get(field)) { *slot = eval(&Execution::new(self), b, &[], &[])?; }
        }
        if let Some(b) = &target.filter {
            if !is_true(&eval(&Execution::new(self),b,&row,&[])?) {
                return if self.snapshot_denied() { Err(refused()) } else { Ok(false) };
            }
        }
        let written = target.events.write(self,None,None,Some(row))?;
        // A trigger may have caught the refusal.
        if self.snapshot_denied() { return Err(refused()); }
        Ok(written)
    }

    pub fn copy_finish(&mut self, target: &mut CopyTarget) -> Result<(),SqlError> {
        target.events.fire(self)?;
        if self.snapshot_denied() { return Err(refused()); }
        self.memory.clear();
        Ok(())
    }

    /// Convert table COPY TO to a projection, preserving order and column names.
    /// The binary format needs the values too.
    pub fn copy_source(&self, source: &sql::CopySource, binary: bool) -> Result<QueryResult, SqlError> {
        match source {
            sql::CopySource::Query(q) => self.select_as(q,binary),
            sql::CopySource::Table(name, list) => {
                self.known_schema(name)?;
                let only = self.lookup(name)?.part.heirs;
                let mut query = Select::default();
                let first = sql::TableRef { sample: None, column_types:Vec::new(), item_columns: Vec::new(), lateral: false, rows_from: Vec::new(), function: None, name: name.clone(), alias: None, columns: Vec::new(), derived: None, system_columns:0, known: Vec::new(), only, nested: None };
                query.from.push(sql::FromItem { first, joins: Vec::new() });
                let table = self.lookup(name)?;
                if table.part.key.is_some() {
                    let mut e = SqlError::new("42809",format!("cannot copy from partitioned table \"{}\"",table.name));
                    e.hint = Some("Try the COPY (SELECT ...) TO variant.".to_string());
                    return Err(e);
                }
                if let Some(list) = list {
                    let mut seen = BTreeSet::new();
                    for id in list {
                        if table.columns.iter().any(|c|c.name==id.name && c.generated.is_some()) { return Err(generated(&id.name)); }
                        if !seen.insert(id.name.clone()) {
                            return Err(twice(&id.name));
                        }
                        let kind = ExprKind::Column { table: None, name: id.name.clone() };
                        let expr = sql::Expr { kind, position: id.position, height: 1 };
                        query.items.push(SelectItem::Expr { expr, alias: None });
                    }
                } else {
                    for c in table.columns.iter().filter(|c|c.generated.is_none()) {
                        let kind = ExprKind::Column { table:None,name:c.name.clone() };
                        let expr = sql::Expr { kind,position:name.position,height:1 };
                        query.items.push(SelectItem::Expr {expr,alias:None});
                    }
                }
                self.select_as(&query,binary)
            }
        }
    }
}
