//! `WHERE CURRENT OF cursor`. A cursor's rows are materialized, so a simple
//! query's cursor also keeps each row's table and tid, and the condition
//! becomes a comparison of `tableoid` and `ctid` with those.
use super::*;
use sql::{Expr, ExprKind, Select, TableRef};
use std::sync::Arc;

/// The table name that the parser gives the column of `CURRENT OF name`.
const MARK: &str = "\0current of";

/// Where the rows of an updatable cursor came from.
pub(super) struct Updatable {
    /// The scanned tables, those that `FOR UPDATE` names if any do.
    pub tables: Vec<u32>,
    pub locked: bool,
    /// The physical file of each table that a row came from. VACUUM FULL
    /// replaces it, and the addresses below then mean other rows.
    pub files: Vec<(u32,Option<u32>)>,
    /// For each row of the cursor, `tableoid` and `ctid` of each table.
    pub rows: Vec<Vec<(Option<String>,Option<String>)>>,
}

/// What a cursor knows about the row that it is on.
pub(super) struct Place {
    /// Opened by an earlier transaction, `WITH HOLD`.
    pub held: bool,
    pub row: Option<usize>,
    pub updatable: Option<Arc<Updatable>>,
}

/// The cursor that a condition names, if it is `CURRENT OF`.
pub(super) fn named(filter:&Option<Expr>) -> Option<(&str,usize)> {
    match filter {
        Some(Expr { kind: ExprKind::Column { table: Some(t), name }, position, .. }) if t == MARK => Some((name,*position)),
        _ => None,
    }
}

fn quoted(name:&str) -> String { format!("\"{}\"",name.replace('"',"\"\"")) }

/// The items of `SELECT list`.
fn items(list:&str) -> Result<Vec<SelectItem>,SqlError> {
    match sql::parse(&format!("SELECT {}",list))?.into_iter().next() {
        Some(Statement::Select(s)) => Ok(s.items),
        _ => Err(no_transaction()),
    }
}

fn state(message:String) -> SqlError { SqlError::new("24000",message) }

impl Engine {
    /// The query that also returns where each row is, the tables it does that
    /// for and whether they are locked. None for a query whose cursor
    /// PostgreSQL would not update through.
    pub(super) fn updatable_query(&self, s:&Select) -> Result<Option<(Select,Vec<u32>,bool)>,SqlError> {
        if s.set.is_some() || s.distinct.is_some() || !s.group_by.is_empty() || !s.sets.is_empty()
            || s.having.is_some() || !s.ctes.is_empty() { return Ok(None); }
        let locked = !s.locks.is_empty();
        if !locked && (s.from.len() != 1 || s.from.iter().any(|f| !f.joins.is_empty())) { return Ok(None); }
        let mut tables = Vec::new();
        let mut list = Vec::new();
        for r in s.from.iter().flat_map(|f| std::iter::once(&f.first).chain(f.joins.iter().map(|j| &j.table))) {
            if r.nested.is_some() { return Ok(None); }
            if r.function.is_some() || r.derived.is_some() || r.name.schema.is_none() && self.transitions.contains(&r.name.name) {
                return Ok(None);
            }
            let alias = r.alias.as_ref().unwrap_or(&r.name.name);
            if locked && !s.locks.iter().any(|l| l.targets.is_empty() || l.targets.iter().any(|id| &id.name == alias)) { continue; }
            let Ok(t) = self.lookup(&r.name) else { return Ok(None); };
            if t.view.is_some() || t.oid < 16384 { return Ok(None); }
            if !locked && !self.ordered_by_index(t,s) { return Ok(None); }
            tables.push(t.oid);
            list.push(format!("{0}.tableoid, {0}.ctid",quoted(alias)));
        }
        if tables.is_empty() { return Ok(None); }
        let mut augmented = s.clone();
        augmented.items.extend(items(&list.join(", "))?);
        for f in &mut augmented.from {
            f.first.system_columns = 2;
            for j in &mut f.joins { j.table.system_columns = 2; }
        }
        Ok(Some((augmented,tables,locked)))
    }

    /// Whether PostgreSQL would read the table in the query's order, without
    /// the sort that makes a cursor not updatable.
    fn ordered_by_index(&self, t:&Table, s:&Select) -> bool {
        let Some(first) = s.order_by.first() else { return true; };
        let columns: Vec<Option<usize>> = s.order_by.iter().map(|o| match &o.expr.kind {
            ExprKind::Column { name, .. } if o.descending == first.descending => t.column_index(name),
            _ => None,
        }).collect();
        std::iter::once(&t.primary_key).chain(t.indexes.iter().map(|x| &x.keys))
            .any(|keys| keys.len() >= columns.len() && columns.iter().zip(keys).all(|(c,k)| *c == Some(*k)))
    }

