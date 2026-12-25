//! `pg_get_ruledef`: a rule's statement in PostgreSQL's layout, with each name
//! as it is now.

use sql::{Expr, ExprKind, FromItem, InsertSource, RuleDef, RuleEvent, Select, SelectItem, Statement, TableRef};
use types::SqlError;
use super::{walk, Rule};
use crate::catalog::ColumnDef;
use crate::system::{self, quote};
use crate::Engine;

/// The rule's relation, whose columns `NEW` and `OLD` have.
struct Row<'a> {
    name: &'a sql::QualifiedName,
    columns: Vec<ColumnDef>,
    /// Where the rule's text finds its names.
    path: sql::SearchPath,
}

/// The parts of a query as printed.
struct Parts {
    targets: Vec<String>,
    /// The column that each target is, if it is one.
    columns: Vec<Option<String>>,
    filter: Option<String>,
}

impl Engine {
    pub(crate) fn ruledef(&self, id: u32, pretty: bool) -> Option<String> {
        let rule: &Rule = self.objects.rules.list.get(&id)?;
        let def = self.current_rule(rule).ok()?;
        self.shown_rule(rule, &def, pretty).ok().flatten().or_else(|| Some(format!("{};", self.source_shown(&rule.source))))
    }

    fn shown_rule(&self, rule: &Rule, def: &RuleDef, pretty: bool) -> Result<Option<String>, SqlError> {
        let table = self.rule_table(rule.rel)?;
        let row = Row { name: &def.table, columns: table.columns.clone(), path: Some(rule.path.clone()) };
        let relation = if pretty { self.reg_name(2205, rule.rel) } else {
            format!("{}.{}", quote(self.space_name(table.schema)), quote(&table.name)) };
        let event = match def.event {
            RuleEvent::Select => "SELECT", RuleEvent::Insert => "INSERT", RuleEvent::Update => "UPDATE", RuleEvent::Delete => "DELETE",
        };
        let mut out = format!("CREATE RULE {} AS\n    ON {} TO {}", quote(&rule.name), event, relation);
        let tokens = sql::lexer::tokenize(&rule.source)?;
        if let Some(qual) = &def.qual {
            let one = Expr { kind: ExprKind::Number("1".to_string()), position: 0, height: 1 };
            let mut probe = Select { items: vec![SelectItem::Expr { expr: one, alias: None }], filter: Some(qual.clone()), ..Select::default() };
            let Some(Parts { mut filter, .. }) = self.shown_parts(&row, &mut probe, &tokens, pretty)? else { return Ok(None); };
            let Some(filter) = filter.take() else { return Ok(None); };
            out.push_str(&format!("\n   WHERE {}", filter));
        }
        out.push_str(if def.instead { " DO INSTEAD " } else { " DO " });
        if def.actions.is_empty() {
            out.push_str("NOTHING;");
            return Ok(Some(out));
        }
        let many = def.actions.len() > 1;
        if many { out.push('('); }
        for action in &def.actions {
            let Some(text) = self.shown_action(&row, action, &tokens, pretty)? else { return Ok(None); };
            if text.starts_with('\n') { out.truncate(out.trim_end_matches(' ').len()); }
            out.push_str(&text);
            out.push(';');
            if many { out.push('\n'); }
        }
        if many { out.push_str(");"); }
        Ok(Some(out))
    }

