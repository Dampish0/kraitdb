//! Constraint triggers: the queue of events that wait for `SET CONSTRAINTS`
//! or the commit, and the constraint that `pg_constraint` shows for each.
//! `constraints` owns the modes, and `trigger` collects a statement's events.
use super::*;
use plpgsql::{Trigger, Var};
use sql::Alter;

/// What an AFTER ROW event of a constraint trigger needs to wait.
#[derive(Clone, Copy)]
pub(super) struct Deferral {
    pub trigger: u32,
    pub table: u32,
    pub initial: bool,
}

struct Event {
    of: Deferral,
    function: u32,
    vars: Vec<Var>,
    fired: bool,
}

/// The deferred events of a transaction, in the order they happened. Nothing
/// leaves the queue before the transaction ends: a rollback forgets the events
/// queued since its mark, and brings back those that fired since.
#[derive(Default)]
pub(super) struct Queue {
    events: Vec<Event>,
    /// Positions in `events`, in the order they fired.
    fired: Vec<usize>,
}

/// How long both lists of a `Queue` were.
#[derive(Clone, Copy)]
pub(super) struct QueueMark(usize, usize);

impl Queue {
    pub fn mark(&self) -> QueueMark { QueueMark(self.events.len(), self.fired.len()) }

    pub fn rewind(&mut self, to: QueueMark) {
        for i in self.fired.drain(to.1.min(self.fired.len())..) {
            if let Some(e) = self.events.get_mut(i) { e.fired = false; }
        }
        self.events.truncate(to.0);
    }

    pub fn push(&mut self, of: Deferral, function: u32, vars: Vec<Var>) {
        self.events.push(Event { of, function, vars, fired: false });
    }

    pub fn len(&self) -> usize { self.events.len() }

    pub fn waiting(&self) -> bool { self.events.len() > self.fired.len() }

    pub fn holds(&self, wanted: impl Fn(&Deferral) -> bool) -> bool {
        self.waiting() && self.events.iter().any(|e| !e.fired && wanted(&e.of))
    }

    /// Take the first event in `from..to` that is still waiting and `due`: its
    /// position, trigger, function and variables. It counts as fired from now.
    pub fn take(&mut self, from: usize, to: usize, due: impl Fn(u32, bool) -> bool) -> Option<(usize, u32, u32, Vec<Var>)> {
        let mut at = from;
        while at < to {
            let e = self.events.get_mut(at)?;
            if !e.fired && due(e.of.trigger, e.of.initial) {
                e.fired = true;
                let found = (at, e.of.trigger, e.function, e.vars.clone());
                self.fired.push(at);
                return Some(found);
            }
            at = at.saturating_add(1);
        }
        None
    }
}

/// How an event of `t` can wait, if it can.
pub(super) fn deferral(t: &Trigger) -> Option<Deferral> {
    t.mode.filter(|_| t.constraint).map(|initial| Deferral { trigger: t.oid, table: t.table_oid, initial })
}

/// The `pg_constraint` OID of a constraint trigger, and the reverse. Neither
/// allocated OIDs nor those of a partition's triggers have this bit set.
pub(super) fn constraint_oid(trigger: u32) -> u32 { trigger ^ 0x4000_0000 }

/// `DEFERRABLE INITIALLY DEFERRED` as `pg_get_triggerdef` spells it.
pub(super) fn timing(mode: Option<bool>) -> &'static str {
    match mode {
        None => "NOT DEFERRABLE INITIALLY IMMEDIATE",
        Some(false) => "DEFERRABLE INITIALLY IMMEDIATE",
        Some(true) => "DEFERRABLE INITIALLY DEFERRED",
    }
}

/// `pg_get_constraintdef` of a constraint trigger.
fn definition(mode: Option<bool>) -> &'static str {
    match mode {
        None => "TRIGGER",
        Some(false) => "TRIGGER DEFERRABLE",
        Some(true) => "TRIGGER DEFERRABLE INITIALLY DEFERRED",
    }
}

