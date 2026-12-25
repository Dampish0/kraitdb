//! Rules on tables and views. A rule keeps the text of its statement and the
//! identity of each relation that the text names, so renames don't break it.
//! A write to a relation with rules is rewritten, on the parsed statement, into
//! the statements that PostgreSQL's rewriter would make; see `docs/rules.md`.

mod commands;
pub(super) mod rewrite;
mod shown;
mod walk;

use std::collections::BTreeMap;
use std::sync::Arc;
use sql::{QualifiedName, RuleDef, RuleEvent};
use types::SqlError;
use crate::catalog::Table;
use crate::Engine;

/// The catalog record of one rule.
pub(super) const TAG: u8 = 156;
/// `pg_rewrite`, as a comment names its class.
pub(super) const CLASS: u32 = 2618;
/// The start of the name that a call has when it only says that its argument
/// was written under another search path. The rest is that path. No client can
/// send a zero byte.
pub(super) const PATH: &str = "\0path";
/// Rules that may be expanding at once.
const DEPTH: usize = 16;

/// `pg_rewrite.ev_type` of the events that a rule of its own can have.
pub(super) const UPDATE: u8 = b'2';
pub(super) const INSERT: u8 = b'3';
pub(super) const DELETE: u8 = b'4';

#[derive(Clone)]
pub(super) struct Rule {
    pub rel: u32,
    pub event: u8,
    pub instead: bool,
    /// `pg_rewrite.ev_enabled`: O, D, R or A.
    pub enabled: u8,
    pub name: String,
    /// The `CREATE RULE` statement.
    pub source: String,
    /// The column names that the relation had then, by position.
    pub columns: Vec<String>,
    /// Each relation that the text reads or writes, in the order that
    /// [`walk::statement`] meets them, with its column names then.
    pub refs: Vec<(u32, Vec<String>)>,
    /// The schemas where the text's other names were found, so that whoever
    /// writes to the relation can't put another function in their place.
    pub path: Arc<Vec<u32>>,
}

#[derive(Clone, Default)]
pub(super) struct Rules {
    /// By the rule's own OID.
    pub list: BTreeMap<u32, Arc<Rule>>,
    /// The relations and events whose actions are running.
    pub active: Vec<(u32, u8)>,
}

pub(super) use rewrite::Original;

pub(super) fn invalid() -> SqlError { SqlError::new("XX001", "invalid rule catalog entry".to_string()) }

/// The search path that the name of a [`PATH`] call gives.
pub(super) fn marked(name: &str) -> sql::SearchPath {
    let ids = name.strip_prefix(PATH).filter(|ids| !ids.is_empty())?;
    Some(Arc::new(ids.split(',').filter_map(|id| id.parse().ok()).collect()))
}

pub(super) fn event_code(event: RuleEvent) -> u8 {
    match event { RuleEvent::Select => b'1', RuleEvent::Update => UPDATE, RuleEvent::Insert => INSERT, RuleEvent::Delete => DELETE }
}

fn put_text(out: &mut Vec<u8>, text: &str) -> Result<(), SqlError> {
    let n = u32::try_from(text.len()).map_err(|_| invalid())?;
    out.extend_from_slice(&n.to_le_bytes());
    out.extend_from_slice(text.as_bytes());
    Ok(())
}

/// Takes the fields of a record off its front.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], SqlError> {
        let head = self.0.get(..n).ok_or_else(invalid)?;
        self.0 = self.0.get(n..).ok_or_else(invalid)?;
        Ok(head)
    }
    fn byte(&mut self) -> Result<u8, SqlError> { self.take(1)?.first().copied().ok_or_else(invalid) }
    fn number(&mut self) -> Result<u32, SqlError> {
        let [a, b, c, d] = self.take(4)? else { return Err(invalid()); };
        Ok(u32::from_le_bytes([*a, *b, *c, *d]))
    }
    fn text(&mut self) -> Result<String, SqlError> {
        let n = usize::try_from(self.number()?).map_err(|_| invalid())?;
        String::from_utf8(self.take(n)?.to_vec()).map_err(|_| invalid())
    }
    fn names(&mut self) -> Result<Vec<String>, SqlError> {
        let mut out = Vec::new();
        for _ in 0..self.number()? { out.push(self.text()?); }
        Ok(out)
    }
}

