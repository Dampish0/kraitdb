//! Comments on objects whose own record has no room for them (catalog tag
//! 149): their records, their lifetime and what the catalogs show of them.
//! Comments on tables, columns and indexes stay in the table record, and
//! those on schemas in the schema record.
use super::*;
use plpgsql::Target;

pub(super) const COMMENT: u8 = 149;
pub(super) const RELATION: u32 = 1259;
pub(super) const PROC: u32 = 1255;
pub(super) const TYPE: u32 = 1247;
pub(super) const CONSTRAINT: u32 = 2606;
const TRIGGER: u32 = 2620;
const POLICY: u32 = 3256;
pub(super) const EXTENSION: u32 = 3079;
pub(super) const OPERATOR: u32 = 2617;
pub(super) const CAST: u32 = 2605;
const NAMESPACE: u32 = 2615;
const DATABASE: u32 = 1262;
const ROLE: u32 = 1260;
const PLPGSQL: u32 = 13667;

/// The class, object and sub-object. A constraint is kept by the table or
/// domain that holds it and a hash of its name, which outlives a rebuild of
/// its index.
pub(super) type Target3 = (u32, u32, u32);

/// Each comment with the key of its record.
pub(super) type Comments = BTreeMap<Target3, (u32, String)>;

fn invalid() -> SqlError { SqlError::new("XX001", "invalid comment record in rattleDB catalog".to_string()) }

fn word(bytes: &[u8], at: usize) -> Result<u32, SqlError> {
    let part = bytes.get(at..at.saturating_add(4)).ok_or_else(invalid)?;
    <[u8; 4]>::try_from(part).map(u32::from_le_bytes).map_err(|_| invalid())
}

/// Whether the record is a comment, which is then added to `all`.
pub(super) fn load(all: &mut Comments, key: u32, bytes: &[u8]) -> Result<bool, SqlError> {
    if bytes.first() != Some(&COMMENT) { return Ok(false); }
    if bytes.get(1) != Some(&1) { return Err(invalid()); }
    let target = (word(bytes, 2)?, word(bytes, 6)?, word(bytes, 10)?);
    let text = std::str::from_utf8(bytes.get(14..).ok_or_else(invalid)?).map_err(|_| invalid())?;
    if all.insert(target, (key, text.to_string())).is_some() { return Err(invalid()); }
    Ok(true)
}

fn shared(class: u32) -> bool { matches!(class, DATABASE | ROLE) }

/// FNV-1a, never zero: a zero sub-object is the object itself.
pub(super) fn hash(name: &str) -> u32 {
    name.bytes().fold(0x811c_9dc5u32, |h, b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193)) | 1
}

fn missing_relation(name: &QualifiedName) -> SqlError {
    SqlError::new("42P01", format!("relation \"{}\" does not exist", namespace::display_name(name)))
}

fn wrong_kind(name: &str, kind: &str) -> SqlError {
    let article = if kind == "index" { "an" } else { "a" };
    SqlError::new("42809", format!("\"{}\" is not {} {}", name, article, kind))
}

fn not_owner(kind: &str, name: &str) -> SqlError { roles::denied(format!("must be owner of {} {}", kind, name)) }

/// What holds the columns or constraints that a comment names.
enum Relation {
    Table(Table),
    Sequence(u32),
    Index(u32, String),
    Composite(u32),
}

impl Engine {
    fn owns(&self, id: u32, kind: &str) -> bool { self.sec().has(self.uid(), self.owner_of(id, kind), "usage") }

