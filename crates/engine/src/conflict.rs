//! ON CONFLICT resolves arbiters during analysis. Probe only those
//! indexes after BEFORE INSERT has produced the final EXCLUDED tuple.
use super::*;

pub(super) fn target(s: &Insert) -> sql::TableRef {
    sql::TableRef { sample: None, column_types:Vec::new(), item_columns: Vec::new(), lateral:false, rows_from:Vec::new(), name:s.table.clone(),alias:s.alias.clone(),columns:Vec::new(),derived:None,function:None,system_columns:s.system_columns, known: Vec::new(), only: false, nested: None }
}

#[derive(Clone)]
pub(super) struct Conflict {
    pub selected: BTreeSet<usize>,
    indexes: Vec<index::Index>,
    /// No target: every unique index decides, also those a partition has of its own.
    every: bool,
    pub assignments: Vec<(usize,Bound)>,
    pub filter: Option<Bound>,
}

impl Engine {
    pub(super) fn bind_conflict(&self, s: &Insert) -> Result<Option<Conflict>,SqlError> {
        let Some(c) = &s.conflict else { return Ok(None); };
        let table = self.lookup(&s.table)?;
        let mut keys = BTreeSet::new();
        let mut expressions = Vec::new();
        for e in &c.columns {
            if let ExprKind::Column {name,..} = &e.kind {
                keys.insert(table.column_index(name).ok_or_else(||
                    SqlError::at("42703",format!("column \"{}\" does not exist",name),e.position))?);
            } else { expressions.push(self.settled(table,e,"transform expression")?.1); }
        }
        let predicate = match &c.predicate {
            Some(e) => Some(self.settled(table,e,"transform expression")?.1),
            None => None,
        };
        let mut indexes = Vec::new();
        let (base,inferred) = if c.constraint.is_none() && table.view.is_some() {
            self.arbiters(table,keys.clone())?
        } else { (table,keys.clone()) };
        for x in &base.indexes {
            if !x.unique() { continue; }
            if let Some(id) = &c.constraint {
                if x.owner == index::Owner::None || x.spec.name != id.name { continue; }
            }
            if !c.columns.is_empty() {
                if x.extra.options.exclude || !x.implied(&access::terms(predicate.as_ref())) ||
                    x.keys.len()!=inferred.len().saturating_add(expressions.len()) ||
                    !inferred.iter().all(|i|x.keys.contains(i)) ||
                    !expressions.iter().all(|e|x.extra.expressions.values().any(|(_,b)|b==e)) { continue; }
            }
            if x.extra.options.mode.is_some() {
                return Err(SqlError::new("55000","ON CONFLICT does not support deferrable unique constraints/exclusion constraints as arbiters".to_string()));
            }
            if x.extra.options.exclude && !c.assignments.is_empty() {
                return Err(SqlError::new("42809","ON CONFLICT DO UPDATE not supported with exclusion constraints".to_string()));
            }
            indexes.push(x.clone());
        }
        if indexes.is_empty() {
            if let Some(id) = &c.constraint {
                return Err(SqlError::new("42704",format!("constraint \"{}\" for table \"{}\" does not exist",id.name,table.name)));
            }
            if !c.columns.is_empty() {
                return Err(SqlError::new("42P10","there is no unique or exclusion constraint matching the ON CONFLICT specification".to_string()));
            }
        }
        for b in expressions.iter().chain(predicate.iter()) { keys.extend(constraints::references(b)); }
        if c.constraint.is_some() {
            for x in &indexes { keys.extend(x.keys.iter().copied()); }
        }
        if !keys.is_empty() { self.table_right(table,"select",&keys.iter().copied().collect::<Vec<_>>())?; }
        // The conflicting row and EXCLUDED carry no system columns.
        let plain = sql::TableRef { system_columns:0, ..target(s) };
        let mut scope = Scope::table(table,&plain)?;
        if !c.assignments.is_empty() {
            let mut excluded = target(s);
            excluded.alias = Some("excluded".to_string());
            scope.append(Scope::table(table,&excluded)?)?;
        }
        let bind = || self.assignments(table,&scope,&c.assignments,&c.filter);
        let single = self.images.try_borrow().map_err(|_|no_transaction())?.single;
        let (filter,assignments) = if single { bind()? } else { self.between_writes(table,bind)? };
        let width=table.columns.len();
        let mut reads=BTreeSet::new();
        for b in filter.iter().chain(assignments.iter().map(|(_,b)|b)) {
            b.read_columns(scope.columns.len(),&mut reads);
        }
        for i in reads { keys.insert(if i<width { i } else { i.saturating_sub(width) }); }
        Ok(Some(Conflict { every:c.constraint.is_none() && c.columns.is_empty(),selected:keys,indexes,filter,assignments }))
    }
}

impl Conflict {
    /// The same clause for a partition `leaf` of `table`.
    pub fn within(&self,db:&Engine,table:&Table,leaf:&Table) -> Conflict {
        let indexes=if self.every { leaf.indexes.iter().filter(|x|x.unique() && x.extra.options.mode.is_none()).cloned().collect() }
            else { self.indexes.iter().filter_map(|x|db.descended(table,&x.spec.name,leaf).cloned()).collect() };
        Conflict { indexes,..self.clone() }
    }

    /// The names of the arbiters that a conflict target chose.
    pub fn arbiters(&self) -> Vec<&str> {
        if self.every { return Vec::new(); }
        self.indexes.iter().map(|x|x.spec.name.as_str()).collect()
    }

    /// The row's key in each arbiter, made before the transaction is borrowed.
    pub fn keys(&self,db:&Engine,row:&[Value]) -> Result<Vec<Option<Row>>,SqlError> {
        self.indexes.iter().map(|x|x.key(db,row)).collect()
    }

    pub fn find(&self,tx: &Txn, keys: &[Option<Row>]) -> Result<Option<store::Tid>,SqlError> {
        for (x,key) in self.indexes.iter().zip(keys) {
            let Some(key) = key else { continue; };
            if !x.extra.options.nulls_equal && key.iter().any(Value::is_null) { continue; }
            let mut found = None;
            tx.range(x.oid,btree::Bound::Included(key),btree::Bound::Included(key),
                btree::Direction::Forward,|_,tid| { found = Some(tid); Ok(false) })?;
            if found.is_some() { return Ok(found); }
        }
        Ok(None)
    }
}