    /// `probe`'s select list and condition as printed, reading `NEW` and `OLD`.
    fn shown_parts(&self, row: &Row<'_>, probe: &mut Select, tokens: &[sql::lexer::Token], pretty: bool)
        -> Result<Option<Parts>, SqlError> {
        let from = self.shown_probe(row, probe)?;
        probe.from.push(from);
        let (_, facts) = self.noting(true, || self.stored(None, || self.under_path(&row.path, || self.plan(probe, None, None))))?;
        let mut reader = system::Reader::new(self, &facts, tokens.to_vec(), Default::default());
        let Some(tree) = reader.read(probe, true) else { return Ok(None); };
        let system::Body::Select(body) = &tree.body else { return Ok(None); };
        let print = |node: &system::Node| -> Option<String> {
            let mut printer = system::Printer::new(self, pretty);
            printer.alone(node, true)?;
            Some(rows_named(row, printer.out))
        };
        let Some(targets) = body.targets.iter().map(print).collect::<Option<Vec<_>>>() else { return Ok(None); };
        let filter = match &body.filter {
            Some(node) => match print(node) { Some(text) => Some(text), None => return Ok(None) },
            None => None,
        };
        let columns = body.targets.iter().map(|node| match &node.kind {
            system::Form::Var { name: Some(name), .. } => Some(own_name(row, name)),
            _ => None,
        }).collect();
        Ok(Some(Parts { targets, columns, filter }))
    }

    /// Replace `NEW` and `OLD` in `probe` with the columns of a `__r` to join.
    fn shown_probe(&self, row: &Row<'_>, probe: &mut Select) -> Result<FromItem, SqlError> {
        let mut put = |e: &mut Expr| -> Result<bool, SqlError> {
            let ExprKind::Column { table: Some(t), name } = &mut e.kind else { return Ok(false); };
            if t != "new" && t != "old" { return Ok(false); }
            if let Some(i) = row.columns.iter().position(|c| c.name == *name) {
                *name = format!("__{}_{}", t, i);
                *t = "__r".to_string();
            }
            Ok(true)
        };
        walk::query(probe, &mut walk::Visit { relation: &mut |_| Ok(()), expr: &mut put })?;
        let n = row.columns.len();
        let list: Vec<String> = ["new", "old"].iter().flat_map(|kind| (0..n).map(move |i| format!("__{}_{}", kind, i))).collect();
        let values: Vec<String> = ["new", "old"].iter().flat_map(|_| row.columns.iter().map(|c| format!("t.{}", quote(&c.name)))).collect();
        let text = format!("select 1 from (select {} from t as t) __r", values.join(", "));
        let Some(Statement::Select(mut query)) = sql::parse(&text)?.pop() else { return Err(super::invalid()); };
        let mut item = query.from.pop().ok_or_else(super::invalid)?;
        if let Some(inner) = &mut item.first.derived {
            if let Some(f) = inner.from.first_mut() { f.first.name = row.name.clone(); }
            for (expr, name) in inner.items.iter_mut().zip(list) {
                if let SelectItem::Expr { alias, .. } = expr { *alias = Some(name); }
            }
        }
        Ok(item)
    }

    /// A string or a null takes the type of the column that it is given to.
    fn shown_value(&self, e: &Expr, column: Option<&ColumnDef>) -> Result<Expr, SqlError> {
        let Some(c) = column.filter(|_| matches!(e.kind, ExprKind::String(_) | ExprKind::Null)) else { return Ok(e.clone()); };
        let oid = if c.domain != 0 { c.domain } else { c.ty.oid() };
        let Some(label) = self.full_label(oid) else { return Ok(e.clone()); };
        Ok(Expr { kind: ExprKind::Cast { operand: Box::new(e.clone()), type_name: sql::parse_type(&label)? },
            position: e.position, height: e.height.saturating_add(1) })
    }

    /// A query inside an action, which `level` indents.
    fn shown_query(&self, row: &Row<'_>, query: &Select, tokens: &[sql::lexer::Token], pretty: bool, level: usize, output: bool)
        -> Result<Option<String>, SqlError> {
        let query_items = query.items.clone();
        let exists = Expr { kind: ExprKind::Exists(Box::new(query.clone())), position: 0, height: 2 };
        let one = Expr { kind: ExprKind::Number("1".to_string()), position: 0, height: 1 };
        let mut probe = Select { items: vec![SelectItem::Expr { expr: one, alias: None }], filter: Some(exists), ..Select::default() };
        let from = self.shown_probe(row, &mut probe)?;
        probe.from.push(from);
        let (_, facts) = self.noting(true, || self.stored(None, || self.under_path(&row.path, || self.plan(&probe, None, None))))?;
        let mut reader = system::Reader::new(self, &facts, tokens.to_vec(), Default::default());
        let Some(tree) = reader.read(&probe, true) else { return Ok(None); };
        let system::Body::Select(body) = &tree.body else { return Ok(None); };
        let Some(system::Node { kind: system::Form::Query { query, .. }, .. }) = &body.filter else { return Ok(None); };
        let mut inner = (**query).clone();
        inner.prefix = true;
        // An INSERT gives a bare string its type, so the query doesn't show one.
        if let (false, system::Body::Select(body)) = (output, &mut inner.body) {
            for (node, item) in body.targets.iter_mut().zip(&query_items) {
                if let SelectItem::Expr { expr: Expr { kind: ExprKind::String(s), .. }, .. } = item {
                    *node = system::Node { kind: system::Form::Const(s.clone()), ty: 705, typmod: -1 };
                }
            }
        }
        let mut printer = system::Printer::new(self, pretty);
        printer.indent(level);
        // Columns are named by the target, not by the query.
        if printer.query(&inner, None, output).is_none() { return Ok(None); }
        Ok(Some(rows_named(row, printer.out)))
    }

    fn shown_from(&self, item: &TableRef) -> Result<Option<String>, SqlError> {
        if item.derived.is_some() || item.function.is_some() || item.nested.is_some() { return Ok(None); }
        let t = self.lookup(&item.name)?;
        let mut out = self.reg_name(2205, t.oid);
        if let Some(alias) = item.alias.as_ref().filter(|a| **a != t.name) { out.push_str(&format!(" {}", quote(alias))); }
        Ok(Some(out))
    }

    fn shown_action(&self, row: &Row<'_>, action: &Statement, tokens: &[sql::lexer::Token], pretty: bool)
        -> Result<Option<String>, SqlError> {
        match action {
            Statement::Notify(channel, payload) => {
                let mut out = format!("\n NOTIFY {}", quote(channel));
                if !payload.is_empty() { out.push_str(&format!(", '{}'", payload.replace('\'', "''"))); }
                Ok(Some(out))
            }
            Statement::Select(q) => self.shown_query(row, q, tokens, pretty, 0, true),
            Statement::Insert(i) => {
                if i.conflict.is_some() || i.overriding.is_some() { return Ok(None); }
                let t = self.lookup(&i.table)?;
                let mut out = format!(" INSERT INTO {}", self.reg_name(2205, t.oid));
                if let Some(alias) = &i.alias { out.push_str(&format!(" AS {}", quote(alias))); }
                if matches!(i.source, InsertSource::DefaultValues) {
                    out.push_str(" DEFAULT VALUES");
                } else {
                    let given = match &i.source {
                        InsertSource::Values(rows) => rows.first().map_or(0, |r| r.len()),
                        InsertSource::Select(q) => q.items.len(),
                        _ => 0,
                    };
                    let targets: Vec<&ColumnDef> = match &i.columns {
                        Some(names) => names.iter().filter_map(|n| t.columns.iter().find(|c| c.name == n.name)).collect(),
                        None => t.columns.iter().take(given).collect(),
                    };
                    let list: Vec<String> = targets.iter().map(|c| quote(&c.name)).collect();
                    out.push_str(&format!(" ({})", list.join(", ")));
                    match &i.source {
                        InsertSource::Values(rows) => {
                            let mut shown = Vec::new();
                            for values in rows {
                                let (mut items, mut defaults) = (Vec::new(), Vec::new());
                                for (n, e) in values.iter().enumerate() {
                                    if matches!(e.kind, ExprKind::Default) {
                                        defaults.push(n);
                                        continue;
                                    }
                                    let e = self.shown_value(e, targets.get(n).copied())?;
                                    items.push(SelectItem::Expr { expr: e, alias: None });
                                }
                                let mut probe = Select { items, ..Select::default() };
                                let Some(Parts { targets: mut items, .. }) = self.shown_parts(row, &mut probe, tokens, pretty)? else { return Ok(None); };
                                for n in defaults { items.insert(n.min(items.len()), "DEFAULT".to_string()); }
                                shown.push(format!("({})", items.join(", ")));
                            }
                            if shown.len() == 1 { out.push_str("\n  "); } else { out.push(' '); }
                            out.push_str(&format!("VALUES {}", shown.join(", ")));
                        }
                        InsertSource::Select(q) => {
                            let Some(text) = self.shown_query(row, q, tokens, pretty, 8, false)? else { return Ok(None); };
                            out.push(' ');
                            out.push_str(&text);
                        }
                        _ => {}
                    }
                }
                let own = TableRef { name: i.table.clone(), alias: i.alias.clone(), ..self.shown_target()? };
                let Some(returning) = self.shown_returning(row, &i.returning, own, &[], tokens, pretty)? else { return Ok(None); };
                out.push_str(&returning);
                Ok(Some(out))
            }
            Statement::Update(u) => {
                let Some(target) = self.shown_from(&u.table)? else { return Ok(None); };
                let t = self.lookup(&u.table.name)?;
                let mut items = Vec::new();
                for a in &u.assignments {
                    let e = self.shown_value(&a.value, t.columns.iter().find(|c| c.name == a.column.name))?;
                    items.push(SelectItem::Expr { expr: e, alias: None });
                }
                let mut from = vec![FromItem { first: u.table.clone(), joins: Vec::new() }];
                from.extend(u.from.iter().cloned());
                let mut probe = Select { items, from, filter: u.filter.clone(), ..Select::default() };
                let Some(Parts { targets: values, filter, .. }) = self.shown_parts(row, &mut probe, tokens, pretty)? else { return Ok(None); };
                let sets: Vec<String> = u.assignments.iter().zip(values).map(|(a, v)| format!("{} = {}", quote(&a.column.name), v)).collect();
                let mut out = format!(" UPDATE {} SET {}", target, sets.join(", "));
                let Some(list) = self.shown_list(&u.from)? else { return Ok(None); };
                if !list.is_empty() { out.push_str(&format!("\n   FROM {}", list)); }
                if let Some(filter) = filter { out.push_str(&format!("\n  WHERE {}", filter)); }
                let Some(returning) = self.shown_returning(row, &u.returning, u.table.clone(), &u.from, tokens, pretty)? else { return Ok(None); };
                out.push_str(&returning);
                Ok(Some(out))
            }
            Statement::Delete(d) => {
                let Some(target) = self.shown_from(&d.table)? else { return Ok(None); };
                let mut from = vec![FromItem { first: d.table.clone(), joins: Vec::new() }];
                from.extend(d.from.iter().cloned());
                let one = Expr { kind: ExprKind::Number("1".to_string()), position: 0, height: 1 };
                let mut probe = Select { items: vec![SelectItem::Expr { expr: one, alias: None }], from, filter: d.filter.clone(), ..Select::default() };
                let Some(Parts { filter, .. }) = self.shown_parts(row, &mut probe, tokens, pretty)? else { return Ok(None); };
                let mut out = format!(" DELETE FROM {}", target);
                let Some(list) = self.shown_list(&d.from)? else { return Ok(None); };
                if !list.is_empty() { out.push_str(&format!("\n   USING {}", list)); }
                if let Some(filter) = filter { out.push_str(&format!("\n  WHERE {}", filter)); }
                let Some(returning) = self.shown_returning(row, &d.returning, d.table.clone(), &d.from, tokens, pretty)? else { return Ok(None); };
                out.push_str(&returning);
                Ok(Some(out))
            }
            _ => Ok(None),
        }
    }

    /// An entry of a FROM list to fill in.
    fn shown_target(&self) -> Result<TableRef, SqlError> {
        let Some(Statement::Select(mut q)) = sql::parse("select 1 from t")?.pop() else { return Err(super::invalid()); };
        Ok(q.from.pop().ok_or_else(super::invalid)?.first)
    }

    fn shown_list(&self, from: &[FromItem]) -> Result<Option<String>, SqlError> {
        let mut list = Vec::new();
        for f in from {
            if !f.joins.is_empty() { return Ok(None); }
            let Some(text) = self.shown_from(&f.first)? else { return Ok(None); };
            list.push(text);
        }
        Ok(Some(list.join(", ")))
    }

    fn shown_returning(&self, row: &Row<'_>, returning: &[SelectItem], target: TableRef, from: &[FromItem],
                       tokens: &[sql::lexer::Token], pretty: bool) -> Result<Option<String>, SqlError> {
        if returning.is_empty() { return Ok(Some(String::new())); }
        let mut list = vec![FromItem { first: target, joins: Vec::new() }];
        list.extend(from.iter().cloned());
        let mut probe = Select { items: returning.to_vec(), from: list, ..Select::default() };
        let Some(parts) = self.shown_parts(row, &mut probe, tokens, pretty)? else { return Ok(None); };
        let mut shown = Vec::new();
        for ((mut text, column), item) in parts.targets.into_iter().zip(&parts.columns).zip(returning) {
            // PostgreSQL shows the name of all but a column that keeps its own.
            if let SelectItem::Expr { expr, alias } = item {
                let name = alias.clone().unwrap_or_else(|| crate::bind::column_name(expr));
                if column.as_ref() != Some(&name) { text.push_str(&format!(" AS {}", quote(&name))); }
            }
            shown.push(text);
        }
        Ok(Some(format!("\n  RETURNING {}", shown.join(",\n    "))))
    }
}

/// The name of a column, also of `NEW` or `OLD`, whose names `__r` changes.
fn own_name(row: &Row<'_>, name: &str) -> String {
    name.strip_prefix("__new_").or_else(|| name.strip_prefix("__old_")).and_then(|i| i.parse::<usize>().ok())
        .and_then(|i| row.columns.get(i)).map_or_else(|| name.to_string(), |c| c.name.clone())
}

/// The printed columns of `__r` as `NEW` and `OLD` name them.
fn rows_named(row: &Row<'_>, mut text: String) -> String {
    for (i, c) in row.columns.iter().enumerate().rev() {
        for kind in ["new", "old"] {
            let name = format!("__{}_{}", kind, i);
            let shown = format!("{}.{}", kind, quote(&c.name));
            text = text.replace(&format!("__r.{}", name), &shown).replace(&name, &shown);
        }
    }
    text
}