impl Engine {
    /// Fire the events that are due, and those that this queues, until none
    /// is left. A commit makes every event due. Says whether any fired.
    pub(super) fn fire_events(&mut self, commit: bool) -> Result<bool, SqlError> {
        let (mut from, mut any) = (0, false);
        loop {
            let end = self.timing.queued();
            if from >= end { return Ok(any); }
            let mut at = from;
            while let Some((i, trigger, function, mut vars)) = self.timing.next_event(at, end, commit) {
                at = i.saturating_add(1);
                any = true;
                self.check_cancel()?;
                // As in PostgreSQL, a dropped trigger's events are forgotten.
                let Some((t, _)) = self.objects.triggers.get(&trigger) else { continue; };
                // It may have been renamed while the event waited.
                if let Some(v) = vars.iter_mut().find(|v| v.name == "tg_name") { v.value = types::Value::Text(t.name.clone()); }
                self.invoke_with(function, Vec::new(), Vec::new(), vars, transition::Relations::default())?;
                // No statement follows that would load what the function defined.
                if !self.snapshot_denied() { self.refresh()?; }
            }
            from = end;
        }
    }

    /// Whether trigger events still wait for this transaction's commit.
    pub fn deferred_events(&self) -> bool { self.timing.waiting() }

    /// PostgreSQL lets no command change a table that queued events are on.
    pub(super) fn guard_events(&self, table: &Table, command: &str) -> Result<(), SqlError> {
        if !self.timing.holds(|of| of.table == table.oid) { return Ok(()); }
        Err(SqlError::new("55006", format!("cannot {} \"{}\" because it has pending trigger events", command, table.name)))
    }

    /// The constraint trigger of a table with this name.
    pub(super) fn constraint_trigger(&self, table: u32, name: &str) -> Option<&Trigger> {
        self.objects.triggers.values().map(|(t, _)| t).find(|t| t.constraint && t.table_oid == table && t.constraint_name() == name)
    }

    /// What ALTER TABLE cannot do to a table because of its triggers: change
    /// it while events wait, or treat a constraint trigger as a constraint.
    pub(super) fn guard_alter(&self, table: &Table, action: &Alter) -> Result<(), SqlError> {
        if !matches!(action, Alter::Rename(..) | Alter::RenameRelation(_) | Alter::RenameConstraint(..)) {
            self.guard_events(table, "ALTER TABLE")?;
        }
        let exists = |name: &str| SqlError::new("42710", format!("constraint \"{}\" for relation \"{}\" already exists", name, table.name));
        let has = |name: &str| self.constraint_trigger(table.oid, name).is_some();
        match action {
            Alter::Constraint(sql::Constraint::Check(Some(n), ..) | sql::Constraint::Foreign { name: Some(n), .. }, _)
                | Alter::PrimaryKey { name: Some(n), .. } | Alter::Unique { name: Some(n), .. }
                | Alter::UsingIndex { name: Some(n), .. } if has(n) => Err(exists(n)),
            Alter::RenameConstraint(_, new) if has(&new.name) => Err(exists(&new.name)),
            Alter::Validate(n) if has(&n.name) => Err(SqlError::new("42809",
                format!("constraint \"{}\" of relation \"{}\" is not a foreign key or check constraint", n.name, table.name))),
            Alter::DropConstraint(n, ..) => {
                let Some(t) = self.constraint_trigger(table.oid, &n.name) else { return Ok(()); };
                let on = self.reg_name(2205, table.oid);
                Err(SqlError::new("2BP01", format!("cannot drop constraint {} on table {} because trigger {} on table {} requires it",
                    n.name, on, t.name, on)).with_hint(format!("You can drop trigger {} on table {} instead.", t.name, on)))
            }
            _ => Ok(()),
        }
    }

    /// A new constraint trigger: find its FROM table, and refuse a name that
    /// a constraint of the table already has.
    pub(super) fn settle_constraint_trigger(&self, t: &mut Trigger, table: &Table) -> Result<(), SqlError> {
        if !t.constraint { return Ok(()); }
        if !t.from.is_empty() { t.from_oid = self.ddl_table(&functions_user::qualified(&t.from))?.oid; }
        if !self.constraint_taken(table, &t.name) { return Ok(()); }
        Err(SqlError::new("23505", "duplicate key value violates unique constraint \"pg_constraint_conrelid_contypid_conname_index\"".to_string())
            .with_detail(format!("Key (conrelid, contypid, conname)=({}, 0, {}) already exists.", table.oid, t.name)))
    }