    /// The portal that `CURRENT OF name` means: the value of a procedural
    /// variable of that name, or the name itself.
    fn portal_name(&self, name:&str, position:usize) -> Result<String,SqlError> {
        let Some(bound) = self.local(None,None,name,position)? else { return Ok(name.to_string()); };
        match eval(&query::Execution::new(self),&bound,&[],&[])? {
            Value::Text(portal) => Ok(portal),
            Value::Null => Err(SqlError::new("42704",format!("cursor variable \"{}\" is null",name))),
            _ => Err(SqlError::new("42804",format!("variable \"{}\" is not of type refcursor",name))),
        }
    }

    /// The condition that stands for `CURRENT OF`, if `filter` is one.
    pub(super) fn current_of(&self, filter:&Option<Expr>, target:&TableRef) -> Result<Option<Expr>,SqlError> {
        let Some((name,position)) = named(filter) else { return Ok(None); };
        let name = self.portal_name(name,position)?;
        let table = self.writable(&target.name)?;
        if table.view.is_some() {
            return Err(SqlError::new("0A000","WHERE CURRENT OF on a view is not implemented".to_string()));
        }
        let place = self.temporary.cursors.place(&name)?;
        if place.held { return Err(state(format!("cursor \"{}\" is held from a previous transaction",name))); }
        // PostgreSQL wants the cursor to scan each partition that the
        // statement would write, and reports the first that it doesn't.
        let below = |a:&Table,b:u32| a.oid == b || self.above(a).iter().any(|t| t.oid == b) || self.ancestors(a).contains(&b);
        let leaves: Vec<&Table> = self.members(table,target.only).into_iter().map(|m| m.table).collect();
        let shown = |t:Option<&&Table>| t.map_or_else(|| table.name.clone(),|t| t.name.clone());
        let not_simple = |t:String| state(format!("cursor \"{}\" is not a simply updatable scan of table \"{}\"",name,t));
        let found = place.updatable.ok_or_else(|| not_simple(shown(leaves.first())))?;
        let uncovered = leaves.iter().find(|leaf| !found.tables.iter().any(|&oid| below(leaf,oid)));
        if let Some(leaf) = uncovered {
            if found.locked {
                return Err(state(format!("cursor \"{}\" does not have a FOR UPDATE/SHARE reference to table \"{}\"",name,leaf.name)));
            }
            return Err(not_simple(leaf.name.clone()));
        }
        let db = self.tx()?;
        if found.files.iter().any(|&(rel,file)| matches!((file,db.relation_file(rel)),(Some(a),Some(b)) if a != b)) {
            return Err(SqlError::new("40001","could not serialize access due to concurrent update".to_string()));
        }
        let mut matched = found.tables.iter().enumerate()
            .filter(|(_,&oid)| leaves.iter().any(|leaf| below(leaf,oid))).map(|(i,_)| i);
        let index = match (matched.next(),matched.next()) {
            (Some(i),None) => i,
            (_,_) if found.locked => return Err(state(format!("cursor \"{}\" has multiple FOR UPDATE/SHARE references to table \"{}\"",name,shown(leaves.first())))),
            _ => return Err(not_simple(shown(leaves.first()))),
        };
        let row = place.row.ok_or_else(|| state(format!("cursor \"{}\" is not positioned on a row",name)))?;
        let alias = quoted(target.alias.as_ref().unwrap_or(&target.name.name));
        // An outer join's row may have none of this table.
        let condition = match found.rows.get(row).and_then(|r| r.get(index)) {
            Some((Some(oid),Some(tid))) => format!("{0}.tableoid = '{1}'::oid AND {0}.ctid = '{2}'::tid",alias,oid,tid),
            _ => "false".to_string(),
        };
        match items(&condition)?.into_iter().next() {
            Some(SelectItem::Expr { expr, .. }) => Ok(Some(expr)),
            _ => Err(no_transaction()),
        }
    }

    /// `UPDATE` with its `CURRENT OF` resolved.
    pub(super) fn update_current(&mut self, s:&sql::Update) -> Result<QueryResult,SqlError> {
        if let Some(done) = self.update_convalidated(s)? { return Ok(done); }
        match self.current_of(&s.filter,&s.table)? {
            Some(filter) => {
                let mut s = s.clone();
                s.filter = Some(filter);
                s.table.system_columns = 2;
                self.update(&s)
            }
            None => self.update(s),
        }
    }

    pub(super) fn delete_current(&mut self, s:&sql::Delete) -> Result<QueryResult,SqlError> {
        match self.current_of(&s.filter,&s.table)? {
            Some(filter) => {
                let mut s = s.clone();
                s.filter = Some(filter);
                s.table.system_columns = 2;
                self.delete(&s)
            }
            None => self.delete(s),
        }
    }
}