    /// Set the comment, or with an empty one remove it.
    pub(super) fn set_comment(&mut self, target: Target3, text: &str) -> Result<(), SqlError> {
        let old = self.objects.comments.get(&target).map(|c| c.0);
        if !shared(target.0) {
            self.hold_object(target.1, format!("c{:?}", target), true, &|_, one| one.comments.contains_key(&target))?;
        }
        let tx = self.batch.get_mut().as_mut().ok_or_else(no_transaction)?;
        if text.is_empty() {
            if let Some(key) = old {
                tx.catalog_delete(key)?;
                self.objects.comments.remove(&target);
            }
            return Ok(());
        }
        let key = match old { Some(key) => key, None => tx.catalog_oid()? };
        let mut bytes = vec![COMMENT, 1];
        for part in [target.0, target.1, target.2] { bytes.extend_from_slice(&part.to_le_bytes()); }
        bytes.extend_from_slice(text.as_bytes());
        if shared(target.0) { tx.catalog_put_shared(key, &bytes)?; } else { tx.catalog_put(key, &bytes)?; }
        self.objects.comments.insert(target, (key, text.to_string()));
        Ok(())
    }

    fn comment_relation(&self, name: &QualifiedName) -> Result<Relation, SqlError> {
        self.known_schema(name)?;
        let schema = self.resolve_schema(name);
        namespace::allow(schema)?;
        let key = namespace::key(schema, &name.name);
        if let Some(t) = self.tables.get(&key) { return Ok(Relation::Table(t.clone())); }
        if let Some(s) = self.objects.sequences.get(&key) { return Ok(Relation::Sequence(s.id)); }
        if let Some((t, x)) = self.tables.values().filter(|t| t.schema == schema).find_map(|t|
            t.indexes.iter().find(|x| x.spec.name == name.name).map(|x| (t, x))) {
            return Ok(Relation::Index(x.oid, t.key()));
        }
        // A composite type is found like a relation, along the search path.
        let written = namespace::display_name(name);
        if let Some((id, t)) = self.named(&written) {
            if matches!(t.kind, named::Data::Composite(_)) { return Ok(Relation::Composite(id)); }
        }
        Err(missing_relation(name))
    }

    /// Store the comment of a table, column or index in the table record.
    fn comment_table(&mut self, mut table: Table, oid: u32, column: usize, value: &str) -> Result<(), SqlError> {
        if value.is_empty() { table.comments.remove(&(oid, column)); }
        else { table.comments.insert((oid, column), value.to_string()); }
        table.save(self.batch.get_mut().as_mut().ok_or_else(no_transaction)?)?;
        self.tables.insert(table.key(), table);
        Ok(())
    }

    fn comment_on_relation(&mut self, kind: &str, raw: &str, value: &str) -> Result<(), SqlError> {
        let name = functions_user::qualified(raw);
        let local = name.name.clone();
        match self.comment_relation(&name)? {
            Relation::Table(t) => {
                if t.kind() != kind { return Err(wrong_kind(&local, kind)); }
                if !self.owns(t.oid, "table") { return Err(not_owner(kind, &local)); }
                self.comment_table(t.clone(), t.oid, 0, value)
            }
            Relation::Index(oid, table) => {
                if kind != "index" { return Err(wrong_kind(&local, kind)); }
                let t = self.tables.get(&table).cloned().ok_or_else(no_transaction)?;
                if !self.owns(t.oid, "table") { return Err(not_owner(kind, &local)); }
                self.comment_table(t, oid, 0, value)
            }
            Relation::Sequence(id) => {
                if kind != "sequence" { return Err(wrong_kind(&local, kind)); }
                if !self.owns(id, "sequence") { return Err(not_owner(kind, &local)); }
                self.set_comment((RELATION, id, 0), value)
            }
            Relation::Composite(_) => Err(wrong_kind(&local, kind)),
        }
    }

