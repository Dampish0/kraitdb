//! Statement-local RETURNING relations. Materialize each writer once,
//! including unreferenced writers. Reads of a modified base relation
//! use its pre-statement image, distinct from the RETURNING relation.
use super::*;
use std::sync::{Arc,Mutex};

#[derive(Default)]
pub(super) struct Changes {
    pub results:BTreeMap<String,(Option<Vec<join::Slot>>,Vec<Row>)>,
    /// By table, and whether without those that inherit from it.
    pub prior:BTreeMap<(u32,bool),Vec<Row>>,
}

/// The rows of a table that a statement writes, as they were before its first
/// write. Subqueries that run between its writes read them here. Until then,
/// and for a statement that writes a single row after they ran, it is empty
/// and the table itself is read.
#[derive(Clone,Default)]
pub(super) struct Image(Arc<Mutex<Option<Arc<Vec<Row>>>>>);

impl PartialEq for Image {
    fn eq(&self,other:&Self) -> bool { Arc::ptr_eq(&self.0,&other.0) }
}

impl std::fmt::Debug for Image {
    fn fmt(&self,f:&mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str("Image") }
}

impl Image {
    pub fn rows(&self) -> Result<Option<Arc<Vec<Row>>>,SqlError> {
        Ok(self.0.lock().map_err(|_|no_transaction())?.clone())
    }
}

/// What the running statement has to keep of the tables that it writes.
#[derive(Default)]
pub(super) struct Images {
    /// A subquery being bound runs between writes.
    between:bool,
    /// The statement inserts one row, so its checks run before every write.
    pub single:bool,
    written:BTreeSet<u32>,
    /// With what the references ask for of the system columns.
    made:BTreeMap<(u32,bool),(Image,u8)>,
}

impl Engine {
    /// Run a statement that writes with images of its own.
    pub(super) fn writing<T>(&mut self,single:bool,run:impl FnOnce(&mut Engine) -> Result<T,SqlError>) -> Result<T,SqlError> {
        let saved=std::mem::replace(self.images.get_mut(),Images { single,..Images::default() });
        let result=run(self);
        *self.images.get_mut()=saved;
        result
    }

    /// Bind expressions that are evaluated while `table` is being written.
    pub(super) fn between_writes<T>(&self,table:&Table,bind:impl FnOnce() -> Result<T,SqlError>) -> Result<T,SqlError> {
        let mut written=self.family(table);
        let mut work:Vec<u32>=table.view.iter().flat_map(|v|v.dependencies.iter().copied()).collect();
        while let Some(oid)=work.pop() {
            if written.contains(&oid) { continue; }
            written.push(oid);
            if let Some(t)=self.tables.of(oid) {
                written.extend(self.family(t));
                if let Some(v)=&t.view { work.extend(v.dependencies.iter().copied()); }
            }
        }
        let before={
            let mut images=self.images.try_borrow_mut().map_err(|_|no_transaction())?;
            images.written.extend(written);
            std::mem::replace(&mut images.between,true)
        };
        let result=bind();
        self.images.try_borrow_mut().map_err(|_|no_transaction())?.between=before;
        result
    }

    /// The image of a table with, or for true without, those that inherit from it.
    pub(super) fn image(&self,of:(u32,bool),system:u8) -> Result<Option<Image>,SqlError> {
        let mut images=self.images.try_borrow_mut().map_err(|_|no_transaction())?;
        if !images.between || !images.written.contains(&of.0) { return Ok(None); }
        let made=images.made.entry(of).or_default();
        made.1=made.1.max(system);
        Ok(Some(made.0.clone()))
    }

    /// Fill the images. The statement's first write follows.
    pub(super) fn take_images(&self) -> Result<(),SqlError> {
        let images:Vec<_>=self.images.try_borrow().map_err(|_|no_transaction())?.made.iter().map(|(&of,i)|(of,i.clone())).collect();
        for ((oid,only),(image,system)) in images {
            if image.rows()?.is_some() { continue; }
            let table=self.input_table(oid)?;
            let mut rows=Vec::new();
            for part in self.members(table,only) {
                for (tid,mut row) in part.scan(&*self.tx()?,self.cancel.as_deref())? {
                    system_columns::extend(&*self.tx()?,part.table,system,tid,&mut row)?;
                    rows.push(row);
                }
            }
            *image.0.lock().map_err(|_|no_transaction())?=Some(Arc::new(rows));
        }
        Ok(())
    }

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
        self.memory.add(crate::memory::rows_bytes(&rows))?;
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
                    for oid in self.family(self.writable(name)?) {
                        for only in [false,true] {
                            if self.changes.try_borrow().map_err(|_|no_transaction())?.prior.contains_key(&(oid,only)) { continue; }
                            let table = self.trigger_table(oid)?;
                            if only && !table.part.heirs { continue; }
                            let mut rows = Vec::new();
                            for part in self.members(table,only) {
                                rows.extend(part.scan(&self.tx()?,self.cancel.as_deref())?.into_iter().map(|(_,r)|r));
                            }
                            self.changes.get_mut().prior.insert((oid,only),rows);
                        }
                    }
                    self.check_rules_in_with(stmt,true)?;
                    let result = self.run(stmt)?;
                    self.publish_change(c,result.columns,result.typed_rows)?;
                } else {
                    let plan = self.plan(&c.query,None,None)?;
                    let rows = plan.execute(&Execution::new(self),&[])?;
                    self.publish_change(c,Some(self.result_columns(&plan)),rows)?;
                }
            }
            self.check_rules_in_with(body,false)?;
            self.run(body)
        })();
        *self.changes.get_mut() = saved;
        result
    }
}
