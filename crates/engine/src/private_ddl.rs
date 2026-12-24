//! Definition changes that stay private until COMMIT, as rows do. They only
//! make new objects, or change ones that the same transaction made: nobody
//! else can have seen those, so other sessions go on reading, writing and
//! defining meanwhile. Everything else takes the installer lease.
use super::*;
use sql::{Alter, ColumnDef, Constraint, CreateTable, TypeAction};

/// Whether a statement only makes objects, or changes what `own` accepts.
fn makes(statement: &Statement, own: &dyn Fn(&QualifiedName) -> bool, permanent: &dyn Fn(&QualifiedName) -> bool) -> bool {
    match statement {
        Statement::Existing(inner) => match &**inner {
            Statement::Alter(name, action) => own(name) && alters(action, own, 0),
            _ => false,
        },
        Statement::CreateTable(s) => permanent(&s.name) && refers(s, own),
        Statement::TableAs(s, None, ..) => permanent(&s.name),
        Statement::CreateIndex(s) => !s.concurrently && own(&s.table),
        Statement::CreateSchema(..) => true,
        Statement::View(v) => !v.replace && !v.temporary && permanent(&v.name),
        Statement::Sequence { name, alter: false, options, .. } => !options.temporary && permanent(name)
            && options.owner.iter().flatten().all(|(t, _)| own(t)),
        Statement::TypeDdl(name, action, _) => permanent(name) && matches!(action,
            TypeAction::Enum(_) | TypeAction::Composite(_) | TypeAction::Range(_) | TypeAction::Domain(..)),
        Statement::Alter(name, action) => own(name) && alters(action, own, 0),
        Statement::DropTable(s) => s.names.iter().all(own),
        _ => false,
    }
}

/// A foreign key or a parent also changes what writers of the other table
/// have to do, so that has to be one that nobody else writes.
fn refers(s: &CreateTable, own: &dyn Fn(&QualifiedName) -> bool) -> bool {
    s.parent.iter().all(|p| own(&p.0)) && s.inherits.iter().all(own)
        && s.constraints.iter().chain(s.columns.iter().flat_map(|c| c.constraints.iter()))
            .all(|c| references(c, own, Some(&s.name)))
}

fn references(constraint: &Constraint, own: &dyn Fn(&QualifiedName) -> bool, new: Option<&QualifiedName>) -> bool {
    match constraint {
        Constraint::Check(..) => true,
        Constraint::Foreign { parent, .. } => new == Some(parent) || own(parent),
    }
}

fn alters(action: &Alter, own: &dyn Fn(&QualifiedName) -> bool, depth: usize) -> bool {
    let column = |c: &ColumnDef| c.constraints.iter().all(|c| references(c, own, None));
    let deeper = depth.saturating_add(1);
    match action {
        Alter::Constraint(c, _) => references(c, own, None),
        Alter::Add(c) | Alter::AddMissing(c) => column(c),
        Alter::Multiple(all) => depth < 4 && all.iter().all(|a| alters(a, own, deeper)),
        Alter::Only(a) => depth < 4 && alters(a, own, deeper),
        Alter::Attach(p, _) | Alter::Detach(p, false) | Alter::Inherit(p) | Alter::NoInherit(p) => own(p),
        Alter::Detach(_, true) | Alter::AttachIndex(_) | Alter::Persistence(_) => false,
        _ => true,
    }
}

/// Whether the first statement of a transaction may define privately, as far
/// as its text tells.
pub fn may_define(statement: &Statement) -> bool {
    makes(statement, &|_| false, &|n| n.schema.as_deref().map_or(true, |s| !s.starts_with("pg_temp")))
}