    fn comment_on_column(&mut self, raw: &str, column: &str, value: &str) -> Result<(), SqlError> {
        // A name of three parts starts with the database.
        let parts: Vec<&str> = raw.split('\0').collect();
        let raw = match parts.as_slice() {
            [database, schema, table] => {
                if *database != self.settings.database {
                    return Err(SqlError::new("0A000", format!("cross-database references are not implemented: {}", parts.join("."))));
                }
                format!("{}\0{}", schema, table)
            }
            [_] | [_, _] => raw.to_string(),
            _ => return Err(SqlError::new("42601", format!("improper relation name (too many dotted names): {}", parts.join(".")))),
        };
        let name = functions_user::qualified(&raw);
        let local = name.name.clone();
        let none = || SqlError::new("42703", format!("column \"{}\" of relation \"{}\" does not exist", column, local));
        let refused = |kinds: &str| SqlError::new("42809", format!("cannot set comment on relation \"{}\"", local))
            .with_detail(format!("This operation is not supported for {}.", kinds));
        match self.comment_relation(&name)? {
            Relation::Table(t) => {
                let at = t.column_index(column).ok_or_else(none)?.saturating_add(1);
                if !self.owns(t.oid, "table") { return Err(not_owner("relation", &local)); }
                self.comment_table(t.clone(), t.oid, at, value)
            }
            Relation::Composite(id) => {
                let at = self.field_number(id, column).ok_or_else(none)?;
                if !self.owns(id, "type") { return Err(not_owner("relation", &local)); }
                self.set_comment((RELATION, id, at), value)
            }
            Relation::Sequence(_) => Err(refused("sequences")),
            Relation::Index(..) => Err(refused("indexes")),
        }
    }

    fn field_number(&self, id: u32, field: &str) -> Option<u32> {
        let Some(named::Data::Composite(fields)) = self.objects.types.get(&id).map(|t| &t.kind) else { return None; };
        fields.iter().position(|f| f.0 == field).and_then(|i| u32::try_from(i.saturating_add(1)).ok())
    }

    /// The type that `text` names, as COMMENT and the cast commands read it.
    pub(super) fn written_type(&self, text: &str) -> Result<(Type, u32), SqlError> {
        let (ty, _, domain) = self.signature_type(text, signature::Place::Result)?;
        Ok((ty, domain))
    }

    fn comment_on_type(&mut self, domain: bool, text: &str, value: &str) -> Result<(), SqlError> {
        let (ty, over) = self.written_type(text)?;
        let id = if over != 0 { over } else { ty.oid() };
        if domain && !matches!(self.objects.types.get(&id).map(|t| &t.kind), Some(named::Data::Domain(_))) {
            return Err(wrong_kind(text, "domain"));
        }
        let owned = if id < 16384 { self.superuser() } else { self.owns(id, "type") };
        if !owned { return Err(not_owner("type", &self.type_name(if over != 0 { Type::Named(over) } else { ty }))); }
        self.set_comment((TYPE, id, 0), value)
    }

    fn comment_on_routine(&mut self, procedure: Option<bool>, raw: &str, args: Option<Vec<plpgsql::Argument>>,
                          value: &str) -> Result<(), SqlError> {
        let id = self.routine_for(procedure, raw, args)?;
        let f = self.objects.functions.get(&id).cloned().ok_or_else(functions_user::invalid)?;
        let kind = if f.procedure { "procedure" } else { "function" };
        if !self.owns(id, "function") { return Err(not_owner(kind, &f.name)); }
        self.set_comment((PROC, id, 0), value)
    }

    fn comment_on_role(&mut self, name: &str, value: &str) -> Result<(), SqlError> {
        let id = self.role_id(name)?;
        let refused = |detail: String| Err(roles::denied("permission denied".to_string()).with_detail(detail));
        if !self.superuser() {
            if self.sec().admin(id) {
                return refused("The current user must have the SUPERUSER attribute.".to_string());
            }
            if !self.sec().roles.get(&self.uid()).map_or(false, |r| r.createrole) || !self.sec().has(self.uid(), id, "admin") {
                return refused(format!("The current user must have the CREATEROLE attribute and the ADMIN option on role \"{}\".", name));
            }
        }
        self.set_comment((ROLE, id, 0), value)
    }