impl Rule {
    pub(super) fn record(&self) -> Result<Vec<u8>, SqlError> {
        let mut out = vec![TAG, 1];
        out.extend_from_slice(&self.rel.to_le_bytes());
        out.extend_from_slice(&[self.event, u8::from(self.instead), self.enabled]);
        put_text(&mut out, &self.name)?;
        put_text(&mut out, &self.source)?;
        let names = |out: &mut Vec<u8>, list: &[String]| -> Result<(), SqlError> {
            out.extend_from_slice(&u32::try_from(list.len()).map_err(|_| invalid())?.to_le_bytes());
            for name in list { put_text(out, name)?; }
            Ok(())
        };
        names(&mut out, &self.columns)?;
        out.extend_from_slice(&u32::try_from(self.refs.len()).map_err(|_| invalid())?.to_le_bytes());
        for (oid, columns) in &self.refs {
            out.extend_from_slice(&oid.to_le_bytes());
            names(&mut out, columns)?;
        }
        out.extend_from_slice(&u32::try_from(self.path.len()).map_err(|_| invalid())?.to_le_bytes());
        for id in self.path.iter() { out.extend_from_slice(&id.to_le_bytes()); }
        Ok(out)
    }
}

/// Take a catalog record if it is a rule.
pub(super) fn load(rules: &mut Rules, oid: u32, bytes: &[u8]) -> Result<bool, SqlError> {
    let [TAG, version, rest @ ..] = bytes else { return Ok(false); };
    if *version != 1 { return Err(invalid()); }
    let mut r = Reader(rest);
    let rel = r.number()?;
    let (event, instead, enabled) = (r.byte()?, r.byte()? != 0, r.byte()?);
    let (name, source, columns) = (r.text()?, r.text()?, r.names()?);
    let mut refs = Vec::new();
    for _ in 0..r.number()? {
        let oid = r.number()?;
        refs.push((oid, r.names()?));
    }
    let mut path = Vec::new();
    for _ in 0..r.number()? { path.push(r.number()?); }
    if !r.0.is_empty() { return Err(invalid()); }
    rules.list.insert(oid, Arc::new(Rule { rel, event, instead, enabled, name, source, columns, refs, path: Arc::new(path) }));
    Ok(true)
}

/// The `CREATE RULE` that a rule keeps.
pub(super) fn definition(source: &str) -> Result<RuleDef, SqlError> {
    match sql::rule_command(source)? {
        Some(sql::RuleCommand::Create(def)) => Ok(*def),
        _ => Err(invalid()),
    }
}

/// Every expression in a rule's condition and actions, subexpressions too.
pub(super) fn expressions(def: &mut RuleDef, found: &mut dyn FnMut(&sql::Expr)) -> Result<(), SqlError> {
    let mut relation = |_: walk::Relation<'_>| -> Result<(), SqlError> { Ok(()) };
    let mut expr = |e: &mut sql::Expr| -> Result<bool, SqlError> { found(e); Ok(false) };
    let mut visit = walk::Visit { relation: &mut relation, expr: &mut expr };
    for action in &mut def.actions { walk::statement(action, &mut visit)?; }
    if let Some(qual) = &mut def.qual { walk::expression(qual, &mut visit)?; }
    Ok(())
}

impl Engine {
    /// `e`, written under the search path `path`, for a place in text that was
    /// written under `around`.
    pub(super) fn written_under(&self, e: sql::Expr, path: &sql::SearchPath, around: &sql::SearchPath) -> sql::Expr {
        let ids = |p: &sql::SearchPath| self.under_path(p, || self.path_ids(true));
        if matches!(e.kind, sql::ExprKind::Column { .. }) || ids(path) == ids(around) { return e; }
        let list: Vec<String> = path.iter().flat_map(|p| p.iter()).map(|id| id.to_string()).collect();
        let (position, height) = (e.position, e.height.saturating_add(1));
        let name = format!("{}{}", PATH, list.join(","));
        sql::Expr { kind: sql::ExprKind::Function { name, args: vec![e], star: false, distinct: false, builtin: false }, position, height }
    }

    /// The name of a type that means it under every search path.
    pub(super) fn full_label(&self, oid: u32) -> Option<String> {
        self.under_path(&Some(Arc::new(vec![11])), || self.type_label(oid)).or_else(|| crate::builtin::format_type(oid, None))
    }

    /// The rules of a relation for one event, in the order of their names.
    pub(super) fn rules_on(&self, rel: u32, event: u8) -> Vec<(u32, Arc<Rule>)> {
        let mut found: Vec<_> = self.objects.rules.list.iter().filter(|(_, r)| r.rel == rel && r.event == event)
            .map(|(&id, r)| (id, r.clone())).collect();
        found.sort_by(|a, b| a.1.name.cmp(&b.1.name));
        found
    }

    /// The relation that a write names, if rules fire for it.
    pub(super) fn ruled(&self, name: &QualifiedName, event: u8) -> Result<Option<u32>, SqlError> {
        if self.objects.rules.list.is_empty() { return Ok(None); }
        let Ok(table) = self.lookup(name) else { return Ok(None); };
        let oid = table.oid;
        let replica = self.replica()?;
        let fires = self.objects.rules.list.values().any(|r| r.rel == oid && r.event == event && fires(r.enabled, replica));
        Ok(if fires { Some(oid) } else { None })
    }

