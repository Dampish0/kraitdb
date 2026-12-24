//! Turning a write to a relation with rules into the statements that run.
//!
//! An action joins a derived table, `__r`, that selects what the write would
//! have done: its `__new_N` and `__old_N` columns are what the action's text
//! calls `NEW` and `OLD`. So an action runs once, over all the rows, as in
//! PostgreSQL.

use std::collections::BTreeSet;
use std::sync::Arc;
use sql::{Delete, Expr, ExprKind, FromItem, Insert, InsertSource, Principal, RuleDef, Select, SelectItem, Statement, Update};
use types::SqlError;
use super::{invalid, walk, Rule, DEPTH, DELETE, INSERT, UPDATE};
use crate::catalog::{ColumnDef, Table};
use crate::query::Plan;
use crate::{Column, Engine, QueryResult};

/// The write that the session asked for.
#[derive(Clone, Copy)]
pub(crate) enum Original<'a> { Insert(&'a Insert), Update(&'a Update), Delete(&'a Delete) }

impl<'a> Original<'a> {
    fn event(self) -> u8 {
        match self { Original::Insert(_) => INSERT, Original::Update(_) => UPDATE, Original::Delete(_) => DELETE }
    }
    fn verb(self) -> &'static str {
        match self { Original::Insert(_) => "INSERT", Original::Update(_) => "UPDATE", Original::Delete(_) => "DELETE" }
    }
    fn returning(self) -> &'a [SelectItem] {
        match self { Original::Insert(s) => &s.returning, Original::Update(s) => &s.returning, Original::Delete(s) => &s.returning }
    }
    /// Its RETURNING, for the action that gives the rows, and what follows it.
    fn handed(self, principal: &Principal) -> Vec<sql::Handed> {
        let (table, from, rest) = match self {
            Original::Insert(s) => (crate::conflict::target(s), Vec::new(), &s.handed),
            Original::Update(s) => (s.table.clone(), s.from.clone(), &s.handed),
            Original::Delete(s) => (s.table.clone(), s.from.clone(), &s.handed),
        };
        let own = sql::Handed { table, from, items: self.returning().to_vec(), principal: principal.clone() };
        std::iter::once(own).chain(rest.iter().cloned()).collect()
    }
}

/// What rewriting needs to know of the relation.
struct Target {
    oid: u32,
    name: String,
    view: bool,
    columns: Vec<ColumnDef>,
}

impl Target {
    fn of(t: &Table) -> Target {
        Target { oid: t.oid, name: t.name.clone(), view: t.view.is_some(), columns: t.columns.clone() }
    }
    fn index(&self, name: &str) -> Option<usize> { self.columns.iter().position(|c| c.name == name) }
}

fn expression(kind: ExprKind, under: usize) -> Expr { Expr { kind, position: 0, height: under.saturating_add(1) } }

pub(super) fn column(table: &str, name: &str) -> Expr {
    expression(ExprKind::Column { table: Some(table.to_string()), name: name.to_string() }, 0)
}

fn and(left: Option<Expr>, right: Option<Expr>) -> Option<Expr> {
    match (left, right) {
        (Some(left), Some(right)) => {
            let under = left.height.max(right.height);
            Some(expression(ExprKind::Binary { op: sql::BinaryOp::And, left: Box::new(left), right: Box::new(right) }, under))
        }
        (left, right) => left.or(right),
    }
}

/// A SELECT of `items` from `from`, keeping the rows for which `filter` holds.
fn select(items: Vec<Expr>, names: Vec<String>, from: Vec<FromItem>, filter: Option<Expr>) -> Select {
    let items = items.into_iter().zip(names).map(|(expr, name)| SelectItem::Expr { expr, alias: Some(name) }).collect();
    Select { items, from, filter, ..Select::default() }
}

/// `(query) alias(columns)` as an entry of a FROM list.
fn derived(query: Select, alias: &str, columns: Vec<String>) -> Result<FromItem, SqlError> {
    let Some(Statement::Select(mut template)) = sql::parse("select 1 from (select 1) t")?.pop() else { return Err(invalid()); };
    let mut item = template.from.pop().ok_or_else(invalid)?;
    item.first.derived = Some(Box::new(query));
    item.first.alias = Some(alias.to_string());
    item.first.columns = columns.into_iter().map(|name| sql::Ident { name, position: 0 }).collect();
    Ok(item)
}

/// Each `NEW.column` and `OLD.column` replaced by what `with` gives for it.
fn replace<'w>(with: &'w mut dyn FnMut(bool, &str) -> Result<Expr, SqlError>)
    -> impl FnMut(&mut Expr) -> Result<bool, SqlError> + 'w {
    move |e: &mut Expr| {
        let ExprKind::Column { table: Some(table), name } = &e.kind else { return Ok(false); };
        if table != "new" && table != "old" { return Ok(false); }
        let position = e.position;
        *e = with(table == "new", name)?;
        e.position = position;
        Ok(true)
    }
}