    /// The constraint of a table or domain whose name hashes to `sub`, as its
    /// `pg_constraint` OID and name.
    fn constraint(&self, owner: u32, sub: u32) -> Option<(u32, String)> {
        if let Some(named::Data::Domain(d)) = self.objects.types.get(&owner).map(|t| &t.kind) {
            return d.checks.keys().enumerate().find(|(_, name)| hash(name) == sub)
                .and_then(|(i, name)| system::domain_check_oid(owner, i).map(|oid| (oid, name.clone())));
        }
        let table = self.tables.of(owner)?;
        table.rules.iter().map(|r| (r.oid, &r.name))
            .chain(table.indexes.iter().filter(|x| x.owner != index::Owner::None).map(|x| (x.oid, &x.spec.name)))
            .chain(self.objects.triggers.values().map(|(t, _)| t).filter(|t| t.constraint && t.table_oid == owner)
                .map(|t| (constraint_triggers::constraint_oid(t.oid), t.constraint_name())))
            .find(|(_, name)| hash(name) == sub).map(|(oid, name)| (oid, name.clone()))
    }

    fn comment_on_constraint(&mut self, name: &str, on: &str, domain: bool, value: &str) -> Result<(), SqlError> {
        if domain {
            let (ty, over) = self.written_type(&functions_user::qualified(on).name)
                .or_else(|_| self.written_type(&on.replace('\0', ".")))?;
            let id = if over != 0 { over } else { ty.oid() };
            let label = self.type_name(Type::Named(id));
            if self.constraint(id, hash(name)).map(|c| c.1).as_deref() != Some(name) {
                return Err(SqlError::new("42704", format!("constraint \"{}\" for domain {} does not exist", name, label)));
            }
            if !self.owns(id, "type") { return Err(not_owner("type", &label)); }
            return self.set_comment((CONSTRAINT, id, hash(name)), value);
        }
        let table = self.commented_table(on)?;
        if self.constraint(table.0, hash(name)).map(|c| c.1).as_deref() != Some(name) {
            return Err(SqlError::new("42704", format!("constraint \"{}\" for table \"{}\" does not exist", name, table.1)));
        }
        if !self.owns(table.0, "table") { return Err(not_owner("relation", &table.1)); }
        self.set_comment((CONSTRAINT, table.0, hash(name)), value)
    }

    /// The OID and name of the table that a trigger, policy or constraint is on.
    fn commented_table(&self, raw: &str) -> Result<(u32, String), SqlError> {
        let name = functions_user::qualified(raw);
        match self.comment_relation(&name)? {
            Relation::Table(t) => Ok((t.oid, t.name.clone())),
            _ => Err(wrong_kind(&name.name, "table")),
        }
    }