impl Engine {
    /// Whether the statement can run on a private transaction. It is asked
    /// before the statement runs. A denial in the middle remains possible,
    /// and only costs the time until then.
    pub fn defines_privately(&self, statement: &Statement) -> bool {
        // What an event trigger would do is unknown.
        if !self.objects.events.is_empty() { return false; }
        if let Statement::DropIndex(s, false) = statement { return s.names.iter().all(|n| self.owns_index(n)); }
        makes(statement, &|n| self.owns_table(n), &|n| self.permanent(n))
    }

    /// Deny what a private definition statement may not do, itself or in the
    /// functions that it calls. The session then runs it under the lease.
    pub(super) fn keep_private(&self, statement: &Statement) -> Result<(), SqlError> {
        if !self.tx()?.defining() || matches!(statement, Statement::Select(_) | Statement::Explain(_) | Statement::Insert(_)
            | Statement::Update(_) | Statement::Delete(_) | Statement::With(..) | Statement::Setting { .. }
            | Statement::DeclareCursor(_) | Statement::Fetch { .. } | Statement::CloseCursor(_)) || self.defines_privately(statement) {
            return Ok(());
        }
        self.tx()?.deny();
        Err(SqlError::new("25006", "cannot execute the statement on private definitions".to_string()))
    }

    /// Whether what is created under this name is not temporary.
    fn permanent(&self, name: &QualifiedName) -> bool {
        name.schema.as_deref().map_or(true, |s| !s.starts_with("pg_temp"))
            && self.creation_schema(name).map_or(true, |s| s != temporary::TEMP)
    }

    fn owns_table(&self, name: &QualifiedName) -> bool {
        self.tables.get(&namespace::key(self.resolve_schema(name), &name.name)).map_or(false, |t| self.made(t))
    }

    fn owns_index(&self, name: &QualifiedName) -> bool {
        let schema = self.resolve_schema(name);
        self.tables.values().any(|t| t.schema == schema && self.made(t) && t.indexes.iter().any(|x| x.spec.name == name.name))
    }

    /// Whether the open transaction itself made this permanent table.
    fn made(&self, table: &Table) -> bool {
        table.schema != temporary::TEMP && self.tx().map_or(false, |tx| tx.owns_definition(table.oid))
    }

    /// Whether the statement that starts keeps its definitions private.
    pub fn define_privately(&mut self, on: bool) -> Result<(), SqlError> {
        self.batch.get_mut().as_mut().ok_or_else(no_transaction)?.define_privately(on);
        Ok(())
    }

    /// Whether the open transaction holds definitions that are private.
    pub fn own_definitions(&self) -> bool { self.tx().map_or(false, |tx| tx.defined()) }

    /// Whether the statement was denied only because someone else has
    /// committed definitions since it began.
    pub fn outdated(&self) -> bool { self.tx().map_or(false, |tx| tx.outdated()) }

    /// Let the denied statement run again as it did.
    pub fn again(&self) { if let Ok(tx) = self.tx() { tx.again(); } }

    /// A role can be dropped from another database, which doesn't see the
    /// objects that the open transaction made for it.
    fn check_roles(&self) -> Result<(), SqlError> {
        let (tx, sec) = (self.tx()?, self.sec());
        for a in sec.acls.values().filter(|a| tx.owns_definition(a.id)) {
            let named = a.items.iter().flat_map(|g| [g.by, g.to]);
            if let Some(gone) = std::iter::once(a.owner).chain(named).find(|r| *r != 0 && !sec.roles.contains_key(r)) {
                return Err(SqlError::new("42704", format!("role {} was concurrently dropped", gone)));
            }
        }
        Ok(())
    }

    /// Read the definitions again: the committed ones that the transaction
    /// sees by now, with its own among them.
    pub fn merge_definitions(&mut self) -> Result<(), SqlError> {
        let (tables, spaces, objects) = definition::load(&self.tx()?, self.cancel.as_deref())?;
        self.tables = tables.into();
        self.spaces = spaces;
        self.objects = objects;
        self.plans = Plans::default();
        self.restore_counters();
        self.current();
        self.stale = false;
        self.check_roles()
    }
}
