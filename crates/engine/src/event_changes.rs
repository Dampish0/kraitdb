//! From the inventories before and after a statement, what it created,
//! altered and dropped, as PostgreSQL's event trigger functions report it.
use super::*;
use event_objects::{words, Command, Dropped, Inventory, Key, Object, RELATION, TYPE, ROUTINE, CONSTRAINT, OPERATOR, CAST, TRIGGER, NAMESPACE, EXTENSION, POLICY};
use functions_user::qualified;
use plpgsql::{parse_utility, Argument, CollationCommand, ObjectCommand, Target, Utility};

/// Whether an ALTER TABLE action may remove an object.
fn removes(action: &sql::Alter) -> bool {
    use sql::Alter as A;
    match action {
        A::Multiple(all) => all.iter().any(removes),
        A::Only(inner) => removes(inner),
        A::Drop(..) | A::DropExisting(..) | A::DropConstraint(..) | A::Default(_, None) | A::Identity(..) => true,
        _ => false,
    }
}

/// The columns and constraints of `table` that an ALTER TABLE names to drop.
fn dropped_parts(action: &sql::Alter, table: &Key, all: &Inventory, named: &mut Vec<Key>) {
    use sql::Alter as A;
    match action {
        A::Multiple(list) => for a in list { dropped_parts(a, table, all, named); },
        A::Only(inner) => dropped_parts(inner, table, all, named),
        A::Drop(column, _) | A::DropExisting(column, _) => named.push((RELATION, table.1, column.name.clone())),
        A::DropConstraint(name, ..) => named.extend(all.iter().filter(|(k, o)| k.0 == CONSTRAINT && o.relation == table.1
            && o.names.last().map_or(false, |n| *n == name.name)).map(|(k, _)| k.clone())),
        _ => {}
    }
}

impl Engine {
    /// The relation, sequence or index that a name stands for.
    fn inventory_relation(&self, n: &QualifiedName, all: &Inventory) -> Option<Key> {
        let schema = self.resolve_schema(n);
        let schema = if schema == temporary::TEMP { "pg_temp" } else { self.space_name(schema) };
        all.iter().find(|(k, o)| k.0 == RELATION && k.2.is_empty() && o.schema.as_deref() == Some(schema)
            && o.name.as_deref() == Some(n.name.as_str())).map(|(k, _)| k.clone())
    }

    fn named_text(&self, raw: &str, all: &Inventory) -> Option<Key> {
        self.inventory_relation(&qualified(raw), all)
    }

    /// The objects that a statement names: those it alters, comments on or
    /// was asked to drop.
    pub(super) fn event_targets(&self, statement: &Statement, all: &Inventory) -> Vec<Key> {
        use Statement as S;
        let find = |class: u32, test: &dyn Fn(&Key, &Object) -> bool| -> Option<Key> {
            all.iter().find(|(k, o)| k.0 == class && test(k, o)).map(|(k, _)| k.clone())
        };
        let schema = |name: &str| find(NAMESPACE, &|_, o| o.name.as_deref() == Some(name));
        let named_type = |n: &QualifiedName| {
            all.iter().find(|(k, o)| k.0 == TYPE && k.2.is_empty() && o.name.as_deref() == Some(n.name.as_str())
                && n.schema.as_ref().map_or(true, |s| o.schema.as_ref() == Some(s))).map(|(k, _)| k.clone())
        };
        let one = match statement {
            S::Existing(inner) => return self.event_targets(inner, all),
            S::Alter(n, sql::Alter::Rename(_, new)) => self.inventory_relation(n, all).map(|k| (k.0, k.1, new.name.clone())),
            S::Alter(n, _) | S::Owner(n, false, _) | S::ViewOwner(n, _, _) | S::AlterView(n, _, _) | S::Refresh(n, ..) =>
                self.inventory_relation(n, all),
            S::Sequence { name, .. } | S::AlterSequence(name, ..) => self.inventory_relation(name, all),
            S::View(v) => self.inventory_relation(&v.name, all),
            S::Owner(n, true, _) => schema(&n.name),
            S::RenameSchema(old, _) => schema(old),
            S::Statistics(s) => {
                let key = |n: &QualifiedName| self.owned_statistics(n).ok()
                    .map(|s| (statistics_objects::CLASS, s.oid, String::new()));
                match &**s {
                    sql::StatisticsStmt::Alter { name, .. } => key(name),
                    sql::StatisticsStmt::Drop { names, .. } => return names.iter().filter_map(key).collect(),
                    sql::StatisticsStmt::Create { .. } => None,
                }
            }
            S::DropSchema(names, ..) => return names.iter().filter_map(|n| schema(n)).collect(),
            S::DropTable(d) | S::DropSequence(d) | S::DropIndex(d, _) | S::DropView(d, _) =>
                return d.names.iter().filter_map(|n| self.inventory_relation(n, all)).collect(),
            S::TypeDdl(n, ..) => named_type(n),
            S::DropType(d, _) => return d.names.iter().filter_map(named_type).collect(),
            S::Routine(src) | S::Comment(src) => return self.utility_targets(src, all),
            S::Reindex(r) => {
                let Some(found) = r.name.as_ref().and_then(|n| self.inventory_relation(n, all)) else { return Vec::new(); };
                if all.get(&found).map_or(false, |o| o.kind == "index") { Some(found) } else {
                    return all.iter().filter(|(_, o)| o.kind == "index" && o.relation == found.1).map(|(k, _)| k.clone()).collect();
                }
            }
            _ => None,
        };
        one.into_iter().collect()
    }

