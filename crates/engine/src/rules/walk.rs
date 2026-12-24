//! A walk over the parsed statement of a rule: every relation that it names
//! and every expression in it, in an order that depends only on the text.

use sql::{Expr, FromItem, InsertSource, JoinCondition, QualifiedName, Select, SelectItem, Statement, TableRef};
use types::SqlError;
use crate::views::{children, window_exprs};

/// A place that names a relation.
pub(super) enum Relation<'a> {
    /// What the statement writes, with the columns it names. An `INSERT` has
    /// no alias to take, so none is offered for it.
    Target { name: &'a mut QualifiedName, columns: Vec<&'a mut String>,
             spelled: Option<(&'a mut Option<String>, &'a mut Vec<String>)> },
    /// An entry of a FROM list.
    Read(&'a mut TableRef),
}

pub(super) struct Visit<'v> {
    pub relation: &'v mut dyn FnMut(Relation<'_>) -> Result<(), SqlError>,
    /// Returns whether it replaced the node, whose children are then skipped.
    pub expr: &'v mut dyn FnMut(&mut Expr) -> Result<bool, SqlError>,
}

enum Node<'a> { Query(&'a mut Select), Expr(&'a mut Expr), From(&'a mut FromItem) }

fn items<'a>(list: &'a mut [SelectItem], pending: &mut Vec<Node<'a>>) {
    for item in list.iter_mut() {
        if let SelectItem::Expr { expr, .. } = item { pending.push(Node::Expr(expr)); }
    }
}

fn run<'a>(mut pending: Vec<Node<'a>>, visit: &mut Visit<'_>) -> Result<(), SqlError> {
    // The stack gives up the last first; this order is as good as any.
    while let Some(node) = pending.pop() {
        match node {
            Node::Expr(e) => {
                if (visit.expr)(e)? { continue; }
                let mut expressions = Vec::new();
                let mut queries = Vec::new();
                children(e, &mut expressions, &mut queries);
                pending.extend(expressions.into_iter().map(Node::Expr));
                pending.extend(queries.into_iter().map(Node::Query));
            }
            Node::From(f) => {
                let mut tables = vec![&mut f.first];
                for join in &mut f.joins {
                    tables.push(&mut join.table);
                    if let JoinCondition::On(e) = &mut join.condition { pending.push(Node::Expr(e)); }
                }
                for r in tables {
                    if r.nested.is_some() {
                        pending.extend(r.nested.iter_mut().map(|inner| Node::From(&mut **inner)));
                    } else if r.derived.is_some() {
                        pending.extend(r.derived.iter_mut().map(|q| Node::Query(&mut **q)));
                    } else if r.function.is_some() {
                        if let Some((e, _)) = &mut r.function { pending.push(Node::Expr(e)); }
                        pending.extend(r.rows_from.iter_mut().map(Node::Expr));
                    } else {
                        (visit.relation)(Relation::Read(r))?;
                    }
                }
            }
            Node::Query(s) => {
                if !s.ctes.is_empty() {
                    return Err(SqlError::new("0A000", "WITH is not supported in a rule".to_string()));
                }
                if let Some(set) = &mut s.set {
                    let sql::Compound { left, right, rows, .. } = &mut **set;
                    pending.push(Node::Query(left));
                    pending.push(Node::Query(right));
                    pending.extend(rows.iter_mut().flatten().map(Node::Query));
                }
                items(&mut s.items, &mut pending);
                pending.extend(s.from.iter_mut().map(Node::From));
                let mut expressions = Vec::new();
                for (_, w) in &mut s.windows { window_exprs(w, &mut expressions); }
                pending.extend(expressions.into_iter().map(Node::Expr));
                pending.extend(s.filter.iter_mut().map(Node::Expr));
                pending.extend(s.having.iter_mut().map(Node::Expr));
                pending.extend(s.group_by.iter_mut().map(Node::Expr));
                pending.extend(s.order_by.iter_mut().map(|o| Node::Expr(&mut o.expr)));
                pending.extend(s.distinct.iter_mut().flatten().map(Node::Expr));
                pending.extend(s.limit.iter_mut().map(Node::Expr));
                pending.extend(s.offset.iter_mut().map(Node::Expr));
            }
        }
    }
    Ok(())
}

pub(super) fn expression(e: &mut Expr, visit: &mut Visit<'_>) -> Result<(), SqlError> {
    run(vec![Node::Expr(e)], visit)
}

pub(super) fn query(s: &mut Select, visit: &mut Visit<'_>) -> Result<(), SqlError> {
    run(vec![Node::Query(s)], visit)
}

/// One action. What it writes comes first.
pub(super) fn statement(s: &mut Statement, visit: &mut Visit<'_>) -> Result<(), SqlError> {
    let mut pending = Vec::new();
    match s {
        Statement::Select(q) => pending.push(Node::Query(q)),
        Statement::Insert(i) => {
            let columns = i.columns.iter_mut().flatten().map(|c| &mut c.name).collect();
            (visit.relation)(Relation::Target { name: &mut i.table, columns, spelled: None })?;
            match &mut i.source {
                InsertSource::Select(q) => pending.push(Node::Query(q)),
                InsertSource::Values(rows) => pending.extend(rows.iter_mut().flatten().map(Node::Expr)),
                _ => {}
            }
            pending.extend(i.places.iter_mut().flatten().map(Node::Expr));
            if let Some(c) = &mut i.conflict {
                pending.extend(c.assignments.iter_mut().map(|a| Node::Expr(&mut a.value)));
                pending.extend(c.filter.iter_mut().map(Node::Expr));
            }
            items(&mut i.returning, &mut pending);
        }
        Statement::Update(u) => {
            let columns = u.assignments.iter_mut().map(|a| {
                pending.push(Node::Expr(&mut a.value));
                &mut a.column.name
            }).collect();
            (visit.relation)(Relation::Target { name: &mut u.table.name, columns,
                spelled: Some((&mut u.table.alias, &mut u.table.known)) })?;
            pending.extend(u.from.iter_mut().map(Node::From));
            pending.extend(u.filter.iter_mut().map(Node::Expr));
            items(&mut u.returning, &mut pending);
        }
        Statement::Delete(d) => {
            (visit.relation)(Relation::Target { name: &mut d.table.name, columns: Vec::new(),
                spelled: Some((&mut d.table.alias, &mut d.table.known)) })?;
            pending.extend(d.from.iter_mut().map(Node::From));
            pending.extend(d.filter.iter_mut().map(Node::Expr));
            items(&mut d.returning, &mut pending);
        }
        _ => {}
    }
    run(pending, visit)
}
