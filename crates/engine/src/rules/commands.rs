//! CREATE, DROP, ALTER and COMMENT ON RULE, and ENABLE and DISABLE RULE.

use sql::{Expr, ExprKind, RuleCommand, RuleDef, RuleEvent, SelectItem, Statement};
use std::sync::Arc;
use types::SqlError;
use super::{event_code, walk, Rule, CLASS};
use crate::{Engine, QueryResult};

fn error(code: &'static str, message: String) -> SqlError { SqlError::new(code, message) }

fn no_rule(name: &str, table: &str) -> String { format!("rule \"{}\" for relation \"{}\" does not exist", name, table) }

fn duplicate(name: &str, table: &str) -> SqlError {
    error("42710", format!("rule \"{}\" for relation \"{}\" already exists", name, table))
}

fn not_named_return(table: &str) -> SqlError {
    error("42P17", format!("non-view rule for \"{}\" must not be named \"_RETURN\"", table))
}

fn notice(tag: &str, message: String) -> QueryResult {
    QueryResult::command(tag.to_string()).with_notice("NOTICE", SqlError::new("00000", message))
}

/// What may not be in a rule's condition or actions for its event.
fn check_names(e: &Expr, event: RuleEvent, columns: &[String]) -> Result<(), SqlError> {
    let ExprKind::Column { table: Some(t), name } = &e.kind else { return Ok(()); };
    check_row(t, event, e.position)?;
    if (t == "new" || t == "old") && name != sql::WHOLE_ROW && !columns.contains(name) {
        return Err(SqlError::at("42703", format!("column {}.{} does not exist", t, name), e.position));
    }
    Ok(())
}

fn check_row(t: &str, event: RuleEvent, _position: usize) -> Result<(), SqlError> {
    if t == "old" && event == RuleEvent::Insert { return Err(error("42P17", "ON INSERT rule cannot use OLD".to_string())); }
    if t == "new" && event == RuleEvent::Delete { return Err(error("42P17", "ON DELETE rule cannot use NEW".to_string())); }
    Ok(())
}

impl Engine {
    pub(crate) fn rule_command(&mut self, command: RuleCommand, src: &str) -> Result<QueryResult, SqlError> {
        let tag = match &command {
            RuleCommand::Create(_) => "CREATE RULE",
            RuleCommand::Drop { .. } => "DROP RULE",
            RuleCommand::Rename { .. } => "ALTER RULE",
            RuleCommand::Enable { .. } => "ALTER TABLE",
            RuleCommand::Comment { .. } => "COMMENT",
        };
        self.check_write(tag)?;
        match command {
            RuleCommand::Create(def) => self.create_rule(*def, src),
            RuleCommand::Drop { missing, name, table, cascade: _ } => {
                let t = match self.lookup(&table) {
                    Ok(t) => t,
                    Err(e) if missing && e.code == "42P01" =>
                        return Ok(notice(tag, format!("relation \"{}\" does not exist, skipping", table.name))),
                    Err(e) => return Err(e),
                };
                let (rel, relation, view) = (t.oid, t.name.clone(), t.view.is_some());
                if view && name.name == "_RETURN" {
                    return Err(error("2BP01", format!("cannot drop rule _RETURN on view {} because view {} requires it", relation, relation))
                        .with_hint(format!("You can drop view {} instead.", relation)));
                }
                let Some(id) = self.rule_named(rel, &name.name) else {
                    if missing { return Ok(notice(tag, format!("{}, skipping", no_rule(&name.name, &relation)))); }
                    return Err(error("42704", no_rule(&name.name, &relation)));
                };
                self.require_owner(rel, "relation", &relation)?;
                self.remove_rule(id)?;
                Ok(QueryResult::command(tag.to_string()))
            }
            RuleCommand::Rename { name, table, new } => {
                let t = self.lookup(&table)?;
                let (rel, relation, kind, view) = (t.oid, t.name.clone(), t.kind(), t.view.is_some());
                self.require_owner(rel, kind, &relation)?;
                if view && name.name == "_RETURN" { return Err(error("42P17", "renaming an ON SELECT rule is not allowed".to_string())); }
                let id = self.rule_named(rel, &name.name).ok_or_else(|| error("42704", no_rule(&name.name, &relation)))?;
                if self.rule_named(rel, &new.name).is_some() || view && new.name == "_RETURN" {
                    return Err(duplicate(&new.name, &relation));
                }
                if new.name == "_RETURN" { return Err(not_named_return(&relation)); }
                let mut rule: Rule = (**self.objects.rules.list.get(&id).ok_or_else(super::invalid)?).clone();
                rule.name = new.name;
                self.save_rule(id, rule)?;
                Ok(QueryResult::command(tag.to_string()))
            }
            RuleCommand::Enable { table, name, mode, missing } => {
                let t = match self.lookup(&table) {
                    Ok(t) => t,
                    Err(e) if missing && e.code == "42P01" =>
                        return Ok(notice(tag, format!("relation \"{}\" does not exist, skipping", table.name))),
                    Err(e) => return Err(e),
                };
                let (rel, relation, kind, view) = (t.oid, t.name.clone(), t.kind(), t.view.is_some());
                if view {
                    let action = match mode { 'D' => "DISABLE RULE", 'R' => "ENABLE REPLICA RULE", 'A' => "ENABLE ALWAYS RULE", _ => "ENABLE RULE" };
                    return Err(error("42809", format!("ALTER action {} cannot be performed on relation \"{}\"", action, relation))
                        .with_detail("This operation is not supported for views.".to_string()));
                }
                self.require_owner(rel, kind, &relation)?;
                let id = self.rule_named(rel, &name.name).ok_or_else(|| error("42704", no_rule(&name.name, &relation)))?;
                let mut rule: Rule = (**self.objects.rules.list.get(&id).ok_or_else(super::invalid)?).clone();
                rule.enabled = u8::try_from(mode).map_err(|_| super::invalid())?;
                self.save_rule(id, rule)?;
                Ok(QueryResult::command(tag.to_string()))
            }
            RuleCommand::Comment { name, table, text } => {
                let t = self.lookup(&table)?;
                let (rel, relation) = (t.oid, t.name.clone());
                let id = self.rule_named(rel, &name.name).ok_or_else(|| error("42704", no_rule(&name.name, &relation)))?;
                self.require_owner(rel, "relation", &relation)?;
                self.set_comment((CLASS, id, 0), text.as_deref().unwrap_or(""))?;
                Ok(QueryResult::command(tag.to_string()))
            }
        }
    }

    fn create_rule(&mut self, mut def: RuleDef, src: &str) -> Result<QueryResult, SqlError> {
        if let Some(schema) = &def.table.schema {
            if self.space_id(schema).is_none() { return Err(error("3F000", format!("schema \"{}\" does not exist", schema))); }
        }
        let t = self.lookup(&def.table)?;
        let (rel, relation, kind, view) = (t.oid, t.name.clone(), t.kind(), t.view.is_some());
        let columns: Vec<String> = t.columns.iter().map(|c| c.name.clone()).collect();
        if kind == "materialized view" { return Err(error("0A000", "rules on materialized views are not supported".to_string())); }
        if rel < 16384 { return Err(error("42501", format!("permission denied: \"{}\" is a system catalog", relation))); }
        self.require_owner(rel, kind, &relation)?;
        let name = def.name.name.clone();
        if def.event == RuleEvent::Select {
            if !view {
                return Err(error("42809", format!("relation \"{}\" cannot have ON SELECT rules", relation))
                    .with_detail("This operation is not supported for tables.".to_string()));
            }
            return self.create_select_rule(&def, &relation);
        }
        if name == "_RETURN" { return Err(not_named_return(&relation)); }
        let existing = self.rule_named(rel, &name);
        if existing.is_some() && !def.replace { return Err(duplicate(&name, &relation)); }

        // What each action reads and writes, and what NEW and OLD may be.
        let mut refs = Vec::new();
        {
            let event = def.event;
            let mut note = |found: walk::Relation<'_>| -> Result<(), SqlError> {
                let named = match &found {
                    walk::Relation::Target { name, .. } => (**name).clone(),
                    walk::Relation::Read(r) => r.name.clone(),
                };
                let t = self.lookup(&named)?;
                refs.push((t.oid, t.columns.iter().map(|c| c.name.clone()).collect()));
                Ok(())
            };
            let mut check = |e: &mut Expr| -> Result<bool, SqlError> { check_names(e, event, &columns).map(|_| false) };
            for action in &mut def.actions {
                if matches!(action, Statement::Select(q) if q.set.is_some()) {
                    return Err(error("0A000", "UNION, INTERSECT and EXCEPT are not supported as rule actions".to_string()));
                }
                let items: &[SelectItem] = match action {
                    Statement::Select(q) => &q.items,
                    Statement::Insert(i) => match &i.source { sql::InsertSource::Select(q) => &q.items, _ => &[] },
                    _ => &[],
                };
                for item in items {
                    if let SelectItem::TableWildcard { table, position } = item { check_row(table, event, *position)?; }
                }
                walk::statement(action, &mut walk::Visit { relation: &mut note, expr: &mut check })?;
            }
            if let Some(qual) = &mut def.qual {
                walk::expression(qual, &mut walk::Visit { relation: &mut note, expr: &mut check })?;
            }
        }
        if sql::lexer::tokenize(src)?.iter().any(|t| matches!(t.kind, sql::lexer::TokenKind::Param(_))) {
            return Err(error("42P02", "there is no parameter $1".to_string()));
        }
        let source = self.pinned_rule_source(&mut def, src)?;
        super::rewrite::expand(self, &mut def)?;
        let mut returning = 0usize;
        for action in &def.actions {
            let list: &[SelectItem] = match action {
                Statement::Insert(s) => &s.returning,
                Statement::Update(s) => &s.returning,
                Statement::Delete(s) => &s.returning,
                _ => &[],
            };
            if list.is_empty() { continue; }
            if def.qual.is_some() {
                return Err(error("0A000", "RETURNING lists are not supported in conditional rules".to_string()));
            }
            if !def.instead {
                return Err(error("0A000", "RETURNING lists are not supported in non-INSTEAD rules".to_string()));
            }
            if returning > 0 { return Err(error("0A000", "cannot have RETURNING lists in more than one rule action".to_string())); }
            returning = returning.saturating_add(list.len());
            if returning > columns.len() { return Err(error("42P17", "RETURNING list has too many entries".to_string())); }
            if returning < columns.len() { return Err(error("42P17", "RETURNING list has too few entries".to_string())); }
        }
        self.check_rule(&def, rel)?;

        let path: Vec<u32> = self.path_ids(true).into_iter().filter(|&id| id != crate::temporary::TEMP).collect();
        let (id, enabled) = match existing {
            Some(id) => (id, self.objects.rules.list.get(&id).map_or(b'O', |r| r.enabled)),
            None => (self.batch.get_mut().as_mut().ok_or_else(crate::no_transaction)?.catalog_oid()?, b'O'),
        };
        self.save_rule(id, Rule { rel, event: event_code(def.event), instead: def.instead, enabled, name,
            source, columns, refs, path: Arc::new(path) })?;
        Ok(QueryResult::command("CREATE RULE".to_string()))
    }

    /// The only ON SELECT rule is a view's own, which CREATE OR REPLACE RULE
    /// gives a new query.
    fn create_select_rule(&mut self, def: &RuleDef, relation: &str) -> Result<QueryResult, SqlError> {
        if def.qual.is_some() { return Err(error("0A000", "event qualifications are not implemented for rules on SELECT".to_string())); }
        if !def.instead || def.actions.len() != 1 || !matches!(def.actions.first(), Some(Statement::Select(_))) {
            return Err(error("0A000", "rules on SELECT must have action INSTEAD SELECT".to_string()));
        }
        if def.name.name != "_RETURN" { return Err(error("42P17", format!("view rule for \"{}\" must be named \"_RETURN\"", relation))); }
        if !def.replace { return Err(error("55000", format!("\"{}\" is already a view", relation))); }
        let text = def.texts.first().ok_or_else(super::invalid)?;
        let quoted = |s: &str| format!("\"{}\"", s.replace('"', "\"\""));
        let name = match &def.table.schema {
            Some(schema) => format!("{}.{}", quoted(schema), quoted(&def.table.name)),
            None => quoted(&def.table.name),
        };
        let mut parsed = sql::parse(&format!("create or replace view {} as {}", name, text))?;
        let Some(Statement::View(view)) = parsed.pop() else { return Err(super::invalid()); };
        self.create_view(&view)?;
        Ok(QueryResult::command("CREATE RULE".to_string()))
    }
}