    pub(super) fn comment(&mut self, target: Target, value: Option<String>) -> Result<QueryResult, SqlError> {
        let result = QueryResult::command("COMMENT".to_string());
        let value = value.unwrap_or_default();
        match target {
            Target::Relation(kind, name) => self.comment_on_relation(kind, &name, &value)?,
            Target::Column(relation, column) => self.comment_on_column(&relation, &column, &value)?,
            Target::Schema(name) => {
                let id = self.required_schema(&name)?;
                namespace::allow(id)?;
                let mut space = self.spaces.get(&id).cloned().ok_or_else(no_transaction)?;
                self.require_owner(id, "schema", &name)?;
                self.hold_object(id, format!("s{}", id), true, &|key, _| key == id)?;
                space.comment = value;
                self.put_schema(id, space)?;
            }
            Target::Type(domain, text) => self.comment_on_type(domain, &text, &value)?,
            Target::Routine(procedure, name, args) => self.comment_on_routine(procedure, &name, args, &value)?,
            Target::Aggregate(name, args) => {
                let id = self.aggregate_for(&name, args)?;
                let short = functions_user::qualified(&name).name;
                self.own_aggregate(id, &short)?;
                self.set_comment((PROC, id, 0), &value)?;
            }
            Target::Operator(target) => {
                let name = functions_user::qualified(&target.0).name;
                let id = self.operator_for(target)?;
                self.require_owner(id, "operator", &name)?;
                self.set_comment((OPERATOR, id, 0), &value)?;
            }
            Target::SearchConfiguration(name) => {
                let (id, _) = self.owned_configuration(&name)?;
                self.set_comment((search_configs::CLASS, id, 0), &value)?;
            }
            Target::Collation(name) => {
                let (id, _) = self.owned_collation(&name)?;
                self.set_comment((collations::CLASS, id, 0), &value)?;
            }
            Target::Cast(types) => {
                let id = self.cast_for(types.0, types.1)?;
                let c = self.objects.casts.get(&id).ok_or_else(no_transaction)?;
                self.own_cast(&c.def.source, &c.def.target)?;
                self.set_comment((CAST, id, 0), &value)?;
            }
            Target::Language(name) => self.comment_on_language(&name, &value)?,
            Target::Extension(name) => {
                let id = if name == "plpgsql" { Some(PLPGSQL) }
                    else { self.objects.statistics.extensions.get(&name).map(|e| e.0) };
                let id = id.ok_or_else(|| SqlError::new("42704", format!("extension \"{}\" does not exist", name)))?;
                if !self.superuser() { return Err(not_owner("extension", &name)); }
                // PL/pgSQL's default comment is built in: a NUL hides it.
                let text = if value.is_empty() && id == PLPGSQL { "\0" } else { value.as_str() };
                self.set_comment((EXTENSION, id, 0), text)?;
            }
            Target::Role(name) => self.comment_on_role(&name, &value)?,
            Target::LargeObject(oid) => self.comment_large_object(oid, Some(value))?,
            Target::Database(name) => {
                let found = self.sec().databases.iter().find(|(_, d)| d.name == name).map(|(&id, _)| id);
                let Some(id) = found else {
                    return Ok(result.with_notice("WARNING",
                        SqlError::new("3D000", format!("database \"{}\" does not exist", name))));
                };
                if !self.owns(id, "database") { return Err(not_owner("database", &name)); }
                // The built-in databases have comments that a removal must hide.
                let text = if value.is_empty() && matches!(id, 1 | 4 | 5) { "\0" } else { value.as_str() };
                self.set_comment((DATABASE, id, 0), text)?;
            }
            Target::Trigger(name, on) => {
                let (table, label) = self.commented_table(&on)?;
                let found = self.objects.triggers.iter().find(|(_, (t, _))| t.table_oid == table && t.name == name).map(|(&id, _)| id);
                let id = found.ok_or_else(|| SqlError::new("42704",
                    format!("trigger \"{}\" for table \"{}\" does not exist", name, label)))?;
                if !self.owns(table, "table") { return Err(not_owner("relation", &label)); }
                self.set_comment((TRIGGER, id, 0), &value)?;
            }
            Target::Policy(name, on) => {
                let (table, label) = self.commented_table(&on)?;
                let found = self.sec().policies.iter().find(|(_, p)| p.table == table && p.name == name).map(|(&id, _)| id);
                let id = found.ok_or_else(|| SqlError::new("42704",
                    format!("policy \"{}\" for table \"{}\" does not exist", name, label)))?;
                if !self.owns(table, "table") { return Err(not_owner("relation", &label)); }
                self.set_comment((POLICY, id, 0), &value)?;
            }
            Target::EventTrigger(name) => {
                let id = self.owned_event_trigger(&name)?.oid;
                self.set_comment((event_triggers::CLASS, id, 0), &value)?;
            }
            Target::Statistics(name) => {
                let id = self.owned_statistics(&functions_user::qualified(&name))?.oid;
                self.set_comment((statistics_objects::CLASS, id, 0), &value)?;
            }
            Target::Constraint(name, on, domain) => self.comment_on_constraint(&name, &on, domain, &value)?,
            Target::Unsupported(kind) => {
                return Err(SqlError::new("0A000", format!("COMMENT ON {} is not supported yet", kind)));
            }
        }
        Ok(result)
    }

