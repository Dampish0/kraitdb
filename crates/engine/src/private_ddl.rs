//! Definition changes that stay private until COMMIT, as rows do. They make
//! new objects, change ones that the same transaction made, or change what no
//! running statement has to know of before COMMIT: comments, privileges and
//! the replacement of functions and views. Other sessions go on reading,
//! writing and defining meanwhile. Everything else takes the installer lease.
use super::*;
use plpgsql::{Alteration, Cursor, ObjectCommand, Target, Utility, parse_utility};
use sql::{Alter, ColumnDef, Constraint, CreateTable, RuleCommand, TypeAction};

/// Whether a statement only makes objects, changes what `own` accepts, or
/// changes what can wait for COMMIT.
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
        Statement::View(v) => !v.temporary && permanent(&v.name),
        Statement::Routine(src) | Statement::Comment(src) => kept(src, own, permanent),
        Statement::Owner(name, false, _) | Statement::ViewOwner(name, ..) => own(name),
        Statement::Sequence { name, alter: false, options, .. } => !options.temporary && permanent(name)
            && options.owner.iter().flatten().all(|(t, _)| own(t)),
        Statement::TypeDdl(name, action, _) => permanent(name) && matches!(action,
            TypeAction::Enum(_) | TypeAction::Composite(_) | TypeAction::Range(_) | TypeAction::Domain(..)),
        Statement::Alter(name, action) => own(name) && alters(action, own, 0),
        Statement::DropTable(s) => s.names.iter().all(own),
        // What refers to a new table is new too, so CASCADE stays among them.
        Statement::Truncate(names, ..) => names.iter().all(own),
        _ => false,
    }
}

/// `makes` for a statement that is kept as its text.
fn kept(src: &str, own: &dyn Fn(&QualifiedName) -> bool, permanent: &dyn Fn(&QualifiedName) -> bool) -> bool {
    match sql::rule_command(src) {
        Ok(Some(rule)) => return match &rule {
            RuleCommand::Create(d) => own(&d.table),
            RuleCommand::Drop { table, .. } | RuleCommand::Rename { table, .. } | RuleCommand::Enable { table, .. } => own(table),
            RuleCommand::Comment { .. } => true,
        },
        Ok(None) => {}
        Err(_) => return false,
    }
    if let Some(known) = security(src, own) { return known; }
    let named = |name: &str| functions_user::qualified(name);
    match parse_utility(src) {
        Ok(Utility::Create(f)) => permanent(&named(&f.name)),
        Ok(Utility::Trigger(t)) => own(&named(&t.table)) && (t.from.is_empty() || own(&named(&t.from))),
        Ok(Utility::DropTrigger(_, _, table) | Utility::Enable(table, ..) | Utility::RenameTrigger(_, table, _)) => own(&named(&table)),
        Ok(Utility::Object(ObjectCommand::CreateAggregate(d))) => permanent(&named(&d.name)),
        // Comments on what the whole cluster shares, and on large objects,
        // are not kept among this database's definitions.
        Ok(Utility::Object(ObjectCommand::Comment(target, _))) => !matches!(target, Target::Role(_) | Target::Database(_)
            | Target::LargeObject(_) | Target::Extension(_) | Target::Language(_) | Target::EventTrigger(_) | Target::Unsupported(_)),
        _ => false,
    }
}