    fn constraint_taken(&self, table: &Table, name: &str) -> bool {
        table.rules.iter().any(|r| r.name == name) || self.constraint_trigger(table.oid, name).is_some()
            || table.indexes.iter().any(|x| x.owner != index::Owner::None && x.spec.name == name)
    }

    /// `RENAME CONSTRAINT`, if `old` is that of a trigger. The trigger keeps
    /// its name.
    pub(super) fn rename_trigger_constraint(&mut self, table: &Table, old: &str, new: &str) -> Result<bool, SqlError> {
        let Some(mut t) = self.constraint_trigger(table.oid, old).cloned() else { return Ok(false); };
        if self.constraint_taken(table, new) {
            return Err(SqlError::new("42710", format!("constraint \"{}\" for relation \"{}\" already exists", new, table.name)));
        }
        t.renamed = if t.name == new { String::new() } else { new.to_string() };
        let source = self.objects.triggers.get(&t.oid).map(|(_, source)| source.clone()).ok_or_else(functions_user::invalid)?;
        self.save_trigger(Some(t.oid), &t, &source)?;
        self.objects.triggers.insert(t.oid, (t, source));
        Ok(true)
    }

    /// `ALTER TRIGGER ... RENAME TO`. A constraint trigger's constraint keeps
    /// its name.
    pub(super) fn rename_trigger(&mut self, name: &str, table: &str, new: &str) -> Result<QueryResult, SqlError> {
        use sql::lexer::TokenKind::Word;
        let result = QueryResult::command("ALTER TRIGGER".to_string());
        let table = self.ddl_table(&functions_user::qualified(table))?.clone();
        self.require_owner(table.oid, "table", &table.name)?;
        if let Some(root) = self.trigger_above(table.oid, name) {
            return Err(SqlError::new("XX000", format!("cannot rename trigger \"{}\" on table \"{}\"", name, table.name))
                .with_hint(format!("Rename the trigger on the partitioned table \"{}\" instead.", self.trigger_table(root)?.name)));
        }
        let named = |name: &str| self.objects.triggers.values().find(|(t, _)| t.table_oid == table.oid && t.name == name);
        let Some((mut t, source)) = named(name).cloned() else {
            return Err(SqlError::new("42704", format!("trigger \"{}\" for table \"{}\" does not exist", name, table.name)));
        };
        if name == new { return Ok(result); }
        if named(new).is_some() {
            return Err(SqlError::new("42710", format!("trigger \"{}\" for relation \"{}\" already exists", new, table.name)));
        }
        let below: Vec<u32> = if t.row { self.tree(&table).into_iter().map(|t| t.oid).collect() } else { Vec::new() };
        self.guard_trigger_name(new, &table, t.row, &below)?;
        // The stored statement names the trigger right after TRIGGER.
        let tokens = sql::lexer::tokenize(&source)?;
        let place = tokens.iter().position(|token| matches!(&token.kind, Word { text, .. } if text == "trigger"))
            .and_then(|i| tokens.get(i.saturating_add(1))).ok_or_else(functions_user::invalid)?;
        let (Some(head), Some(tail)) = (source.get(..place.start), source.get(place.end..)) else { return Err(functions_user::invalid()); };
        let source = format!("{}{}{}", head, system::quote(new), tail);
        if t.constraint {
            let constraint = t.constraint_name().clone();
            t.renamed = if constraint == new { String::new() } else { constraint };
        }
        t.name = new.to_string();
        self.save_trigger(Some(t.oid), &t, &source)?;
        self.objects.triggers.insert(t.oid, (t, source));
        Ok(result)
    }

    /// `pg_get_constraintdef` of a constraint trigger.
    pub(super) fn trigger_constraint(&self, oid: u32) -> Option<String> {
        let all = self.placed_triggers().ok()?;
        all.into_iter().find(|t| t.2.constraint && constraint_oid(t.0) == oid).map(|t| definition(t.2.mode).to_string())
    }
}