    pub(super) fn rule_table(&self, oid: u32) -> Result<&Table, SqlError> {
        self.tables.of(oid).ok_or_else(invalid)
    }

    /// The names and definitions of a relation's rules, for `pg_rules`.
    pub(super) fn rule_definitions(&self, rel: u32) -> Vec<(String, String)> {
        self.objects.rules.list.iter().filter(|(_, r)| r.rel == rel)
            .filter_map(|(&id, r)| Some((r.name.clone(), self.ruledef(id, false)?))).collect()
    }

    /// The rule `name` of the relation `rel`.
    pub(super) fn rule_named(&self, rel: u32, name: &str) -> Option<u32> {
        self.objects.rules.list.iter().find(|(_, r)| r.rel == rel && r.name == name).map(|(&id, _)| id)
    }

    pub(super) fn save_rule(&mut self, oid: u32, rule: Rule) -> Result<(), SqlError> {
        let bytes = rule.record()?;
        let tx = self.batch.get_mut().as_mut().ok_or_else(crate::no_transaction)?;
        tx.catalog_put(oid, &bytes)?;
        self.objects.rules.list.insert(oid, Arc::new(rule));
        Ok(())
    }

    pub(super) fn remove_rule(&mut self, oid: u32) -> Result<(), SqlError> {
        self.set_comment((CLASS, oid, 0), "")?;
        self.batch.get_mut().as_mut().ok_or_else(crate::no_transaction)?.catalog_delete(oid)?;
        self.objects.rules.list.remove(&oid);
        Ok(())
    }

    /// Drop the rules of a relation that is going.
    pub(super) fn remove_rules(&mut self, rel: u32) -> Result<(), SqlError> {
        let ids: Vec<u32> = self.objects.rules.list.iter().filter(|(_, r)| r.rel == rel).map(|(&id, _)| id).collect();
        for id in ids { self.remove_rule(id)?; }
        Ok(())
    }

