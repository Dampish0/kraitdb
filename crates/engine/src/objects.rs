//! The commands that `plpgsql::ObjectCommand` holds: which module runs each.
use super::*;
use plpgsql::{CollationCommand, Argument, ObjectCommand};

/// The command tag, as a read-only transaction refuses it by.
pub(super) fn command_name(command: &ObjectCommand) -> &'static str {
    match command {
        ObjectCommand::Comment(..) => "COMMENT",
        ObjectCommand::CreateAggregate(_) => "CREATE AGGREGATE",
        ObjectCommand::DropAggregate(..) => "DROP AGGREGATE",
        ObjectCommand::AlterAggregate(..) => "ALTER AGGREGATE",
        ObjectCommand::CreateOperator(_) => "CREATE OPERATOR",
        ObjectCommand::DropOperator(..) => "DROP OPERATOR",
        ObjectCommand::AlterOperator(..) => "ALTER OPERATOR",
        ObjectCommand::CreateAccessMethod(..) => "CREATE ACCESS METHOD",
        ObjectCommand::DropAccessMethod(..) => "DROP ACCESS METHOD",
        ObjectCommand::CreateCast(_) => "CREATE CAST",
        ObjectCommand::DropCast(..) => "DROP CAST",
        ObjectCommand::Collation(CollationCommand::Create { .. }) => "CREATE COLLATION",
        ObjectCommand::Collation(CollationCommand::Drop(..)) => "DROP COLLATION",
        ObjectCommand::Collation(CollationCommand::Alter(..)) => "ALTER COLLATION",
        ObjectCommand::Search(plpgsql::SearchCommand::Create(..)) => "CREATE TEXT SEARCH CONFIGURATION",
        ObjectCommand::Search(plpgsql::SearchCommand::Drop(..)) => "DROP TEXT SEARCH CONFIGURATION",
        ObjectCommand::Search(plpgsql::SearchCommand::Alter(..)) => "ALTER TEXT SEARCH CONFIGURATION",
        ObjectCommand::CreateLanguage(_) => "CREATE LANGUAGE",
        ObjectCommand::DropLanguage(..) => "DROP LANGUAGE",
        ObjectCommand::CreateEventTrigger(_) => "CREATE EVENT TRIGGER",
        ObjectCommand::AlterEventTrigger(..) => "ALTER EVENT TRIGGER",
        ObjectCommand::DropEventTrigger(..) => "DROP EVENT TRIGGER",
    }
}

impl Engine {
    pub(super) fn object_command(&mut self, command: ObjectCommand) -> Result<QueryResult, SqlError> {
        match command {
            ObjectCommand::Comment(target, value) => self.comment(target, value),
            ObjectCommand::CreateAggregate(def) => self.create_aggregate(*def),
            ObjectCommand::DropAggregate(missing, list, cascade) => self.drop_aggregate(missing, list, cascade),
            ObjectCommand::AlterAggregate(target, action) => self.alter_aggregate(target, action),
            ObjectCommand::CreateOperator(def) => self.create_operator(*def),
            ObjectCommand::DropOperator(missing, list, cascade) => self.drop_operator(missing, list, cascade),
            ObjectCommand::AlterOperator(target, change) => self.alter_operator(target, change),
            ObjectCommand::CreateAccessMethod(name, index, handler) =>
                self.create_access_method(name, index, &handler.replace('\0', ".")),
            ObjectCommand::DropAccessMethod(missing, name, cascade) => self.drop_access_method(missing, &name, cascade),
            ObjectCommand::CreateCast(def) => self.create_cast(*def),
            ObjectCommand::DropCast(missing, types) => self.drop_cast(missing, types.0, types.1),
            ObjectCommand::Collation(command) => self.collation_command(command),
            ObjectCommand::Search(command) => self.search_command(command),
            ObjectCommand::CreateLanguage(def) => self.create_language(*def),
            ObjectCommand::DropLanguage(missing, names) => self.drop_languages(missing, names),
            ObjectCommand::CreateEventTrigger(def) => self.create_event_trigger(*def),
            ObjectCommand::AlterEventTrigger(name, change) => self.alter_event_trigger(name, change),
            ObjectCommand::DropEventTrigger(missing, names, _) => self.drop_event_triggers(missing, names),
        }
    }

    /// The routine that a command names by signature, or the error for none.
    pub(super) fn routine_for(&self, procedure: Option<bool>, raw: &str, mut args: Option<Vec<Argument>>) -> Result<u32, SqlError> {
        if let Some(a) = &mut args {
            self.resolve_arguments(a, false).map_err(|mut e| {
                if e.code == "42704" { e.message = signature::quoted_type(&e.message); }
                e
            })?;
        }
        match self.find_routine(procedure, raw, args.as_deref())? {
            routine_alter::Found::Routine(id, _) => Ok(id),
            routine_alter::Found::Missing(signature) => {
                let name = namespace::display_name(&functions_user::qualified(raw));
                let mut e = routine_alter::not_found(procedure, signature, &name);
                e.hint = None;
                Err(e)
            }
        }
    }
}
