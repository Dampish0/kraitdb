//! COPY FROM uses one append undo record for the whole stream. The session
//! must end its batch with rollback on any read, conversion or row error.
use super::*;

pub struct CopyTarget {
    table: String,
    defaults: Vec<Option<Bound>>,
    pub columns: Vec<(String, Type)>,
    slots: Vec<usize>,
}

impl Engine {
    pub fn copy_target(&mut self, name: &QualifiedName, list: &Option<Vec<sql::Ident>>) -> Result<CopyTarget, SqlError> {
        let table = self.lookup(name)?;
        let mut slots = Vec::new();
        if let Some(list) = list {
            for id in list {
                let i = table.column_index(&id.name).ok_or_else(|| SqlError::new("42703",
                    format!("column \"{}\" of relation \"{}\" does not exist", id.name, table.name)))?;
                if slots.contains(&i) {
                    return Err(SqlError::new("42701", format!("column \"{}\" specified more than once", id.name)));
                }
                slots.push(i);
            }
        } else {
            slots.extend(0..table.columns.len());
        }
        let mut defaults = Vec::new();
        for (i,c) in table.columns.iter().enumerate() {
            defaults.push(if slots.contains(&i) { None } else { Some(bind_default(c)?) });
        }
        let columns = slots.iter().filter_map(|&i| table.columns.get(i)).map(|c| (c.name.clone(),c.ty)).collect();
        let undo = Undo::Appended { table: name.name.clone(), len: table.scan().len() };
        self.batch.as_mut().ok_or_else(|| SqlError::new("XX000", String::from("COPY outside batch")))?.push(undo);
        Ok(CopyTarget { table: name.name.clone(), defaults, columns, slots })
    }

    pub fn copy_row(&mut self, target: &CopyTarget, values: Vec<Value>) -> Result<(), SqlError> {
        self.check_cancel()?;
        let mut row = vec![Value::Null; target.defaults.len()];
        for (slot, default) in row.iter_mut().zip(&target.defaults) {
            if let Some(b) = default { *slot = eval(&Execution::new(self), b, &[], &[])?; }
        }
        for (&i, value) in target.slots.iter().zip(values) {
            if let Some(slot) = row.get_mut(i) { *slot = value; }
        }
        let table = self.tables.get_mut(&target.table).ok_or_else(|| SqlError::new("42P01", String::from("table disappeared")))?;
        table.insert(check_row(table, row)?)
    }

    /// Convert table COPY TO to a projection, preserving order and column names.
    pub fn copy_source(&self, source: &sql::CopySource) -> Result<QueryResult, SqlError> {
        match source {
            sql::CopySource::Query(q) => self.select(q),
            sql::CopySource::Table(name, list) => {
                let mut query = Select::default();
                let first = sql::TableRef { name: name.clone(), alias: None, columns: Vec::new(), derived: None };
                query.from.push(sql::FromItem { first, joins: Vec::new() });
                if let Some(list) = list {
                    let mut seen = BTreeSet::new();
                    for id in list {
                        if !seen.insert(id.name.clone()) {
                            return Err(SqlError::new("42701", format!("column \"{}\" specified more than once", id.name)));
                        }
                        let kind = ExprKind::Column { table: None, name: id.name.clone() };
                        let expr = sql::Expr { kind, position: id.position, height: 1 };
                        query.items.push(SelectItem::Expr { expr, alias: None });
                    }
                } else {
                    query.items.push(SelectItem::Wildcard { position: name.position });
                }
                self.select(&query)
            }
        }
    }
}
