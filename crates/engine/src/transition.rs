//! Transition tables: the rows that a statement removed and added, which the
//! function of an AFTER trigger with REFERENCING reads as relations. Rows are
//! kept only for a queue that has such a trigger.
use super::*;
use plpgsql::Trigger;
use std::sync::Arc;

/// What a statement wrote: the event, the old row and the new row.
#[derive(Default)]
pub(super) struct Captured(Vec<(&'static str,Option<Row>,Option<Row>)>);

impl Captured {
    pub fn push(&mut self, op:&'static str, old:Option<Row>, new:Option<Row>) { self.0.push((op,old,new)); }

    pub fn append(&mut self, other:&mut Captured) { self.0.append(&mut other.0); }

    /// A row that an UPDATE moved to another partition was updated, although
    /// the partitions deleted and inserted it.
    pub fn moved(&mut self) { for r in &mut self.0 { r.0 = "UPDATE"; } }

    fn rows(&self, op:&str, new:bool) -> Arc<Vec<Row>> {
        Arc::new(self.0.iter().filter(|r| r.0 == op)
            .filter_map(|r| if new { r.2.clone() } else { r.1.clone() }).collect())
    }
}

/// The relations that one trigger call sees, by name.
#[derive(Clone,Default)]
pub(super) struct Relations {
    /// The table whose row type the relations have.
    table: u32,
    names: BTreeMap<String,Arc<Vec<Row>>>,
}

impl Relations {
    pub fn contains(&self, name:&str) -> bool { self.names.contains_key(name) }

    pub fn rows(&self, name:&str) -> Result<Vec<Row>,SqlError> {
        Ok(self.names.get(name).ok_or_else(no_transaction)?.to_vec())
    }

    /// Distinguishes the cached plans of one function: the same query has
    /// other columns when another table's trigger calls it.
    pub fn shape(&self) -> String {
        if self.names.is_empty() { return String::new(); }
        format!("{}:{:?}",self.table,self.names.keys().collect::<Vec<_>>())
    }
}

/// Which relations a trigger asks for, and of which event.
#[derive(Clone,PartialEq,Eq,PartialOrd,Ord)]
pub(super) struct Wants {
    table: u32,
    op: &'static str,
    old: Option<String>,
    new: Option<String>,
}

impl Wants {
    pub fn of(t:&Trigger, op:&str) -> Option<Wants> {
        if t.referencing.is_empty() { return None; }
        let op = ["INSERT","UPDATE","DELETE"].into_iter().find(|o| *o == op)?;
        Some(Wants { table:t.table_oid, op, old:t.old_table().map(str::to_string), new:t.new_table().map(str::to_string) })
    }

    pub fn relations(&self, captured:&Captured) -> Relations {
        let mut names = BTreeMap::new();
        for (name,new) in [(&self.old,false),(&self.new,true)] {
            if let Some(name) = name { names.insert(name.clone(),captured.rows(self.op,new)); }
        }
        Relations { table:self.table, names }
    }
}

/// Whether any of these triggers needs old rows, and new rows.
pub(super) fn kept(triggers:&[(Trigger,Option<Bound>)]) -> (bool,bool) {
    (triggers.iter().any(|(t,_)| t.old_table().is_some()),triggers.iter().any(|(t,_)| t.new_table().is_some()))
}

impl Engine {
    /// PostgreSQL's refusals of a REFERENCING clause, in its order.
    pub(super) fn check_referencing(&self, t:&Trigger, table:&Table) -> Result<(),SqlError> {
        if t.referencing.is_empty() { return Ok(()); }
        let unsupported = |m:String| SqlError::new("0A000",m);
        let invalid = |m:&str| SqlError::new("42P17",m.to_string());
        let (mut old,mut new) = (None,None);
        for (is_new,is_table,name) in &t.referencing {
            if !is_table {
                return Err(unsupported("ROW variable naming in the REFERENCING clause is not supported".to_string())
                    .with_hint("Use OLD TABLE or NEW TABLE for naming transition tables.".to_string()));
            }
            if table.view.is_some() {
                return Err(SqlError::new("42809",format!("\"{}\" is a view",table.name))
                    .with_detail("Triggers on views cannot have transition tables.".to_string()));
            }
            if t.row && table.part.parent.is_some() {
                return Err(unsupported("ROW triggers with transition tables are not supported on partitions".to_string()));
            }
            if t.row && !table.part.inherits.is_empty() {
                return Err(unsupported("ROW triggers with transition tables are not supported on inheritance children".to_string()));
            }
            if t.before { return Err(invalid("transition table name can only be specified for an AFTER trigger")); }
            if t.events.iter().any(|e| e == "TRUNCATE") {
                return Err(unsupported("TRUNCATE triggers with transition tables are not supported".to_string()));
            }
            if t.events.len() != 1 {
                return Err(unsupported("transition tables cannot be specified for triggers with more than one event".to_string()));
            }
            if !t.columns.is_empty() {
                return Err(unsupported("transition tables cannot be specified for triggers with column lists".to_string()));
            }
            let (slot,allowed,clause,only) = if *is_new { (&mut new,["INSERT","UPDATE"],"NEW TABLE","an INSERT or UPDATE") }
                else { (&mut old,["DELETE","UPDATE"],"OLD TABLE","a DELETE or UPDATE") };
            if !t.events.iter().any(|e| allowed.contains(&e.as_str())) {
                return Err(invalid(&format!("{} can only be specified for {} trigger",clause,only)));
            }
            if slot.replace(name).is_some() { return Err(invalid(&format!("{} cannot be specified multiple times",clause))); }
        }
        if old.is_some() && old == new { return Err(invalid("OLD TABLE name and NEW TABLE name cannot be the same")); }
        if t.row && table.part.key.is_some() {
            return Err(unsupported(format!("\"{}\" is a partitioned table",table.name))
                .with_detail("ROW triggers with transition tables are not supported on partitioned tables.".to_string()));
        }
        Ok(())
    }

    /// The scope of a FROM item that names a transition table.
    pub(super) fn transition_scope(&self, r:&sql::TableRef) -> Result<Option<join::Scope>,SqlError> {
        if r.name.schema.is_some() || !self.transitions.contains(&r.name.name) { return Ok(None); }
        let table = self.trigger_table(self.transitions.table)?;
        let name = r.alias.as_ref().unwrap_or(&r.name.name).clone();
        let columns = table.columns.iter().map(|c| join::Slot { wire:None,name:c.name.clone(),table:name.clone(),
            ty:c.ty,typmod:c.typmod(),origin:None }).collect();
        let mut scope = join::Scope::default();
        scope.add(name,r,columns)?;
        Ok(Some(scope))
    }
}