    fn comment_exists(&self, target: Target3) -> bool {
        let (class, id, sub) = target;
        match class {
            RELATION if sub == 0 => self.objects.sequences.values().any(|s| s.id == id),
            RELATION => matches!(self.objects.types.get(&id).map(|t| &t.kind),
                Some(named::Data::Composite(f)) if usize::try_from(sub).map_or(false, |n| n <= f.len())),
            PROC => self.objects.functions.contains_key(&id),
            OPERATOR => self.objects.operators.contains_key(&id),
            CAST => self.objects.casts.contains_key(&id),
            collations::CLASS => self.objects.collations.contains_key(&id),
            search_configs::CLASS => id < 16384 || self.objects.configurations.contains_key(&id),
            event_triggers::CLASS => self.objects.events.values().any(|t| t.oid == id),
            statistics_objects::CLASS => self.objects.extended.values().any(|s| s.oid == id),
            TYPE => id < 16384 || self.objects.types.contains_key(&id) || self.tables.values().any(|t| t.oid == id),
            CONSTRAINT => self.constraint(id, sub).is_some(),
            TRIGGER => self.objects.triggers.contains_key(&id),
            POLICY => self.sec().policies.contains_key(&id),
            EXTENSION => id == PLPGSQL || self.objects.statistics.extensions.values().any(|e| e.0 == id),
            DATABASE => self.sec().databases.contains_key(&id),
            ROLE => self.sec().roles.contains_key(&id),
            _ => true,
        }
    }

    /// What a change of definitions may move: the constraints and composite
    /// fields that have comments, by what doesn't change in a rename.
    pub(super) fn comment_anchors(&self) -> Vec<(Target3, u32, String)> {
        self.objects.comments.keys().filter_map(|&target| match target {
            (CONSTRAINT, owner, sub) => self.constraint(owner, sub).map(|(oid, name)| (target, oid, name)),
            (RELATION, id, sub) if sub != 0 => {
                let Some(named::Data::Composite(f)) = self.objects.types.get(&id).map(|t| &t.kind) else { return None; };
                let field = f.get(usize::try_from(sub.checked_sub(1)?).ok()?)?;
                Some((target, u32::try_from(f.len()).ok()?, field.0.clone()))
            }
            _ => None,
        }).collect()
    }

    /// Move the comments of renamed constraints and shifted fields, then drop
    /// every comment whose object is gone.
    pub(super) fn settle_comments(&mut self, anchors: Vec<(Target3, u32, String)>) -> Result<(), SqlError> {
        for (target, number, name) in anchors {
            let (class, owner, _) = target;
            let moved = if class == CONSTRAINT {
                if self.constraint(owner, target.2).is_some() { continue; }
                let Some(table) = self.tables.of(owner) else { continue; };
                let renamed = table.rules.iter().map(|r| (r.oid, &r.name))
                    .chain(table.indexes.iter().map(|x| (x.oid, &x.spec.name)))
                    .chain(self.objects.triggers.values().filter(|(t, _)| t.constraint)
                        .map(|(t, _)| (constraint_triggers::constraint_oid(t.oid), t.constraint_name())))
                    .find(|(oid, _)| *oid == number);
                renamed.map(|(_, new)| (class, owner, hash(new)))
            } else {
                let Some(named::Data::Composite(f)) = self.objects.types.get(&owner).map(|t| &t.kind) else { continue; };
                match self.field_number(owner, &name) {
                    Some(at) if at == target.2 => continue,
                    Some(at) => Some((class, owner, at)),
                    // Renamed where it was.
                    None if u32::try_from(f.len()) == Ok(number) => continue,
                    None => None,
                }
            };
            let Some(text) = self.objects.comments.get(&target).map(|c| c.1.clone()) else { continue; };
            self.set_comment(target, "")?;
            if let Some(to) = moved { self.set_comment(to, &text)?; }
        }
        let gone: Vec<Target3> = self.objects.comments.keys().copied().filter(|&t| !self.comment_exists(t)).collect();
        for target in gone { self.set_comment(target, "")?; }
        Ok(())
    }

