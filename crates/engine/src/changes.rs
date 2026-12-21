//! Statement-local RETURNING relations. Materialize each writer once,
//! including unreferenced writers. Reads of a modified base relation
//! use its pre-statement image, distinct from the RETURNING relation.
use super::*;

#[derive(Default)]
pub(super) struct Changes {
    pub results:BTreeMap<String,(Option<Vec<join::Slot>>,Vec<Row>)>,
    pub prior:BTreeMap<u32,Vec<Row>>,
}

impl Engine {
    fn publish_change(&self,c:&sql::Cte,columns:Option<Vec<Column>>,rows:Vec<Row>) -> Result<(),SqlError> {
        let mut slots = None;
        if let Some(cols) = columns {
            if c.columns.len()>cols.len() {
                return Err(SqlError::at("42P10",format!("WITH query \"{}\" has {} columns available but {} columns specified",
                    c.name.name,cols.len(),c.columns.len()),c.name.position));
            }
            let mut list = Vec::new();
            for (i,col) in cols.into_iter().enumerate() {
                let ty = if self.objects.types.contains_key(&col.type_oid) { Type::Named(col.type_oid) }
                    else { parameter_type(col.type_oid)? };
                list.push(join::Slot { name:c.columns.get(i).map_or(col.name,|id|id.name.clone()),
                    table:c.name.name.clone(),ty,wire:None,typmod:col.type_modifier,origin:None });
            }
            slots = Some(list);
        }
        let mut frame = self.changes.try_borrow_mut().map_err(|_|no_transaction())?;
        if frame.results.insert(c.name.name.clone(),(slots,rows)).is_some() {
            return Err(SqlError::at("42712",format!("WITH query name \"{}\" specified more than once",c.name.name),c.name.position));
        }
        Ok(())
    }

    /// Check the entire statement before invoking any triggers or defaults.
    pub(super) fn describe_changes(&self,ctes:&[sql::Cte],body:&Statement) -> Result<Option<Vec<Column>>,SqlError> {
        let saved = std::mem::take(&mut *self.changes.try_borrow_mut().map_err(|_|no_transaction())?);
        let result = (|| {
            for c in ctes {
                let cols = match &c.change {
                    Some(stmt) => self.analyze(stmt)?,
                    None => Some(self.result_columns(&self.plan(&c.query,None,None)?)),
                };
                self.publish_change(c,cols,Vec::new())?;
            }
            self.analyze(body)
        })();
        *self.changes.try_borrow_mut().map_err(|_|no_transaction())? = saved;
        result
    }

    pub(super) fn with_changes(&mut self,ctes:&[sql::Cte],body:&Statement) -> Result<QueryResult,SqlError> {
        self.describe_changes(ctes,body)?;
        let saved = std::mem::take(self.changes.get_mut());
        let result = (|| {
            for c in ctes {
                if let Some(stmt) = &c.change {
                    let name = match stmt.as_ref() {
                        Statement::Insert(s)=>&s.table,
                        Statement::Delete(s)=>&s.table.name,
                        Statement::Update(s)=>&s.table.name,
                        Statement::Merge(s)=>&s.table.name,
                        _=>return Err(no_transaction()),
                    };
                    let t = self.writable(name)?;
                    let oid = t.oid;
                    if !self.changes.try_borrow().map_err(|_|no_transaction())?.prior.contains_key(&oid) {
                        let rows = t.scan(&self.tx()?,self.cancel.as_deref())?;
                        self.changes.get_mut().prior.insert(oid,rows.into_iter().map(|(_,r)|r).collect());
                    }
                    let result = self.run(stmt)?;
                    self.publish_change(c,result.columns,result.typed_rows)?;
                } else {
                    let plan = self.plan(&c.query,None,None)?;
                    let rows = plan.execute(&Execution::new(self),&[])?;
                    self.publish_change(c,Some(self.result_columns(&plan)),rows)?;
                }
            }
            self.run(body)
        })();
        *self.changes.get_mut() = saved;
        result
    }
}