    fn utility_targets(&self, src: &str, all: &Inventory) -> Vec<Key> {
        let part = |class: u32, table: &str, name: &str| -> Option<Key> {
            let table = self.named_text(table, all)?;
            all.iter().find(|(k, o)| k.0 == class && o.relation == table.1 && o.names.last().map_or(false, |n| n == name))
                .map(|(k, _)| k.clone())
        };
        let routine = |procedure: Option<bool>, name: &str, args: Option<Vec<Argument>>| {
            self.routine_for(procedure, name, args).ok().map(|id| (ROUTINE, id, String::new()))
        };
        let collation = |name: &str| self.collation_oid(name).ok().map(|id| (collations::CLASS, id, String::new()));
        // A policy is named by `CREATE | ALTER | DROP POLICY [IF EXISTS] p ON t`.
        let words = words(src);
        if words.get(1).map_or(false, |w| w == "policy") {
            let Ok(mut c) = plpgsql::Cursor::new(src) else { return Vec::new(); };
            c.eat("create"); c.eat("alter"); c.eat("drop"); c.eat("policy");
            if c.eat("if") { c.eat("exists"); }
            let (Ok(name), true) = (c.id(), c.eat("on")) else { return Vec::new(); };
            return c.object().ok().and_then(|table| part(POLICY, &table, &name)).into_iter().collect();
        }
        let Ok(utility) = parse_utility(src) else { return Vec::new(); };
        let one = match utility {
            Utility::Create(mut f) => {
                if self.resolve_arguments(&mut f.args, false).is_err() { return Vec::new(); }
                routine(Some(f.procedure), &f.name, Some(f.args.into_iter().filter(|a| a.mode != "out").collect()))
            }
            Utility::Alter(procedure, name, args, _) => routine(procedure, &name, args),
            Utility::Drop(procedure, _, targets, _) =>
                return targets.into_iter().filter_map(|(name, args)| routine(procedure, &name, args)).collect(),
            Utility::Trigger(t) => part(TRIGGER, &t.table, &t.name),
            Utility::DropTrigger(_, name, table) | Utility::RenameTrigger(name, table, _) => part(TRIGGER, &table, &name),
            Utility::Enable(table, ..) => self.named_text(&table, all),
            Utility::Do(_) => None,
            Utility::Object(command) => match command {
                ObjectCommand::Comment(target, _) => match target {
                    Target::Relation(_, raw) => self.named_text(&raw, all),
                    Target::Column(table, column) => self.named_text(&table, all).map(|k| (k.0, k.1, column)),
                    Target::Schema(name) => all.iter().find(|(k, o)| k.0 == NAMESPACE && o.name.as_deref() == Some(name.as_str()))
                        .map(|(k, _)| k.clone()),
                    Target::Type(_, text) => self.written_type(&text).ok().map(|(_, oid)| (TYPE, oid, String::new())),
                    Target::Routine(procedure, name, args) => routine(procedure, &name, args),
                    Target::Trigger(name, table) => part(TRIGGER, &table, &name),
                    Target::Collation(name) => collation(&name),
                    Target::Policy(name, table) => part(POLICY, &table, &name),
                    Target::Statistics(name) => self.owned_statistics(&qualified(&name)).ok()
                        .map(|s| (statistics_objects::CLASS, s.oid, String::new())),
                    Target::Constraint(name, table, false) => part(CONSTRAINT, &table, &name),
                    Target::Extension(name) => all.iter().find(|(k, o)| k.0 == EXTENSION && o.name.as_deref() == Some(name.as_str()))
                        .map(|(k, _)| k.clone()),
                    _ => None,
                },
                ObjectCommand::DropOperator(_, list, _) => return list.into_iter()
                    .filter_map(|t| self.operator_for(t).ok()).map(|id| (OPERATOR, id, String::new())).collect(),
                ObjectCommand::DropAggregate(_, list, _) => return list.into_iter()
                    .filter_map(|(name, args)| self.aggregate_for(&name, args).ok()).map(|id| (ROUTINE, id, String::new())).collect(),
                ObjectCommand::Collation(command) => match command {
                    CollationCommand::Create { .. } => None,
                    CollationCommand::Alter(name, _) => collation(&name),
                    CollationCommand::Drop(_, names, _) => return names.iter().filter_map(|n| collation(n)).collect(),
                },
                ObjectCommand::DropCast(_, types) =>
                    self.cast_for(types.0, types.1).ok().map(|id| (CAST, id, String::new())),
                _ => None,
            },
        };
        one.into_iter().collect()
    }