/// Have the relations in the subqueries of `e` checked as `principal`, except
/// in those that another role is set for.
fn answer_for(e: &mut Expr, principal: &Principal) -> Result<(), SqlError> {
    let mut mark = |e: &mut Expr| -> Result<bool, SqlError> {
        let query = match &mut e.kind {
            ExprKind::Scalar(q) | ExprKind::ArrayQuery(q) | ExprKind::Exists(q) => q,
            ExprKind::Quantified { query, .. } => query,
            _ => return Ok(false),
        };
        if query.principal.is_none() { query.principal = Some(principal.clone()); }
        Ok(false)
    };
    walk::expression(e, &mut walk::Visit { relation: &mut keep, expr: &mut mark })
}

fn keep(_: walk::Relation<'_>) -> Result<(), SqlError> { Ok(()) }

/// The columns of `NEW` and of `OLD` that an action and its rule's condition
/// read.
fn needs(action: &mut Statement, qual: &mut Option<Expr>, table: &Target) -> Result<(BTreeSet<usize>, BTreeSet<usize>), SqlError> {
    let (mut new, mut old) = (BTreeSet::new(), BTreeSet::new());
    let mut note = |e: &mut Expr| -> Result<bool, SqlError> {
        if let ExprKind::Column { table: Some(t), name } = &e.kind {
            if let Some(i) = table.index(name) {
                if t == "new" { new.insert(i); } else if t == "old" { old.insert(i); }
            }
        }
        Ok(false)
    };
    walk::statement(action, &mut walk::Visit { relation: &mut keep, expr: &mut note })?;
    if let Some(q) = qual { walk::expression(q, &mut walk::Visit { relation: &mut keep, expr: &mut note })?; }
    Ok((new, old))
}

/// The action joined to `__r`, with the rule's condition. A list of rows in
/// VALUES gives one statement for each.
fn joined(db: &Engine, mut action: Statement, mut qual: Option<Expr>, source: Select, table: &Target)
    -> Result<Vec<Statement>, SqlError> {
    let mut with = |new: bool, name: &str| -> Result<Expr, SqlError> {
        let i = table.index(name).ok_or_else(invalid)?;
        Ok(column("__r", &format!("__{}_{}", if new { "new" } else { "old" }, i)))
    };
    {
        let mut put = replace(&mut with);
        walk::statement(&mut action, &mut walk::Visit { relation: &mut keep, expr: &mut put })?;
        if let Some(q) = &mut qual { walk::expression(q, &mut walk::Visit { relation: &mut keep, expr: &mut put })?; }
    }
    let rows = derived(source, "__r", Vec::new())?;
    Ok(match action {
        Statement::Select(mut q) => {
            q.from.push(rows);
            q.filter = and(q.filter.take(), qual);
            vec![Statement::Select(q)]
        }
        Statement::Update(mut u) => {
            u.from.push(rows);
            u.filter = and(u.filter.take(), qual);
            vec![Statement::Update(u)]
        }
        Statement::Delete(mut d) => {
            d.from.push(rows);
            d.filter = and(d.filter.take(), qual);
            vec![Statement::Delete(d)]
        }
        Statement::Insert(mut i) => {
            let target = Target::of(db.lookup(&i.table)?);
            let mut columns: Vec<usize> = match &i.columns {
                Some(names) => names.iter().filter_map(|c| target.index(&c.name)).collect(),
                None => (0..target.columns.len()).collect(),
            };
            let source = std::mem::replace(&mut i.source, InsertSource::DefaultValues);
            let selects = match source {
                InsertSource::Select(mut q) => {
                    q.from.push(rows);
                    q.filter = and(q.filter.take(), qual);
                    vec![*q]
                }
                InsertSource::Values(values) => values.into_iter().map(|row| {
                    let items: Vec<Expr> = row.into_iter().enumerate().map(|(n, e)| match e.kind {
                        ExprKind::Default => columns.get(n).and_then(|&c| target.columns.get(c))
                            .map_or_else(|| expression(ExprKind::Null, 0), default_of),
                        _ => e,
                    }).collect();
                    Select { items: items.into_iter().map(|expr| SelectItem::Expr { expr, alias: None }).collect(),
                        from: vec![rows.clone()], filter: qual.clone(), ..Select::default() }
                }).collect(),
                _ => {
                    // DEFAULT VALUES, once for each row: name one column.
                    columns = vec![0];
                    let first = target.columns.first().ok_or_else(invalid)?;
                    i.columns = Some(vec![sql::Ident { name: first.name.clone(), position: 0 }]);
                    vec![Select { items: vec![SelectItem::Expr { expr: default_of(first), alias: None }],
                        from: vec![rows], filter: qual, ..Select::default() }]
                }
            };
            selects.into_iter().map(|q| {
                let mut one = i.clone();
                one.source = InsertSource::Select(Box::new(q));
                Statement::Insert(one)
            }).collect()
        }
        Statement::Notify(channel, payload) => vec![Statement::Notify(channel, payload)],
        _ => return Err(invalid()),
    })
}

fn default_of(c: &ColumnDef) -> Expr { c.default.clone().unwrap_or_else(|| expression(ExprKind::Null, 0)) }

/// The columns of the relation that a statement writes, for its `*`.
fn all_columns(db: &Engine, name: &sql::QualifiedName) -> Result<Vec<String>, SqlError> {
    Ok(db.lookup(name)?.columns.iter().map(|c| c.name.clone()).collect())
}

/// Write out each `*` that would otherwise take in the columns of `__r`, and
/// `NEW.*` and `OLD.*`.
pub(super) fn expand(db: &Engine, def: &mut RuleDef) -> Result<(), SqlError> {
    let row = all_columns(db, &def.table)?;
    let items = |list: &mut Vec<SelectItem>, star: &[(String, String)]| {
        let mut out = Vec::new();
        for item in std::mem::take(list) {
            let (table, position) = match &item {
                SelectItem::Wildcard { position } => (None, *position),
                SelectItem::TableWildcard { table, position } => (Some(table.clone()), *position),
                _ => { out.push(item); continue; }
            };
            let mut push = |t: &str, name: &str| {
                let mut e = column(t, name);
                e.position = position;
                out.push(SelectItem::Expr { expr: e, alias: None });
            };
            match table.as_deref() {
                Some(t @ ("new" | "old")) => for name in &row { push(t, name); },
                Some(t) if star.iter().any(|(own, _)| own == t) =>
                    for (t, name) in star.iter().filter(|(own, _)| own == t) { push(t, name); },
                None if !star.is_empty() => for (t, name) in star { push(t, name); },
                _ => out.push(item),
            }
        }
        *list = out;
    };
    let whole = |values: &mut Vec<Expr>| {
        let mut out = Vec::new();
        for e in std::mem::take(values) {
            match &e.kind {
                ExprKind::Column { table: Some(t), name } if name == sql::WHOLE_ROW && (t == "new" || t == "old") =>
                    for name in &row { let mut c = column(t, name); c.position = e.position; out.push(c); },
                _ => out.push(e),
            }
        }
        *values = out;
    };
    // The target's own columns, as `*` in RETURNING means them.
    let own = |name: &sql::QualifiedName, alias: Option<&String>| -> Result<Vec<(String, String)>, SqlError> {
        let shown = alias.unwrap_or(&name.name);
        Ok(all_columns(db, name)?.into_iter().map(|c| (shown.clone(), c)).collect())
    };
    for action in &mut def.actions {
        match action {
            Statement::Select(q) => {
                // Without names to write out, `*` takes each FROM entry's.
                let entries: Vec<String> = q.from.iter().flat_map(|f| f.tables()).map(|r| r.alias.clone().unwrap_or_else(|| r.name.name.clone())).collect();
                if !entries.is_empty() && q.items.iter().any(|i| matches!(i, SelectItem::Wildcard { .. })) {
                    q.items = q.items.drain(..).flat_map(|item| match item {
                        SelectItem::Wildcard { position } => entries.iter()
                            .map(|t| SelectItem::TableWildcard { table: t.clone(), position }).collect(),
                        other => vec![other],
                    }).collect();
                }
                items(&mut q.items, &[]);
            }
            Statement::Insert(i) => {
                let own = own(&i.table, i.alias.as_ref())?;
                items(&mut i.returning, &own);
                match &mut i.source {
                    InsertSource::Values(rows) => for row in rows { whole(row); },
                    InsertSource::Select(q) => {
                        if q.items.iter().any(|x| matches!(x, SelectItem::Wildcard { .. })) {
                            let entries: Vec<String> = q.from.iter().flat_map(|f| f.tables())
                                .map(|r| r.alias.clone().unwrap_or_else(|| r.name.name.clone())).collect();
                            q.items = q.items.drain(..).flat_map(|item| match item {
                                SelectItem::Wildcard { position } => entries.iter()
                                    .map(|t| SelectItem::TableWildcard { table: t.clone(), position }).collect(),
                                other => vec![other],
                            }).collect();
                        }
                        items(&mut q.items, &[]);
                    }
                    _ => {}
                }
            }
            Statement::Update(u) => {
                let own = own(&u.table.name, u.table.alias.as_ref())?;
                items(&mut u.returning, &own);
            }
            Statement::Delete(d) => {
                let own = own(&d.table.name, d.table.alias.as_ref())?;
                items(&mut d.returning, &own);
            }
            _ => {}
        }
    }
    Ok(())
}

/// The original's columns that a source can be made of.
struct Written {
    targets: Vec<usize>,
}

impl Engine {
    /// The columns that an INSERT gives values, in order.
    fn rule_targets(&self, s: &Insert, table: &Target) -> Result<Written, SqlError> {
        let targets = match &s.columns {
            Some(columns) => columns.iter().map(|c| table.index(&c.name).ok_or_else(|| SqlError::at("42703",
                format!("column \"{}\" of relation \"{}\" does not exist", c.name, table.name), c.position)))
                .collect::<Result<Vec<_>, _>>()?,
            None => {
                let n = match &s.source {
                    InsertSource::Values(rows) => rows.first().map_or(0, |r| r.len()),
                    InsertSource::Select(q) => self.plan(q, None, None)?.targets.len(),
                    _ => 0,
                };
                (0..table.columns.len().min(n)).collect()
            }
        };
        Ok(Written { targets })
    }

    fn typed(&self, e: Expr, c: &ColumnDef) -> Result<Expr, SqlError> {
        let oid = if c.domain != 0 { c.domain } else { c.ty.oid() };
        let Some(label) = self.full_label(oid) else { return Ok(e); };
        let type_name = sql::parse_type(&label)?;
        let under = e.height;
        Ok(expression(ExprKind::Cast { operand: Box::new(e), type_name }, under))
    }

    /// What `__r` selects for the columns in `new` and `old`, read with the
    /// rights and policies of `writer`. [`Engine::rule_access`] has
    /// checked its rights; it needs none to the other columns of `OLD`.
    /// The slots in `carried` are of its other sources, for RETURNING.
    fn rule_rows(&self, original: Original<'_>, table: &Target, new: &BTreeSet<usize>, old: &BTreeSet<usize>, carried: &BTreeSet<usize>,
                 writer: &Principal) -> Result<Select, SqlError> {
        let mut source = self.rule_source(original, table, new, old)?;
        for i in carried {
            source.items.push(SelectItem::Expr { expr: column(crate::bind::SLOT, &i.to_string()), alias: Some(format!("__from_{}", i)) });
        }
        source.principal = Some(writer.clone());
        if let (Original::Update(s), false) = (original, table.view) {
            // Its policies for UPDATE hide rows from the rules, too.
            if self.protected_as(self.rule_table(table.oid)?, writer.role) {
                let name = s.table.alias.clone().unwrap_or_else(|| s.table.name.name.clone());
                source.locks = vec![sql::RowLock { strength: 2, targets: vec![sql::Ident { name, position: 0 }], nowait: false, skip: false }];
            }
        }
        Ok(source)
    }

    /// What `__r` selects for the columns in `new` and `old`.
    fn rule_source(&self, original: Original<'_>, table: &Target, new: &BTreeSet<usize>, old: &BTreeSet<usize>)
        -> Result<Select, SqlError> {
        let new_names = || new.iter().map(|i| format!("__new_{}", i));
        let names: Vec<String> = new_names().chain(old.iter().map(|i| format!("__old_{}", i))).collect();
        let dummy = || (vec![expression(ExprKind::Number("1".to_string()), 0)], vec!["__dummy".to_string()]);
        let columns = |indexes: &BTreeSet<usize>| -> Result<Vec<&ColumnDef>, SqlError> {
            indexes.iter().map(|&i| table.columns.get(i).ok_or_else(invalid)).collect()
        };
        match original {
            Original::Insert(s) => {
                let written = self.rule_targets(s, table)?;
                let value = |i: usize, row: &[Expr]| -> Result<Expr, SqlError> {
                    let c = table.columns.get(i).ok_or_else(invalid)?;
                    let given = written.targets.iter().position(|&t| t == i).and_then(|p| row.get(p))
                        .filter(|e| !matches!(e.kind, ExprKind::Default));
                    self.typed(given.cloned().unwrap_or_else(|| default_of(c)), c)
                };
                let row_of = |row: &[Expr], from: Vec<FromItem>| -> Result<Select, SqlError> {
                    let items = new.iter().map(|&i| value(i, row)).collect::<Result<Vec<_>, _>>()?;
                    let (items, names) = if items.is_empty() { dummy() } else { (items, names.clone()) };
                    Ok(select(items, names, from, None))
                };
                match &s.source {
                    InsertSource::Values(rows) => {
                        let mut selects = rows.iter().map(|r| row_of(r, Vec::new())).collect::<Result<Vec<_>, _>>()?.into_iter();
                        let left = selects.next().ok_or_else(invalid)?;
                        let Some(right) = selects.next() else { return Ok(left); };
                        let set = sql::Compound { op: sql::SetOp::Union, all: true, left, right,
                            rows: Some(selects.collect()), height: 1 };
                        Ok(Select { set: Some(Box::new(set)), ..Select::default() })
                    }
                    InsertSource::Select(q) => {
                        let aliases: Vec<String> = (0..written.targets.len()).map(|p| format!("__c{}", p)).collect();
                        let row: Vec<Expr> = aliases.iter().map(|a| column("__s", a)).collect();
                        let from = derived((**q).clone(), "__s", aliases)?;
                        row_of(&row, vec![from])
                    }
                    _ => row_of(&[], Vec::new()),
                }
            }
            Original::Update(s) => {
                let shown = s.table.alias.clone().unwrap_or_else(|| s.table.name.name.clone());
                let mut items = Vec::new();
                for c in columns(new)? {
                    let set = s.assignments.iter().rev().find(|a| a.column.name == c.name);
                    items.push(match set {
                        Some(a) if matches!(a.value.kind, ExprKind::Default) => self.typed(default_of(c), c)?,
                        Some(a) => self.typed(a.value.clone(), c)?,
                        None => column(&shown, &c.name),
                    });
                }
                for c in columns(old)? { items.push(column(&shown, &c.name)); }
                let (items, names) = if items.is_empty() { dummy() } else { (items, names) };
                let mut from = vec![FromItem { first: s.table.clone(), joins: Vec::new() }];
                from.extend(s.from.iter().cloned());
                Ok(select(items, names, from, s.filter.clone()))
            }
            Original::Delete(s) => {
                let shown = s.table.alias.clone().unwrap_or_else(|| s.table.name.name.clone());
                let items: Vec<Expr> = columns(old)?.iter().map(|c| column(&shown, &c.name)).collect();
                let (items, names) = if items.is_empty() { dummy() } else { (items, names) };
                let mut from = vec![FromItem { first: s.table.clone(), joins: Vec::new() }];
                from.extend(s.from.iter().cloned());
                Ok(select(items, names, from, s.filter.clone()))
            }
        }
    }

    /// Bind what `def` would run, so CREATE RULE refuses what could not.
    pub(super) fn check_rule(&self, def: &RuleDef, rel: u32) -> Result<(), SqlError> {
        let table = Target::of(self.rule_table(rel)?);
        let all: BTreeSet<usize> = (0..table.columns.len()).collect();
        // Every column of both rows, typed, from the relation itself.
        let source = || -> Result<Select, SqlError> {
            let shown = def.table.name.clone();
            let items: Vec<Expr> = all.iter().chain(&all).filter_map(|&i| table.columns.get(i))
                .map(|c| column(&shown, &c.name)).collect();
            let names = all.iter().map(|i| format!("__new_{}", i)).chain(all.iter().map(|i| format!("__old_{}", i))).collect();
            let Some(Statement::Select(mut q)) = sql::parse("select 1 from t")?.pop() else { return Err(invalid()); };
            let mut from = q.from.pop().ok_or_else(invalid)?;
            from.first.name = def.table.clone();
            Ok(select(items, names, vec![from], None))
        };
        if let Some(qual) = &def.qual {
            let probe = Statement::Select(select(vec![expression(ExprKind::Number("1".to_string()), 0)],
                vec!["__dummy".to_string()], Vec::new(), None));
            for statement in joined(self, probe, Some(qual.clone()), source()?, &table)? {
                if let Statement::Select(q) = statement { self.plan(&q, None, None)?; }
            }
        }
        for action in &def.actions {
            for statement in joined(self, action.clone(), None, source()?, &table)? {
                let listed = match &statement {
                    Statement::Insert(s) => !s.returning.is_empty(),
                    Statement::Update(s) => !s.returning.is_empty(),
                    Statement::Delete(s) => !s.returning.is_empty(),
                    _ => false,
                };
                if listed { self.check_returned(&statement, &source()?, &table)?; }
                match statement {
                    Statement::Select(q) => { self.plan(&q, None, None)?; }
                    Statement::Insert(s) => { self.bind_insert(&s)?; }
                    Statement::Update(s) => { self.bind_update(&s)?; }
                    Statement::Delete(s) => { self.bind_delete(&s)?; }
                    _ => {}
                }
            }
        }
        Ok(())
    }

    /// A rule's RETURNING list stands for the relation's columns, so each
    /// entry must have the type of its column.
    fn check_returned(&self, action: &Statement, source: &Select, table: &Target) -> Result<(), SqlError> {
        let want = self.result_columns(&self.plan(source, None, None)?);
        let Some(got) = self.analyze(action)? else { return Ok(()); };
        let label = |oid: u32| self.type_label(oid).or_else(|| crate::builtin::format_type(oid, None))
            .unwrap_or_else(|| oid.to_string());
        for (n, ((g, w), c)) in got.iter().zip(&want).zip(&table.columns).enumerate() {
            let entry = n.saturating_add(1);
            if g.type_oid != w.type_oid {
                return Err(SqlError::new("42P17", format!("RETURNING list's entry {} has different type from column \"{}\"", entry, c.name))
                    .with_detail(format!("RETURNING list entry has type {}, but column \"{}\" has type {}.",
                        label(g.type_oid), c.name, label(w.type_oid))));
            }
            if g.type_modifier != w.type_modifier {
                return Err(SqlError::new("42P17", format!("RETURNING list's entry {} has different size from column \"{}\"", entry, c.name)));
            }
        }
        Ok(())
    }

    /// Who the text of a rule on `table` speaks for.
    fn author(&self, table: &Target, rule: &Rule) -> Principal {
        Principal { role: self.owner_id(table.oid), path: Some(rule.path.clone()), cleared: false }
    }

    /// The original, leaving out what the conditional INSTEAD rules take.
    fn unless_taken(&self, original: Original<'_>, table: &Target, rules: &[(Arc<Rule>, RuleDef)]) -> Result<Statement, SqlError> {
        let own = self.path_now();
        let mut conditions = Vec::new();
        for (r, d) in rules {
            let Some(q) = d.qual.as_ref().filter(|_| r.instead) else { continue; };
            let mut q = q.clone();
            answer_for(&mut q, &self.author(table, r))?;
            conditions.push((q, Some(r.path.clone())));
        }
        let not_true = |q: Expr| {
            let under = q.height;
            expression(ExprKind::IsBool { operand: Box::new(q), value: Some(true), negated: true }, under)
        };
        let substituted = |mut q: Expr, with: &mut dyn FnMut(bool, &str) -> Result<Expr, SqlError>| -> Result<Expr, SqlError> {
            walk::expression(&mut q, &mut walk::Visit { relation: &mut keep, expr: &mut replace(with) })?;
            Ok(q)
        };
        Ok(match original {
            Original::Insert(s) => {
                let written = self.rule_targets(s, table)?;
                let targets = if written.targets.is_empty() { vec![0] } else { written.targets };
                let mut new: BTreeSet<usize> = targets.iter().copied().collect();
                let mut filter = None;
                for (q, path) in conditions {
                    let q = substituted(q, &mut |_, name| {
                        let i = table.index(name).ok_or_else(invalid)?;
                        new.insert(i);
                        Ok(column("__r", &format!("__new_{}", i)))
                    })?;
                    filter = and(filter, Some(not_true(self.written_under(q, &path, &own))));
                }
                let from = derived(self.rule_source(original, table, &new, &BTreeSet::new())?, "__r", Vec::new())?;
                let items = targets.iter().map(|i| column("__r", &format!("__new_{}", i))).collect();
                let names = targets.iter().map(|i| format!("__new_{}", i)).collect();
                let mut s = s.clone();
                s.columns = Some(targets.iter().filter_map(|&i| table.columns.get(i))
                    .map(|c| sql::Ident { name: c.name.clone(), position: 0 }).collect());
                s.places = Vec::new();
                s.source = InsertSource::Select(Box::new(select(items, names, vec![from], filter)));
                Statement::Insert(s)
            }
            Original::Update(s) => {
                let shown = s.table.alias.clone().unwrap_or_else(|| s.table.name.name.clone());
                let mut changed = s.clone();
                for (q, path) in conditions {
                    let q = substituted(q, &mut |new, name| {
                        let set = s.assignments.iter().rev().find(|a| a.column.name == name).filter(|_| new);
                        let c = table.index(name).and_then(|i| table.columns.get(i)).ok_or_else(invalid)?;
                        let value = match set {
                            Some(a) if matches!(a.value.kind, ExprKind::Default) => self.typed(default_of(c), c)?,
                            Some(a) => self.typed(a.value.clone(), c)?,
                            None => return Ok(column(&shown, name)),
                        };
                        Ok(self.written_under(value, &own, &path))
                    })?;
                    changed.filter = and(changed.filter.take(), Some(not_true(self.written_under(q, &path, &own))));
                }
                Statement::Update(changed)
            }
            Original::Delete(s) => {
                let shown = s.table.alias.clone().unwrap_or_else(|| s.table.name.name.clone());
                let mut changed = s.clone();
                for (q, path) in conditions {
                    let q = substituted(q, &mut |_, name| Ok(column(&shown, name)))?;
                    changed.filter = and(changed.filter.take(), Some(not_true(self.written_under(q, &path, &own))));
                }
                Statement::Delete(changed)
            }
        })
    }

    /// What a rule's action returns for the original's RETURNING, which `plan`
    /// binds: the entries of the action's own `list`, which stand for the
    /// relation's columns, and the columns in `carried` of the other sources.
    /// What the original doesn't read is left out.
    fn rule_returning(&self, table: &Target, list: &[SelectItem], plan: &Plan) -> Result<(Vec<SelectItem>, BTreeSet<usize>), SqlError> {
        if plan.system_columns() > 0 {
            return Err(SqlError::new("0A000", format!("RETURNING of system columns is not supported for relation \"{}\", which has rules", table.name)));
        }
        let read = plan.listed();
        let mut out = Vec::new();
        let mut carried = BTreeSet::new();
        for i in 0..plan.row_width() {
            let expr = if !read.contains(&i) { expression(ExprKind::Null, 0) }
                else if i < table.columns.len() {
                    match list.get(i) { Some(SelectItem::Expr { expr, .. }) => expr.clone(), _ => return Err(invalid()) }
                } else {
                    carried.insert(i);
                    column("__r", &format!("__from_{}", i))
                };
            out.push(SelectItem::Expr { expr, alias: None });
        }
        Ok((out, carried))
    }

    /// Refuse what the writer may not do to the relation or read in its
    /// statement, all of which is bound here with its own rights: the actions
    /// run as the relation's owner. Gives the plan of RETURNING.
    fn rule_access(&self, original: Original<'_>, table: &Target) -> Result<Option<Plan>, SqlError> {
        let returned = || match original {
            Original::Insert(s) => self.returning(&crate::conflict::target(s), &[], &s.returning),
            Original::Update(s) => self.returning(&s.table, &s.from, &s.returning),
            Original::Delete(s) => self.returning(&s.table, &s.from, &s.returning),
        };
        match original {
            Original::Insert(s) if table.view => {
                self.table_right(self.rule_table(table.oid)?, "insert", &[])?;
                let written = self.rule_targets(s, table)?.targets.into_iter().collect();
                self.plan(&self.rule_source(original, table, &written, &BTreeSet::new())?, None, None)?;
            }
            Original::Insert(s) => { self.bind_insert(s)?; self.bind_conflict(s)?; }
            Original::Update(s) => { self.bind_update(s)?; }
            Original::Delete(s) => { self.bind_delete(s)?; }
        }
        returned()
    }

    /// The columns that a write to a view with rules returns. It binds the
    /// parameters, too. `None` for a table, which is described as usual.
    pub(crate) fn describe_ruled(&self, original: Original<'_>, rel: u32) -> Result<Option<Option<Vec<Column>>>, SqlError> {
        let table = Target::of(self.rule_table(rel)?);
        if !table.view { return Ok(None); }
        Ok(Some(self.rule_access(original, &table)?.map(|p| self.result_columns(&p))))
    }

    /// Run one statement that a rule made, as the relation's owner.
    fn run_action(&mut self, statement: &Statement, rel: u32, event: u8, author: &Principal) -> Result<QueryResult, SqlError> {
        self.advance()?;
        let saved = self.objects.rules.active.clone();
        self.objects.rules.active.push((rel, event));
        let role = self.view_role.replace(Some(author.role));
        let path = self.set_path(author.path.clone());
        let result = self.run_statement(statement);
        self.set_path(path);
        self.view_role.set(role);
        self.objects.rules.active = saved;
        // Its positions are in the rule's text, not the client's.
        result.map_err(|e| SqlError { position: None, ..e })
    }

    /// Refuse the rules that PostgreSQL can't use for a write in a statement
    /// with WITH: in its list only one unconditional INSTEAD action will do,
    /// and in its body only one statement may come of the write.
    pub(crate) fn check_rules_in_with(&self, statement: &Statement, listed: bool) -> Result<(), SqlError> {
        let (name, event) = match statement {
            Statement::Insert(s) => (&s.table, INSERT),
            Statement::Update(s) => (&s.table.name, UPDATE),
            Statement::Delete(s) => (&s.table.name, DELETE),
            _ => return Ok(()),
        };
        let Some(rel) = self.ruled(name, event)? else { return Ok(()); };
        let mut rules = Vec::new();
        for (_, rule) in self.rules_on(rel, event) { rules.push((super::definition(&rule.source)?, rule)); }
        let unconditional = rules.iter().any(|(d, r)| r.instead && d.qual.is_none());
        let queries = rules.iter().map(|(d, _)| d.actions.len()).sum::<usize>() + usize::from(!unconditional);
        let refuse = |what: &str| Err(SqlError::new("0A000", what.to_string()));
        if !listed {
            if queries > 1 { return refuse("WITH cannot be used in a query that is rewritten by rules into multiple queries"); }
            return Ok(());
        }
        for (d, r) in &rules {
            if !r.instead { return refuse("DO ALSO rules are not supported for data-modifying statements in WITH"); }
            if d.qual.is_some() { return refuse("conditional DO INSTEAD rules are not supported for data-modifying statements in WITH"); }
            if d.actions.is_empty() { return refuse("DO INSTEAD NOTHING rules are not supported for data-modifying statements in WITH"); }
            if matches!(d.actions.first(), Some(Statement::Notify(..))) {
                return refuse("DO INSTEAD NOTIFY rules are not supported for data-modifying statements in WITH");
            }
        }
        if queries > 1 { return refuse("multi-statement DO INSTEAD rules are not supported for data-modifying statements in WITH"); }
        Ok(())
    }

    /// Carry out a write to the relation `rel` through its rules.
    pub(crate) fn rewrite(&mut self, rel: u32, original: Original<'_>) -> Result<QueryResult, SqlError> {
        // The writes are not the ones that the statement's text shows.
        if self.tx()?.private_writer() {
            self.tx()?.deny();
            return Err(SqlError::new("25006", format!("cannot execute {} in a read-only transaction", original.verb())));
        }
        let event = original.event();
        let table = Target::of(self.rule_table(rel)?);
        if self.objects.rules.active.contains(&(rel, event)) {
            return Err(SqlError::new("42P17", format!("infinite recursion detected in rules for relation \"{}\"", table.name)));
        }
        if self.objects.rules.active.len() >= DEPTH {
            return Err(SqlError::new("54001", "stack depth limit exceeded".to_string()));
        }
        let replica = self.settings.current("session_replication_role")?.as_deref() == Some("replica");
        let mut rules = Vec::new();
        for (_, rule) in self.rules_on(rel, event) {
            if !super::fires(rule.enabled, replica) { continue; }
            let def = self.current_rule(&rule)?;
            rules.push((rule, def));
        }
        let unconditional = rules.iter().any(|(r, d)| r.instead && d.qual.is_none());
        let conditional = rules.iter().any(|(r, d)| r.instead && d.qual.is_some());
        if let Original::Insert(s) = original {
            let acts = [INSERT, UPDATE].iter().any(|&e| self.rules_on(rel, e).iter().any(|(_, r)| {
                super::definition(&r.source).map_or(true, |d| !d.actions.is_empty())
            }));
            if s.conflict.is_some() && acts {
                return Err(SqlError::new("0A000",
                    "INSERT with ON CONFLICT clause cannot be used with table that has INSERT or UPDATE rules".to_string()));
            }
        }
        if table.view && conditional && !unconditional {
            let (doing, verb) = match original {
                Original::Insert(_) => ("insert into", "inserting into"),
                Original::Update(_) => ("update", "updating"),
                Original::Delete(_) => ("delete from", "deleting from"),
            };
            return Err(SqlError::new("55000", format!("cannot {} view \"{}\"", doing, table.name))
                .with_detail("Views with conditional DO INSTEAD rules are not automatically updatable.".to_string())
                .with_hint(format!("To enable {} the view, provide an INSTEAD OF {} trigger or an unconditional ON {} DO INSTEAD rule.",
                    verb, original.verb(), original.verb())));
        }
        let asked = !original.returning().is_empty();
        let provider = rules.iter().enumerate().filter(|(_, (r, d))| r.instead && d.qual.is_none())
            .flat_map(|(n, (_, d))| d.actions.iter().enumerate().map(move |(m, a)| (n, m, a)))
            .find(|(_, _, a)| !returned(a).is_empty()).map(|(n, m, _)| (n, m));
        if asked && (unconditional && provider.is_none() || !unconditional && conditional) {
            return Err(SqlError::new("0A000", format!("cannot perform {} RETURNING on relation \"{}\"", original.verb(), table.name))
                .with_hint(format!("You need an unconditional ON {} DO INSTEAD rule with a RETURNING clause.", original.verb())));
        }
        let writer = Principal { role: self.relation_role(), path: self.path_now(), cleared: true };
        let wanted = self.rule_access(original, &table)?;
        // An INSERT runs before its rules' actions, the others after them.
        let mut ran = None;
        if !unconditional && event == INSERT { ran = Some(self.run_original(original, &table, &rules)?); }
        let mut notices = Vec::new();
        let mut returned_rows = None;
        let mut count = 0usize;
        for (n, (rule, def)) in rules.iter().enumerate() {
            let author = self.author(&table, rule);
            for (m, action) in def.actions.iter().enumerate() {
                let (mut action, mut qual) = (action.clone(), def.qual.clone());
                let (new, old) = needs(&mut action, &mut qual, &table)?;
                let provides = asked && provider == Some((n, m));
                let (list, carried) = match &wanted {
                    Some(plan) if provides => self.rule_returning(&table, returned(&action), plan)?,
                    _ => (Vec::new(), BTreeSet::new()),
                };
                let handed = if provides { original.handed(&writer) } else { Vec::new() };
                match &mut action {
                    Statement::Insert(_) if !carried.is_empty() => return Err(SqlError::new("0A000",
                        format!("RETURNING cannot read other relations than \"{}\", whose rule inserts", table.name))),
                    Statement::Insert(s) => { s.returning = list; s.handed = handed; }
                    Statement::Update(s) => { s.returning = list; s.handed = handed; }
                    Statement::Delete(s) => { s.returning = list; s.handed = handed; }
                    _ => {}
                }
                let source = self.rule_rows(original, &table, &new, &old, &carried, &writer)?;
                let mut done = 0usize;
                let mut kept: Option<QueryResult> = None;
                for statement in joined(self, action, qual, source, &table)? {
                    let same = match &statement {
                        Statement::Insert(_) => event == INSERT,
                        Statement::Update(_) => event == UPDATE,
                        Statement::Delete(_) => event == DELETE,
                        _ => false,
                    };
                    let mut result = self.run_action(&statement, rel, event, &author)?;
                    notices.append(&mut result.notices);
                    if same && rule.instead { done = done.saturating_add(affected(&result)); count = done; }
                    if provides {
                        match &mut kept {
                            Some(first) => { first.rows.append(&mut result.rows); first.typed_rows.append(&mut result.typed_rows); }
                            None => kept = Some(result),
                        }
                    }
                }
                if provides { returned_rows = kept; }
            }
        }
        if !unconditional && event != INSERT { ran = Some(self.run_original(original, &table, &rules)?); }
        let tag = |count: usize| if event == INSERT { format!("INSERT 0 {}", count) } else { format!("{} {}", original.verb(), count) };
        let mut result = match (ran, returned_rows) {
            (Some(result), _) => result,
            (None, Some(mut result)) => { result.tag = tag(count); result }
            (None, None) => QueryResult::command(tag(count)),
        };
        result.notices.append(&mut notices);
        Ok(result)
    }

    fn run_original(&mut self, original: Original<'_>, table: &Target, rules: &[(Arc<Rule>, RuleDef)])
        -> Result<QueryResult, SqlError> {
        self.advance()?;
        let changed = if rules.iter().any(|(r, d)| r.instead && d.qual.is_some()) {
            Some(self.unless_taken(original, table, rules)?)
        } else { None };
        // The conditions may read columns that the writer may not. What the
        // writer reads was checked before.
        let cleared = self.cleared.replace(changed.is_some());
        let result = self.run_unless_taken(&changed, original);
        self.cleared.set(cleared);
        result
    }

    fn run_unless_taken(&mut self, changed: &Option<Statement>, original: Original<'_>) -> Result<QueryResult, SqlError> {
        match (changed, original) {
            (Some(Statement::Insert(s)), _) | (None, Original::Insert(s)) => self.insert_bound(s, &self.bind_insert(s)?),
            (Some(Statement::Update(s)), _) | (None, Original::Update(s)) => {
                let (filter, values) = self.bind_update(s)?;
                self.update_bound(s, &filter, &values)
            }
            (Some(Statement::Delete(s)), _) | (None, Original::Delete(s)) => {
                let filter = self.bind_delete(s)?;
                self.delete_bound(s, &filter)
            }
            _ => Err(invalid()),
        }
    }
}

fn returned(action: &Statement) -> &[SelectItem] {
    match action {
        Statement::Insert(s) => &s.returning,
        Statement::Update(s) => &s.returning,
        Statement::Delete(s) => &s.returning,
        _ => &[],
    }
}

/// The rows that a command tag counts.
fn affected(result: &QueryResult) -> usize {
    result.tag.rsplit(' ').next().and_then(|n| n.parse().ok()).unwrap_or(0)
}
