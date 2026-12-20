//! ON CONFLICT resolves arbiters during analysis. Probe only those
//! indexes after BEFORE INSERT has produced the final EXCLUDED tuple.
use super::*;

pub(super) fn target(s: &Insert) -> sql::TableRef {
    sql::TableRef { lateral:false, rows_from:Vec::new(), name:s.table.clone(),alias:s.alias.clone(),columns:Vec::new(),derived:None,function:None }
}

pub(super) struct Conflict {
    pub selected: BTreeSet<usize>,
    indexes: Vec<index::Index>,
    pub assignments: Vec<(usize,Bound)>,
    pub filter: Option<Bound>,
}

impl Engine {
    pub(super) fn bind_conflict(&self, s: &Insert) -> Result<Option<Conflict>,SqlError> {
        let Some(c) = &s.conflict else { return Ok(None); };
        let table = self.lookup(&s.table)?;
        let mut keys = BTreeSet::new();
        for id in &c.columns {
            keys.insert(table.column_index(&id.name).ok_or_else(||
                SqlError::at("42703",format!("column \"{}\" does not exist",id.name),id.position))?);
        }
        let mut indexes = Vec::new();
        let (base,inferred) = if c.constraint.is_none() && table.view.is_some() {
            self.arbiters(table,keys.clone())?
        } else { (table,keys.clone()) };
        for x in &base.indexes {
            if !x.spec.unique { continue; }
            if let Some(id) = &c.constraint {
                if x.owner == index::Owner::None || x.spec.name != id.name { continue; }
            }
            if !inferred.is_empty() && (x.keys.len() != inferred.len() || !x.keys.iter().all(|i| inferred.contains(i))) { continue; }
            indexes.push(x.clone());
        }
        if indexes.is_empty() {
            if let Some(id) = &c.constraint {
                return Err(SqlError::new("42704",format!("constraint \"{}\" for table \"{}\" does not exist",id.name,table.name)));
            }
            if !keys.is_empty() {
                return Err(SqlError::new("42P10","there is no unique or exclusion constraint matching the ON CONFLICT specification".to_string()));
            }
        }
        if c.constraint.is_some() {
            for x in &indexes { keys.extend(x.keys.iter().copied()); }
        }
        if !keys.is_empty() { self.table_right(table,"select",&keys.iter().copied().collect::<Vec<_>>())?; }
        let mut scope = Scope::table(table,&target(s))?;
        if !c.assignments.is_empty() {
            let mut excluded = target(s);
            excluded.alias = Some("excluded".to_string());
            scope.append(Scope::table(table,&excluded)?)?;
        }
        let (filter,assignments) = self.assignments(table,&scope,&c.assignments,&c.filter)?;
        let width=table.columns.len();
        let mut reads=BTreeSet::new();
        for b in filter.iter().chain(assignments.iter().map(|(_,b)|b)) {
            b.read_columns(scope.columns.len(),&mut reads);
        }
        for i in reads { keys.insert(if i<width { i } else { i.saturating_sub(width) }); }
        Ok(Some(Conflict { selected:keys,indexes,filter,assignments }))
    }
}

impl Conflict {
    pub fn find(&self, tx: &Txn, row: &[Value]) -> Result<Option<store::Tid>,SqlError> {
        for x in &self.indexes {
            let key = x.key(row)?;
            if key.iter().any(Value::is_null) { continue; }
            let mut found = None;
            tx.range(x.oid,btree::Bound::Included(&key),btree::Bound::Included(&key),
                btree::Direction::Forward,|_,tid| { found = Some(tid); Ok(false) })?;
            if found.is_some() { return Ok(found); }
        }
        Ok(None)
    }
}