/// The same for GRANT, REVOKE and row level security. `None` for others.
fn security(src: &str, own: &dyn Fn(&QualifiedName) -> bool) -> Option<bool> {
    let mut c = Cursor::new(src).ok()?;
    let verb = c.word(0).to_string();
    if matches!(verb.as_str(), "grant" | "revoke") {
        let on = (0..c.src.len()).take_while(|&i| !matches!(c.word(i), "" | "to" | "from")).find(|&i| c.word(i) == "on");
        // Without ON it grants a role.
        return Some(on.map_or(false, |i| !matches!(c.word(i.saturating_add(1)),
            "database" | "large" | "language" | "foreign" | "tablespace" | "parameter")));
    }
    if !matches!(verb.as_str(), "create" | "alter" | "drop") { return None; }
    if c.word(1) == "policy" {
        c.bump();
        c.bump();
        if verb == "drop" && c.eat("if") { c.eat("exists"); }
        let named = c.id().is_ok() && c.eat("on");
        return Some(named && roles::qualified(&mut c).map_or(false, |t| own(&t)));
    }
    if verb == "alter" && c.word(1) == "table" && (2..9).any(|i| c.word(i) == "row" && c.word(i + 1) == "level") {
        c.bump();
        c.bump();
        if c.eat("if") { c.eat("exists"); }
        c.eat("only");
        return Some(roles::qualified(&mut c).map_or(false, |t| own(&t)));
    }
    None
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
        match statement {
            Statement::DropIndex(s, false) => return s.names.iter().all(|n| self.owns_index(n)),
            Statement::Owner(n, true, _) => return self.spaces.iter().any(|(&oid, s)| s.name == n.name && self.made_here(oid)),
            Statement::Owner(n, false, _) => {
                let key = namespace::key(self.resolve_schema(n), &n.name);
                if self.objects.sequences.get(&key).map_or(false, |s| self.made_here(s.id)) { return true; }
            }
            Statement::Routine(src) => if let Ok(Utility::Alter(_, name, _, Alteration::Owner(_))) = parse_utility(src) {
                return self.candidates(&name).map_or(false, |ids| !ids.is_empty() && ids.into_iter().all(|id| self.made_here(id)));
            },
            _ => {}
        }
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
    pub(super) fn made(&self, table: &Table) -> bool {
        table.schema != temporary::TEMP && self.made_here(table.oid)
    }

    fn made_here(&self, oid: u32) -> bool { self.tx().map_or(false, |tx| tx.owns_definition(oid)) }

    /// Before a change of object `oid` that others may have: hold it, so that
    /// a second change waits. `what` names the thing changed, and `changed`
    /// says whether definitions loaded from one new entry have it. `again`
    /// runs the second statement on the first one's result, where PostgreSQL
    /// locks the object; otherwise it fails, where PostgreSQL only holds the
    /// catalog row.
    pub(super) fn hold_object(&self, oid: u32, what: String, again: bool,
        changed: &dyn Fn(u32, &functions_user::Catalog) -> bool) -> Result<(), SqlError> {
        let tx = self.tx()?;
        if tx.owns_definition(oid) { return Ok(()); }
        tx.revise(oid);
        let takes = |key: u32, bytes: &[u8]| {
            let mut one = functions_user::Catalog::default();
            // One that can't be read might.
            one.load(key, bytes).map_or(true, |_| changed(key, &one))
        };
        let name = format!("\0{}", what);
        if again { return tx.claim(0, &name, &takes); }
        if tx.hold(0, &name, &takes)? { return Err(store::locks::changed()); }
        Ok(())
    }

    /// Hold the name and argument types of a routine that is defined, so that
    /// two definitions of one signature wait and overloads don't. `old` is
    /// the routine that it replaces.
    pub(super) fn hold_routine(&self, schema: u32, name: &str, args: &[u32], replace: bool,
        old: Option<u32>) -> Result<(), SqlError> {
        let tx = self.tx()?;
        if let Some(oid) = old { tx.revise(oid); }
        let takes = |key: u32, bytes: &[u8]| {
            let mut one = functions_user::Catalog::default();
            one.load(key, bytes).map_or(true, |_| one.functions.values()
                .any(|f| f.schema == schema && f.name == name && signature::inputs(&f.args) == args))
        };
        if !tx.hold(schema, &format!("\0f{} {:?}", name, args), &takes)? { return Ok(()); }
        // PostgreSQL waited on the row that it replaces, or on the unique
        // index where both are new.
        if old.is_some() { return Err(store::locks::changed()); }
        if !replace { return tx.claim(schema, &format!("\0r{} {:?}", name, args), &takes); }
        Err(SqlError::new("23505", "duplicate key value violates unique constraint \"pg_proc_proname_args_nsp_index\"".to_string()))
    }

    /// Whether the statement that starts keeps its definitions private.
    pub fn define_privately(&mut self, on: bool) -> Result<(), SqlError> {
        self.batch.get_mut().as_mut().ok_or_else(no_transaction)?.define_privately(on);
        Ok(())
    }

    /// Whether the open transaction holds definitions that are private.
    pub fn own_definitions(&self) -> bool { self.tx().map_or(false, |tx| tx.defined()) }

    /// Whether it changed, privately, definitions that other sessions had.
    pub fn revises_definitions(&self) -> bool { self.tx().map_or(false, |tx| tx.revises()) }

    /// Whether the statement was denied only because someone else has
    /// committed definitions since it began.
    pub fn outdated(&self) -> bool { self.tx().map_or(false, |tx| tx.outdated()) }

    /// Let the denied statement run again as it did.
    pub fn again(&self) { if let Ok(tx) = self.tx() { tx.again(); } }

    /// A role can be dropped from another database, which doesn't see the
    /// objects that the open transaction made for it.
    fn check_roles(&self) -> Result<(), SqlError> {
        let (tx, sec) = (self.tx()?, self.sec());
        for a in sec.acls.values().filter(|a| tx.wrote_definition(a.id)) {
            let named = a.items.iter().flat_map(|g| [g.by, g.to]);
            if let Some(gone) = std::iter::once(a.owner).chain(named).find(|r| *r != 0 && !sec.roles.contains_key(r)) {
                return Err(SqlError::new("42704", format!("role {} was concurrently dropped", gone)));
            }
        }
        for p in sec.policies.iter().filter(|(&id, _)| tx.wrote_definition(id)).map(|(_, p)| p) {
            if let Some(gone) = p.roles.iter().find(|r| **r != 0 && !sec.roles.contains_key(r)) {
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