    /// The comment of an object, `class` being its catalog if one was named.
    pub(super) fn description(&self, class: Option<u32>, oid: u32, sub: u32) -> Option<String> {
        if class.map_or(true, |c| c == RELATION) {
            let column = usize::try_from(sub).unwrap_or(usize::MAX);
            if let Some(text) = self.tables.holder(oid).and_then(|t| t.comments.get(&(oid, column))) { return Some(text.clone()); }
        }
        if sub == 0 && class.map_or(true, |c| c == NAMESPACE) {
            if let Some(s) = self.spaces.get(&oid).filter(|s| !s.comment.is_empty()) { return Some(s.comment.clone()); }
        }
        // Only these have comments under another key or built-in ones.
        if let Some(c) = class.filter(|c| !matches!(*c, CONSTRAINT | DATABASE | EXTENSION | lo_catalog::CLASS | languages::CLASS | 3600..=3764)) {
            return self.objects.comments.get(&(c, oid, sub)).map(|c| c.1.clone()).filter(|text| text != "\0");
        }
        self.description_rows().into_iter()
            .find(|row| row.0 == oid && row.2 == sub && class.map_or(!shared(row.1), |c| c == row.1))
            .map(|row| row.3)
    }

    /// The object, class, sub-object and text of each comment that isn't in a
    /// table or schema record, with those that are built in.
    fn description_rows(&self) -> Vec<(u32, u32, u32, String)> {
        let mut out = Vec::new();
        for (&(class, id, sub), (_, text)) in &self.objects.comments {
            let (id, sub) = if class == CONSTRAINT {
                let Some((oid, _)) = self.constraint(id, sub) else { continue; };
                (oid, 0)
            } else { (id, sub) };
            out.push((id, class, sub, text.clone()));
        }
        let builtin = [(1, DATABASE, "default template for new databases"), (4, DATABASE, "unmodifiable empty database"),
            (5, DATABASE, "default administrative connection database"), (PLPGSQL, EXTENSION, "PL/pgSQL procedural language")];
        let languages = languages::LANGUAGES.map(|(id, _, text)| (id, languages::CLASS, text));
        for (id, class, text) in builtin.into_iter().chain(languages) {
            if !self.objects.comments.contains_key(&(class, id, 0)) { out.push((id, class, 0, text.to_string())); }
        }
        out.extend(system::text_search_comments());
        out.extend(self.large_comments().unwrap_or_default().into_iter().map(|(id, text)| (id, lo_catalog::CLASS, 0, text)));
        out.retain(|row| row.3 != "\0");
        out
    }

    /// The rows of `pg_description` or `pg_shdescription`.
    pub(super) fn comment_rows(&self, rows: &mut system::Rows) {
        let of_shared = rows.table.name == "pg_shdescription";
        let id = |n: u32| Value::Int8(i64::from(n));
        let number = |n: u32| Value::Int4(i32::try_from(n).unwrap_or(0));
        for (oid, class, sub, text) in self.description_rows() {
            if shared(class) != of_shared { continue; }
            if of_shared {
                rows.push(&[("objoid", id(oid)), ("classoid", id(class)), ("description", Value::Text(text))]);
            } else {
                rows.push(&[("objoid", id(oid)), ("classoid", id(class)), ("objsubid", number(sub)), ("description", Value::Text(text))]);
            }
        }
        if of_shared { return; }
        for (&oid, s) in &self.spaces {
            if s.comment.is_empty() { continue; }
            rows.push(&[("objoid", id(oid)), ("classoid", id(NAMESPACE)), ("objsubid", number(0)), ("description", Value::Text(s.comment.clone()))]);
        }
    }
}