    /// The statement of a rule with the present names of everything it names.
    pub(super) fn current_rule(&self, rule: &Rule) -> Result<RuleDef, SqlError> {
        let mut def = definition(&rule.source)?;
        let table = self.rule_table(rule.rel)?;
        let now: Vec<String> = table.columns.iter().map(|c| c.name.clone()).collect();
        let renamed: Vec<(String, String)> = rule.columns.iter().zip(&now).filter(|(a, b)| a != b)
            .map(|(a, b)| (a.clone(), b.clone())).collect();
        def.table = QualifiedName { schema: Some(self.space_name(table.schema).to_string()), name: table.name.clone(), position: def.table.position };
        def.name.name = rule.name.clone();
        let mut refs = rule.refs.iter();
        let mut follow = |found: walk::Relation<'_>| -> Result<(), SqlError> {
            let (oid, then) = refs.next().ok_or_else(invalid)?;
            let t = self.tables.values().chain(self.virtuals.values()).find(|t| t.oid == *oid).ok_or_else(invalid)?;
            let schema = self.space_name(t.schema).to_string();
            let moved: Vec<bool> = then.iter().zip(&t.columns).map(|(old, c)| *old != c.name).collect();
            let present = |name: &mut String| {
                if let Some(i) = then.iter().position(|old| old == name) {
                    if let Some(c) = t.columns.get(i) { *name = c.name.clone(); }
                }
            };
            match found {
                walk::Relation::Target { name, columns, spelled } => {
                    if let Some((alias, known)) = spelled {
                        if alias.is_none() && name.name != t.name { *alias = Some(name.name.clone()); }
                        if moved.iter().any(|&m| m) { *known = then.clone(); }
                    }
                    name.schema = Some(schema);
                    name.name = t.name.clone();
                    for column in columns { present(column); }
                }
                walk::Relation::Read(r) => {
                    if r.alias.is_none() && r.name.name != t.name { r.alias = Some(r.name.name.clone()); }
                    r.name.schema = Some(schema);
                    r.name.name = t.name.clone();
                    if moved.iter().any(|&m| m) { r.known = then.clone(); }
                }
            }
            Ok(())
        };
        for action in &mut def.actions { walk::statement(action, &mut walk::Visit { relation: &mut follow, expr: &mut |_| Ok(false) })?; }
        if let Some(qual) = &mut def.qual { walk::expression(qual, &mut walk::Visit { relation: &mut follow, expr: &mut |_| Ok(false) })?; }
        if !renamed.is_empty() {
            let mut present = |e: &mut sql::Expr| -> Result<bool, SqlError> {
                if let sql::ExprKind::Column { table: Some(t), name } = &mut e.kind {
                    if t == "new" || t == "old" {
                        if let Some((_, now)) = renamed.iter().find(|(then, _)| then == name) { *name = now.clone(); }
                    }
                }
                Ok(false)
            };
            let mut keep = |_: walk::Relation<'_>| -> Result<(), SqlError> { Ok(()) };
            for action in &mut def.actions { walk::statement(action, &mut walk::Visit { relation: &mut keep, expr: &mut present })?; }
            if let Some(qual) = &mut def.qual { walk::expression(qual, &mut walk::Visit { relation: &mut keep, expr: &mut present })?; }
        }
        rewrite::expand(self, &mut def)?;
        Ok(def)
    }

    /// Report the rules of other relations that read one of `relations`, and
    /// with CASCADE drop them.
    pub(super) fn rule_dependents(&mut self, relations: &[(u32, String)], gone: &crate::sequence::Gone, cascade: bool,
                                  out: &mut crate::views::Cascade) -> Result<(), SqlError> {
        for (oid, label) in relations {
            let ids: Vec<(u32, Arc<Rule>)> = self.objects.rules.list.iter()
                .filter(|(_, r)| r.rel != *oid && r.refs.iter().any(|(o, _)| o == oid))
                .map(|(&id, r)| (id, r.clone())).collect();
            for (id, rule) in ids {
                if gone.objects.contains(&rule.rel) { continue; }
                let Ok(table) = self.rule_table(rule.rel) else { continue; };
                let label_of = format!("rule {} on {} {}", rule.name, table.kind(), table.name);
                out.add_at(id, label_of, label);
                if cascade { self.remove_rule(id)?; }
            }
        }
        Ok(())
    }

    /// Whether `rel` has a rule of its own, enabled or not.
    pub(super) fn has_rules(&self, rel: u32) -> bool {
        self.objects.rules.list.values().any(|r| r.rel == rel)
    }

    /// Whether the text of a rule reads or writes the column at `index` of
    /// `rel`: it names it, or writes it in an INSERT without a column list.
    fn rule_uses_column(&self, rule: &Rule, rel: u32, index: usize) -> Result<bool, SqlError> {
        let then = if rule.rel == rel { rule.columns.get(index) } else {
            rule.refs.iter().find(|(o, _)| *o == rel).and_then(|(_, c)| c.get(index))
        };
        let Some(then) = then else { return Ok(false); };
        let tokens = sql::lexer::tokenize(&rule.source)?;
        if tokens.iter().any(|t| matches!(&t.kind, sql::lexer::TokenKind::Word { text, .. } if text == then)) { return Ok(true); }
        for action in definition(&rule.source)?.actions {
            let sql::Statement::Insert(i) = action else { continue; };
            let sql::InsertSource::Values(rows) = &i.source else { continue; };
            if i.columns.is_none() && rows.iter().any(|r| r.len() > index)
                && self.under_path(&Some(rule.path.clone()), || self.lookup(&i.table).map_or(false, |t| t.oid == rel)) { return Ok(true); }
        }
        Ok(false)
    }

    /// Report the rules that use a column that is being dropped, and with
    /// CASCADE drop them.
    pub(super) fn rule_column_dependents(&mut self, rel: u32, column: &str, root: &str, cascade: bool,
                                         out: &mut crate::views::Cascade) -> Result<(), SqlError> {
        let Some(index) = self.tables.of(rel).and_then(|t| t.column_index(column)) else { return Ok(()); };
        let ids: Vec<(u32, Arc<Rule>)> = self.objects.rules.list.iter()
            .filter(|(_, r)| r.rel == rel || r.refs.iter().any(|(o, _)| *o == rel))
            .map(|(&id, r)| (id, r.clone())).collect();
        for (id, rule) in ids {
            if !self.rule_uses_column(&rule, rel, index)? { continue; }
            let table = self.rule_table(rule.rel)?;
            out.add_at(id, format!("rule {} on {} {}", rule.name, table.kind(), table.name), root);
            if cascade { self.remove_rule(id)?; }
        }
        Ok(())
    }

    /// Keep the rules' column lists in step with DROP COLUMN, which takes the
    /// column at `index` of `rel`.
    pub(super) fn drop_rule_column(&mut self, rel: u32, index: usize) -> Result<(), SqlError> {
        let ids: Vec<(u32, Arc<Rule>)> = self.objects.rules.list.iter()
            .filter(|(_, r)| r.rel == rel || r.refs.iter().any(|(o, _)| *o == rel))
            .map(|(&id, r)| (id, r.clone())).collect();
        for (id, rule) in ids {
            let mut changed = (*rule).clone();
            if changed.rel == rel && index < changed.columns.len() { changed.columns.remove(index); }
            for (o, columns) in &mut changed.refs {
                if *o == rel && index < columns.len() { columns.remove(index); }
            }
            self.save_rule(id, changed)?;
        }
        Ok(())
    }

}

pub(crate) fn fires(enabled: u8, replica: bool) -> bool {
    enabled == b'A' || enabled == if replica { b'R' } else { b'O' }
}