    /// What `statement`, with the command tag `tag`, made of `before`.
    pub(super) fn event_changes(&self, statement: &Statement, tag: &str, targets: Vec<Key>, before: &Inventory,
        after: &Inventory) -> Result<(Vec<Command>, Vec<Dropped>), SqlError> {
        let removing = tag.starts_with("DROP") || match statement {
            Statement::Alter(_, action) => removes(action),
            Statement::TypeDdl(_, _, src) => words(src).iter().any(|w| w == "drop"),
            Statement::Routine(src) => tag.starts_with("ALTER") && words(src).iter().any(|w| w == "drop"),
            _ => false,
        };
        let same = |all: &Inventory, o: &Object| all.values().any(|x| x.kind == o.kind && x.identity == o.identity);
        let mut dropped = Vec::new();
        if removing {
            let mut named = targets.clone();
            if let Statement::Alter(_, action) = statement {
                if let Some(table) = targets.first() { dropped_parts(action, table, before, &mut named); }
            }
            let gone: Vec<(&Key, &Object)> = before.iter()
                .filter(|(k, o)| !after.contains_key(*k) && !same(after, o)).collect();
            let roots: Vec<u32> = gone.iter().filter(|(k, _)| named.contains(k)).map(|(_, o)| o.relation)
                .filter(|&r| r != 0).collect();
            let has = |relation: u32| gone.iter().any(|(k, _)| k.0 == RELATION && k.1 == relation && k.2.is_empty());
            for (key, o) in &gone {
                // A column that goes with its table isn't reported.
                if o.kind == "table column" && has(o.relation) { continue; }
                let original = named.contains(key);
                let normal = !original && !roots.contains(&o.relation) && o.kind != "type";
                dropped.push(Dropped { class: key.0, oid: key.1, original, normal, object: (*o).clone() });
            }
            // The named objects with their parts, then what cascaded.
            dropped.sort_by_key(|d| {
                let root = targets.iter().position(|k| k.1 == d.oid && k.0 == d.class
                    || d.object.relation != 0 && k.0 == RELATION && k.1 == d.object.relation);
                (root.unwrap_or(usize::MAX), !d.original, d.object.relation, d.object.rank, d.oid)
            });
        }
        let mut commands = Vec::new();
        let row = |key: &Key, o: &Object, tag: String| Command {
            object: Some((key.0, key.1, o.sub)), tag, kind: o.kind.to_string(),
            schema: if matches!(o.kind, "trigger" | "policy") { None } else { o.schema.clone() },
            identity: Some(o.identity.clone()),
        };
        if tag.starts_with("DROP") { return Ok((commands, dropped)); }
        if matches!(tag, "GRANT" | "REVOKE" | "ALTER DEFAULT PRIVILEGES") {
            let Statement::Routine(src) = statement else { return Ok((commands, dropped)); };
            let words = words(src);
            let after_on = words.iter().position(|w| w == "on").and_then(|i| words.get(i.saturating_add(1)));
            let mut kind = after_on.map_or("table", String::as_str).to_ascii_uppercase();
            if !matches!(kind.as_str(), "TABLE" | "TABLES" | "SEQUENCE" | "SEQUENCES" | "FUNCTION" | "FUNCTIONS"
                | "PROCEDURE" | "ROUTINE" | "ROUTINES" | "SCHEMA" | "SCHEMAS" | "TYPE" | "TYPES" | "DOMAIN" | "LANGUAGE") {
                kind = "TABLE".to_string();
            }
            commands.push(Command { object: None, tag: tag.to_string(), kind, schema: None, identity: None });
            return Ok((commands, dropped));
        }
        let mut made: Vec<(&Key, &Object)> = after.iter().filter(|(k, o)| !before.contains_key(*k) && !same(before, o)
            && !matches!(o.kind, "table column" | "default value" | "table constraint" | "domain constraint" | "rule")
            && !(o.kind == "type" && (o.relation != 0 || !k.2.is_empty()))).collect();
        match tag {
            "CREATE TABLE" | "CREATE TABLE AS" | "SELECT INTO" | "CREATE SCHEMA" => {}
            "ALTER TABLE" | "ALTER FOREIGN TABLE" => made.retain(|(_, o)| o.kind == "sequence"),
            "CREATE EXTENSION" => made.retain(|(_, o)| o.kind == "extension"),
            "CREATE MATERIALIZED VIEW" | "CREATE VIEW" => made.retain(|(_, o)| o.kind.ends_with("view")),
            _ if tag.starts_with("ALTER") => made.clear(),
            _ => {}
        }
        // Sequences come before the table that they serve, and are given to
        // its column after it.
        // CREATE SCHEMA makes its other objects one by one.
        let each = tag == "CREATE SCHEMA";
        made.sort_by_key(|(k, o)| (match o.kind { "schema" => 0, "sequence" => 1, "index" if !each => 3, "trigger" if !each => 4, _ => 2 }, k.1));
        let own_tag = |kind: &str| {
            let main = tag.strip_prefix("CREATE ").map_or(false, |rest| match kind {
                "table" => matches!(rest, "TABLE" | "TABLE AS"),
                "type" => matches!(rest, "TYPE" | "DOMAIN"),
                _ => false,
            }) || tag == "SELECT INTO" && kind == "table";
            if main { tag.to_string() } else { format!("CREATE {}", if kind == "statistics object" { "STATISTICS".to_string() }
                else { kind.to_ascii_uppercase() }) }
        };
        for (key, o) in &made { commands.push(row(key, o, own_tag(o.kind))); }
        let mut altered = targets;
        // A new table's foreign keys are added to it afterwards.
        if tag == "CREATE TABLE" {
            for (key, o) in &made {
                if o.kind != "table" { continue; }
                let foreign = self.tables.of(key.1)
                    .map_or(false, |t| t.rules.iter().any(|r| matches!(r.test, constraints::Test::Foreign(_))));
                if foreign { commands.push(row(key, o, "ALTER TABLE".to_string())); }
            }
        }
        altered.retain(|k| !made.iter().any(|(m, _)| *m == k));
        for key in altered {
            let Some(o) = after.get(&key) else { continue; };
            // A replaced view is reported for its columns and for itself.
            if tag == "CREATE VIEW" && before.contains_key(&key) { commands.push(row(&key, o, tag.to_string())); }
            commands.push(row(&key, o, tag.to_string()));
        }
        for (key, o) in &made {
            if o.kind == "sequence" && o.relation != 0 && matches!(tag, "CREATE TABLE" | "ALTER TABLE") {
                commands.push(row(key, o, "ALTER SEQUENCE".to_string()));
            }
        }
        Ok((commands, dropped))
    }
}
