//! COPY FROM shares INSERT constraints and one store mark across all frames.
use super::*;

fn generated(name:&str) -> SqlError {
    SqlError::new("42P10",format!("column \"{}\" is a generated column",name))
        .with_detail("Generated columns cannot be used in COPY.".to_string())
}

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
    pub columns: Vec<(String, Type)>,
    slots: Vec<usize>,
    domains: Vec<u32>,
    pub invalid_field: Option<usize>,
}

impl CopyTarget {
    /// Whether this field's text goes to `copy_row` as it is, because the
    /// type's input function needs the catalog (`oid`, `regclass`).
    pub fn unparsed(&self,field: usize) -> bool {
        self.domains.get(field).map_or(false,|&id| builtin_domains::is(id))
    }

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
                let i = table.column_index(&id.name).ok_or_else(|| SqlError::new("42703",
                    format!("column \"{}\" of relation \"{}\" does not exist", id.name, table.name)))?;
                if table.columns.get(i).map_or(false,|c|c.generated.is_some()) { return Err(generated(&id.name)); }
                if slots.contains(&i) {
                    return Err(SqlError::new("42701", format!("column \"{}\" specified more than once", id.name)));
                }
                slots.push(i);
            }
        } else {
            slots.extend(table.columns.iter().enumerate().filter(|(_,c)|c.generated.is_none()).map(|(i,_)|i));
        }
        self.table_right(table,"insert",&slots)?;
        if self.protected(table) { return Err(SqlError::new("0A000","COPY FROM not supported with row-level security".to_string())); }
        Ok((table,slots))
    }

    /// The columns that each row of COPY FROM has a field for.
    pub fn copy_names(&mut self, name: &QualifiedName, list: &Option<Vec<sql::Ident>>) -> Result<Vec<String>, SqlError> {
        let (table,slots) = self.copy_slots(name,list)?;
        Ok(slots.iter().filter_map(|&i| table.columns.get(i)).map(|c| c.name.clone()).collect())
    }

    pub fn copy_target(&mut self, name: &QualifiedName, list: &Option<Vec<sql::Ident>>) -> Result<CopyTarget, SqlError> {
        let (table,slots) = self.copy_slots(name,list)?;
        let mut defaults = Vec::new();
        for (i,c) in table.columns.iter().enumerate() {
            defaults.push(if slots.contains(&i) { None } else { Some(self.column_default(c)?) });
        }
        let columns = slots.iter().filter_map(|&i| table.columns.get(i)).map(|c| (c.name.clone(),c.ty)).collect();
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
        Ok(CopyTarget { mark, announced, queued, session, events, defaults, columns, slots,domains,invalid_field: None })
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

    pub fn copy_row(&mut self, target: &mut CopyTarget, values: Vec<Value>) -> Result<bool, SqlError> {
        self.check_cancel()?;
        let mut row = vec![Value::Null; target.defaults.len()];
        for (slot, default) in row.iter_mut().zip(&target.defaults) {
            if let Some(b) = default { *slot = eval(&Execution::new(self), b, &[], &[])?; }
        }
        for (field,(&i, mut value)) in target.slots.iter().zip(values).enumerate() {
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
                            return Err(SqlError::new("42701", format!("column \"{}\" specified more than once", id.name)));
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
